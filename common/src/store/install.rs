//! Store project downloads, SHA-256 verification, zip extraction, and local install/removal.
use super::{IndexEntry, Manifest, fetch_deny_list, is_blocked, pin_matches};

/// Windows device names: a file or folder called `CON`, `com1.txt`, `LPT9.log` ... is the device, not a file,
/// whatever extension or trailing spaces/dots follow the stem.
fn windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches([' ', '.']).to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit())
}

/// One path component Windows will take literally: not empty, at most 255 bytes, no trailing dot or space
/// (Win32 strips those, so `app.`/`app ` and `app` would be the same folder, and `...` the parent), no `:`
/// (drive letter or alternate data stream), no separators or other characters Windows forbids, and not a
/// device name. `.` and `..` fail the trailing-dot rule.
fn safe_component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.ends_with(['.', ' '])
        && name.chars().all(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        && !windows_reserved(name)
}

/// True when `project` is safe to use as a folder name under `%LOCALAPPDATA%\WinRust\store`: at most 64
/// characters (the manifest's own name cap) of ASCII letters, digits, space, `.`, `_` and `-`, with no
/// leading/trailing space or dot and no device name. In particular `...` is refused: Windows normalizes it
/// to the store root itself, so removing such a "project" would delete every installed app.
pub fn safe_project_name(project: &str) -> bool {
    project.len() <= 64
        && project == project.trim()
        && !project.starts_with('.')
        && project.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
        && safe_component(project)
}

/// The per-user store root every project folder lives directly under.
fn store_root() -> std::path::PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join("WinRust").join("store")
}

/// Per-user install folder for an approved project (never under Program Files).
/// Returns `None` for a name that is not safe to use as a folder name.
pub fn install_dir(project: &str) -> Option<std::path::PathBuf> {
    safe_project_name(project).then(|| store_root().join(project))
}

/// `dir` canonicalized, but only if it really is a direct child of the store root: the name check alone
/// cannot see a junction/symlink planted where the install folder should be, and deleting or extracting
/// through one would touch whatever it points at.
fn verified_child(dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let root = store_root().canonicalize().map_err(|e| e.to_string())?;
    let target = dir.canonicalize().map_err(|e| e.to_string())?;
    if target.parent() == Some(root.as_path()) {
        Ok(target)
    } else {
        Err("install folder is not a direct child of the store folder; refusing to touch it".into())
    }
}

/// True if a project is installed per user.
pub fn is_installed(project: &str) -> bool {
    install_dir(project).is_some_and(|d| d.join("winrust.toml").is_file())
}

/// Remove a project installed per user. Returns Ok even if the folder is already gone. Refuses when what
/// sits at the install path is not a real direct child of the store root (a planted junction/symlink is
/// removed as a link only, never followed into its target).
pub fn remove_project(project: &str) -> Result<(), String> {
    let Some(d) = install_dir(project) else {
        return Err("unsafe project name".into());
    };
    let Ok(meta) = std::fs::symlink_metadata(&d) else {
        return Ok(()); // already gone
    };
    if meta.file_type().is_symlink() {
        return std::fs::remove_dir(&d).or_else(|_| std::fs::remove_file(&d)).map_err(|e| e.to_string());
    }
    let target = verified_child(&d)?;
    if target.is_dir() {
        std::fs::remove_dir_all(&target).map_err(|e| e.to_string())
    } else {
        std::fs::remove_file(&target).map_err(|e| e.to_string())
    }
}

/// The file name a download URL writes to when it is not a zip: the last path segment,
/// with any directory part stripped, falling back to `app.bin`.
pub fn download_file_name(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let name = path.rsplit(['/', '\\']).next().unwrap_or("");
    if safe_component(name) {
        name.to_string()
    } else {
        "app.bin".to_string()
    }
}

/// Fetch the raw manifest text from a repository at a pinned commit. None on failure.
pub fn fetch_manifest_text(repo: &str, commit: &str) -> Option<String> {
    if repo.trim().is_empty() || commit.trim().is_empty() {
        return None;
    }
    let url = format!("https://raw.githubusercontent.com/{repo}/{commit}/winrust.toml");
    let text = crate::mods::fetch(&url)?;
    let m = Manifest::parse(&text).ok()?;
    m.validate().ok()?;
    Some(text)
}

/// Fetch and validate a project's manifest from its repository at a pinned commit.
/// Returns None on network failure or invalid manifest.
pub fn fetch_manifest(repo: &str, commit: &str) -> Option<Manifest> {
    let m = fetch_manifest_text(repo, commit).and_then(|t| Manifest::parse(&t).ok())?;
    m.validate().ok()?;
    Some(m)
}

/// URL of an author's projects page (GitHub profile).
pub fn author_url(author: &str) -> String {
    format!("https://github.com/{author}")
}

/// Lower-case hex SHA-256 of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).iter().map(|x| format!("{x:02x}")).collect()
}

/// Download the bytes of an https URL (curl). None on failure.
pub fn download(url: &str) -> Option<Vec<u8>> {
    crate::mods::fetch_bytes(url)
}

/// Extract a zip archive's bytes into `dir` (creates it). Every entry is validated before anything is
/// written: no traversal, no Windows-hostile component (`a.txt:evil` ADS, `CON`, trailing dot/space), no
/// duplicate or case-colliding entries (`App.exe` + `app.exe`), no file/folder conflicts, no path Windows
/// cannot open. While writing, each entry's canonical parent must stay inside `dir`, so a junction planted
/// in a pre-existing tree cannot redirect writes outside it; symlink entries become plain files.
pub fn extract_zip(data: &[u8], dir: &std::path::Path) -> Result<(), String> {
    use std::io::Cursor;
    let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
    // the zip reader indexes entries by name, so exact duplicates collapse into one and the
    // per-entry duplicate check below never sees them; read the central directory names directly
    if let Some(eocd) = data.windows(4).rposition(|w| w == b"PK\x05\x06").filter(|&e| e + 22 <= data.len() && e + 22 + u16::from_le_bytes([data[e + 20], data[e + 21]]) as usize == data.len()) {
        let mut at = u32::from_le_bytes([data[eocd + 16], data[eocd + 17], data[eocd + 18], data[eocd + 19]]) as usize;
        let mut names: std::collections::HashSet<String> = std::collections::HashSet::new();
        while at + 46 <= data.len() && &data[at..at + 4] == b"PK\x01\x02" {
            let (n, x, c) = (u16::from_le_bytes([data[at + 28], data[at + 29]]) as usize,
                u16::from_le_bytes([data[at + 30], data[at + 31]]) as usize,
                u16::from_le_bytes([data[at + 32], data[at + 33]]) as usize);
            if at + 46 + n > data.len() {
                break;
            }
            let name = String::from_utf8_lossy(&data[at + 46..at + 46 + n]).replace('\\', "/").to_ascii_lowercase();
            if !name.ends_with('/') && !names.insert(name.clone()) {
                return Err(format!("duplicate zip entry {name:?}"));
            }
            at += 46 + n + x + c;
        }
    }
    let mut seen: std::collections::HashMap<String, bool> = std::collections::HashMap::new(); // lower-cased path -> is_dir
    let mut entries: Vec<(usize, std::path::PathBuf, bool)> = Vec::new();
    for i in 0..archive.len() {
        let file = archive.by_index(i).map_err(|e| e.to_string())?;
        let name = file.name().unwrap_or_default();
        // enclosed_name strips a leading root/drive prefix instead of refusing it; an entry that
        // claims an absolute path is hostile even if the stripped form would land inside dir.
        let b = name.as_bytes();
        if name.starts_with(['/', '\\']) || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') {
            return Err(format!("zip entry {name:?} escapes the install folder"));
        }
        let Some(rel) = file.enclosed_name() else {
            return Err(format!("zip entry {name:?} escapes the install folder"));
        };
        if rel.as_os_str().is_empty() {
            continue; // a bare "./" entry
        }
        let is_dir = name.ends_with(['/', '\\']);
        for part in rel.components() {
            let part = part.as_os_str().to_str().unwrap_or("");
            if !safe_component(part) {
                return Err(format!("zip entry {name:?} has a name Windows would not take literally"));
            }
        }
        if dir.join(&rel).to_string_lossy().chars().count() > 259 {
            return Err(format!("zip entry {name:?} makes a path too long for Windows"));
        }
        // Windows paths are case-insensitive: entries must not collide, repeat, or sit inside a file entry
        let key = rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        let parts: Vec<&str> = key.split('/').collect();
        let mut prefix = String::new();
        for part in &parts[..parts.len() - 1] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            match seen.get(&prefix).copied() {
                Some(false) => return Err(format!("zip entry {name:?} is inside a file entry")),
                Some(true) => {}
                None => {
                    seen.insert(prefix.clone(), true);
                }
            }
        }
        match seen.get(&key).copied() {
            Some(was_dir) if !(was_dir && is_dir) => return Err(format!("duplicate zip entry {name:?}")),
            Some(_) => {}
            None => {
                seen.insert(key, is_dir);
            }
        }
        entries.push((i, rel, is_dir));
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let root = dir.canonicalize().map_err(|e| e.to_string())?;
    for (i, rel, is_dir) in entries {
        let outpath = dir.join(&rel);
        let parent = outpath.parent().ok_or("zip entry has no parent folder")?;
        // a junction/symlink already sitting in the target tree must not redirect the write,
        // whether or not canonicalize resolves it on this Windows version
        let mut probe = dir.to_path_buf();
        for part in rel.parent().map(|p| p.components().collect::<Vec<_>>()).unwrap_or_default() {
            probe.push(part);
            if std::fs::symlink_metadata(&probe).is_ok_and(|m| {
                use std::os::windows::fs::MetadataExt;
                m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
            }) {
                return Err(format!("zip entry {:?} would be written through a link", rel.display()));
            }
        }
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let real_parent = parent.canonicalize().map_err(|e| e.to_string())?;
        if !real_parent.starts_with(&root) {
            return Err(format!("zip entry {:?} would be written outside the install folder", rel.display()));
        }
        if is_dir {
            if std::fs::symlink_metadata(&outpath).is_ok_and(|m| m.file_type().is_symlink() || !m.is_dir()) {
                return Err(format!("zip folder {:?} already exists as something else", rel.display()));
            }
            std::fs::create_dir_all(&outpath).map_err(|e| e.to_string())?;
            continue;
        }
        if std::fs::symlink_metadata(&outpath).is_ok() {
            return Err(format!("zip entry {:?} already exists in the install folder", rel.display()));
        }
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let mut outfile = std::fs::File::create(&outpath).map_err(|e| e.to_string())?;
        std::io::copy(&mut file, &mut outfile).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Install an approved project per user: fetch manifest, check pin + deny list, download, verify sha256,
/// extract into install_dir, write winrust.toml. Returns the install dir.
pub fn install_project(entry: &IndexEntry) -> Result<std::path::PathBuf, String> {
    if entry.repo.trim().is_empty() {
        return Err("missing repo".into());
    }
    let manifest = fetch_manifest(&entry.repo, &entry.commit).ok_or_else(|| "could not fetch manifest".to_string())?;
    if !pin_matches(&manifest, entry, &entry.commit) {
        return Err("manifest does not match the pinned index entry".into());
    }
    let deny = fetch_deny_list(crate::mods::DENY_LIST);
    if is_blocked(&deny, &entry.commit, &manifest.sha256) {
        return Err("project is on the deny list".into());
    }
    let bytes = download(&manifest.download).ok_or_else(|| "download failed".to_string())?;
    if sha256_hex(&bytes).to_lowercase() != manifest.sha256.to_lowercase() {
        return Err("download hash does not match the manifest".into());
    }
    let dir = install_dir(&entry.name).ok_or_else(|| "unsafe project name".to_string())?;
    // a failed removal must stop the install: extracting into the old tree would follow any junction
    // the previous install (or the app itself) planted inside it, writing outside the install folder
    remove_project(&entry.name)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dir = verified_child(&dir)?;
    if bytes.starts_with(b"PK") {
        extract_zip(&bytes, &dir)?;
    } else {
        let fname = download_file_name(&manifest.download);
        std::fs::write(dir.join(fname), &bytes).map_err(|e| e.to_string())?;
    }
    if let Some(text) = fetch_manifest_text(&entry.repo, &entry.commit) {
        let _ = std::fs::write(dir.join("winrust.toml"), text);
    } else {
        // ensure is_installed marker exists
        let _ = std::fs::write(dir.join("winrust.toml"), "");
    }
    Ok(dir)
}
