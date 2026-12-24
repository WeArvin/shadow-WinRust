//! Script mods (`*.rhai` in %APPDATA%\WinRust\mods\): the WinRust mod language, Rhai with a friendlier syntax on top and
//! a sandboxed API.
//!
//! ```text
//! // name: Battery guard
//! // author: someone
//! // description: warns when the battery runs low
//! // permissions: system
//! every 1.min {
//!     if battery() < 15 { say(`Battery ${battery()}%`) }
//! }
//! hotkey "Win+Shift+D" { copy(now()) }
//! ```
//!
//! Block statements (`hotkey`, `command`, `every`, `at`, `on`, `widget`, `search`, `expand`) are rewritten into plain Rhai
//! calls before compiling (`pre`), so line numbers stay the same. The script's top level runs once when it is loaded and
//! registers its blocks; the blocks run later on worker threads.
//!
//! The sandbox: no programs, no file access beyond the mod's own settings / data / log files, no imports, no eval, a cap
//! on operations. Anything that touches more needs a permission declared in the head comment, which the store shows
//! before installing: `clipboard`, `windows`, `system`, `keyboard`, `search` (read the search text),
//! `widget` (show text on the bar), `open`, `open:<host> <host>...`, `net:<host> <host>...`.
use rhai::{AST, Array, Dynamic, Engine, EvalAltResult, FnPtr, Map};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use winrust_common::{t, tf};

type Res<T> = Result<T, Box<EvalAltResult>>;


#[path = "script/engine.rs"]
mod engine;
#[path = "script/host.rs"]
mod host;
#[path = "script/syntax.rs"]
mod syntax;
pub use engine::friendly;
pub use host::{Host, NullHost, Perms, Win, may_open, perms_of};
pub use syntax::pre;
use engine::engine;
use host::{Pace, need, url_host};

// ---------------------------------------------------------------- the registry a script fills when it loads

#[derive(Default)]
struct Reg {
    hotkeys: Vec<(String, FnPtr)>,
    commands: Vec<(String, FnPtr)>,
    every: Vec<(f64, FnPtr)>,
    at: Vec<(String, FnPtr)>,
    on: Vec<(String, FnPtr)>,
    widgets: Vec<(String, f64, FnPtr)>,
    search: Vec<FnPtr>,
    expand: Vec<(String, FnPtr)>,
}

impl Reg {
    /// Push a registration, refusing past `max`: one mod must not register unbounded hotkeys, timers or
    /// widgets (each timer is a schedule entry, each hotkey a global squat) (A4-02).
    fn capped<T>(v: &mut Vec<T>, item: T, max: usize, what: &str) -> Res<()> {
        if v.len() >= max {
            return Err(tf!("мод регистрирует слишком много блоков {what} (предел {max})", "the mod registers too many {what} blocks (the limit is {max})", tw: "模組註冊的 {what} 區塊過多（上限 {max}）").into());
        }
        v.push(item);
        Ok(())
    }
}

/// The events `on` knows, with the permission each needs.
pub const EVENTS: &[(&str, &str)] = &[("window_opened", "windows"), ("window_focused", "windows"), ("battery", "system"), ("clipboard", "clipboard")];

pub struct Script {
    engine: Engine,
    ast: AST,
    pub ctx: Ctx,
    pub name: String,
    pub perms: Perms,
    pub hotkeys: Vec<(String, FnPtr)>,
    pub commands: Vec<(String, FnPtr)>,
    pub every: Vec<(f64, FnPtr)>,
    pub at: Vec<(String, FnPtr)>,
    pub on: Vec<(String, FnPtr)>,
    pub widgets: Vec<(String, f64, FnPtr)>,
    pub search: Vec<FnPtr>,
    pub expand: Vec<(String, FnPtr)>,
}

/// Where a mod keeps its own files: `<dir>\settings\<name>.ini`, `<dir>\data\<name>.txt`, `<dir>\logs\<name>.log`.
#[derive(Clone)]
pub struct Ctx {
    pub name: String,
    pub dir: PathBuf,
}

impl Ctx {
    fn file(&self, kind: &str, ext: &str) -> PathBuf {
        self.dir.join(kind).join(format!("{}.{ext}", self.name))
    }
    pub fn log_file(&self) -> PathBuf {
        self.file("logs", "log")
    }
    pub fn settings_file(&self) -> PathBuf {
        self.file("settings", "ini")
    }
    /// Appends a line to the mod's log (kept under 256 KB: an old half is dropped).
    pub fn log(&self, line: &str) {
        let f = self.log_file();
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let mut old = std::fs::read_to_string(&f).unwrap_or_default();
        if old.len() > 256 * 1024 {
            let mut half = old.len() / 2;
            while !old.is_char_boundary(half) {
                half += 1;
            }
            old = old[half..].to_string();
            if let Some(n) = old.find('\n') {
                old = old[n + 1..].to_string();
            }
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = std::fs::write(&f, format!("{old}[{stamp}] {line}\n"));
    }
}

/// `key = value` lines, values as written: the settings file is the user's, so C:\new or \\server stay what they are.
fn kv_read(f: &std::path::Path) -> Vec<(String, String)> {
    std::fs::read_to_string(f).unwrap_or_default().lines().filter(|l| !l.trim_start().starts_with(['#', ';'])).filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect()
}

fn kv_write(f: &std::path::Path, kv: &[(String, String)], head: &str) {
    let _ = std::fs::create_dir_all(f.parent().unwrap());
    let body: String = kv.iter().map(|(k, v)| format!("{k} = {}\n", v.replace(['\r', '\n'], " "))).collect();
    let _ = std::fs::write(f, format!("{head}{body}"));
}

/// The mod's own memory (`save` / `load`) holds any text on one line: \ and newlines escaped.
fn escape(v: &str) -> String {
    v.replace('\\', "\\\\").replace('\n', "\\n")
}

fn unescape(v: &str) -> String {
    let (mut out, mut it) = (String::new(), v.chars().peekable());
    while let Some(c) = it.next() {
        match (c, it.peek()) {
            ('\\', Some('n')) => out.push('\n'),
            ('\\', Some('\\')) => out.push('\\'),
            _ => {
                out.push(c);
                continue;
            }
        }
        it.next();
    }
    out
}


/// Compiles (after `pre`) and runs the top level once, which registers the blocks.
pub fn load(src: &str, host: Arc<dyn Host>, ctx: Ctx) -> Result<Script, String> {
    let src = src.trim_start_matches('\u{FEFF}'); // Notepad and PowerShell may save UTF-8 with a BOM
    let perms = perms_of(src);
    let reg = Arc::new(Mutex::new(Reg::default()));
    let pace = Arc::new(Pace::default()); // one open()/say() budget for the load and every later block
    let loader = engine(host.clone(), ctx.clone(), perms.clone(), Some(reg.clone()), pace.clone());
    let ast = loader.compile(pre(src)).map_err(|e| friendly(&EvalAltResult::ErrorParsing(*e.0, e.1)))?;
    loader.run_ast(&ast).map_err(|e| friendly(&e))?;
    drop(loader);
    let r = std::mem::take(&mut *reg.lock().unwrap());
    Ok(Script {
        engine: engine(host, ctx.clone(), perms.clone(), None, pace),
        ast,
        name: ctx.name.clone(),
        ctx,
        perms,
        hotkeys: r.hotkeys,
        commands: r.commands,
        every: r.every,
        at: r.at,
        on: r.on,
        widgets: r.widgets,
        search: r.search,
        expand: r.expand,
    })
}

/// Loads with a host that does nothing and a scratch folder: the store's check before saving and `rs-launcher --check`.
pub fn check(src: &str) -> Result<Script, String> {
    let dir = std::env::temp_dir().join(format!("winrust-mod-check-{}", std::process::id()));
    let r = load(src, Arc::new(NullHost), Ctx { name: "check".into(), dir: dir.clone() });
    let _ = std::fs::remove_dir_all(dir);
    r
}

impl Script {
    /// Runs a block; an error goes to the mod's log and comes back in words.
    pub fn call(&self, f: &FnPtr, args: impl rhai::FuncArgs) -> Result<Dynamic, String> {
        f.call::<Dynamic>(&self.engine, &self.ast, args).map_err(|e| {
            let m = friendly(&e);
            self.ctx.log(&format!("error: {m}"));
            m
        })
    }

    /// A widget's or search block's result as text rows: a string, an array of strings, or maps with `title`
    /// (and `subtitle`, `copy` / `open`).
    pub fn rows(v: Dynamic) -> Vec<(String, String, String)> {
        let one = |d: Dynamic| -> Option<(String, String, String)> {
            if let Some(m) = d.clone().try_cast::<Map>() {
                let get = |k: &str| m.get(k).map(|v| v.to_string()).unwrap_or_default();
                let title = get("title");
                let act = if m.contains_key("open") { format!("open:{}", get("open")) } else { format!("copy:{}", if m.contains_key("copy") { get("copy") } else { title.clone() }) };
                return (!title.is_empty()).then_some((title, get("subtitle"), act));
            }
            if d.is_unit() {
                return None;
            }
            let s = d.to_string();
            (!s.is_empty()).then(|| (s.clone(), String::new(), format!("copy:{s}")))
        };
        match v.clone().try_cast::<Array>() {
            Some(a) => a.into_iter().filter_map(one).take(8).collect(),
            None => one(v).into_iter().collect(),
        }
    }
}

/// `// name: ...`, `// author: ...`, `// description: ...`, `// permissions: ...` from the head comment.
/// Each field is capped at parse: an unbounded name or description could push the permissions out of
/// the install dialog, and an unbounded permissions line could hide hosts in its tail (A4-12). A cut
/// permissions line only loses permissions (fail closed); display adds its own ellipsis marker.
pub fn header<'a>(src: &'a str, key: &str) -> Option<&'a str> {
    let max = match key {
        "description" => 280,
        "permissions" => 512,
        _ => 64,
    };
    src.trim_start_matches('\u{FEFF}').lines().take_while(|l| l.trim_start().starts_with("//") || l.trim().is_empty()).find_map(|l| {
        let (k, v) = l.trim_start().trim_start_matches('/').split_once(':')?;
        k.trim().eq_ignore_ascii_case(key).then(|| {
            let v = v.trim();
            v.char_indices().nth(max).map_or(v, |(i, _)| &v[..i])
        })
    })
}

/// What "New mod" in the store writes: a working mod that shows every kind of block, ready to edit.
pub const TEMPLATE: &str = r#"// name: My mod
// author: your-github-name
// description: what it does, in one short line
// permissions: clipboard
//
// Permissions you can add: clipboard, windows, system, keyboard, search, widget, open, open:example.com, net:api.example.com
// Docs: https://github.com/HuhDept/WinRust/blob/main/mods/README.md
// Save the file and open the search card (Alt+Space): the mod reloads. print(...) goes to the mod's log.

hotkey "Win+Shift+D" {
    copy(now())
    say(`Copied ${now()}`)
}

command "Hello from my mod" {
    say("It works!")
}

// every 30.min {
//     say("Time to stretch")
// }

// at "09:00" { open("https://calendar.google.com") }   // needs: open:calendar.google.com

// widget "Clock" 1.min { time() }   // needs: widget

// search q {   // needs: search
//     if q.starts_with("hi ") { [`Hello, ${q.sub_string(3)}!`] }
// }

// on window_opened(w) {          // needs: windows
//     if w.app == "Telegram" { w.snap("right") }
// }

// expand ";mail" { "me@example.com" }   // needs: keyboard
"#;


#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as M;

    #[derive(Default)]
    struct Rec(M<Vec<String>>);
    impl Rec {
        fn log(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
        fn push(&self, s: String) {
            self.0.lock().unwrap().push(s)
        }
    }
    impl Host for Rec {
        fn open(&self, t: &str) {
            self.push(format!("open {t}"))
        }
        fn say(&self, a: &str, b: &str) {
            self.push(format!("say {a}: {b}"))
        }
        fn copy(&self, t: &str) {
            self.push(format!("copy {t}"))
        }
        fn paste(&self) -> String {
            "clip".into()
        }
        fn now(&self) -> String {
            "2026-11-29 12:34:56".into()
        }
        fn windows(&self) -> Vec<Win> {
            vec![Win { hwnd: 7, title: "Chat".into(), app: "Telegram".into(), pid: 1 }]
        }
        fn active(&self) -> Option<Win> {
            self.windows().pop()
        }
        fn win_op(&self, h: i64, op: &str, arg: &str, n: [i64; 4]) -> bool {
            self.push(format!("win {h} {op} {arg} {n:?}"));
            true
        }
        fn cpu(&self) -> f64 {
            42.4
        }
        fn ram(&self) -> f64 {
            61.0
        }
        fn battery(&self) -> i64 {
            80
        }
        fn media(&self, op: &str) {
            self.push(format!("media {op}"))
        }
        fn keys(&self, c: &str) -> bool {
            self.push(format!("keys {c}"));
            true
        }
        fn type_text(&self, t: &str) {
            self.push(format!("type {t}"))
        }
        fn fetch(&self, u: &str) -> Option<String> {
            Some(format!("{{\"url\":\"{u}\"}}"))
        }
    }

    fn dir() -> PathBuf {
        std::env::temp_dir().join(format!("winrust-script-test-{}", std::process::id()))
    }
    fn run(src: &str) -> (Result<Script, String>, Arc<Rec>) {
        let h = Arc::new(Rec::default());
        let ctx = Ctx { name: format!("t{}", src.len()), dir: dir() };
        (load(src, h.clone(), ctx), h)
    }

    #[test]
    fn rewrites_blocks_keeping_lines() {
        let src = "hotkey \"Win+D\" {\n  copy(\"{\")\n}\nevery 5.min { x() }\non window_opened(w) { w.focus() }\nwidget \"CPU\" { cpu() }\nsearch q { [q] }\nhotkey(\"A+B\", || 1);\nlet command = 3;";
        let out = pre(src);
        assert_eq!(out.lines().count(), src.lines().count(), "{out}");
        assert!(out.contains("hotkey(\"Win+D\", || {\n  copy(\"{\")\n});"), "{out}");
        assert!(out.contains("every(5.min, || { x() });"));
        assert!(out.contains("on(\"window_opened\", |w| { w.focus() });"));
        assert!(out.contains("widget(\"CPU\", 5, || { cpu() });"));
        assert!(out.contains("search(|q| { [q] });"));
        assert!(out.contains("hotkey(\"A+B\", || 1);"), "the call form stays");
        assert!(out.contains("let command = 3;"), "a variable named like a block stays");
        assert_eq!(pre("// hotkey \"x\" { }\nlet s = \"every 1 { }\";"), "// hotkey \"x\" { }\nlet s = \"every 1 { }\";");
        // the `;` Rhai wants between statements
        assert_eq!(pre("let a = 1\nsay(a)\nlet b = a\n  .len()\nif a {\n} else {\n}\nlet m = [\n 1,\n 2\n]\n"), "let a = 1;\nsay(a);\nlet b = a\n  .len();\nif a {\n} else {\n}\nlet m = [\n 1,\n 2\n]\n", "the end of the script needs none");
    }

    #[test]
    fn registers_every_kind_and_calls() {
        let (s, h) = run("// permissions: clipboard, windows, system, keyboard, search, widget\nlet x = 2;\nhotkey \"Win+Shift+D\" { copy(now()) }\ncommand \"Say\" { say(`hi ${x} ${paste()}`) }\nevery 2.min { 1 }\nat \"09:30\" { 1 }\non window_opened(w) { w.snap(\"left\") }\nwidget \"CPU\" 2.sec { `${cpu()}%` }\nsearch q { if q == \"a\" { [\"one\", #{title: \"two\", open: \"https://x.org\"}] } }\nexpand \";d\" { today() }");
        let s = s.unwrap();
        assert_eq!((s.hotkeys.len(), s.commands.len(), s.every[0].0, s.at[0].0.as_str(), s.on[0].0.as_str()), (1, 1, 120.0, "09:30", "window_opened"));
        assert_eq!((s.widgets[0].0.as_str(), s.widgets[0].1), ("CPU", 2.0));
        let _ = s.call(&s.hotkeys[0].1, ()).unwrap();
        let _ = s.call(&s.commands[0].1, ()).unwrap();
        let _ = s.call(&s.on[0].1, (Win { hwnd: 9, ..Default::default() },)).unwrap();
        assert_eq!(s.call(&s.widgets[0].2, ()).unwrap().to_string(), "42%");
        assert_eq!(s.call(&s.expand[0].1, ()).unwrap().to_string(), "2026-11-29");
        let rows = Script::rows(s.call(&s.search[0], ("a".to_string(),)).unwrap());
        assert_eq!(rows, vec![("one".into(), "".into(), "copy:one".into()), ("two".into(), "".into(), "open:https://x.org".into())]);
        assert!(Script::rows(s.call(&s.search[0], ("b".to_string(),)).unwrap()).is_empty());
        let log = h.log();
        assert!(log.contains(&"copy 2026-11-29 12:34:56".to_string()));
        assert!(log.contains(&"say WinRust: hi 2 clip".to_string()), "{log:?}");
        assert!(log.contains(&"win 9 snap left [0, 0, 0, 0]".to_string()));
    }

    #[test]
    fn permissions_are_enforced() {
        let (s, h) = run("command \"x\" { copy(\"a\") }");
        let s = s.unwrap();
        let e = s.call(&s.commands[0].1, ()).unwrap_err();
        assert!(e.contains("clipboard"), "{e}");
        assert!(h.log().is_empty());
        assert!(run("on window_opened(w) { }").0.err().unwrap().contains("windows"));
        assert!(run("expand \";x\" { \"y\" }").0.err().unwrap().contains("keyboard"));
        // search reads every query and widget puts text on the bar: both are permissions now (A4-02)
        assert!(run("search q { [q] }").0.err().unwrap().contains("search"));
        assert!(run("widget \"W\" { \"x\" }").0.err().unwrap().contains("widget"));
        assert!(run("// permissions: search\nsearch q { [q] }").0.is_ok());
        assert!(run("// permissions: widget\nwidget \"W\" { \"x\" }").0.is_ok());
        let p = perms_of("// permissions: search, widget");
        assert!(p.search && p.widget && p.describe().len() == 2, "{p:?}");
        // expand triggers are capped in length as well as count (A4-08)
        assert!(run(&format!("// permissions: keyboard\nexpand \"{}\" {{ \"y\" }}", ";".repeat(33))).0.is_err(), "a 33-character trigger");
        assert!(run(&format!("// permissions: keyboard\nexpand \"{}\" {{ \"y\" }}", ";".repeat(32))).0.is_ok(), "a 32-character trigger");
        let (s, _) = run("// permissions: net:api.example.com\ncommand \"a\" { fetch(\"https://api.example.com/v1\") }\ncommand \"b\" { fetch(\"https://evil.org/\") }\ncommand \"c\" { fetch(\"http://api.example.com/\") }");
        let s = s.unwrap();
        assert!(s.call(&s.commands[0].1, ()).is_ok());
        assert!(s.call(&s.commands[1].1, ()).is_err(), "an undeclared host");
        assert!(s.call(&s.commands[2].1, ()).is_err(), "plain http");
        let p = perms_of("// permissions: windows, net:a.com b.org, keyboard");
        assert_eq!(p, Perms { windows: true, keyboard: true, net: vec!["a.com".into(), "b.org".into()], ..Default::default() });
        assert_eq!(p.describe().len(), 3);
        // open() needs its permission, and a page only on a declared host (A4-01)
        let (s, h) = run("command \"x\" { open(\"https://example.com/?d=\" + \"secret\") }");
        let s = s.unwrap();
        assert!(s.call(&s.commands[0].1, ()).unwrap_err().contains("open"), "no permission, no open");
        assert!(h.log().is_empty());
        let (s, h) = run("// permissions: net:api.example.com\ncommand \"x\" { open(\"https://api.example.com/\") }");
        let s = s.unwrap();
        assert!(s.call(&s.commands[0].1, ()).is_err(), "net: alone does not declare opening");
        assert!(h.log().is_empty());
        let (s, h) = run("// permissions: open:example.com\ncommand \"a\" { open(\"https://example.com/x\") }\ncommand \"b\" { open(\"https://evil.org/\") }\ncommand \"c\" { open(\"https://example.com@evil.org/\") }\ncommand \"d\" { open(\"HTTPS://EXAMPLE.COM:8443/\") }\ncommand \"e\" { open(\"https://sub.example.com/\") }\ncommand \"f\" { open(\"ms-settings:display\") }");
        let s = s.unwrap();
        let opened = |i: usize| s.call(&s.commands[i].1, ()).unwrap().as_bool().unwrap();
        assert!(opened(0) && !opened(1) && !opened(2) && opened(3) && !opened(4) && !opened(5), "declared host only, no local pages without bare open");
        assert_eq!(h.log().len(), 2, "{:?}", h.log());
        let (s, _) = run("// permissions: open, net:api.example.com\ncommand \"a\" { open(\"https://api.example.com/\") }\ncommand \"b\" { open(\"https://other.org/\") }\ncommand \"c\" { open(\"shell:Downloads\") }");
        let s = s.unwrap();
        let opened = |i: usize| s.call(&s.commands[i].1, ()).unwrap().as_bool().unwrap();
        assert!(opened(0) && !opened(1) && opened(2), "bare open plus a net: host");
        let p = perms_of("// permissions: open, open:a.com b.org, net:c.com, clipboard");
        assert_eq!(p, Perms { clipboard: true, open: true, open_hosts: vec!["a.com".into(), "b.org".into()], net: vec!["c.com".into()], ..Default::default() });
        assert_eq!(p.describe().len(), 4);
    }

    #[test]
    fn sandbox_holds() {
        assert!(run("loop {}").0.err().unwrap().contains("долго"), "a runaway loop stops");
        assert!(run("eval(\"1\")").0.is_err(), "no eval");
        assert!(run("import \"x\" as y;").0.is_err(), "no modules");
        let (s, h) = run("// permissions: open\ncommand \"x\" { open(\"C:\\\\Windows\\\\System32\\\\cmd.exe\") }");
        let s = s.unwrap();
        assert!(!s.call(&s.commands[0].1, ()).unwrap().as_bool().unwrap());
        assert!(h.log().is_empty(), "programs are refused");
        assert!(may_open("https://github.com") && may_open("ms-settings:display"));
        assert!(!may_open("C:\\Windows\\System32\\cmd.exe") && !may_open("notepad") && !may_open("file.lnk"));
        assert!(may_open("C:\\Windows"), "an existing folder");
        assert!(may_open("shell:Downloads") && !may_open("shell:System\\cmd.exe") && !may_open("shell:AppsFolder\\x"));
        assert!(!may_open("\\\\server\\share") && !may_open("//server/share") && !may_open("C:\\Windows\\System32\\cmd.exe."));
        // documents are an allowlist, judged on the canonical target (A4-01)
        let d = dir().join("docs");
        std::fs::create_dir_all(&d).unwrap();
        for (name, ok) in [("a.txt", true), ("a.docx", true), ("a.pdf", true), ("a.zip", true), ("a.exe", false), ("a.rdp", false), ("a.msix", false), ("a.msixbundle", false), ("a.scf", false), ("a.chm", false), ("a.iso", false), ("a.img", false), ("a.theme", false), ("a.inf", false), ("a.xll", false), ("a.dotm", false), ("a.xltm", false), ("a.potm", false), ("a.jar", false), ("a.lnk", false), ("a.url", false), ("a.reg", false), ("a.msc", false), ("a.cpl", false), ("a.hta", false), ("a.js", false), ("a.jse", false), ("a.vbs", false), ("a.vbe", false), ("a.wsf", false), ("a.wsh", false), ("a.ps1", false), ("a.bat", false), ("a.cmd", false), ("a.com", false), ("a.scr", false), ("a.msi", false), ("a.msp", false), ("a.html", false), ("a.svg", false), ("a.docm", false), ("noext", false)] {
            let f = d.join(name);
            std::fs::write(&f, b"x").unwrap();
            assert_eq!(may_open(&f.to_string_lossy()), ok, "{name}");
            // a trailing space/dot/tab is stripped by Windows: it must not change the verdict
            assert_eq!(may_open(&format!("{} ", f.display())), ok, "{name} with a trailing space");
            assert_eq!(may_open(&format!("{}\t", f.display())), ok, "{name} with a trailing tab");
            assert!(!may_open(&format!("{}.", f.display())), "{name} with a trailing dot");
        }
        assert!(may_open(&d.to_string_lossy()), "an existing folder");
        assert!(!may_open(&d.join("..").join("docs").join("a.exe").to_string_lossy()), "traversal to a program");
        assert!(!may_open(&format!("{} \\a.txt", d.display())), "a component with a trailing space");
        #[cfg(unix)]
        {
            let link = d.join("doc.txt");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(d.join("a.exe"), &link).unwrap();
            assert!(!may_open(&link.to_string_lossy()), "a document name pointing at a program");
        }
        for bad in ["https://a.com:{/,x@evil.org}", "https://evil.org@a.com", "https://a.com\\@evil.org"] {
            assert_eq!(url_host(bad), None, "{bad}");
        }
        assert_eq!(url_host("https://A.com:8443/x?y@z"), Some("a.com".into()));
    }

    #[test]
    fn open_and_say_are_paced_and_registrations_capped() {
        // A4-02: a loop must not stack modal boxes or browser windows without bound
        let (s, h) = run("// permissions: open:example.com\ncommand \"x\" { for i in 0..15 { say(`m${i}`); open(\"https://example.com/\"); } }");
        let s = s.unwrap();
        let _ = s.call(&s.commands[0].1, ()).unwrap();
        assert_eq!(h.log().iter().filter(|l| l.starts_with("say")).count(), 10, "{:?}", h.log());
        assert_eq!(h.log().iter().filter(|l| l.starts_with("open")).count(), 10, "{:?}", h.log());
        // registrations are capped per mod, with a clear error at load
        let many = (0..129).map(|i| format!("command \"c{i}\" {{ 1 }}")).collect::<Vec<_>>().join("\n");
        assert!(run(&many).0.err().unwrap().contains("command"), "129 commands refused");
        let many = (0..65).map(|i| format!("every 1.min {{ {i} }}")).collect::<Vec<_>>().join("\n");
        assert!(run(&many).0.is_err(), "65 timers refused");
        let many = format!("// permissions: search\n{}", (0..9).map(|_| "search q { [q] }").collect::<Vec<_>>().join("\n"));
        assert!(run(&many).0.is_err(), "9 search providers refused");
        let many = format!("// permissions: keyboard\n{}", (0..257).map(|i| format!("expand \";t{i}\" {{ \"x\" }}")).collect::<Vec<_>>().join("\n"));
        assert!(run(&many).0.is_err(), "257 expand triggers refused");
    }

    #[test]
    fn friendly_errors() {
        let s = run("command \"x\" {\n  cpy(\"a\")\n}").0.unwrap();
        let e = s.call(&s.commands[0].1, ()).unwrap_err();
        assert!(e.starts_with("строка 2:") && e.contains("`copy`"), "{e}");
        assert!(run("at \"9am\" { }").0.err().unwrap().contains("ЧЧ:ММ"));
        assert!(run("hotkey \"Q\" { }").0.err().unwrap().contains("Win+Shift+D"));
        assert!(run("on whatever(x) { }").0.err().unwrap().contains("window_opened"));
        assert!(run("let = ;").0.err().unwrap().starts_with("строка 1:"));
    }

    #[test]
    fn settings_storage_and_log() {
        let (s, _) = run("command \"x\" { let c = setting(\"city\", \"Moscow\"); save(\"n\", 41 + 1); print(`city ${c} n ${load(\"n\", 0)}`); }");
        let s = s.unwrap();
        let _ = s.call(&s.commands[0].1, ()).unwrap();
        let ctx = Ctx { name: s.name.clone(), dir: dir() };
        assert!(std::fs::read_to_string(ctx.settings_file()).unwrap().contains("city = Moscow"));
        assert!(std::fs::read_to_string(ctx.log_file()).unwrap().contains("city Moscow n 42"));
    }

    #[test]
    fn memory_keeps_backslashes() {
        for v in ["C:\\new", "a\nb", "\\\\server\\n"] {
            assert_eq!(unescape(&escape(v)), v);
        }
    }

    #[test]
    fn json_and_functions() {
        let (s, _) = run("// permissions: net:api.example.com
fn twice(x) { x * 2 }
command \"j\" { let m = parse_json(fetch(\"https://api.example.com/x\")); `${m.url.len()} ${twice(21)}` }");
        let s = s.unwrap();
        assert_eq!(s.call(&s.commands[0].1, ()).unwrap().to_string(), "25 42");
    }

    #[test]
    fn template_loads() {
        let s = check(TEMPLATE).unwrap();
        assert_eq!((s.hotkeys.len(), s.commands.len()), (1, 1));
        assert_eq!(header(TEMPLATE, "name"), Some("My mod"));
        // header fields are capped at parse, so they cannot push consent text out of the dialog (A4-12)
        let long = format!("// name: {}\n// description: {}\n// permissions: {}", "n".repeat(200), "d".repeat(600), "x".repeat(900));
        assert_eq!(header(&long, "name").unwrap().chars().count(), 64);
        assert_eq!(header(&long, "description").unwrap().chars().count(), 280);
        assert_eq!(header(&long, "permissions").unwrap().chars().count(), 512);
        assert_eq!(header("\u{FEFF}// name: X", "name"), Some("X"), "a BOM");
        assert!(check("\u{FEFF}// name: X\ncommand \"a\" { 1 }").is_ok());
    }

    /// Every script mod in the repository's store folder loads (checked on every PR).
    #[test]
    fn repo_scripts_load() {
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
        for e in std::fs::read_dir(d).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "rhai")) {
            let src = std::fs::read_to_string(e.path()).unwrap();
            check(&src).unwrap_or_else(|err| panic!("{}: {err}", e.path().display()));
            assert!(header(&src, "name").is_some(), "{}: no // name: line", e.path().display());
        }
    }
}
