use super::*;

/// A newer signed release than this one, found by the installer window (None until found, or when up to date).
pub(crate) static NEWER: Mutex<Option<String>> = Mutex::new(None);

/// This build's version. Not the installed one: an old WinRust.exe then called itself new and hid the update (#311).
pub(crate) fn current() -> &'static str {
    concat!("v", env!("CARGO_PKG_VERSION"))
}

/// Asks GitHub for the latest signed manifest (only to compare versions, nothing is installed); remembers a newer one in `NEWER`.
pub(crate) fn look_for_update() -> Option<String> {
    let r = probe().ok().flatten();
    *NEWER.lock().unwrap() = r.clone();
    r
}

pub(super) fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Checks real internet reachability through Windows' documented `INetworkListManager` COM API.
pub(crate) fn internet_online() -> bool {
    use windows::Win32::Networking::NetworkListManager::{INetworkListManager, NLM_CONNECTIVITY_IPV4_INTERNET, NLM_CONNECTIVITY_IPV6_INTERNET, NetworkListManager};
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(nlm) = CoCreateInstance::<_, INetworkListManager>(&NetworkListManager, None, CLSCTX_ALL) else {
            return false;
        };
        let Ok(c) = nlm.GetConnectivity() else {
            return false;
        };
        (c.0 & (NLM_CONNECTIVITY_IPV4_INTERNET.0 | NLM_CONNECTIVITY_IPV6_INTERNET.0)) != 0
    }
}

pub(super) fn save_state(latest: Option<&str>, note: &str) {
    let _ = i18n::install::write_update_state(now_secs(), latest, note);
}


/// Background headless loop (`WinRust.exe autoupdate watch`): no window, no tray icon.
/// - Boot offline -> wait quietly until internet returns, then check immediately.
/// - No update -> wait 1 hour (even if internet drops mid-hour, finish the 1-hour timer).
/// - Timer ends offline -> stop timer and wait for internet to come back, then check immediately.
pub(crate) fn autoupdate_watch() -> Result<String, String> {
    watch_loop(false)
}

/// `autoupdate watch --handoff`: the new WinRust.exe taking over from a watcher whose self was
/// swapped under it (A1-02). Waits for the old watcher to release the watch lock and exit.
pub(crate) fn autoupdate_watch_handoff() -> Result<String, String> {
    watch_loop(true)
}

fn watch_loop(wait_for_lock: bool) -> Result<String, String> {
    if !autoupdate_enabled() {
        return Ok(t!("автообновление отключено", "autoupdate: disabled", ja: "自動更新: 無効", pt: "autoupdate: desativado", zh: "自动更新：已禁用", es: "autoupdate: desactivado", de: "autoupdate: deaktiviert", fr: "autoupdate : désactivé", tr: "autoupdate: devre dışı", tw: "自動更新：已停用", ko: "자동 업데이트: 사용 안 함", uk: "автооновлення: вимкнено").into());
    }
    let mut lock = WatchLock::acquire();
    if wait_for_lock {
        for _ in 0..120 {
            if lock.is_some() {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(500));
            lock = WatchLock::acquire();
        }
    }
    let Some(_lock) = lock else {
        return Ok("autoupdate watch: already running".into());
    };
    const POLL_SECS: u64 = 15;
    let mut phase = schedule::initial_phase(internet_online());
    let mut notified_ver: Option<String> = None;
    loop {
        if !autoupdate_enabled() {
            return Ok(t!("автообновление отключено", "autoupdate: disabled", ja: "自動更新: 無効", pt: "autoupdate: desativado", zh: "自动更新：已禁用", es: "autoupdate: desactivado", de: "autoupdate: deaktiviert", fr: "autoupdate : désactivé", tr: "autoupdate: devre dışı", tw: "自動更新：已停用", ko: "자동 업데이트: 사용 안 함", uk: "автооновлення: вимкнено").into());
        }
        if phase == schedule::Phase::CheckNow {
            if !internet_online() {
                phase = schedule::Phase::WaitForNetwork;
                continue;
            }
            if i18n::install::notify_only_enabled() {
                match probe_latest() {
                    Ok(Some(v)) => {
                        if notified_ver.as_deref() != Some(v.as_str()) {
                            notified_ver = Some(v.clone());
                            notify_user_update(&v);
                        }
                    }
                    Ok(None) => {
                        notified_ver = None;
                    }
                    Err(e) => {
                        log(&format!("autoupdate watch: {e}"));
                    }
                }
            } else {
                // Default matches upstream behavior: silent background apply when Auto-update is on.
                let ver_before = tracked_version();
                match autoupdate(None) {
                    Ok(_m) => {
                        notified_ver = None;
                        let ver_after = tracked_version();
                        if ver_after != ver_before {
                            let stale = i18n::install::stale_components(&i18n::install::installed_components());
                            if !stale.is_empty() {
                                notify_user_update(&ver_after);
                            }
                        }
                    }
                    Err(e) => {
                        log(&format!("autoupdate watch: {e}"));
                    }
                }
            }
            // A1-02: a newer WinRust.exe is on disk than this image: hand the watch over to it
            // (it waits for our lock) and exit, instead of running the old updater until reboot.
            // The boot task alone would not relaunch us (boot trigger, IgnoreNew), so spawn first;
            // if the spawn fails, keep watching with the old image rather than none.
            if self_swapped_under_us() {
                match Command::new(self_exe()).args(["autoupdate", "watch", "--handoff"])
                    .creation_flags(0x0800_0000).stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
                    Ok(_) => {
                        log("autoupdate watch: handing over to the updated WinRust.exe");
                        return Ok("autoupdate watch: handed over to the updated WinRust.exe".into());
                    }
                    Err(e) => log(&format!("autoupdate watch: handoff spawn failed, keeping old watcher: {e}")),
                }
            }
            phase = schedule::after_check();
        }
        thread::sleep(std::time::Duration::from_secs(POLL_SECS));
        phase = schedule::step(phase, POLL_SECS, internet_online());
    }
}

/// Launches the fullscreen-safe update popup (`WinRust Updater.exe --notify <ver>`).
/// From an interactive session it checks `is_fullscreen_or_busy()` first; from Session 0 (SYSTEM)
/// it launches into the active console user's session so the popup itself checks fullscreen state there.
pub(crate) fn notify_user_update(version: &str) {
    let exe = {
        let s = self_exe();
        let u = i18n::install::updater_exe();
        if i18n::install::settings_installed() && s.is_file() {
            s
        } else if u.is_file() {
            u
        } else {
            s
        }
    };
    if !exe.is_file() {
        return;
    }
    let mut my_session = 0u32;
    let ok = unsafe {
        use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
        ProcessIdToSessionId(std::process::id(), &mut my_session) != 0
    };
    if ok && my_session != 0 {
        if i18n::install::is_fullscreen_or_busy() {
            return;
        }
        let _ = Command::new(exe).args(["--notify", version]).creation_flags(0x0800_0000).spawn();
        return;
    }
    // Session 0 (SYSTEM watcher): launch inside the active console user's session.
    let _ = spawn_notify_in_console_session(&exe, version);
}

pub(super) fn spawn_notify_in_console_session(exe: &Path, version: &str) -> bool {
    use windows_sys::Win32::{
        Security::{DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, TOKEN_ALL_ACCESS, TokenLinkedToken, TokenPrimary},
        System::{
            RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken},
            Threading::{CREATE_NO_WINDOW, CreateProcessAsUserW, PROCESS_INFORMATION, STARTUPINFOW},
        },
    };
    unsafe {
        let sid = WTSGetActiveConsoleSessionId();
        if sid == u32::MAX {
            return false;
        }
        let mut user_tok: HANDLE = null_mut();
        if WTSQueryUserToken(sid, &mut user_tok) == 0 {
            return false;
        }
        // Prefer linked elevated token so a requireAdministrator exe can open inside the user's session without error 740.
        let mut linked: HANDLE = null_mut();
        let mut ret = 0u32;
        let use_tok = if GetTokenInformation(user_tok, TokenLinkedToken, (&mut linked as *mut HANDLE).cast(), size_of::<HANDLE>() as u32, &mut ret) != 0 && !linked.is_null() {
            linked
        } else {
            user_tok
        };
        let mut prim: HANDLE = null_mut();
        let dup = DuplicateTokenEx(use_tok, TOKEN_ALL_ACCESS, null(), SecurityImpersonation, TokenPrimary, &mut prim) != 0;
        if !linked.is_null() {
            CloseHandle(linked);
        }
        CloseHandle(user_tok);
        if !dup {
            return false;
        }
        let mut cmd = wide(&format!("\"{}\" --notify {}", exe.display(), version));
        let mut si: STARTUPINFOW = zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        let desktop = wide(r"winsta0\default");
        si.lpDesktop = desktop.as_ptr() as *mut u16;
        let mut pi: PROCESS_INFORMATION = zeroed();
        let started = CreateProcessAsUserW(prim, null(), cmd.as_mut_ptr(), null(), null(), 0, CREATE_NO_WINDOW, null(), null(), &si, &mut pi) != 0;
        CloseHandle(prim);
        if started {
            CloseHandle(pi.hProcess);
            CloseHandle(pi.hThread);
        }
        started
    }
}

/// Debug watcher for PowerShell testing: uses a short `interval_secs` (e.g. 10) instead of 3600
/// and prints every connectivity/timer transition live without installing anything.
#[cfg(debug_assertions)]
pub(crate) fn autoupdate_watch_debug(interval_secs: u64, mut say: impl FnMut(&str)) -> Result<String, String> {
    let interval = interval_secs.max(3);
    let poll = (interval / 5).clamp(1, 5);
    let mut online = internet_online();
    let mut phase = schedule::initial_phase(online);
    say(&format!("debug-watch: interval={interval}s poll={poll}s online={online} start={phase:?}"));
    for tick in 1..=200 {
        if phase == schedule::Phase::CheckNow {
            if !online {
                phase = schedule::Phase::WaitForNetwork;
                say(&format!("[tick {tick}] OFFLINE -> WaitForNetwork (stopped timer)"));
            } else {
                let res = probe_latest();
                say(&format!("[tick {tick}] ONLINE CheckNow -> {res:?}"));
                phase = schedule::Phase::WaitTimer { remaining_secs: interval };
                say(&format!("[tick {tick}] -> WaitTimer({interval}s)"));
            }
        }
        thread::sleep(std::time::Duration::from_secs(poll));
        online = internet_online();
        let next = schedule::step(phase, poll, online);
        say(&format!("[tick {tick}] online={online} {phase:?} -> {next:?}"));
        phase = next;
    }
    Ok("debug-watch: finished".into())
}
