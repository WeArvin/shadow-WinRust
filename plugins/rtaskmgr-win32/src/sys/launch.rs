use std::ptr::null_mut;
use winapi::um::{
    errhandlingapi::GetLastError,
    handleapi::CloseHandle,
    winnt::{HANDLE, PROCESS_QUERY_LIMITED_INFORMATION},
};
use super::wide;

#[link(name = "shell32")]
unsafe extern "system" {
    fn IsUserAnAdmin() -> i32;
}

// ---------- администратор ----------
pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

/// Запускает запланированную задачу `rtaskmgr` (её регистрирует установщик, уровень "Highest"): та же программа
/// с правами администратора и без окна UAC. false — задачи нет или она не запустилась.
pub fn run_elevated_task() -> bool {
    use std::os::windows::process::CommandExt;
    let exe = winrust_common::launch::system_program("schtasks.exe");
    let dir = std::path::Path::new(&exe).parent().map(|p| p.to_path_buf());
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(["/run", "/tn", "rtaskmgr"]).creation_flags(0x0800_0000);
    if let Some(d) = dir { cmd.current_dir(d); }
    cmd.status().is_ok_and(|s| s.success())
}

/// Запускает себя заново с запросом UAC и аргументами `args`. true — пользователь согласился.
pub fn relaunch_as_admin(args: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let (verb, path, params) = (wide("runas"), wide(&exe.to_string_lossy()), wide(args));
    unsafe { winapi::um::shellapi::ShellExecuteW(null_mut(), verb.as_ptr(), path.as_ptr(), params.as_ptr(), std::ptr::null(), 1) as usize > 32 }
}

// ---------- системный диспетчер задач ----------

/// Запуск через IFEO: Windows передаёт первым аргументом путь к taskmgr.exe, дальше — его собственные аргументы
/// (например `/0 /startup` из «Параметров»). Возвращает эти аргументы; None — нас запустили напрямую.
pub fn taskmgr_args(args: &[String]) -> Option<String> {
    let first = args.first()?;
    first.to_lowercase().trim_matches('"').ends_with("taskmgr.exe").then(|| args[1..].join(" "))
}

/// Создаёт процесс под отладкой и сразу отпускает: такой запуск проходит мимо IFEO "Debugger".
/// Возвращает (дескриптор процесса, код ошибки CreateProcess).
pub(super) fn spawn_past_ifeo(exe: &str, cmdline: &str) -> Result<HANDLE, u32> {
    use winapi::um::{debugapi::DebugActiveProcessStop, processthreadsapi::*, winbase::{DEBUG_ONLY_THIS_PROCESS, DebugSetProcessKillOnExit}};
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let mut cmd = wide(cmdline);
        let ok = CreateProcessW(wide(exe).as_ptr(), cmd.as_mut_ptr(), null_mut(), null_mut(), 0, DEBUG_ONLY_THIS_PROCESS, null_mut(), null_mut(), &mut si, &mut pi);
        if ok == 0 {
            return Err(GetLastError());
        }
        DebugSetProcessKillOnExit(0); // our exit must not take it down
        DebugActiveProcessStop(pi.dwProcessId);
        CloseHandle(pi.hThread);
        Ok(pi.hProcess)
    }
}

/// Открывает настоящий диспетчер задач Windows (обходя наш собственный IFEO-перехват, иначе снова запустились бы мы).
/// Без прав администратора Taskmgr.exe не стартует (ERROR_ELEVATION_REQUIRED): тогда просим UAC для себя
/// с `--real-taskmgr` и делаем это уже оттуда; `elevate` = false не даёт этому зациклиться.
pub fn start_real_taskmgr(args: &str, elevate: bool) -> bool {
    let exe = winrust_common::launch::system_program("Taskmgr.exe");
    match spawn_past_ifeo(&exe, &format!("\"{exe}\" {args}")) {
        Ok(h) => {
            unsafe { CloseHandle(h) };
            true
        }
        Err(740) if elevate => relaunch_as_admin(&format!("--real-taskmgr {args}")),
        Err(_) => false,
    }
}


/// Запускает команду так, как её ввели: сначала целой командной строкой (аргументы сохраняются),
/// при неудаче — через ShellExecute (URL, документы, ассоциации, переменные окружения).
/// Окно «Выполнить» самого проводника здесь не используется: оно живёт в отдельном COM-процессе
/// explorer.exe, который после закрытия диалога висит ещё десятки секунд (своё время жизни COM-сервера).
pub fn run_task(cmd: &str) -> bool {
    use winapi::um::processthreadsapi::{CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW};
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return false;
    }
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let mut line = wide(cmd);
        let ok = CreateProcessW(std::ptr::null(), line.as_mut_ptr(), null_mut(), null_mut(), 0, 0, null_mut(), null_mut(), &mut si, &mut pi) != 0;
        if ok {
            CloseHandle(pi.hProcess);
            CloseHandle(pi.hThread);
            return true;
        }
        let (op, file) = (wide("open"), wide(cmd));
        winapi::um::shellapi::ShellExecuteW(null_mut(), op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1) as usize > 32
    }
}

// ---------- запуск с обычными правами ----------
/// Запускает `cmdline` с токеном процесса-донора из нашего сеанса (sihost.exe: есть всегда и работает без повышения).
/// Иначе программа, закрытая профилем и запущенная обратно отсюда, унаследовала бы права администратора.
/// The donor's identity, session and user are re-verified (A3-25), and the child gets the
/// donor user's environment block, not this elevated process's environment.
pub fn run_unelevated(donors: &[super::identity::ProcId], cmdline: &str) -> bool {
    use winapi::um::{
        processthreadsapi::{OpenProcessToken, PROCESS_INFORMATION, STARTUPINFOW},
        securitybaseapi::DuplicateTokenEx,
        winnt::{SecurityImpersonation, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary, MAXIMUM_ALLOWED},
    };
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn CreateProcessWithTokenW(tok: HANDLE, logon: u32, app: *const u16, cmd: *mut u16, flags: u32, env: *mut std::ffi::c_void, dir: *const u16, si: *mut STARTUPINFOW, pi: *mut PROCESS_INFORMATION) -> i32;
    }
    #[link(name = "userenv")]
    unsafe extern "system" {
        fn CreateEnvironmentBlock(env: *mut *mut std::ffi::c_void, tok: HANDLE, inherit: i32) -> i32;
        fn DestroyEnvironmentBlock(env: *mut std::ffi::c_void) -> i32;
    }
    for donor in donors {
        if !donor.name.eq_ignore_ascii_case("sihost.exe")
            || super::identity::session_of(donor.pid).is_none_or(|s| Some(s) != super::identity::own_session())
            || !super::identity::same_user(donor)
        {
            continue;
        }
        let ok = super::identity::verified(donor, PROCESS_QUERY_LIMITED_INFORMATION, |h| unsafe {
            let mut tok: HANDLE = null_mut();
            if OpenProcessToken(h, TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY, &mut tok) == 0 {
                return false;
            }
            let mut prim: HANDLE = null_mut();
            let dup = DuplicateTokenEx(tok, MAXIMUM_ALLOWED, null_mut(), SecurityImpersonation, TokenPrimary, &mut prim) != 0;
            CloseHandle(tok);
            if !dup {
                return false;
            }
            let mut env: *mut std::ffi::c_void = null_mut();
            if CreateEnvironmentBlock(&mut env, prim, 0) == 0 {
                CloseHandle(prim);
                return false; // never fall back to inheriting the admin environment
            }
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let mut cmd = wide(cmdline);
            let r = CreateProcessWithTokenW(prim, 0, std::ptr::null(), cmd.as_mut_ptr(), 0x0400 /*CREATE_UNICODE_ENVIRONMENT*/, env, std::ptr::null(), &mut si, &mut pi) != 0;
            if r {
                CloseHandle(pi.hProcess);
                CloseHandle(pi.hThread);
            }
            DestroyEnvironmentBlock(env);
            CloseHandle(prim);
            r
        });
        if ok == Some(true) {
            return true;
        }
    }
    false
}
