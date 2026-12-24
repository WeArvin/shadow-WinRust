//! Replaces installed exes with a downloaded one, all targets or none. A running exe cannot be overwritten but can be
//! renamed: the old one becomes `<name>.old` (deleted by the next run, or restored by it when a crash between the two
//! renames left no target at all). The new file is staged as `<name>.new`, flushed to disk, and moved in with one
//! rename, so a power cut never leaves a half-written exe. Also a test target (std only).
use std::{fs, io, path::{Path, PathBuf}};

fn with_ext(p: &Path, ext: &str) -> PathBuf {
    PathBuf::from(format!("{}.{ext}", p.display()))
}

/// A free name for the old file: a previous `.old` may still belong to a running program.
fn aside(dst: &Path) -> PathBuf {
    let old = with_ext(dst, "old");
    let _ = fs::remove_file(&old);
    if !old.exists() {
        return old;
    }
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    with_ext(dst, &format!("old{t}"))
}

/// Copies `src` to `dst` and flushes it to disk before returning: a rename that follows must never put a name on
/// bytes a power cut can still take back (A1-14).
fn copy_synced(src: &Path, dst: &Path) -> io::Result<()> {
    let mut from = fs::File::open(src)?;
    let mut to = fs::File::create(dst)?;
    io::copy(&mut from, &mut to)?;
    if let Ok(m) = from.metadata() {
        let _ = to.set_permissions(m.permissions()); // what fs::copy did; a failure here is not worth losing the update over
    }
    to.sync_all()
}

/// A version marker (`version.txt`, `plugins.txt`) written whole or not at all: temp file beside it, flushed, then
/// renamed over the old marker, so a crash cannot leave a torn version string behind (A1-14). std cannot flush a
/// directory on Windows, so the rename itself is the last step.
pub(crate) fn write_marker(path: &Path, text: &str) -> Result<(), String> {
    use io::Write;
    let tmp = with_ext(path, "tmp");
    let staged = fs::File::create(&tmp).and_then(|mut f| f.write_all(text.as_bytes()).and_then(|_| f.sync_all()));
    staged.and_then(|_| fs::rename(&tmp, path)).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

/// Leftovers of earlier swaps in one folder. A `.new` was never live: delete it. A `.old` beside a live target is
/// the previous version: delete it. But a `.old` whose target is missing means a crash between the two renames of
/// `swap_all` — that file is the only working copy left, so it goes back to the target name instead of being
/// deleted (A1-14); when even the restore fails, it stays for the next run.
pub(crate) fn sweep_leftovers(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut left: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| {
        let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        n.contains(".exe.old") || n.ends_with(".exe.new")
    }).collect();
    // the plain `.old` before `.old<seconds>` asides, so the newest previous version is the one restored
    left.sort_by_key(|p| p.file_name().map(|n| n.len()).unwrap_or(0));
    for p in left {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let lower = name.to_lowercase();
        if lower.ends_with(".exe.new") {
            let _ = fs::remove_file(&p);
        } else if let Some(target) = lower.find(".exe.old").and_then(|at| name.get(..at + 4)).map(|n| dir.join(n)) { // "<name>.exe", in the file's own case
            if target.exists() {
                let _ = fs::remove_file(&p);
            } else {
                let _ = fs::rename(&p, &target);
            }
        }
    }
}

pub(crate) fn swap_all(new: &Path, targets: &[PathBuf]) -> Result<(), String> {
    let err = |p: &Path, e: io::Error| format!("{}: {e}", p.display());
    for t in targets {
        let stage = with_ext(t, "new");
        if let Err(e) = copy_synced(new, &stage) {
            targets.iter().for_each(|t| drop(fs::remove_file(with_ext(t, "new"))));
            return Err(err(t, e));
        }
    }
    let mut done: Vec<(&PathBuf, PathBuf)> = vec![];
    for t in targets {
        let old = aside(t);
        let moved = fs::rename(t, &old).map_err(|e| err(t, e)).and_then(|_| {
            fs::rename(with_ext(t, "new"), t).map_err(|e| match fs::rename(&old, t) {
                Ok(()) => err(t, e),
                // the target name is empty and the old copy could not go back: say so, the next sweep restores it
                Err(back) => format!("{}; {}: {back}", err(t, e), old.display()),
            })
        });
        match moved {
            Ok(()) => done.push((t, old)),
            Err(e) => {
                let mut e = e;
                for (d, o) in done.iter().rev() {
                    if let Err(back) = fs::rename(o, d) {
                        e = format!("{e}; rollback {}: {back}", d.display());
                    }
                }
                targets.iter().for_each(|t| drop(fs::remove_file(with_ext(t, "new"))));
                return Err(e);
            }
        }
    }
    Ok(())
}

/// Removes a folder, trying again for up to `tries` x 100 ms: a program that was just ended holds its exe a little longer.
pub(crate) fn remove_dir(dir: &Path, tries: u32) -> Result<(), String> {
    for left in (0..tries).rev() {
        match fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                if left == 0 {
                    return Err(format!("{}: {e}", dir.display()));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            _ => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)] // share_mode is Windows-only; the rest of this file's tests are plain std
    #[test]
    fn a_folder_is_removed_once_its_program_has_ended() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = dir("busy");
        let hold = |p: &Path| fs::OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(p).unwrap();
        let busy = hold(&d.join("a.exe"));
        assert!(remove_dir(&d, 2).is_err() && d.join("a.exe").exists());
        let ends = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(busy);
        });
        remove_dir(&d, 50).unwrap();
        ends.join().unwrap();
        assert!(!d.exists());
        remove_dir(&d, 1).unwrap(); // nothing there: nothing to do
    }

    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("winrust-swap-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn all_targets_get_the_new_file_and_keep_the_old_one_aside() {
        let d = dir("ok");
        let (a, b, n) = (d.join("a.exe"), d.join("b.exe"), d.join("n"));
        fs::write(&a, "old").unwrap();
        fs::write(&b, "old").unwrap();
        fs::write(&n, "new").unwrap();
        swap_all(&n, &[a.clone(), b.clone()]).unwrap();
        assert_eq!((fs::read_to_string(&a).unwrap(), fs::read_to_string(&b).unwrap()), ("new".into(), "new".into()));
        assert_eq!(fs::read_to_string(d.join("a.exe.old")).unwrap(), "old");
        assert!(!d.join("a.exe.new").exists());
    }

    #[test]
    fn a_failure_on_the_second_target_restores_the_first() {
        let d = dir("fail");
        let (a, b, n) = (d.join("a.exe"), d.join("b.exe"), d.join("n")); // b.exe does not exist: its rename fails
        fs::write(&a, "old").unwrap();
        fs::write(&n, "new").unwrap();
        assert!(swap_all(&n, &[a.clone(), b]).is_err());
        assert_eq!(fs::read_to_string(&a).unwrap(), "old");
        assert!(!d.join("a.exe.new").exists() && !d.join("b.exe.new").exists());
    }

    #[test]
    fn sweep_restores_the_old_copy_when_the_target_is_missing() {
        // A1-14: a crash between rename(t -> .old) and rename(.new -> t) leaves no target; the .old is the
        // only working copy and must go back, not be swept away
        let d = dir("restore");
        fs::write(d.join("a.exe.old"), "old").unwrap();
        fs::write(d.join("a.exe.new"), "new").unwrap();
        sweep_leftovers(&d);
        assert_eq!(fs::read_to_string(d.join("a.exe")).unwrap(), "old");
        assert!(!d.join("a.exe.old").exists() && !d.join("a.exe.new").exists());
    }

    #[test]
    fn sweep_deletes_leftovers_beside_a_live_target() {
        let d = dir("sweep");
        fs::write(d.join("a.exe"), "new").unwrap();
        fs::write(d.join("a.exe.old"), "old").unwrap();
        fs::write(d.join("a.exe.old123"), "older").unwrap();
        fs::write(d.join("b.exe.new"), "staged").unwrap();
        fs::write(d.join("keep.txt"), "keep").unwrap();
        sweep_leftovers(&d);
        assert_eq!(fs::read_to_string(d.join("a.exe")).unwrap(), "new");
        assert!(!d.join("a.exe.old").exists() && !d.join("a.exe.old123").exists() && !d.join("b.exe.new").exists());
        assert!(d.join("keep.txt").exists());
        sweep_leftovers(&d.join("no-such-dir")); // nothing there: nothing to do, no panic
    }

    #[test]
    fn sweep_restores_the_plain_old_before_a_timestamped_aside() {
        let d = dir("aside");
        fs::write(d.join("a.exe.old123"), "older").unwrap();
        fs::write(d.join("a.exe.old"), "old").unwrap();
        sweep_leftovers(&d);
        assert_eq!(fs::read_to_string(d.join("a.exe")).unwrap(), "old");
        assert!(!d.join("a.exe.old123").exists(), "the extra aside goes once a target is live again");
    }

    #[test]
    fn a_marker_is_replaced_whole_and_leaves_no_temp() {
        let d = dir("marker");
        let m = d.join("version.txt");
        write_marker(&m, "v0.8.8").unwrap();
        assert_eq!(fs::read_to_string(&m).unwrap(), "v0.8.8");
        write_marker(&m, "v0.8.9").unwrap();
        assert_eq!(fs::read_to_string(&m).unwrap(), "v0.8.9");
        assert!(!d.join("version.txt.tmp").exists());
        assert!(write_marker(&d.join("no-such-dir").join("version.txt"), "v1").is_err());
    }

    #[test]
    fn a_failed_copy_touches_nothing() {
        let d = dir("copy");
        let (a, n) = (d.join("a.exe"), d.join("n"));
        fs::write(&a, "old").unwrap();
        fs::write(&n, "new").unwrap();
        assert!(swap_all(&n, &[a.clone(), d.join("no-such-dir").join("b.exe")]).is_err());
        assert_eq!(fs::read_to_string(&a).unwrap(), "old");
        assert!(!d.join("a.exe.new").exists());
    }
}
