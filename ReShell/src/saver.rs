//! Replacement for SuperSaver.ps1: 60 Hz, Power Saver-based scheme, launchers closed.
//! `on` first saves the active scheme GUID and refresh rate (saver_state.txt); `off` restores
//! exactly those, so a custom plan — e.g. one with sleep/display timeouts set to never — comes
//! back untouched instead of a hardcoded Balanced (A2-16).
use std::{fs, path::PathBuf, process::Command};
use windows_sys::Win32::Graphics::Gdi::*;

const NAME: &str = "SuperSaver";
const SAVER: &str = "a1841308-3541-4fab-bc81-f71556f20b4a"; // built-in Power Saver
const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
const BRIGHTNESS: &str = "aded5e82-b909-4619-9949-f5d71dac0bcb"; // SUB_VIDEO / VIDEO BRIGHTNESS
const SUB_VIDEO: &str = "7516b95f-f776-4464-8c53-06167f40cc99";
const LAUNCHERS: &[&str] = &["steam", "steamwebhelper", "Discord", "EpicGamesLauncher", "Battle.net", "RiotClientServices", "GalaxyClient", "EADesktop", "Origin"];

fn hz_file() -> PathBuf {
    crate::data_dir().join("saver_hz.txt") // pre-A2-16 saves; read on 'off' only when no state file exists
}

fn state_file() -> PathBuf {
    crate::data_dir().join("saver_state.txt")
}

/// What `on` found before changing anything, and `off` must put back.
#[derive(Debug, PartialEq)]
struct Saved {
    scheme: String,
    hz: u32,
}

fn format_state(saved: &Saved) -> String {
    format!("scheme={}\nhz={}\n", saved.scheme, saved.hz)
}

fn parse_state(text: &str) -> Option<Saved> {
    let mut scheme = None;
    let mut hz = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("scheme=") {
            scheme = guid_in(v.trim());
        } else if let Some(v) = line.strip_prefix("hz=") {
            hz = v.trim().parse().ok();
        }
    }
    Some(Saved { scheme: scheme?, hz: hz? })
}

fn read_state() -> Option<Saved> {
    parse_state(&fs::read_to_string(state_file()).ok()?)
}

fn write_state(saved: &Saved) -> bool {
    let tmp = crate::data_dir().join("saver_state.txt.tmp");
    fs::write(&tmp, format_state(saved)).is_ok() && fs::rename(&tmp, state_file()).is_ok()
}

/// What `off` should activate. Balanced is only the legacy fallback: a saver switched on before
/// state saving existed, still active, with nothing saved to restore. When another plan is active
/// (the user already switched, or saver was never on) it is left exactly as it is.
#[derive(Debug, PartialEq)]
enum Restore {
    Saved(String),
    KeepActive,
    LegacyBalanced,
}

fn restore_target(saved: Option<&str>, active: Option<&str>, saver: Option<&str>) -> Restore {
    if let Some(g) = saved {
        if Some(g) != saver {
            return Restore::Saved(g.to_owned());
        }
    }
    if active.is_some() && active == saver {
        Restore::LegacyBalanced
    } else {
        Restore::KeepActive
    }
}

fn devmode() -> DEVMODEA {
    let mut dm: DEVMODEA = unsafe { std::mem::zeroed() };
    dm.dmSize = size_of::<DEVMODEA>() as u16;
    unsafe { EnumDisplaySettingsA(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm) };
    dm
}

fn get_hz() -> u32 { devmode().dmDisplayFrequency }

fn set_hz(hz: u32) -> bool {
    let mut dm = devmode();
    dm.dmDisplayFrequency = hz;
    dm.dmFields = DM_DISPLAYFREQUENCY;
    // CDS_TEST first so an unsupported rate never touches the display; flags 0 = this session only
    unsafe { ChangeDisplaySettingsA(&dm, CDS_TEST) == DISP_CHANGE_SUCCESSFUL && ChangeDisplaySettingsA(&dm, 0) == DISP_CHANGE_SUCCESSFUL }
}

fn powercfg(args: &[&str]) -> String {
    Command::new("powercfg").args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn powercfg_ok(args: &[&str]) -> bool {
    Command::new("powercfg").args(args).output().is_ok_and(|o| o.status.success())
}

/// GUID of the scheme in force now, from `powercfg /getactivescheme`.
fn active_scheme() -> Option<String> {
    guid_in(&powercfg(&["/getactivescheme"]))
}

/// GUID of our scheme from `powercfg /l`, if it exists.
fn find_scheme() -> Option<String> {
    powercfg(&["/l"]).lines().find(|l| l.contains(NAME)).and_then(guid_in)
}

/// The GUID on a line of powercfg's output, found by its shape: the label before it is translated.
fn guid_in(s: &str) -> Option<String> {
    let guid = |w: &&str| w.len() == 36 && w.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() });
    // Lowercased: /l, /getactivescheme and the saved state must compare equal for the same scheme.
    s.split_whitespace().find(guid).map(|g| g.to_ascii_lowercase())
}

pub fn run(on: bool) -> i32 {
    let existing = find_scheme();
    if !on {
        return off(existing);
    }
    let active = active_scheme();
    let already_on = existing.is_some() && active == existing;
    let cur = get_hz();
    if !already_on {
        // Save the prior plan and rate before touching either; without that, 'off' could not put
        // them back, so refuse to switch rather than strand the machine on a guessed plan.
        let saved = read_state();
        // A state saved by an earlier 'on' that never finished (still on that scheme) is the
        // original prior state; a rate already at 60 likewise keeps the saved original rate.
        let scheme = match &saved {
            Some(s) if Some(&s.scheme) == active.as_ref() => Some(s.scheme.clone()),
            _ => active.clone(),
        };
        let hz = if cur == 60 { saved.as_ref().map_or(60, |s| s.hz) } else { cur };
        let Some(scheme) = scheme.filter(|g| Some(g) != existing.as_ref()) else {
            eprintln!("{}", winrust_common::t!("could not read the active power scheme; saver not switched on", "could not read the active power scheme; saver not switched on", tw: "無法讀取目前的電源計劃；未開啟省電模式", uk: "не вдалося прочитати активну схему живлення; ощадний режим не увімкнено"));
            return 1;
        };
        if !write_state(&Saved { scheme, hz }) {
            eprintln!("{}", winrust_common::t!("could not save the current power state; saver not switched on", "could not save the current power state; saver not switched on", tw: "無法儲存目前的電源狀態；未開啟省電模式", uk: "не вдалося зберегти поточний стан живлення; ощадний режим не увімкнено"));
            return 1;
        }
        let _ = fs::remove_file(hz_file()); // superseded by the state file; a stale rate must not win later
    }
    if cur != 60 && !set_hz(60) {
        eprintln!("{}", winrust_common::t!("60 Hz not supported on this display", "60 Hz not supported on this display", tw: "這部顯示器不支援 60 Hz", uk: "60 Гц не підтримується на цьому дисплеї"));
    }
    let mut kill = Command::new("taskkill");
    kill.arg("/F");
    for n in LAUNCHERS { kill.args(["/IM", &format!("{n}.exe")]); }
    let _ = kill.output(); // not running -> error exit, ignored on purpose

    let g = match existing.or_else(|| guid_in(&powercfg(&["/duplicatescheme", SAVER]))) {
        Some(g) => g,
        None => { eprintln!("{}", winrust_common::t!("could not create power scheme", "could not create power scheme", tw: "無法建立電源計劃", uk: "не вдалося створити схему живлення")); return 1; }
    };
    powercfg(&["/changename", &g, NAME, "Max battery life"]);
    // DC = on battery: CPU 40%, no turbo, passive cooling, screen off 1 min, sleep 10 min, brightness 20%
    for (sub, set, v) in [
        ("SUB_PROCESSOR", "PROCTHROTTLEMAX", "40"), ("SUB_PROCESSOR", "PERFBOOSTMODE", "0"), ("SUB_PROCESSOR", "SYSCOOLPOL", "0"),
        ("SUB_VIDEO", "VIDEOIDLE", "60"), ("SUB_SLEEP", "STANDBYIDLE", "600"), (SUB_VIDEO, BRIGHTNESS, "20"),
    ] {
        powercfg(&["/setdcvalueindex", &g, sub, set, v]);
    }
    if powercfg_ok(&["/setactive", &g]) { 0 } else { 1 }
}

/// Restores the scheme and rate `on` saved, then removes the SuperSaver scheme. The state file is
/// kept when a restore step fails, so running `off` again retries instead of forgetting the prior
/// plan. Only the primary display's rate is handled, as before.
fn off(existing: Option<String>) -> i32 {
    let saved = read_state();
    let active = active_scheme();
    let mut ok = true;
    let mut resolved = true; // nothing left for a retry of 'off' to restore
    match restore_target(saved.as_ref().map(|s| s.scheme.as_str()), active.as_deref(), existing.as_deref()) {
        Restore::Saved(g) => {
            if active.as_deref() != Some(&g) && !powercfg_ok(&["/setactive", &g]) {
                // The saved scheme is gone (deleted since 'on'): fall back only if SuperSaver is
                // still the active one; a plan the user picked meanwhile stays.
                ok = false;
                eprintln!("{}", winrust_common::t!("the saved power scheme no longer exists", "the saved power scheme no longer exists", tw: "已儲存的電源計劃已不存在", uk: "збереженої схеми живлення більше не існує"));
                if active.is_some() && active == existing {
                    resolved = powercfg_ok(&["/setactive", BALANCED]);
                }
            }
        }
        Restore::LegacyBalanced => { ok = powercfg_ok(&["/setactive", BALANCED]); }
        Restore::KeepActive => {}
    }
    if let Some(g) = &existing {
        if active_scheme().as_deref() != Some(g) {
            powercfg(&["/d", g]);
        }
    }
    let hz = saved.as_ref().map(|s| s.hz).or_else(|| fs::read_to_string(hz_file()).ok().and_then(|s| s.trim().parse().ok()));
    if let Some(hz) = hz {
        if get_hz() != hz && !set_hz(hz) {
            ok = false;
            resolved = false;
        }
    }
    if resolved {
        let _ = fs::remove_file(state_file());
        let _ = fs::remove_file(hz_file());
    }
    if ok { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_guid() {
        let id = "a1841308-3541-4fab-bc81-f71556f20b4a";
        for line in [format!("Power Scheme GUID: {id}  (SuperSaver)"), format!("GUID схемы питания: {id}  (SuperSaver)")] {
            assert_eq!(super::guid_in(&line).as_deref(), Some(id));
        }
        assert_eq!(super::guid_in("nothing"), None);
    }

    #[test]
    fn state_round_trips_and_rejects_garbage() {
        let saved = super::Saved { scheme: "381b4222-f694-41f0-9685-ff5bb260df2e".into(), hz: 144 };
        assert_eq!(super::parse_state(&super::format_state(&saved)), Some(saved));
        assert_eq!(super::parse_state("scheme=nope\nhz=144\n"), None);
        assert_eq!(super::parse_state("hz=144\n"), None);
        assert_eq!(super::parse_state(""), None);
    }

    #[test]
    fn off_restores_the_saved_scheme_and_otherwise_leaves_the_plan_alone() {
        use super::{Restore, restore_target};
        let (custom, saver, balanced) = ("aaaaaaaa-1111-2222-3333-444444444444", "bbbbbbbb-1111-2222-3333-444444444444", super::BALANCED);
        // The A2-16 case: a custom (never-sleep) plan was active before 'on'; it comes back.
        assert_eq!(restore_target(Some(custom), Some(saver), Some(saver)), Restore::Saved(custom.into()));
        assert_eq!(restore_target(Some(balanced), Some(saver), Some(saver)), Restore::Saved(balanced.into()), "Balanced only when it really was the prior plan");
        // Saver never on / user already switched: do not stomp the current plan.
        assert_eq!(restore_target(None, Some(custom), Some(saver)), Restore::KeepActive);
        assert_eq!(restore_target(None, Some(custom), None), Restore::KeepActive);
        assert_eq!(restore_target(None, None, Some(saver)), Restore::KeepActive, "unknown active plan: guess nothing");
        // Legacy: switched on before state saving, still active, nothing saved.
        assert_eq!(restore_target(None, Some(saver), Some(saver)), Restore::LegacyBalanced);
        // A saved scheme that is the saver itself is no prior state at all.
        assert_eq!(restore_target(Some(saver), Some(custom), Some(saver)), Restore::KeepActive);
    }
}
