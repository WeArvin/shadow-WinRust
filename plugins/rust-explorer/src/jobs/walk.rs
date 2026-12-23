use super::*;
use std::{fs, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}}};
use winrust_common::{t, tf};
use crate::undo::UndoAction;

/// What a job posts back to the window as WM_JOB: the error (if any), an undo record for a finished file
/// operation, and whether a failed job already changed the disk (so older undo entries must be blocked).
/// `cut`: a cut that fully arrived, with its clipboard sequence number (the clipboard may be emptied now).
pub(crate) struct JobDone { pub err: Option<String>, pub undo: Option<UndoAction>, pub invalidate_undo: bool, pub cut: Option<u32> }

pub(crate) enum JobProduct { Undo(UndoAction), Moved(UndoAction, u32), Partial(UndoAction, String), Warning(String), Invalidate, None }

pub(super) struct JobError { pub(super) message: String, pub(super) invalidate_undo: bool }

impl From<String> for JobError {
    fn from(message: String) -> Self { Self { message, invalidate_undo: false } }
}

pub(super) fn begin(h: isize, what: String) -> Option<Arc<Progress>> {
    if RUNNING.swap(true, Relaxed) {
        // one job at a time; a confirmed delete or pack must not just vanish
        crate::warn(h as _, t!("Дождитесь окончания текущей операции и повторите.", "Wait for the running operation to finish, then try again.", ja: "実行中の操作が終わってから、もう一度お試しください。", pt: "Aguarde o término da operação atual e tente novamente.", zh: "请等待当前操作完成后重试。", es: "Espera a que termine la operación en curso y vuelve a intentarlo.", de: "Warten Sie, bis der laufende Vorgang beendet ist, und versuchen Sie es erneut.", fr: "Attendez la fin de l’opération en cours, puis réessayez.", tr: "Süren işlemin bitmesini bekleyip tekrar deneyin.", tw: "請等目前的作業完成後再試一次。", uk: "Дочекайтеся завершення поточної операції та повторіть спробу."));
        return None;
    }
    let p = Progress::new(what);
    LAST_CANCELLED.store(false, Relaxed);
    LAST_FAILED.store(false, Relaxed);
    *FINISHED.lock().unwrap_or_else(|e| e.into_inner()) = None; // a new job: the previous final snapshot is no longer relevant
    *JOB.lock().unwrap_or_else(|e| e.into_inner()) = Some(p.clone());
    if !unsafe { crate::progress::show(&p.what) } {
        *JOB.lock().unwrap_or_else(|e| e.into_inner()) = None;
        RUNNING.store(false, Relaxed);
        return None; // never start a job that could wait for a missing dialog
    }
    Some(p)
}

pub(super) fn complete(p: &Progress, failed: bool) {
    LAST_CANCELLED.store(p.cancelled(), Relaxed);
    LAST_FAILED.store(failed, Relaxed);
    *FINISHED.lock().unwrap_or_else(|e| e.into_inner()) = Some(snapshot_of(p, false));
    *JOB.lock().unwrap_or_else(|e| e.into_inner()) = None;
    RUNNING.store(false, Relaxed);
    unsafe { crate::progress::job_ended(); }
}

/// Runs a worker and posts its error and undo record back as WM_JOB.
pub(super) fn spawn(h: isize, what: String, f: impl FnOnce(&Arc<Progress>) -> Result<JobProduct, JobError> + Send + 'static) -> bool {
    let Some(p) = begin(h, what) else { return false };
    let ticker = std::thread::spawn({
        let p = p.clone();
        move || {
            // repaint the status line a few times a second while the job runs
            while RUNNING.load(Relaxed) {
                unsafe { crate::ui::status_dirty(h as _) };
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            drop(p);
        }
    });
    std::thread::spawn(move || {
        background_io(); // the whole job (walking, copying, deleting) stays friendly to the UI and other apps
        let r = f(&p);
        complete(&p, matches!(r, Err(_) | Ok(JobProduct::Partial(..) | JobProduct::Warning(_))));
        let _ = ticker.join();
        let mut cut = None;
        let (err, undo, invalidate_undo) = match r {
            Ok(JobProduct::Undo(undo)) => (None, Some(undo), false),
            Ok(JobProduct::Moved(undo, seq)) => { cut = Some(seq); (None, Some(undo), false) }
            Ok(JobProduct::Partial(undo, err)) => (Some(err), Some(undo), false),
            // Finished, but not completely (e.g. folder links left out of an archive): say so, and
            // block older undo entries like Invalidate, since the disk did change.
            Ok(JobProduct::Warning(err)) => (Some(err), None, true),
            Ok(JobProduct::Invalidate) => (None, None, true),
            Ok(JobProduct::None) => (None, None, false),
            Err(e) => (Some(e.message), None, e.invalidate_undo),
        };
        let _ = crate::wm::JOB.post(h, JobDone { err, undo, invalidate_undo, cut });
    });
    true
}

// ---------- walking ----------

/// A file or folder to create: (source, path relative to the destination, size; None = folder).
pub(super) type Entry = (PathBuf, PathBuf, Option<u64>);

pub(super) fn is_folder_link(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| std::os::windows::fs::FileTypeExt::is_symlink_dir(&m.file_type()))
}

/// The first junction or folder link directly inside `dir` (walk skips them: following could loop or copy a whole drive).
pub(super) fn folder_link_in(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| is_folder_link(p))
}

/// Everything under `src`, folders before their contents. Links and junctions to folders are not followed (no loops).
pub(super) fn walk(src: &Path, rel: PathBuf, out: &mut Vec<Entry>) -> std::io::Result<()> {
    walk_in(src, rel, out, None, false)
}

/// Like `walk`, but stops early (returning no error) as soon as `stop` is set, so cancelling a huge tree is quick.
/// `links`: folder links are listed as folders (never entered), so a delete removes the link itself.
pub(super) fn walk_in(src: &Path, rel: PathBuf, out: &mut Vec<Entry>, stop: Option<&AtomicBool>, links: bool) -> std::io::Result<()> {
    walk_core(src, rel, out, stop, links, None)
}

/// Like `walk_in` for a copy or an archive, but every folder link/junction left out is collected in
/// `skipped`: following one could loop or copy a whole drive, yet silently omitting it makes an
/// incomplete copy or archive look complete (A2-04), so the caller must report them.
pub(super) fn walk_reporting(src: &Path, rel: PathBuf, out: &mut Vec<Entry>, stop: Option<&AtomicBool>, skipped: &mut Vec<PathBuf>) -> std::io::Result<()> {
    walk_core(src, rel, out, stop, false, Some(skipped))
}

fn walk_core(src: &Path, rel: PathBuf, out: &mut Vec<Entry>, stop: Option<&AtomicBool>, links: bool, mut skipped: Option<&mut Vec<PathBuf>>) -> std::io::Result<()> {
    if stop.is_some_and(|s| s.load(Relaxed)) {
        return Ok(());
    }
    let md = fs::symlink_metadata(src)?;
    if links && is_folder_link(src) {
        out.push((src.to_path_buf(), rel, None));
    } else if md.is_dir() {
        out.push((src.to_path_buf(), rel.clone(), None));
        for e in fs::read_dir(src)? {
            let e = e?;
            if stop.is_some_and(|s| s.load(Relaxed)) {
                break;
            }
            walk_core(&e.path(), rel.join(e.file_name()), out, stop, links, skipped.as_deref_mut())?;
        }
    } else if md.file_type().is_symlink() && fs::metadata(src).is_ok_and(|m| m.is_dir()) {
        // a directory link: never entered, and never silently dropped either
        if let Some(skipped) = skipped.as_deref_mut() {
            skipped.push(src.to_path_buf());
        }
    } else {
        out.push((src.to_path_buf(), rel, Some(fs::metadata(src).map_or(md.len(), |m| m.len()))));
    }
    Ok(())
}

/// The first few skipped folder links, one per line, for a warning that must name what was left out.
pub(super) fn link_list(links: &[PathBuf]) -> String {
    let mut lines: Vec<String> = links.iter().take(5).map(|p| p.display().to_string()).collect();
    if links.len() > 5 {
        lines.push(tf!("… и ещё {}", "… and {} more", ja: "… ほか {} 件", pt: "… e mais {}", zh: "… 还有 {} 个", es: "… y {} más", de: "… und {} weitere", fr: "… et {} de plus", tr: "… ve {} tane daha", tw: "… 還有 {} 個", uk: "… і ще {}", links.len() - 5));
    }
    lines.join("\n")
}

/// `name`, or "name (2).ext", "name (3).ext"... the first that does not exist in `dir`.
pub fn free_name(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    free_name_beside(dir, name, is_dir, &mut std::collections::HashSet::new())
}

/// Like `free_name`, but also skips the names already handed out to this batch (`taken`, lowercased), so pasting two
/// sources from different folders that share a name never gives both the same destination.
pub(super) fn free_name_beside(dir: &Path, name: &str, is_dir: bool, taken: &mut std::collections::HashSet<String>) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !is_dir && !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    for n in 1.. {
        let candidate = if n == 1 { name.to_string() } else { format!("{stem} ({n}){ext}") };
        let key = candidate.to_lowercase();
        if !taken.contains(&key) {
            let p = dir.join(&candidate);
            if fs::symlink_metadata(&p).is_err() {
                taken.insert(key);
                return p;
            }
        }
    }
    unreachable!()
}

/// Whether `path` is `base` or lies under it, comparing components the way Windows does (case aside).
pub(super) fn path_inside(path: &Path, base: &Path) -> bool {
    let mut path = path.components();
    for b in base.components() {
        match path.next() {
            Some(p) if p.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase() => {}
            _ => return false,
        }
    }
    true
}

/// Whether `to` is `src` or lies under it, comparing both lexical spellings and canonical targets (junctions, mapped
/// drives, UNC aliases, `\\?\` prefixes).
fn same_or_inside(to: &Path, src: &Path) -> bool {
    if path_inside(to, src) {
        return true;
    }
    fs::canonicalize(to)
        .ok()
        .zip(fs::canonicalize(src).ok())
        .is_some_and(|(to_c, src_c)| path_inside(&to_c, &src_c))
}

/// Plain paths on a drive (not shell items like a phone or a library), and the destination not inside a source.
pub fn can_fast_copy(from: &[PathBuf], to: &Path) -> bool {
    to.is_dir() && to.has_root() && !from.is_empty() && from.iter().all(|p| p.has_root() && fs::symlink_metadata(p).is_ok() && !same_or_inside(to, p))
}

/// `p` is the very item sitting at `dst` (same folder, maybe spelled differently: clipboard and address bar can differ).
pub(crate) fn is_itself(p: &Path, dst: &Path) -> bool {
    fs::canonicalize(p).ok().zip(fs::canonicalize(dst).ok()).is_some_and(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
}

/// Some source's name is already taken in `to` by another item. Copying a file into the folder it sits in is no clash:
/// our copier gives the new file " (2)" (Explorer's " - Copy"), while the shell refuses with "source and destination names
/// are the same". A file from elsewhere with a taken name still goes to the shell, which asks what to do (#433).
pub fn clashes(from: &[PathBuf], to: &Path) -> bool {
    from.iter().any(|p| {
        let Some(name) = p.file_name() else { return false };
        let dst = to.join(name);
        fs::symlink_metadata(&dst).is_ok() && !is_itself(p, &dst)
    })
}

/// The destination accepts new files without elevation (otherwise the shell copy asks for it).
pub fn writable(dir: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
    let t = dir.join(format!(".winrust-{}.tmp", std::process::id()));
    fs::OpenOptions::new().write(true).create_new(true).share_mode(0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(t).is_ok()
}

/// Same volume: a move is a rename there, the shell does that instantly.
pub fn same_volume(a: &Path, b: &Path) -> bool {
    let root = |p: &Path| p.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    root(a).is_some() && root(a) == root(b)
}
