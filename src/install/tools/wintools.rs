use super::*;
use super::super::wintools_links::{self, WT_LINKS};
use winrust_common::assoc::{WT_REPLACES, WT_TYPES};

pub(crate) fn wt_dir() -> PathBuf {
    program_files().join("wintools")
}

fn ifeo(exe: &str) -> String {
    format!(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\{exe}")
}

fn wt_redirected(key: &str) -> bool {
    reg_str(key, "Debugger").is_some_and(|d| d.to_lowercase().contains("wintools.exe"))
}

/// IFEO Debugger, as for Task Manager: the system files stay untouched. Another program's Debugger is left alone.
fn wt_redirect() -> Result<(), String> {
    let exe = format!("\"{}\"", wt_dir().join("wintools.exe").display());
    for name in WT_REPLACES {
        let key = ifeo(name);
        if reg_str(&key, "Debugger").is_some() && !wt_redirected(&key) {
            soft(name, Err(tf!("уже заменён другой программой, не трогаю", "already replaced by another program, left alone", tw: "已由其他程式取代，保持不變", uk: "уже замінено іншою програмою, не чіпаю")));
            continue;
        }
        // Windows 11 filters notepad.exe to its Store app, which skips the Debugger above
        if reg_dword(&key, "UseFilter") == Some(1) {
            run("reg", &["add", &key, "/v", "WinRustUseFilter", "/t", "REG_DWORD", "/d", "1", "/f"])?;
            run("reg", &["add", &key, "/v", "UseFilter", "/t", "REG_DWORD", "/d", "0", "/f"])?;
        }
        run("reg", &["add", &key, "/v", "Debugger", "/t", "REG_SZ", "/d", &exe, "/f"])?;
    }
    Ok(())
}

fn wt_restore() -> Result<(), String> {
    for name in WT_REPLACES {
        let key = ifeo(name);
        if wt_redirected(&key) {
            run("reg", &["delete", &key, "/v", "Debugger", "/f"])?;
        }
        if reg_dword(&key, "WinRustUseFilter") == Some(1) {
            run("reg", &["add", &key, "/v", "UseFilter", "/t", "REG_DWORD", "/d", "1", "/f"])?;
            run("reg", &["delete", &key, "/v", "WinRustUseFilter", "/f"])?;
        }
    }
    Ok(())
}

fn wt_links(remove: bool) {
    let exe = wt_dir().join("wintools.exe");
    let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "''"));
    for (i, (ru, en, tool)) in WT_LINKS.into_iter().enumerate() {
        let preferred = start_lnk(i18n::tables::extra(en, t!(ru, en)));
        let names = wintools_links::names(ru, en).into_iter().map(|n| quote(&start_lnk(n))).collect::<Vec<_>>().join(",");
        let script = format!("& {{\n{}\n}} {} '{tool}' {i} {} @({names}) ${remove}",
            include_str!("../wintools-link.ps1"), quote(&exe), quote(&preferred));
        soft(en, run("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script]));
    }
}

/// Shortcuts, then Windows' own programs are redirected to ours.
pub(crate) fn wt_install() -> Result<(), String> {
    tool_install("wintools.exe", &wt_dir(), None)?;
    wt_links(false);
    soft("Open with", wt_open_with());
    wt_redirect()
}

/// "Open with" and Default apps entries; Windows lets only the user pick the default.
fn wt_open_with() -> Result<(), String> {
    let exe = wt_dir().join("wintools.exe").display().to_string();
    let add = |key: &str, name: Option<&str>, data: &str| {
        let mut a = vec!["add", key, "/d", data, "/f"];
        match name {
            Some(n) => a.extend(["/v", n]),
            None => a.push("/ve"),
        }
        run("reg", &a)
    };
    for (prog, app, tool, what, exts) in WT_TYPES {
        let what = i18n::tables::extra(what, what);
        add(&format!(r"HKLM\SOFTWARE\Classes\{prog}"), None, what)?;
        add(&format!(r"HKLM\SOFTWARE\Classes\{prog}\shell\open\command"), None, &format!("\"{exe}\" {tool} \"%1\""))?;
        let caps = format!(r"SOFTWARE\WinRust\wintools\{tool}\Capabilities");
        add(&format!(r"HKLM\{caps}"), Some("ApplicationName"), i18n::tables::extra(app, app))?;
        add(&format!(r"HKLM\{caps}"), Some("ApplicationDescription"), what)?;
        for e in exts {
            add(&format!(r"HKLM\{caps}\FileAssociations"), Some(&format!(".{e}")), prog)?;
            add(&format!(r"HKLM\SOFTWARE\Classes\.{e}\OpenWithProgids"), Some(prog), "")?;
        }
        add(r"HKLM\SOFTWARE\RegisteredApplications", Some(app), &caps)?;
    }
    Ok(())
}

fn wt_open_without() -> Result<(), String> {
    for (prog, app, _, _, exts) in WT_TYPES {
        for e in exts {
            let _ = run("reg", &["delete", &format!(r"HKLM\SOFTWARE\Classes\.{e}\OpenWithProgids"), "/v", prog, "/f"]);
        }
        let _ = run("reg", &["delete", r"HKLM\SOFTWARE\RegisteredApplications", "/v", app, "/f"]);
        let _ = run("reg", &["delete", &format!(r"HKLM\SOFTWARE\Classes\{prog}"), "/f"]);
    }
    let _ = run("reg", &["delete", r"HKLM\SOFTWARE\WinRust\wintools", "/f"]);
    // A1-04: a surviving registration points at the deleted exe; report it instead of succeeding.
    for (prog, _, _, _, _) in WT_TYPES {
        let key = format!(r"HKLM\SOFTWARE\Classes\{prog}");
        if i18n::reg::exists(&key, None) {
            return Err(tf!("не удалось удалить {key}", "could not delete {key}", tw: "無法刪除 {key}"));
        }
    }
    Ok(())
}

pub(crate) fn wt_uninstall() -> Result<(), String> {
    wt_restore()?; // first: with the exe gone, Notepad and the rest would not start at all
    wt_links(true);
    wt_open_without()?;
    tool_remove("wintools.exe", &wt_dir(), None)
}
