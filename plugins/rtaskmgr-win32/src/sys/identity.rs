//! Process identity (A3-22): a PID alone is not a process. Windows reuses PIDs, and a
//! confirmation dialog can sit open while the process exits and its PID is handed to
//! something else. Every action therefore carries (pid, creation time, image) captured
//! from the snapshot and re-verifies all three through the opened handle before acting.
use std::ptr::null_mut;
use winapi::shared::minwindef::FILETIME;
use winapi::um::{
    handleapi::CloseHandle,
    processthreadsapi::{GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, OpenProcess, ProcessIdToSessionId},
    winbase::QueryFullProcessImageNameW,
    winnt::{HANDLE, PROCESS_QUERY_LIMITED_INFORMATION},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcId {
    pub pid: u32,
    pub start: u64, // creation time, unix seconds (sysinfo's start_time); 0 = unknown, never acted on
    pub name: String,
    pub exe: Option<String>,
}

impl ProcId {
    pub fn key(&self) -> (u32, u64) {
        (self.pid, self.start)
    }
}

/// Killing these blue-screens Windows; no caller may, however it was asked.
pub const CRITICAL: [&str; 8] = ["system", "registry", "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe"];

/// Never killed or throttled by profiles or automatic rules (A3-25): remote access
/// (sshd/Tailscale) and the Unity toolchain must survive a Game/Work profile. A person
/// picking the row by hand in the task manager is a different, explicit choice.
const PROTECTED: [&str; 15] = [
    "sshd.exe", "tailscaled.exe", "tailscale.exe", "tailscale-ipn.exe",
    "unity.exe", "unityhub.exe", "unityshadercompiler.exe", "unitycrashhandler64.exe",
    "unitycrashhandler32.exe", "unitypackagemanager.exe", "bee.exe", "bee_backend.exe",
    "beedriver.exe", "unity.licensing.client.exe", "unityeditor.exe",
];

pub fn is_critical(name: &str) -> bool {
    CRITICAL.contains(&name.to_lowercase().as_str())
}

pub fn is_protected(name: &str) -> bool {
    let n = name.to_lowercase();
    is_critical(&n) || PROTECTED.contains(&n.as_str()) || n.contains("shadercompiler")
}

fn image_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or_default()
}

/// Pure check, tested below: same creation second and same image (full path when the
/// snapshot had one, else the image name). Unknown start time never matches.
pub fn identity_matches(id: &ProcId, created_unix: u64, exe: &str) -> bool {
    if id.start == 0 || created_unix == 0 || id.start != created_unix || exe.is_empty() {
        return false;
    }
    match &id.exe {
        Some(e) if !e.is_empty() => e.eq_ignore_ascii_case(exe),
        _ => image_name(exe).eq_ignore_ascii_case(&id.name),
    }
}

unsafe fn created_unix(h: HANDLE) -> u64 {
    let (mut c, mut x, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) =
        unsafe { (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed()) };
    if unsafe { GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u) } == 0 {
        return 0;
    }
    let ft = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64;
    (ft / 10_000_000).saturating_sub(11_644_473_600) // FILETIME epoch -> unix epoch
}

unsafe fn image_path(h: HANDLE) -> Option<String> {
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&path[..len as usize]))
}

/// Opens the process, verifies it is still the one `id` names (and still running), and
/// only then runs `f` on that same handle, so check and action cannot be split by reuse.
pub(super) fn verified<T>(id: &ProcId, access: u32, f: impl FnOnce(HANDLE) -> T) -> Option<T> {
    unsafe {
        let h = OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, 0, id.pid);
        if h.is_null() {
            return None;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0 && code == 259 /*STILL_ACTIVE*/
            && image_path(h).is_some_and(|exe| identity_matches(id, created_unix(h), &exe));
        let r = ok.then(|| f(h));
        CloseHandle(h);
        r
    }
}

/// The identity of whatever runs under `pid` right now (for fresh snapshots/tests).
#[cfg(test)]
pub fn identity_of(pid: u32) -> Option<ProcId> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let exe = image_path(h);
        let start = created_unix(h);
        CloseHandle(h);
        let exe = exe?;
        Some(ProcId { pid, start, name: image_name(&exe).to_string(), exe: Some(exe) })
    }
}

pub fn alive(id: &ProcId) -> bool {
    verified(id, 0, |_| ()).is_some()
}

pub fn session_of(pid: u32) -> Option<u32> {
    let mut s = u32::MAX;
    (unsafe { ProcessIdToSessionId(pid, &mut s) } != 0).then_some(s)
}

pub fn own_session() -> Option<u32> {
    session_of(std::process::id())
}

fn token_sid(h: HANDLE) -> Option<Vec<u8>> {
    use winapi::um::{
        processthreadsapi::OpenProcessToken,
        securitybaseapi::{GetLengthSid, GetTokenInformation},
        winnt::{TOKEN_QUERY, TOKEN_USER},
    };
    unsafe {
        let mut tok: HANDLE = null_mut();
        if OpenProcessToken(h, TOKEN_QUERY, &mut tok) == 0 {
            return None;
        }
        let mut buf = [0u64; 64]; // u64: TOKEN_USER holds pointers
        let mut need = 0u32;
        let ok = GetTokenInformation(tok, 1 /*TokenUser*/, buf.as_mut_ptr() as *mut _, size_of_val(&buf) as u32, &mut need) != 0;
        CloseHandle(tok);
        if !ok {
            return None;
        }
        let sid = (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid;
        let n = GetLengthSid(sid) as usize;
        (n > 0).then(|| std::slice::from_raw_parts(sid as *const u8, n).to_vec())
    }
}

/// True only when the process runs as the same user as this program. A token we cannot
/// read (system/protected process) is not ours: profiles must not touch it.
pub fn same_user(id: &ProcId) -> bool {
    let mine = token_sid(unsafe { GetCurrentProcess() });
    mine.is_some() && verified(id, 0, token_sid).flatten() == mine
}

/// Asks the targets' visible windows to close (WM_CLOSE) and waits up to `wait_ms` for
/// them to exit on their own, so unsaved state gets its chance before any kill.
pub fn close_gracefully(ids: &[ProcId], wait_ms: u64) {
    use winapi::{
        shared::windef::HWND,
        um::winuser::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE},
    };
    let pids: Vec<u32> = ids.iter().map(|i| i.pid).collect();
    let mut wins: Vec<(HWND, u32)> = vec![];
    unsafe extern "system" fn cb(h: HWND, l: isize) -> i32 {
        let v = unsafe { &mut *(l as *mut Vec<(HWND, u32)>) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if pid != 0 && unsafe { IsWindowVisible(h) } != 0 {
            v.push((h, pid));
        }
        1
    }
    unsafe { EnumWindows(Some(cb), &mut wins as *mut _ as isize) };
    let mut asked = false;
    for (h, pid) in wins {
        if pids.contains(&pid) {
            unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
            asked = true;
        }
    }
    if !asked {
        return;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
    while std::time::Instant::now() < deadline && ids.iter().any(alive) {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(start: u64, exe: Option<&str>) -> ProcId {
        ProcId { pid: 42, start, name: "app.exe".into(), exe: exe.map(Into::into) }
    }

    #[test]
    fn reused_pid_never_matches() {
        assert!(identity_matches(&id(100, Some(r"C:\a\app.exe")), 100, r"c:\A\APP.EXE"));
        assert!(!identity_matches(&id(100, Some(r"C:\a\app.exe")), 101, r"C:\a\app.exe")); // PID reused
        assert!(!identity_matches(&id(100, Some(r"C:\a\app.exe")), 100, r"C:\b\app.exe")); // other image
        assert!(!identity_matches(&id(0, None), 100, r"C:\a\app.exe")); // unknown start
        assert!(!identity_matches(&id(100, None), 0, r"C:\a\app.exe"));
        assert!(identity_matches(&id(100, None), 100, r"C:\x\app.exe")); // name-only snapshot
        assert!(!identity_matches(&id(100, None), 100, r"C:\x\csrss.exe"));
    }

    #[test]
    fn protected_covers_remote_access_and_unity() {
        for n in ["sshd.exe", "TailscaleD.exe", "Unity.exe", "UnityHub.exe", "Bee_Backend.exe",
                  "UnityShaderCompiler.exe", "csrss.exe", "myShaderCompilerTool.exe"] {
            assert!(is_protected(n), "{n}");
        }
        for n in ["steam.exe", "onedrive.exe", "teams.exe", "app.exe"] {
            assert!(!is_protected(n), "{n}");
        }
    }
}
