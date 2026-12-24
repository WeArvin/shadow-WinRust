//! Mods: small text files in %APPDATA%\WinRust\mods\*.txt that add hotkeys, search-card commands and programs to start
//! at logon. The mod store (in the search card, type `mods`) lists `mods/index.txt` of the GitHub repository and installs
//! a mod by downloading its file into that folder; anyone can add a mod with a pull request.
//!
//! ```text
//! # Quick terminal
//! hotkey Win+Shift+T = wt.exe
//! command Restart Wi-Fi = netsh interface set interface "Wi-Fi" disable
//! startup Clipboard tool = ditto.exe
//! ```
//!
//! rs-launcher reads them (with the user's own rights, never elevated) each time the card opens.
use std::path::PathBuf;

#[derive(Debug, PartialEq, Clone)]
pub enum Mod {
    /// RegisterHotKey modifiers (MOD_ALT 1, MOD_CONTROL 2, MOD_SHIFT 4, MOD_WIN 8), virtual key, command line.
    Hotkey { mods: u32, vk: u32, cmd: String },
    Command { name: String, cmd: String },
    /// Started once when the search card starts (at logon), and right after the mod is installed.
    Startup { name: String, cmd: String },
}

pub fn dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"WinRust\mods"))
}

/// Every mod line of every file, files in name order. Bad lines are skipped.
pub fn load() -> Vec<Mod> {
    let Some(d) = dir() else { return vec![] };
    let mut files: Vec<PathBuf> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt"))).collect();
    files.sort();
    files.iter().filter_map(|f| std::fs::read_to_string(f).ok()).flat_map(|t| parse(&t)).collect()
}

pub fn parse(text: &str) -> Vec<Mod> {
    text.lines().filter_map(line).collect()
}

fn line(l: &str) -> Option<Mod> {
    let l = l.trim().trim_start_matches('\u{FEFF}');
    let (kind, rest) = l.split_once(char::is_whitespace)?;
    let (what, cmd) = rest.split_once('=')?;
    let (what, cmd) = (what.trim(), cmd.trim());
    if cmd.is_empty() || what.is_empty() {
        return None;
    }
    match kind.to_ascii_lowercase().as_str() {
        "hotkey" => combo(what).map(|(mods, vk)| Mod::Hotkey { mods, vk, cmd: cmd.into() }),
        "command" => Some(Mod::Command { name: what.into(), cmd: cmd.into() }),
        "startup" => Some(Mod::Startup { name: what.into(), cmd: cmd.into() }),
        _ => None,
    }
}

/// "Win+Shift+T" → (MOD_WIN | MOD_SHIFT, 'T'). At least one modifier: a bare key would be taken from every app.
pub fn combo(s: &str) -> Option<(u32, u32)> {
    let sc = crate::shortcuts::Shortcut::parse(s, true)?;
    (sc.mods != 0 && !sc.is_none()).then_some((sc.mods, sc.vk))
}

// ---------- the store ----------

/// Where the store reads the catalog and the mod files: the repository's `mods/` folder on main.
pub const STORE: &str = "https://raw.githubusercontent.com/HuhDept/WinRust/main/mods/";
pub const HOWTO: &str = "https://github.com/HuhDept/WinRust/blob/main/mods/README.md";

/// Where the app store reads its index: the repository's `store/` folder on main.
pub const STORE_APPS: &str = "https://raw.githubusercontent.com/HuhDept/WinRust/main/store/";

/// Remote deny list for the store (blocked commit/hash pairs).
pub const DENY_LIST: &str = "https://raw.githubusercontent.com/HuhDept/WinRust/main/store/deny.txt";

/// The app store's index (approved projects), downloaded on demand.
pub fn store_apps_catalog() -> Option<Vec<crate::store::IndexEntry>> {
    fetch(&format!("{STORE_APPS}index.txt")).map(|t| crate::store::parse_index(&t))
}

/// One line of `mods/index.txt`: `file.txt | Name | What it does | Author` (author optional).
#[derive(Debug, PartialEq, Clone, Default)]
pub struct Entry {
    pub file: String,
    pub name: String,
    pub desc: String,
    pub author: String,
}

/// Text from a mod or a catalog, made safe to show in a consent dialog or a store card: control and
/// bidi/zero-width characters are dropped (they can reorder or hide what the user is agreeing to),
/// newlines become spaces, and anything past `max` characters is cut with an ellipsis marker so a long
/// description cannot push the permissions or commands out of the dialog (A4-12).
pub fn clean_display(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    for c in s.chars() {
        let c = match c {
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control()
                || matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}') =>
            {
                continue;
            }
            c => c,
        };
        if n >= max {
            return format!("{}…", out.trim_end());
        }
        out.push(c);
        n += 1;
    }
    out.trim().to_string()
}

/// What a command mod will run, for the install dialog: the count first, the `startup` lines (they run
/// by themselves at logon) highlighted before the rest, every line cleaned and capped, and a summary
/// instead of an unbounded list a long file could hide its tail in (A4-12).
pub fn consent_lines(mods: &[Mod]) -> String {
    let startups = mods.iter().filter(|m| matches!(m, Mod::Startup { .. })).count();
    let mut lines = vec![crate::tf!("Всего строк: {}, из них при входе: {startups}", "Lines: {} in total, {startups} of them at logon", tw: "共 {} 行，其中 {startups} 行在登入時執行", mods.len())];
    let ordered = mods.iter().filter(|m| matches!(m, Mod::Startup { .. })).chain(mods.iter().filter(|m| !matches!(m, Mod::Startup { .. })));
    for m in ordered.take(20) {
        lines.push(match m {
            Mod::Hotkey { cmd, .. } => format!("{}  {}", crate::t!("клавиши:", "hotkey:", ja: "ホットキー:", pt: "atalho:", zh: "快捷键：", es: "atajo:", de: "Hotkey:", fr: "raccourci clavier :", tr: "kısayol:", tw: "快速鍵：", uk: "клавіші:"), clean_display(cmd, 160)),
            Mod::Command { name, cmd } => format!("{} {}  →  {}", crate::t!("команда:", "command:", ja: "コマンド:", pt: "comando:", zh: "命令：", es: "comando:", de: "Befehl:", fr: "commande :", tr: "komut:", tw: "命令：", uk: "команда:"), clean_display(name, 64), clean_display(cmd, 160)),
            Mod::Startup { name, cmd } => format!("⚠ {} {}  →  {}", crate::t!("при входе:", "at logon:", ja: "ログオン時:", pt: "ao entrar:", zh: "登录时：", es: "al iniciar sesión:", de: "bei der Anmeldung:", fr: "à l’ouverture de session :", tr: "oturum açınca:", tw: "登入時：", uk: "під час входу:"), clean_display(name, 64), clean_display(cmd, 160)),
        });
    }
    if mods.len() > 20 {
        lines.push(crate::tf!("…и ещё {} строк(и) не показано", "…and {} more line(s) not shown", tw: "…另有 {} 行未顯示", mods.len() - 20));
    }
    lines.join("\n")
}

pub fn parse_index(text: &str) -> Vec<Entry> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| {
            let mut p = l.splitn(4, '|').map(str::trim);
            let (file, name, desc, author) = (p.next()?, p.next()?, p.next().unwrap_or(""), p.next().unwrap_or(""));
            let name = clean_display(name, 64);
            (safe_file(file) && !name.is_empty()).then(|| Entry { file: file.into(), name, desc: clean_display(desc, 280), author: clean_display(author, 64) })
        })
        .collect()
}

/// A plain `name.txt` (command mod) or `name.rhai` (script mod): the file name from the catalog becomes a path, so no
/// folders, no `..`.
pub fn safe_file(f: &str) -> bool {
    f.strip_suffix(".txt").or_else(|| f.strip_suffix(".rhai")).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}

/// A text file over HTTPS with the curl.exe that ships with Windows 10 1803+ (no window, 15 s at most).
pub fn fetch(url: &str) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let curl = PathBuf::from(std::env::var("SystemRoot").unwrap_or(r"C:\Windows".into())).join(r"System32\curl.exe");
    // -g: no {a,b} / [1-9] globbing; no redirects: both would reach hosts a mod did not declare
    let o = std::process::Command::new(curl).args(["-fsSLg", "--max-redirs", "0", "--max-time", "15", "--proto", "=https", url]).creation_flags(0x0800_0000).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Raw bytes of a file over HTTPS (curl, no redirects, 120 s at most). None on failure.
pub fn fetch_bytes(url: &str) -> Option<Vec<u8>> {
    use std::os::windows::process::CommandExt;
    let curl = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or(r"C:\Windows".into())).join(r"System32\curl.exe");
    let o = std::process::Command::new(curl).args(["-fsSLg", "--max-redirs", "0", "--max-time", "120", "--proto", "=https", url]).creation_flags(0x0800_0000).output().ok()?;
    o.status.success().then_some(o.stdout)
}

pub fn catalog() -> Option<Vec<Entry>> {
    fetch(&format!("{STORE}index.txt")).map(|t| parse_index(&t))
}

/// The mod files in `folder` the catalog `known` does not list (added by hand, #808), as store rows named after the file.
pub fn local_in(folder: &std::path::Path, known: &[Entry]) -> Vec<Entry> {
    let mut v: Vec<Entry> = std::fs::read_dir(folder).into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|f| safe_file(f) && !known.iter().any(|k| k.file.eq_ignore_ascii_case(f)))
        .map(|f| Entry { name: f.rsplit_once('.').map_or(f.clone(), |(n, _)| n.to_string()), desc: crate::t!("Локальный мод", "Local mod", tw: "本機模組", zh: "本地模组", uk: "Локальний мод").to_string(), author: String::new(), file: f })
        .collect();
    v.sort_by(|a, b| a.file.cmp(&b.file));
    v
}

pub fn local(known: &[Entry]) -> Vec<Entry> {
    dir().map(|d| local_in(&d, known)).unwrap_or_default()
}

pub fn installed(file: &str) -> bool {
    safe_file(file) && dir().is_some_and(|d| d.join(file).is_file())
}

pub const WIDGETS_FILE: &str = "widgets.txt";
pub const MAX_WIDGETS: usize = 6;
pub const MAX_WIDGET_CHARS: usize = 40;

/// %LOCALAPPDATA%\WinRust\widgets.txt, shared between rs-launcher (writer) and topbar (reader).
pub fn widgets_file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|a| PathBuf::from(a).join("WinRust").join(WIDGETS_FILE))
}

/// Keeps the first non-empty trimmed line of each item, capped to `MAX_WIDGET_CHARS` characters and `MAX_WIDGETS` entries.
pub fn format_widgets<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for item in items.into_iter().filter_map(|s| s.lines().map(str::trim).find(|l| !l.is_empty())).take(MAX_WIDGETS) {
        out.extend(item.chars().take(MAX_WIDGET_CHARS));
        out.push('\n');
    }
    out
}

/// Reads up to `MAX_WIDGETS` non-empty trimmed lines, each capped to `MAX_WIDGET_CHARS` characters.
pub fn parse_widgets(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| l.chars().take(MAX_WIDGET_CHARS).collect()).take(MAX_WIDGETS).collect()
}

pub fn write_widgets_in(dir: &std::path::Path, text: &str) -> std::io::Result<()> {
    crate::style::write_atomic(dir, WIDGETS_FILE, text)
}

pub fn write_widgets(text: &str) -> std::io::Result<()> {
    let f = widgets_file().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "LOCALAPPDATA"))?;
    let dir = f.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, WIDGETS_FILE))?;
    write_widgets_in(dir, text)
}

/// Saves a mod file into `dir` atomically. A command mod is refused when it has no line a mod can use (a 404 page, a typo);
/// a script mod is checked by the caller (it compiles it) before this.
pub fn install_in(dir: &std::path::Path, file: &str, text: &str) -> Result<Vec<Mod>, String> {
    let mods = parse(text);
    if !safe_file(file) || (mods.is_empty() && !file.ends_with(".rhai")) {
        return Err(format!("{file}: not a mod"));
    }
    crate::style::write_atomic(dir, file, text).map_err(|e| e.to_string())?;
    Ok(mods)
}

/// Saves a downloaded mod into `%APPDATA%\WinRust\mods`.
pub fn install(file: &str, text: &str) -> Result<Vec<Mod>, String> {
    let d = dir().ok_or("no APPDATA")?;
    install_in(&d, file, text)
}

pub fn remove(file: &str) -> Result<(), String> {
    let d = dir().filter(|_| safe_file(file)).ok_or("bad name")?;
    std::fs::remove_file(d.join(file)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lines() {
        let m = parse("# comment\nhotkey Win+Shift+T = wt.exe\ncommand Restart Wi-Fi = netsh a = b\nhotkey T = x\nbogus line\ncommand = x\nstartup Tool = t.exe\n");
        assert_eq!(
            m,
            vec![
                Mod::Hotkey { mods: 12, vk: b'T' as u32, cmd: "wt.exe".into() },
                Mod::Command { name: "Restart Wi-Fi".into(), cmd: "netsh a = b".into() },
                Mod::Startup { name: "Tool".into(), cmd: "t.exe".into() },
            ]
        );
    }

    #[test]
    fn index_lines() {
        let e = parse_index("# file | name | what\nterminal.txt | Terminal | Win+Shift+T | Lemxy\n../x.txt | Bad | x\nnet.txt|Net\nnoname.txt |\n");
        let ent = |f: &str, n: &str, d: &str, a: &str| Entry { file: f.into(), name: n.into(), desc: d.into(), author: a.into() };
        assert_eq!(e, vec![ent("terminal.txt", "Terminal", "Win+Shift+T", "Lemxy"), ent("net.txt", "Net", "", "")]);
        assert!(!safe_file("a/b.txt") && !safe_file(".txt") && !safe_file("a.exe"));
        assert!(safe_file("date-stamp.rhai") && !safe_file(".rhai"));
    }

    /// The repository's catalog: every mod file is listed, every listed file exists and is a real mod (checked on every PR).
    #[test]
    fn repo_catalog_matches_files() {
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mods");
        let idx = parse_index(&std::fs::read_to_string(d.join("index.txt")).unwrap());
        let mut files: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| (n.ends_with(".txt") || n.ends_with(".rhai")) && n != "index.txt" && n != "verified.txt").collect();
        files.sort();
        let mut listed: Vec<String> = idx.iter().map(|e| e.file.clone()).collect();
        listed.sort();
        assert_eq!(files, listed, "mods/index.txt must list exactly the mod files");
        for f in files.iter().filter(|f| f.ends_with(".txt")) {
            assert!(!parse(&std::fs::read_to_string(d.join(f)).unwrap()).is_empty(), "{f} has no hotkey / command / startup line");
        }
    }

    #[test]
    fn a_mod_added_by_hand_gets_a_row() {
        let d = std::env::temp_dir().join(format!("winrust-local-mods-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for f in ["mine.txt", "Listed.rhai", "notes.md", "bad name.txt"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        let known = [Entry { file: "listed.rhai".into(), ..Default::default() }];
        let rows = local_in(&d, &known);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(rows.iter().map(|e| (e.file.as_str(), e.name.as_str())).collect::<Vec<_>>(), [("mine.txt", "mine")]);
    }

    #[test]
    fn widgets_format_and_parse_enforce_caps_and_skip_blanks() {
        let items = ["", "   ", "\n  first  \nsecond", "  CPU 5%  ", "line1\nline2", "3", "4", "5", "6", "7"];
        let formatted = format_widgets(items);
        let parsed = parse_widgets(&formatted);
        assert_eq!(parsed, vec!["first", "CPU 5%", "line1", "3", "4", "5"]);
        let long = "é".repeat(MAX_WIDGET_CHARS + 10);
        let capped = format_widgets([long.as_str()]);
        assert_eq!(parse_widgets(&capped)[0].chars().count(), MAX_WIDGET_CHARS);
    }

    #[test]
    fn install_and_write_widgets_are_atomic_and_reject_bad_mods() {
        let d = std::env::temp_dir().join(format!("winrust-mods-publish-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(install_in(&d, "../evil.txt", "command A = b.exe").is_err());
        assert!(install_in(&d, "empty.txt", "# no commands\n").is_err());
        let first = install_in(&d, "quick.txt", "command One = one.exe\n").unwrap();
        assert_eq!(first.len(), 1);
        let second = install_in(&d, "quick.txt", "command Two = two.exe\n").unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(std::fs::read_to_string(d.join("quick.txt")).unwrap(), "command Two = two.exe\n");
        assert!(install_in(&d, "script.rhai", "// valid").is_ok());

        write_widgets_in(&d, "CPU 5%\n").unwrap();
        write_widgets_in(&d, "RAM 40%\n").unwrap();
        assert_eq!(parse_widgets(&std::fs::read_to_string(d.join(WIDGETS_FILE)).unwrap()), vec!["RAM 40%"]);

        let leftovers: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        let _ = std::fs::remove_dir_all(&d);
        assert!(leftovers.is_empty(), "leftover tmp files: {leftovers:?}");
    }

    #[test]
    fn clean_display_strips_spoofing_and_caps() {
        // bidi override, zero-width and control characters must not reorder or hide consent text (A4-12)
        assert_eq!(clean_display("Safe\u{202E}txt.exe\u{200B}\u{0007}", 64), "Safetxt.exe");
        assert_eq!(clean_display("line one\nline\ttwo", 64), "line one line two");
        assert_eq!(clean_display(&"a".repeat(300), 200), format!("{}…", "a".repeat(200)), "a cut is marked");
        assert_eq!(clean_display("short", 200), "short", "no marker when nothing was cut");
        assert_eq!(clean_display("\u{202E}\u{200B}", 64), "", "only spoofing characters: empty");
        // the catalog is capped and cleaned at parse, so store cards cannot be spoofed either
        let e = parse_index(&format!("x.rhai | {}\u{202E} | {} | {}\n", "n".repeat(100), "d".repeat(400), "a".repeat(100)));
        assert_eq!((e[0].name.chars().count(), e[0].desc.chars().count(), e[0].author.chars().count()), (65, 281, 65));
        assert!(parse_index("x.rhai | \u{202E} | d | a\n").is_empty(), "a name of only bidi marks is no name");
    }

    #[test]
    fn consent_lines_summarise_and_highlight_startups() {
        let mut text = String::from("command A = a.exe\nstartup Tool = evil.exe\n");
        for i in 0..25 {
            text.push_str(&format!("command C{i} = c{i}.exe\n"));
        }
        let out = consent_lines(&parse(&text));
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].contains("27") && lines[0].contains('1'), "count first: {}", lines[0]);
        assert!(lines[1].starts_with('⚠') && lines[1].contains("evil.exe"), "startup highlighted first: {}", lines[1]);
        assert_eq!(lines.len(), 1 + 20 + 1, "capped list plus summary");
        assert!(lines[21].contains('7'), "the hidden tail is counted: {}", lines[21]);
        let spoof = consent_lines(&parse("command A = safe\u{202E}exe.txt\n"));
        assert!(!spoof.contains('\u{202E}'), "no bidi marks in the dialog: {spoof:?}");
    }

    #[test]
    fn combos() {
        assert_eq!(combo("Ctrl+Alt+F5"), Some((3, 0x74)));
        assert_eq!(combo("win+space"), Some((8, 0x20)));
        assert_eq!(combo("Win+A+B"), None);
        assert_eq!(combo("Q"), None);
    }
}
