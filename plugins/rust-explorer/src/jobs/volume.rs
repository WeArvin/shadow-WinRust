use super::*;
use super::copy::{Copied, copy_now};
use super::walk::{JobError, JobProduct, spawn};
use std::{fs, path::{Path, PathBuf}, sync::{atomic::{AtomicU8, AtomicU32, Ordering::Relaxed}}};
use winrust_common::{t};
use crate::in_use;
use crate::undo::UndoAction;

// ---------- copying ----------

pub(super) static SEEK_CACHE: [AtomicU8; 26] = [const { AtomicU8::new(0) }; 26]; // 0 unknown, 1 SSD, 2 spinning HDD
static DEVICE_CACHE: [AtomicU32; 26] = [const { AtomicU32::new(u32::MAX) }; 26]; // physical disk number per drive letter
static MTIME_CACHE: [AtomicU8; 26] = [const { AtomicU8::new(0) }; 26]; // 0 unknown, 1 exact times, 2 FAT (2 s), 3 exFAT (10 ms)

/// Opens `\\.\X:` for a device query (no read/write access needed).
fn open_volume(slot: usize) -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*};
    let letter = (b'A' + slot as u8) as char;
    let dev: Vec<u16> = format!(r"\\.\{letter}:").encode_utf16().chain([0]).collect();
    unsafe {
        let h = CreateFileW(dev.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        (h != INVALID_HANDLE_VALUE).then_some(h)
    }
}

pub(super) fn drive_slot(p: &Path) -> Option<usize> {
    use std::path::{Component, Prefix};
    let b = match p.components().next()? {
        Component::Prefix(pre) => match pre.kind() {
            Prefix::Disk(b) | Prefix::VerbatimDisk(b) => b,
            _ => return None,
        },
        _ => return None,
    };
    let u = b.to_ascii_uppercase();
    u.is_ascii_uppercase().then(|| (u - b'A') as usize)
}

/// Drops cached seek-penalty results (e.g. when drives arrive or leave).
pub(crate) fn clear_seek_cache() {
    for c in &SEEK_CACHE {
        c.store(0, Relaxed);
    }
    for c in &DEVICE_CACHE {
        c.store(u32::MAX, Relaxed);
    }
    for c in &MTIME_CACHE {
        c.store(0, Relaxed);
    }
}

/// How far a copy's modification time may sit from its source's purely because the destination
/// filesystem rounds times: FAT keeps 2 s steps, exFAT 10 ms, everything else (NTFS, ReFS, an
/// unknown or network volume) is expected to keep the time CopyFileExW set, exactly. A move may
/// only delete its source when the times agree within this (and the contents match, A2-02).
pub(super) fn mtime_tolerance(p: &Path) -> std::time::Duration {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    let Some(slot) = drive_slot(p) else { return std::time::Duration::ZERO };
    let code = match MTIME_CACHE[slot].load(Relaxed) {
        0 => {
            let root: Vec<u16> = format!("{}:\\", (b'A' + slot as u8) as char).encode_utf16().chain([0]).collect();
            let mut fs_name = [0u16; 16];
            let ok = unsafe {
                let null = std::ptr::null_mut();
                GetVolumeInformationW(root.as_ptr(), null, 0, null as _, null as _, null as _, fs_name.as_mut_ptr(), fs_name.len() as u32)
            };
            let name = String::from_utf16_lossy(&fs_name);
            let code = if ok == 0 { 1 } else if name.starts_with("FAT") { 2 } else if name.starts_with("exFAT") { 3 } else { 1 };
            MTIME_CACHE[slot].store(code, Relaxed);
            code
        }
        code => code,
    };
    match code {
        2 => std::time::Duration::from_secs(2),
        3 => std::time::Duration::from_millis(10),
        _ => std::time::Duration::ZERO,
    }
}

/// Whether the volume is spinning: Some(true) HDD, Some(false) SSD, None when the probe could not tell
/// (not a drive letter, or the device query was refused).
fn seek_probe(p: &Path) -> Option<bool> {
    use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::*};
    let slot = drive_slot(p)?;
    match SEEK_CACHE[slot].load(Relaxed) {
        1 => return Some(false),
        2 => return Some(true),
        _ => {}
    }
    let h = open_volume(slot)?;
    let q = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceSeekPenaltyProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
    let mut d: DEVICE_SEEK_PENALTY_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let mut n = 0u32;
    let ok = unsafe {
        DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, &q as *const _ as _, size_of::<STORAGE_PROPERTY_QUERY>() as u32, &mut d as *mut _ as _, size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32, &mut n, std::ptr::null_mut()) != 0
    };
    unsafe { windows_sys::Win32::Foundation::CloseHandle(h) };
    if !ok {
        return None;
    }
    SEEK_CACHE[slot].store(if d.IncursSeekPenalty { 2 } else { 1 }, Relaxed);
    Some(d.IncursSeekPenalty)
}

/// Whether the volume of `p` is a spinning disk (seeking costs time: avoid parallel I/O and background tree walks).
pub(crate) fn seek_penalty(p: &Path) -> bool {
    seek_probe(p) == Some(true)
}

/// The physical disk behind the drive letter of `p` (two partitions of one disk share their bandwidth).
fn physical_disk(p: &Path) -> Option<u32> {
    use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::*};
    let slot = drive_slot(p)?;
    let cached = DEVICE_CACHE[slot].load(Relaxed);
    if cached != u32::MAX {
        return Some(cached);
    }
    let h = open_volume(slot)?;
    let mut d: STORAGE_DEVICE_NUMBER = unsafe { std::mem::zeroed() };
    let mut n = 0u32;
    let ok = unsafe {
        DeviceIoControl(h, IOCTL_STORAGE_GET_DEVICE_NUMBER, std::ptr::null(), 0, &mut d as *mut _ as _, size_of::<STORAGE_DEVICE_NUMBER>() as u32, &mut n, std::ptr::null_mut()) != 0
    };
    unsafe { windows_sys::Win32::Foundation::CloseHandle(h) };
    if !ok {
        return None;
    }
    DEVICE_CACHE[slot].store(d.DeviceNumber, Relaxed);
    Some(d.DeviceNumber)
}

/// How many copy/delete threads the disks can take without starving the rest of the machine: one at a time on a
/// spinning disk (or between two partitions of one physical disk), two when a probe could not tell, and the usual
/// up-to-8 only when both ends are separate SSDs. A failed probe must never turn a slow disk into 8 parallel I/O
/// streams, which is what made moving a big folder freeze the window and the taskbar.
pub(super) fn io_threads(from: &[PathBuf], to: Option<&Path>) -> usize {
    let probes: Vec<Option<bool>> = from.iter().map(|p| seek_probe(p)).collect();
    let dest = to.map(seek_probe);
    if probes.contains(&Some(true)) || dest == Some(Some(true)) {
        return 1;
    }
    if probes.iter().any(Option::is_none) || matches!(dest, Some(None)) {
        return 2;
    }
    if let Some(to) = to {
        // both ends are known SSDs: are they the same physical disk anyway?
        let (Some(a), Some(b)) = (from.first().and_then(|p| physical_disk(p)), physical_disk(to)) else { return 2 };
        if a == b {
            return 1;
        }
    }
    // two separate SSDs: eight parallel streams, as before, at the background priority set on each worker
    8
}

pub(super) const BIG: u64 = 256 << 20;

/// Null-terminated wide path for the Win32 file calls. Close to MAX_PATH it gets the \\?\ prefix (\\?\UNC\ for a share), as std::fs
/// does for its own calls; shorter paths stay as they are. The prefix turns off normalization, so the path is made absolute first.
pub(crate) fn long_path(p: &Path) -> Vec<u16> {
    use std::{os::windows::ffi::OsStrExt, path::{Component, Prefix}};
    const LONG: usize = 248; // the limit for a folder: MAX_PATH less an 8.3 name
    let plain = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() };
    let short = plain(p);
    if short.len() < LONG { return short; }
    let Ok(full) = std::path::absolute(p) else { return short; };
    let wide = plain(&full);
    let (prefix, skip) = match full.components().next() {
        Some(Component::Prefix(k)) => match k.kind() {
            Prefix::Disk(_) => (r"\\?\", 0),
            Prefix::UNC(..) => (r"\\?\UNC\", 2), // without the two leading separators
            _ => return wide, // already verbatim, or a device
        },
        _ => return wide,
    };
    prefix.encode_utf16().chain(wide[skip..].iter().copied()).collect()
}

/// CopyFileExW; big files without the cache (faster for them, and they do not push everything else out of memory).
/// Only on separate SSDs (`unbuffered`): on a spinning disk unbuffered I/O makes the head seek between the small
/// alternating reads of the source and writes of the copy, cutting a same-disk copy to ~58 MB/s where the cached
/// copy reaches ~120 MB/s (and a read-a-big-block-then-write-it loop ~140 MB/s).
pub(super) fn copy_file(src: &Path, dst: &Path, size: u64, unbuffered: bool, p: &Progress) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{COPY_FILE_FAIL_IF_EXISTS, COPY_FILE_NO_BUFFERING, CopyFileExW};
    unsafe extern "system" fn cb(_total: i64, done: i64, _st: i64, _sd: i64, _id: u32, _r: u32, _s: *mut core::ffi::c_void, _d: *mut core::ffi::c_void, data: *const core::ffi::c_void) -> u32 {
        let (prog, last) = unsafe { &mut *(data as *mut (&Progress, u64)) };
        prog.bytes.fetch_add(done as u64 - *last, Relaxed);
        *last = done as u64;
        // PROGRESS_CANCEL (1) or PROGRESS_CONTINUE (0); while paused the callback holds the copy in place
        if !prog.wait() { 1 } else { 0 }
    }
    let (from, to) = (long_path(src), long_path(dst));
    let run = |flags: u32, state: &mut (&Progress, u64)| -> std::io::Result<()> {
        let ok = unsafe { CopyFileExW(from.as_ptr(), to.as_ptr(), Some(cb), state as *mut _ as _, std::ptr::null_mut(), flags) } != 0;
        if ok { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    };
    let existed = dst.symlink_metadata().is_ok(); // a file that was there before is never removed below
    let mut state: (&Progress, u64) = (p, 0);
    let raw = unbuffered && size >= BIG;
    let mut result = run(COPY_FILE_FAIL_IF_EXISTS | if raw { COPY_FILE_NO_BUFFERING } else { 0 }, &mut state);
    // Unbuffered CopyFileEx is not supported by every file system or removable reader (exFAT SD cards report an OS
    // error): retry the same file with the system cache (#1015). Never retry when the destination exists
    // (ERROR_FILE_EXISTS 80 or ERROR_ALREADY_EXISTS 183): removing it would delete someone else's file.
    if raw && !existed && result.as_ref().is_err_and(|e| !matches!(e.raw_os_error(), Some(80 | 183)) && !e.raw_os_error().is_some_and(in_use::locked) && !p.cancelled()) {
        p.bytes.fetch_sub(state.1, Relaxed); // the first attempt's callback progress is counted again below
        let _ = fs::remove_file(dst); // no half file from the failed unbuffered attempt
        state = (p, 0);
        result = run(COPY_FILE_FAIL_IF_EXISTS, &mut state);
    }
    match result {
        Ok(()) => {
            p.bytes.fetch_add(size.saturating_sub(state.1), Relaxed); // empty files and anything the callback did not report
            Ok(())
        }
        Err(e) => {
            p.bytes.fetch_sub(state.1, Relaxed);
            Err(e)
        }
    }
}

/// Copies `from` into `to` (names that exist there get " (2)"); `cut` (the clipboard sequence number) = a move across
/// drives: the sources go away only when every file arrived.
pub fn copy(h: isize, from: Vec<PathBuf>, to: PathBuf, cut: Option<u32>) -> bool {
    let then_delete = cut.is_some();
    let what = if then_delete { t!("Перемещение", "Moving", ja: "移動中", pt: "Movendo", zh: "正在移动", es: "Moviendo", de: "Verschieben", fr: "Déplacement", tr: "Taşınıyor", tw: "正在移動", uk: "Переміщення") } else { t!("Копирование", "Copying", ja: "コピー中", pt: "Copiando", zh: "正在复制", es: "Copiando", de: "Kopieren", fr: "Copie", tr: "Kopyalanıyor", tw: "正在複製", uk: "Копіювання") }.to_string();
    spawn(h, what, move |p| {
        let pairs = match copy_now(&from, &to, then_delete, p).map_err(|(message, invalidate_undo)| JobError { message, invalidate_undo })? {
            // Folder links were left out (A2-04): undoable as a copy, warning shown, and a cut is
            // not cleared, because the source was not deleted.
            Copied::DoneSkipping(pairs, warning) => return Ok(JobProduct::Partial(UndoAction::Copy(pairs), warning)),
            Copied::Done(pairs) => pairs,
            Copied::Cancelled => return Ok(JobProduct::Invalidate), // the destination was rolled back, the list just refreshes
            Copied::PartiallyMoved(moved) => return Ok(JobProduct::Undo(UndoAction::Move(moved))), // the items already moved stay undoable
        };
        if pairs.is_empty() { return Ok(JobProduct::None); }
        Ok(match cut {
            Some(seq) => JobProduct::Moved(UndoAction::Move(pairs), seq),
            None => JobProduct::Undo(UndoAction::Copy(pairs)),
        })
    })
}

