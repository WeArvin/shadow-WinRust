//! Safety gate for every path the cleaner deletes (A3-01..A3-04).
//! Bases come from the known-folder API, never from the environment of an elevated process;
//! a wipe root must be absolute, must not be (or contain) a home/system folder, and neither
//! it nor any folder above it may be a junction/symlink. Deletion re-checks all of that and
//! only removes entries that already existed, unmodified, when the scan started.
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    time::{Duration, SystemTime},
};

const REPARSE: u32 = 0x400; // FILE_ATTRIBUTE_REPARSE_POINT: junction, symlink, mount point

pub(super) enum Known { Local, Roam, Profile, Windows, ProgramData, Downloads }

/// A known folder as Windows reports it. The environment of an elevated process comes from
/// whoever started it, so %LOCALAPPDATA% / %SystemRoot% / %TEMP% must not name wipe roots.
pub(super) fn known(which: Known) -> Option<PathBuf> {
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Downloads, FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_RoamingAppData, FOLDERID_Windows, SHGetKnownFolderPath},
    };
    let id = match which {
        Known::Local => &FOLDERID_LocalAppData,
        Known::Roam => &FOLDERID_RoamingAppData,
        Known::Profile => &FOLDERID_Profile,
        Known::Windows => &FOLDERID_Windows,
        Known::ProgramData => &FOLDERID_ProgramData,
        Known::Downloads => &FOLDERID_Downloads,
    };
    let mut p: *mut u16 = std::ptr::null_mut();
    if unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p) } != 0 || p.is_null() {
        return None;
    }
    let n = unsafe { (0..).take_while(|&i| *p.add(i) != 0).count() };
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) });
    unsafe { CoTaskMemFree(p as *mut _) };
    let path = PathBuf::from(s);
    path.is_absolute().then_some(path)
}

/// The path with `.` dropped, or None for anything we will not delete through: relative paths,
/// `..`, UNC/verbatim prefixes, alternate data streams (`:` in a name), and names Windows
/// silently trims (trailing dot/space), which would name a different folder than shown.
fn norm(p: &Path) -> Option<PathBuf> {
    if !p.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Prefix(pr) => match pr.kind() {
                Prefix::Disk(_) => out.push(pr.as_os_str()),
                _ => return None,
            },
            Component::RootDir => out.push("\\"),
            Component::CurDir => {}
            Component::ParentDir => return None,
            Component::Normal(name) => {
                let name = name.to_str()?;
                if name.is_empty() || name.contains(':') || name.ends_with(['.', ' ']) {
                    return None;
                }
                out.push(name);
            }
        }
    }
    Some(out)
}

fn low(p: &Path) -> String {
    norm(p).map_or_else(String::new, |p| p.to_string_lossy().to_lowercase())
}

fn at_or_under(child: &str, parent: &str) -> bool {
    child == parent || child.strip_prefix(parent).is_some_and(|r| r.starts_with('\\'))
}

/// Folders a wipe root may never be, and may never contain.
fn protected() -> Vec<String> {
    let mut v: Vec<String> = [Known::Local, Known::Roam, Known::Profile, Known::Windows, Known::ProgramData, Known::Downloads]
        .into_iter().filter_map(known).map(|p| low(&p)).collect();
    if let Some(w) = known(Known::Windows) {
        v.push(low(&w.join("System32")));
        if let Some(users) = known(Known::Profile).and_then(|p| p.parent().map(Path::to_path_buf)) {
            v.push(low(&users));
        }
    }
    v.retain(|s| !s.is_empty());
    v
}

/// Structural check only (no disk access): absolute, below a drive root, not a protected
/// folder or an ancestor of one, and inside Windows/ProgramData only at the exact cache
/// locations the rules name.
pub(super) fn shape_ok(p: &Path) -> bool {
    let Some(p) = norm(p) else { return false };
    let normals = p.components().filter(|c| matches!(c, Component::Normal(_))).count();
    if normals == 0 {
        return false; // a drive root
    }
    let base = p.file_name().map_or_else(String::new, |n| n.to_string_lossy().to_lowercase());
    const NEVER: [&str; 16] = ["windows", "system32", "users", "public", "program files", "program files (x86)",
        "programdata", "appdata", "local", "roaming", "documents", "desktop", "downloads", "pictures", "music", "videos"];
    if NEVER.contains(&base.as_str()) {
        return false;
    }
    let lp = low(&p);
    for prot in protected() {
        if lp == prot || at_or_under(&prot, &lp) {
            return false; // the folder itself, or an ancestor of it
        }
    }
    if let Some(w) = known(Known::Windows) {
        let lw = low(&w);
        if at_or_under(&lp, &lw) {
            // the only places under Windows the cleaner may empty/remove
            let rel = lp[lw.len()..].trim_start_matches('\\');
            const UNDER_WINDOWS: [&str; 5] = ["temp", "minidump", "softwaredistribution\\download",
                "serviceprofiles\\networkservice\\appdata\\local\\microsoft\\windows\\deliveryoptimization\\cache", "windows.old"];
            return UNDER_WINDOWS.contains(&rel);
        }
    }
    if let Some(pd) = known(Known::ProgramData) {
        let lpd = low(&pd);
        if at_or_under(&lp, &lpd) {
            let rel = lp[lpd.len()..].trim_start_matches('\\');
            return ["microsoft\\windows\\wer\\reportarchive", "microsoft\\windows\\wer\\reportqueue"].contains(&rel);
        }
    }
    true
}

/// True when neither `p` nor any folder above it (short of the drive root) is a reparse
/// point, so deleting through `p` cannot be redirected somewhere else. A missing path
/// is not ok: there is nothing verified to delete.
pub(super) fn no_reparse(p: &Path) -> bool {
    let mut cur = Some(p);
    while let Some(c) = cur {
        if c.parent().is_none() {
            break; // the drive root itself
        }
        match fs::symlink_metadata(c) {
            Ok(m) if m.file_attributes() & REPARSE == 0 && !m.file_type().is_symlink() => {}
            _ => return false,
        }
        cur = c.parent();
    }
    true
}

/// The full gate, run at scan time and again immediately before each delete.
pub(super) fn ok(p: &Path) -> bool {
    shape_ok(p) && no_reparse(p)
}

/// %TEMP% is the one environment value still read (there is no known folder for it), so it
/// is believed only when it names a `Temp`/`Tmp` folder inside the profile or Windows.
/// `TEMP=C:\`, `TEMP=<Documents>` and relative values are dropped, not wiped.
pub(super) fn temp_ok(p: &Path) -> bool {
    let Some(p) = norm(p) else { return false };
    let base = p.file_name().map_or_else(String::new, |n| n.to_string_lossy().to_lowercase());
    if base != "temp" && base != "tmp" {
        return false;
    }
    let lp = low(&p);
    [Known::Local, Known::Profile, Known::Windows].into_iter().filter_map(known)
        .any(|root| lp != low(&root) && at_or_under(&lp, &low(&root)))
        && shape_ok(&p)
}

/// May this entry be deleted? It must have existed, unmodified, at scan time (`cutoff`),
/// so a prompt left open cannot delete files an installer or build wrote meanwhile, and
/// temp-type items (`min_age_days`) keep anything touched more recently than that.
fn times_ok(created: Option<SystemTime>, modified: Option<SystemTime>, cutoff: SystemTime, min_age_days: u64, now: SystemTime) -> bool {
    if created.is_none() && modified.is_none() {
        return false;
    }
    if created.is_some_and(|t| t > cutoff) || modified.is_some_and(|t| t > cutoff) {
        return false;
    }
    if min_age_days > 0 {
        let newest = [created, modified].into_iter().flatten().max().unwrap();
        if now.duration_since(newest).map_or(true, |e| e <= Duration::from_secs(min_age_days * 86400)) {
            return false;
        }
    }
    true
}

fn deletable(m: &fs::Metadata, cutoff: SystemTime, min_age_days: u64) -> bool {
    times_ok(m.created().ok(), m.modified().ok(), cutoff, min_age_days, SystemTime::now())
}

fn born_before(m: &fs::Metadata, cutoff: SystemTime) -> bool {
    m.created().map_or(false, |t| t <= cutoff)
}

/// Bytes `wipe` would actually remove, so the list never promises fresh files it will keep.
pub(super) fn deletable_size(p: &Path, cutoff: SystemTime, min_age_days: u64) -> u64 {
    if !ok(p) {
        return 0;
    }
    fn walk(dir: &Path, cutoff: SystemTime, min_age_days: u64) -> u64 {
        let Ok(rd) = fs::read_dir(dir) else { return 0 };
        rd.flatten().map(|e| {
            let Ok(m) = fs::symlink_metadata(e.path()) else { return 0 };
            if m.file_attributes() & REPARSE != 0 || m.file_type().is_symlink() {
                0 // links are unlinked, their target is never counted or touched
            } else if m.is_dir() {
                if born_before(&m, cutoff) { walk(&e.path(), cutoff, min_age_days) } else { 0 }
            } else if deletable(&m, cutoff, min_age_days) {
                m.len()
            } else {
                0
            }
        }).sum()
    }
    walk(p, cutoff, min_age_days)
}

/// Empties `p` (the folder itself stays), re-validating the root and every entry as it goes.
/// Residual race: a same-user process swapping a folder for a junction between the check
/// and the delete is not fully excluded without handle-relative deletion; the cutoff and
/// age checks mean the swapped-in target's fresh files still survive.
pub fn wipe(p: &Path, cutoff: SystemTime, min_age_days: u64) {
    if !ok(p) {
        return;
    }
    fn walk(dir: &Path, cutoff: SystemTime, min_age_days: u64) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let q = e.path();
            let Ok(m) = fs::symlink_metadata(&q) else { continue };
            if m.file_attributes() & REPARSE != 0 || m.file_type().is_symlink() {
                if deletable(&m, cutoff, min_age_days) {
                    // the link itself only, never its target
                    if fs::remove_file(&q).is_err() {
                        let _ = fs::remove_dir(&q);
                    }
                }
            } else if m.is_dir() {
                if born_before(&m, cutoff) {
                    walk(&q, cutoff, min_age_days);
                    let _ = fs::remove_dir(&q); // stays if fresh files were kept inside
                }
            } else if deletable(&m, cutoff, min_age_days) {
                let _ = fs::remove_file(&q); // locked/in-use: skipped
            }
        }
    }
    walk(p, cutoff, min_age_days);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_that_must_never_be_wiped() {
        for bad in [r"C:\", "relative\\temp", r"C:\Users", r"C:\Windows", r"C:\Windows\System32",
                    r"C:\Users\bob\Documents", r"C:\Users\bob\AppData",
                    r"C:\Windows\System32\drivers", r"C:\ProgramData\Microsoft", r"C:\a\..\b",
                    r"\\server\share\temp", r"C:\Temp\file:stream", "C:\\Temp \\x"] {
            assert!(!shape_ok(Path::new(bad)), "{bad}");
        }
        if let Some(home) = known(Known::Profile) {
            assert!(!shape_ok(&home), "the profile itself");
            assert!(!shape_ok(home.parent().unwrap()), "the Users folder");
        }
        for good in [r"C:\Windows\Temp", r"C:\Windows\Minidump", r"C:\Windows\SoftwareDistribution\Download",
                     r"C:\ProgramData\Microsoft\Windows\WER\ReportQueue", r"C:\$Recycle.Bin", r"D:\proj\target"] {
            assert!(shape_ok(Path::new(good)), "{good}");
        }
    }

    #[test]
    fn temp_env_must_name_a_temp_folder_in_the_profile_or_windows() {
        let (local, home, win) = (known(Known::Local), known(Known::Profile), known(Known::Windows));
        if let (Some(local), Some(home), Some(win)) = (local, home, win) {
            assert!(temp_ok(&local.join("Temp")));
            assert!(temp_ok(&win.join("Temp")));
            assert!(!temp_ok(&home.join("Documents")));
            assert!(!temp_ok(&home));
            assert!(!temp_ok(Path::new(r"C:\")));
            assert!(!temp_ok(Path::new(r"C:\Temp"))); // outside profile/Windows: not believed
            assert!(!temp_ok(Path::new("Temp")));
        }
    }

    #[test]
    fn fresh_or_touched_entries_survive_the_cutoff_and_age() {
        let now = SystemTime::now();
        let day = Duration::from_secs(86400);
        let (old, fresh) = (now - day * 3, now - Duration::from_secs(60));
        assert!(times_ok(Some(old), Some(old), now, 1, now));
        assert!(!times_ok(Some(fresh), Some(fresh), now, 1, now)); // younger than a day (A3-04)
        assert!(!times_ok(Some(old), Some(now + day), now, 0, now)); // written after the scan (A3-03)
        assert!(!times_ok(Some(now + day), Some(old), now, 0, now)); // created after the scan
        assert!(!times_ok(None, None, now, 0, now));
        assert!(times_ok(Some(old), None, now, 0, now));
    }

    #[test]
    fn a_junction_at_the_wipe_root_is_refused() {
        let d = std::env::temp_dir().join("rs-du-test-junction");
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("real")).unwrap();
        fs::write(d.join("real/f"), [0u8; 10]).unwrap();
        // a junction needs no privilege; a symlink may, so either link kind proves the gate
        let link = d.join("link");
        let made = std::process::Command::new(winrust_common::launch::system_program("cmd.exe")).args(["/c", "mklink", "/J"]).arg(&link).arg(d.join("real")).output()
            .is_ok_and(|o| o.status.success())
            || std::os::windows::fs::symlink_dir(d.join("real"), &link).is_ok();
        if made {
            assert!(!ok(&link));
            wipe(&link, SystemTime::now(), 0);
            assert!(d.join("real/f").exists(), "the target must be untouched");
            let _ = fs::remove_dir(&link);
        }
        let _ = fs::remove_dir_all(&d);
    }
}
