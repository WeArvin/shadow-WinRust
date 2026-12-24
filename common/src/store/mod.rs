//! The WinRust Store: manifests, the approved-project index, the deny list and submission helpers.
//!
//! WinRust keeps no project data. A project carries its own `winrust.toml`, media and downloads in its
//! repository; WinRust keeps only an index of approved projects and their file hashes.

mod index;
mod install;

pub use index::{
    Blocked, IndexEntry, advisory_url, compare_url, confirm_text, discussion_url, download_host,
    fetch_deny_list, is_blocked, issue_tool_body, issue_url, open_in_browser, parse_deny_list,
    parse_index, pin_matches, submission_body, url_encode, write_index,
};
pub use install::{
    author_url, download, download_file_name, extract_zip, fetch_manifest, fetch_manifest_text,
    install_dir, install_project, is_installed, remove_project, safe_project_name, sha256_hex,
};

/// The categories a project can belong to.
pub const CATEGORIES: &[&str] = &[
    "Apps",
    "Themes",
    "Wallpapers",
    "Mods",
    "Tools",
    "Games",
    "Fun",
    "Productivity",
];

/// A project's manifest, read from `winrust.toml` in its repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub description: String,
    pub category: String,
    pub version: String,
    pub download: String,
    pub sha256: String,
    pub icon: String,
    pub screenshots: Vec<String>,
    pub video: Option<String>,
    pub permissions: Vec<String>,
}

impl Manifest {
    /// Parse a `winrust.toml` text into a `Manifest`. Unknown keys are ignored.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut m = Manifest {
            name: String::new(),
            description: String::new(),
            category: String::new(),
            version: String::new(),
            download: String::new(),
            sha256: String::new(),
            icon: String::new(),
            screenshots: Vec::new(),
            video: None,
            permissions: Vec::new(),
        };
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            // array values may span one line only in this simple format
            let Some((key, value)) = line.split_once('=') else {
                return Err(format!("bad line: {line}"));
            };
            let key = key.trim();
            let value = value.trim();
            match key {
                "name" => m.name = parse_string(value)?,
                "description" => m.description = parse_string(value)?,
                "category" => m.category = parse_string(value)?,
                "version" => m.version = parse_string(value)?,
                "download" => m.download = parse_string(value)?,
                "sha256" => m.sha256 = parse_string(value)?,
                "icon" => m.icon = parse_string(value)?,
                "video" => m.video = Some(parse_string(value)?),
                "screenshots" => m.screenshots = parse_array(value)?,
                "permissions" => m.permissions = parse_array(value)?,
                _ => {}
            }
        }
        Ok(m)
    }

    /// Check that the manifest has the required fields and sane values.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("name is required".into());
        }
        if self.name.chars().count() > 64 {
            return Err("name is too long".into());
        }
        if self.description.trim().is_empty() {
            return Err("description is required".into());
        }
        if self.description.chars().count() > 280 {
            return Err("description is too long".into());
        }
        if !CATEGORIES.iter().any(|c| c.eq_ignore_ascii_case(&self.category)) {
            return Err(format!("unknown category: {}", self.category));
        }
        if self.version.trim().is_empty() || self.version.chars().count() > 32 {
            return Err("version is required and at most 32 characters".into());
        }
        if !self.download.starts_with("https://") || self.download.chars().count() > 512 {
            return Err("download must be an https URL of at most 512 characters".into());
        }
        if self.sha256.len() != 64 || !self.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("sha256 must be 64 hex characters".into());
        }
        if self.icon.trim().is_empty() {
            return Err("icon is required".into());
        }
        for s in &self.screenshots {
            if s.trim().is_empty() {
                return Err("empty screenshot path".into());
            }
        }
        if let Some(v) = &self.video {
            if !v.starts_with("https://") {
                return Err("video must be an https URL".into());
            }
        }
        if self.permissions.len() > 16 || self.screenshots.len() > 16 {
            return Err("too many permissions or screenshots".into());
        }
        for p in &self.permissions {
            if p.trim().is_empty() || p.chars().count() > 64 {
                return Err("empty or over-long permission".into());
            }
        }
        Ok(())
    }
}

fn parse_string(value: &str) -> Result<String, String> {
    let v = value.trim();
    if !(v.starts_with('"') && v.ends_with('"') && v.len() >= 2) {
        return Err(format!("expected a quoted string, got: {v}"));
    }
    let inner = &v[1..v.len() - 1];
    Ok(unescape(inner))
}

fn parse_array(value: &str) -> Result<Vec<String>, String> {
    let v = value.trim();
    if !v.starts_with('[') || !v.ends_with(']') {
        return Err(format!("expected an array, got: {v}"));
    }
    let inner = v[1..v.len() - 1].trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    // split on commas that are outside quotes
    let mut cur = String::new();
    let mut in_str = false;
    let mut esc = false;
    for ch in inner.chars() {
        if esc {
            cur.push(ch);
            esc = false;
            continue;
        }
        if ch == '\\' {
            cur.push(ch);
            esc = true;
            continue;
        }
        if ch == '"' {
            in_str = !in_str;
            cur.push(ch);
            continue;
        }
        if ch == ',' && !in_str {
            let s = cur.trim();
            if !s.is_empty() {
                out.push(parse_string(s)?);
            }
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    let s = cur.trim();
    if !s.is_empty() {
        out.push(parse_string(s)?);
    }
    Ok(out)
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
name = "Deskpet"
description = "A small cat that lives on your taskbar"
category = "Fun"
version = "1.2.0"
download = "https://github.com/user/deskpet/releases/download/v1.2.0/deskpet.zip"
sha256 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
icon = "store/icon.png"
screenshots = ["store/1.png", "store/2.png"]
video = "https://youtu.be/abc"
permissions = ["network"]
"#;

    #[test]
    fn parse_manifest() {
        let m = Manifest::parse(SAMPLE).unwrap();
        assert_eq!(m.name, "Deskpet");
        assert_eq!(m.category, "Fun");
        assert_eq!(m.screenshots, vec!["store/1.png", "store/2.png"]);
        assert_eq!(m.permissions, vec!["network"]);
        assert_eq!(m.video.as_deref(), Some("https://youtu.be/abc"));
    }

    #[test]
    fn validate_manifest() {
        let m = Manifest::parse(SAMPLE).unwrap();
        assert!(m.validate().is_ok());
        let mut bad = m.clone();
        bad.sha256 = "zzz".into();
        assert!(bad.validate().is_err());
        let mut bad2 = m.clone();
        bad2.category = "Nope".into();
        assert!(bad2.validate().is_err());
    }

    #[test]
    fn parse_index_roundtrip() {
        let idx = "deskpet.zip | abc123 | aaaa | Deskpet | Fun | user | user/deskpet\n";
        let v = parse_index(idx);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "Deskpet");
        assert_eq!(v[0].repo, "user/deskpet");
        let out = write_index(&v);
        assert!(out.contains("Deskpet"));
        assert!(out.contains("user/deskpet"));
    }

    #[test]
    fn parse_index_accepts_missing_repo() {
        let idx = "deskpet.zip | abc123 | aaaa | Deskpet | Fun | user\n";
        let v = parse_index(idx);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].repo, "");
    }

    #[test]
    fn deny_list() {
        let t = "abc123 aaaa\n";
        let l = parse_deny_list(t);
        assert!(is_blocked(&l, "abc123", "aaaa"));
        assert!(!is_blocked(&l, "abc123", "bbbb"));
    }

    #[test]
    fn url_encode_and_issue() {
        let u = issue_url("o/r", "hi there", "line1\nline2");
        assert!(u.starts_with("https://github.com/o/r/issues/new?"));
        assert!(u.contains("title=hi+there"));
    }

    #[test]
    fn issue_tool_body_includes_versions() {
        let b = issue_tool_body("Bug", "it broke", "0.8.8", 22000, Some("log line"));
        assert!(b.contains("Type: Bug"));
        assert!(b.contains("WinRust: 0.8.8"));
        assert!(b.contains("Windows build: 22000"));
        assert!(b.contains("log line"));
    }

    #[test]
    fn fetch_manifest_rejects_empty_inputs() {
        assert!(fetch_manifest("", "c1").is_none());
        assert!(fetch_manifest("user/repo", "").is_none());
    }

    #[test]
    fn advisory_url_is_private() {
        assert_eq!(advisory_url("o/r"), "https://github.com/o/r/security/advisories/new");
    }

    #[test]
    fn project_names_cannot_escape_the_store_folder() {
        // `...` and friends: Windows normalizes all-dot and trailing-dot names to the parent folder,
        // so accepting one would make remove_project delete the whole store (A4-18).
        let long = "a".repeat(65);
        for bad in ["", "   ", ".", "..", "...", "....", "app...", "app.", "app ", " app", ".hidden", "../evil", "a/b", "a\\b", "C:evil", "a:b", "a\0b", "CON", "con", "con.txt", "PRN", "aux.log", "NUL", "COM1", "com9.exe", "LPT1", "lpt9", "CON .txt", long.as_str()] {
            assert!(!safe_project_name(bad), "accepted {bad:?}");
            assert!(install_dir(bad).is_none(), "install_dir accepted {bad:?}");
            assert!(remove_project(bad).is_err(), "remove_project accepted {bad:?}");
        }
        for good in ["Deskpet", "my app", "app_v2", "app-2.0", "CONSOLE", "com10", "auxiliary", "app..v2"] {
            assert!(safe_project_name(good), "rejected {good:?}");
            assert!(install_dir(good).is_some());
        }
        assert!(safe_project_name(&"a".repeat(64)), "64 chars is the manifest cap, still allowed");
    }

    #[test]
    fn download_file_name_strips_directories() {
        assert_eq!(download_file_name("https://host/app.zip"), "app.zip");
        assert_eq!(download_file_name("https://host/"), "app.bin");
        assert_eq!(download_file_name("https://host/.."), "app.bin");
        assert_eq!(download_file_name("https://host/dir/"), "app.bin");
        let n = download_file_name("https://host/..\\..\\evil.exe");
        assert!(!n.contains('/') && !n.contains('\\'), "kept a path separator: {n:?}");
        assert_eq!(download_file_name("https://host/app.zip?dl=1"), "app.zip");
        for bad in ["https://host/CON", "https://host/com1.txt", "https://host/app.", "https://host/...", "https://host/a.txt:evil"] {
            assert_eq!(download_file_name(bad), "app.bin", "kept a Windows-hostile name from {bad}");
        }
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
            }
        }
        !crc
    }

    /// A stored (uncompressed) zip with exactly these entries, duplicates and hostile names included:
    /// a writer API might refuse to produce the archives extract_zip must refuse to extract.
    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, body) in entries {
            let (offset, crc, n, size) = (out.len() as u32, crc32(body), name.len() as u16, body.len() as u32);
            out.extend(0x0403_4b50u32.to_le_bytes());
            out.extend([20u16, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>());
            out.extend([0u8; 4]); // time, date
            out.extend(crc.to_le_bytes());
            out.extend(size.to_le_bytes());
            out.extend(size.to_le_bytes());
            out.extend(n.to_le_bytes());
            out.extend(0u16.to_le_bytes()); // extra len
            out.extend(name.as_bytes());
            out.extend(*body);
            central.extend(0x0201_4b50u32.to_le_bytes());
            central.extend([20u16, 20, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>());
            central.extend([0u8; 4]);
            central.extend(crc.to_le_bytes());
            central.extend(size.to_le_bytes());
            central.extend(size.to_le_bytes());
            central.extend(n.to_le_bytes());
            central.extend([0u8; 8]); // extra, comment, disk, internal attrs
            central.extend(0u32.to_le_bytes()); // external attrs
            central.extend(offset.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let cd_start = out.len() as u32;
        out.extend(&central);
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend([0u8; 4]); // disk numbers
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(cd_start.to_le_bytes());
        out.extend(0u16.to_le_bytes()); // comment len
        out
    }

    fn extract_dir(case: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("winrust-store-test-{}-{case}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn extract_zip_writes_a_normal_archive() {
        let dir = extract_dir("good");
        let zip = zip_of(&[("app/", b""), ("app/app.exe", b"MZ"), ("app/readme.txt", b"hi"), ("app/", b"")]);
        extract_zip(&zip, &dir).unwrap();
        assert_eq!(std::fs::read(dir.join("app/app.exe")).unwrap(), b"MZ");
        assert_eq!(std::fs::read(dir.join("app/readme.txt")).unwrap(), b"hi");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_zip_refuses_windows_hostile_entries_before_writing() {
        // A4-20: ADS, device names, trailing dot/space, duplicates and case collisions must not
        // overwrite each other or land somewhere Windows would reinterpret.
        let cases: Vec<Vec<(&str, &[u8])>> = vec![
            vec![("../evil.txt", b"x")],
            vec![("/abs.txt", b"x")],
            vec![("C:\\abs.txt", b"x")],
            vec![("C:abs.txt", b"x")],
            vec![("\\\\server\\share\\evil.txt", b"x")],
            vec![("a.txt:evil", b"x")],
            vec![("CON", b"x")],
            vec![("dir/aux.txt", b"x")],
            vec![("file.txt ", b"x")],
            vec![("file.txt.", b"x")],
            vec![("dir /file.txt", b"x")],
            vec![("a.txt", b"1"), ("a.txt", b"2")],
            vec![("App.exe", b"1"), ("app.exe", b"2")],
            vec![("a", b"1"), ("a/b.txt", b"2")],
            vec![("a/b.txt", b"1"), ("a", b"2")],
            vec![("a/", b""), ("a", b"2")],
            vec![("ok.txt", b"1"), ("CON", b"2")], // nothing at all may be written
        ];
        for (i, entries) in cases.iter().enumerate() {
            let dir = extract_dir(&format!("bad{i}"));
            assert!(extract_zip(&zip_of(entries), &dir).is_err(), "accepted {entries:?}");
            assert!(!dir.join("ok.txt").exists(), "wrote before validating {entries:?}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn extract_zip_refuses_to_overwrite_or_write_through_a_junction() {
        let dir = extract_dir("existing");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"old").unwrap();
        assert!(extract_zip(&zip_of(&[("a.txt", b"new")]), &dir).is_err());
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&dir);
        #[cfg(windows)]
        {
            // a junction planted in the target tree must not redirect extraction outside it
            let outside = extract_dir("outside");
            let dir = extract_dir("junction");
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(dir.join("link")).arg(&outside).output().is_ok_and(|o| o.status.success());
            if made {
                assert!(extract_zip(&zip_of(&[("link/evil.txt", b"x")]), &dir).is_err());
                assert!(!outside.join("evil.txt").exists(), "wrote through the junction");
            }
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::remove_dir_all(&outside);
        }
    }

    #[test]
    fn pin_matches_works() {
        let m = Manifest::parse(SAMPLE).unwrap();
        let e = IndexEntry {
            file: "deskpet.zip".into(),
            commit: "c1".into(),
            sha256: m.sha256.clone(),
            name: m.name.clone(),
            category: m.category.clone(),
            author: "user".into(),
            repo: "user/deskpet".into(),
        };
        assert!(pin_matches(&m, &e, "c1"));
        assert!(!pin_matches(&m, &e, "c2"));
        // the card's name, category and author are pinned too: a manifest that renames itself or
        // comes from another owner than the card showed is refused (A4-17)
        let mut renamed = m.clone();
        renamed.name = "Totally Safe".into();
        assert!(!pin_matches(&renamed, &e, "c1"), "manifest name differs from the card");
        let mut other = e.clone();
        other.author = "someone-else".into();
        assert!(!pin_matches(&m, &other, "c1"), "author differs from the repository owner");
        let mut recat = m.clone();
        recat.category = "Tools".into();
        assert!(!pin_matches(&recat, &e, "c1"), "manifest category differs from the card");
    }

    #[test]
    fn confirm_text_shows_manifest_facts_cleaned() {
        let mut m = Manifest::parse(SAMPLE).unwrap();
        m.description = format!("cat\u{202E} {}", "x".repeat(300));
        let e = IndexEntry { file: "deskpet.zip".into(), commit: "c1".into(), sha256: m.sha256.clone(), name: m.name.clone(), category: m.category.clone(), author: "user".into(), repo: "user/deskpet".into() };
        let text = confirm_text(&e, &m);
        assert!(text.contains("Deskpet") && text.contains("1.2.0") && text.contains("user/deskpet"), "{text}");
        assert!(text.contains("network"), "declared permissions shown: {text}");
        assert!(text.contains("github.com"), "download host shown: {text}");
        assert!(!text.contains('\u{202E}'), "no bidi marks: {text:?}");
        assert!(text.contains('…'), "the long description is cut with a marker: {text}");
        assert_eq!(download_host("https://user@GitHub.com:8443/x.zip"), Some("github.com".into()));
        assert_eq!(download_host("http://github.com/x.zip"), None);
        assert_eq!(download_host("https://exa mple.com/x"), None);
    }
}