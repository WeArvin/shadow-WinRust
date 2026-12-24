use super::*;

/// Calls `go` for every `on <name>` block of the loaded mods.
pub(super) fn event(name: &str, mut go: impl FnMut(Arc<Script>, rhai::FnPtr)) {
    for sc in scripts().into_iter().flatten() {
        for (ev, f) in &sc.on {
            if ev == name {
                go(sc.clone(), f.clone());
            }
        }
    }
}

pub(super) unsafe extern "system" fn win_event(_: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK, ev: u32, h: HWND, obj: i32, child: i32, _: u32, _: u32) {
    if obj != 0 || child != 0 || !script_host::is_real_window(h) {
        return;
    }
    let name = if ev == EVENT_SYSTEM_FOREGROUND { "window_focused" } else { "window_opened" };
    let Some(w) = script_host::WinHost.windows().into_iter().find(|w| w.hwnd == h as i64) else { return };
    event(name, |sc, f| fire(sc, f, (w.clone(),)));
}

/// WM_CLIPBOARDUPDATE: the `on clipboard(text)` blocks, at most twice a second.
pub unsafe fn clipboard_changed() {
    let now = Instant::now();
    if rt(|r| r.clip_at.is_some_and(|t| now.duration_since(t) < Duration::from_millis(500))) {
        return;
    }
    rt(|r| r.clip_at = Some(now));
    let text = get_clip();
    event("clipboard", |sc, f| fire(sc, f, (text.clone(),)));
}

/// The search card's rows from the mods' `search` blocks (called on the card's worker thread).
pub fn search_rows(q: &str, all: &Scripts) -> Vec<String> {
    let mut v = vec![];
    for sc in all.iter().flatten() {
        for f in &sc.search {
            if let Ok(d) = sc.call(f, (q.to_string(),)) {
                for (title, sub, act) in Script::rows(d) {
                    // a row's open: is open() by another name: same permission and host check, else the
                    // row only copies its title, like a plain string row
                    let act = match act.strip_prefix("open:").map(str::to_string) {
                        Some(u) if sc.perms.may_open(&u) => format!("sopen:{u}"),
                        Some(_) => format!("copy:{title}"),
                        None => act,
                    };
                    let sub = if sub.is_empty() { tf!("Мод {}", "Mod {}", ja: "MOD {}", pt: "Mod {}", zh: "模组 {}", tw: "模組 {}", uk: "Мод {}", sc.name) } else { sub };
                    v.push(quick::row(&title, &sub, "\u{EA86}", &act));
                }
            }
        }
    }
    v
}

/// The last typed characters, matched against the mods' expand triggers. Bounded on purpose (A4-08):
/// at most 64 characters, forgotten when the foreground window changes or 5 seconds pass without a
/// keystroke, so a trigger typed half in one app (or half an hour ago) never completes in another and
/// the buffer never holds more of the user's typing than a trigger needs.
pub(super) struct Typed {
    text: String,
    fg: isize,
    at: Option<Instant>,
}

impl Typed {
    pub(super) const fn new() -> Self {
        Typed { text: String::new(), fg: 0, at: None }
    }
    pub(super) fn clear(&mut self) {
        self.text.clear();
        self.at = None;
    }
    /// A keystroke in foreground window `fg` at `now`: a different window or a stale buffer starts over.
    fn refresh(&mut self, fg: isize, now: Instant) {
        if fg != self.fg || self.at.is_some_and(|t| now.duration_since(t) > Duration::from_secs(5)) {
            self.text.clear();
        }
        self.fg = fg;
        self.at = Some(now);
    }
    fn push(&mut self, s: &str) {
        self.text.push_str(s);
        let cut = self.text.char_indices().rev().nth(63).map_or(0, |(i, _)| i);
        self.text.drain(..cut);
    }
}

/// Is the focused control a classic password edit (`Edit` class with ES_PASSWORD)? Then keystrokes are
/// not recorded at all. Browsers and UIA-only fields do not expose this; the buffer bounds above are
/// what covers those. Cached by focus handle: the hook runs on every keystroke.
unsafe fn password_focus(fg: HWND) -> bool {
    static CACHE: Mutex<(isize, bool)> = Mutex::new((0, false));
    let mut info: GUITHREADINFO = zeroed();
    info.cbSize = size_of::<GUITHREADINFO>() as u32;
    if GetGUIThreadInfo(GetWindowThreadProcessId(fg, null_mut()), &mut info) == 0 || info.hwndFocus.is_null() {
        return false;
    }
    let focus = info.hwndFocus;
    let (cached, verdict) = *CACHE.lock().unwrap();
    if cached == focus as isize && cached != 0 {
        return verdict;
    }
    let mut cls = [0u16; 32];
    let n = GetClassNameW(focus, cls.as_mut_ptr(), cls.len() as i32).max(0) as usize;
    let verdict = String::from_utf16_lossy(&cls[..n]).eq_ignore_ascii_case("Edit") && GetWindowLongW(focus, GWL_STYLE) & ES_PASSWORD != 0;
    *CACHE.lock().unwrap() = (focus as isize, verdict);
    verdict
}

/// Text expansions: only the user's own keystrokes count (injected ones, ours included, are skipped);
/// Ctrl / Alt shortcuts, Enter, Tab, arrows and clicks start over.
pub(super) unsafe extern "system" fn kb_hook(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let k = &*(l as *const KBDLLHOOKSTRUCT);
    if n >= 0 && (w == WM_KEYDOWN as usize || w == WM_SYSKEYDOWN as usize) && k.flags & LLKHF_INJECTED == 0 {
        let down = |vk: u16| GetAsyncKeyState(vk as i32) < 0;
        let fg = GetForegroundWindow();
        let mut typed = TYPED.lock().unwrap();
        if password_focus(fg) {
            typed.clear(); // never record password typing, and forget what came before it
        } else {
            typed.refresh(fg as isize, Instant::now());
            match k.vkCode as u16 {
                VK_BACK => _ = typed.text.pop(),
                VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_CAPITAL => {}
                _ if (down(VK_CONTROL) && !down(VK_MENU)) || (down(VK_MENU) && !down(VK_CONTROL)) || down(VK_LWIN) || down(VK_RWIN) => typed.clear(),
                vk => {
                    let mut state = [0u8; 256];
                    if down(VK_SHIFT) {
                        state[VK_SHIFT as usize] = 0x80;
                    }
                    if GetKeyState(VK_CAPITAL as i32) & 1 != 0 {
                        state[VK_CAPITAL as usize] = 1;
                    }
                    let layout = GetKeyboardLayout(GetWindowThreadProcessId(fg, null_mut()));
                    let mut buf = [0u16; 8];
                    // flag 4: do not change the keyboard state (dead keys keep working in the app)
                    let r = ToUnicodeEx(vk as u32, k.scanCode, state.as_ptr(), buf.as_mut_ptr(), buf.len() as i32, 4, layout);
                    match String::from_utf16(&buf[..r.max(0) as usize]) {
                        Ok(s) if r > 0 && !s.chars().any(char::is_control) => {
                            typed.push(&s);
                            let hit = EXPAND.lock().unwrap().iter().position(|(t, _, _)| typed.text.ends_with(t.as_str()));
                            if let Some(i) = hit {
                                typed.clear();
                                PostMessageW(MAIN.load(Relaxed) as HWND, WM_EXPAND, i, 0);
                            }
                        }
                        _ => typed.clear(),
                    }
                }
            }
        }
    }
    CallNextHookEx(null_mut(), n, w, l)
}

/// WM_EXPAND: the trigger was just typed; erase it and type the block's text.
pub fn expand(i: usize) {
    let Some((trigger, si, bi)) = EXPAND.lock().unwrap().get(i).cloned() else { return };
    let Some(sc) = scripts().get(si).cloned().flatten() else { return };
    std::thread::spawn(move || {
        let Some(f) = sc.expand.get(bi).map(|x| x.1.clone()) else { return };
        if let Ok(v) = sc.call(&f, ()) {
            let text = if v.is_unit() { String::new() } else { v.to_string() };
            std::thread::sleep(Duration::from_millis(30)); // let the trigger's last key reach the app first
            script_host::backspaces(trigger.chars().count());
            script_host::type_unicode(&text);
        }
    });
}

/// `rs-launcher --check <file.rhai>`: loads the mod in a sandbox that does nothing and prints what it registers or
/// what is wrong (to the console it was started from). Exit code 0 = fine.
pub fn check_cli(path: &str) -> i32 {
    use std::io::Write;
    use windows_sys::Win32::System::Console::{AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
    // stdout when the caller redirected it (a pipe, CI), else the console it was started from
    let redirected = unsafe {
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        !h.is_null() && h != INVALID_HANDLE_VALUE
    };
    let mut out: Box<dyn Write> = if redirected {
        Box::new(std::io::stdout())
    } else {
        unsafe { AttachConsole(u32::MAX) };
        winrust_common::utf8_console();
        fs::OpenOptions::new().write(true).open("CONOUT$").map_or_else(|_| Box::new(std::io::sink()) as Box<dyn Write>, |f| Box::new(f))
    };
    let src = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(out, "{path}: {e}");
            return 2;
        }
    };
    match script::check(&src) {
        Ok(s) => {
            let _ = writeln!(out, "OK: {}", script::header(&src, "name").unwrap_or(path));
            let _ = writeln!(out, "  hotkeys {}, commands {}, every {}, at {}, on {}, widgets {}, search {}, expand {}", s.hotkeys.len(), s.commands.len(), s.every.len(), s.at.len(), s.on.len(), s.widgets.len(), s.search.len(), s.expand.len());
            for p in s.perms.describe() {
                let _ = writeln!(out, "  permission: {p}");
            }
            0
        }
        Err(e) => {
            let _ = writeln!(out, "{path}: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_buffer_forgets_on_window_change_and_timeout() {
        let t0 = Instant::now();
        let mut typed = Typed::new();
        typed.refresh(1, t0);
        typed.push(";mai");
        typed.refresh(1, t0 + Duration::from_secs(4));
        typed.push("l");
        assert_eq!(typed.text, ";mail", "same window, in time: the trigger completes");
        typed.refresh(2, t0 + Duration::from_secs(4));
        assert_eq!(typed.text, "", "another foreground window starts over (A4-08)");
        typed.push(";mai");
        typed.refresh(2, t0 + Duration::from_secs(10));
        assert_eq!(typed.text, "", "more than 5 s without a keystroke starts over (A4-08)");
        typed.push(&"x".repeat(100));
        assert_eq!(typed.text.chars().count(), 64, "the buffer itself is capped");
    }
}
