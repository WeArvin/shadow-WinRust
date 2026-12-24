use crate::sys;
use std::ptr::null_mut;
use winapi::shared::minwindef::HKEY;
use winapi::um::{winnt::{KEY_READ, REG_SZ}, winreg::*};
use super::profiles::processes;

// ---------- процессы оболочки ----------

pub(super) const SHELL_EXES: [&str; 4] = ["StartMenuExperienceHost.exe", "Widgets.exe", "WidgetService.exe", "PhoneExperienceHost.exe"];
const IFEO: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";

/// Вместо процесса Windows запускает systray.exe: он ничего не показывает и сразу завершается.
fn noop_debugger() -> String {
    winrust_common::launch::system_program("systray.exe")
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub(super) fn debugger(exe: &str) -> Option<String> {
    let mut k: HKEY = null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, w(&format!(r"{IFEO}\{exe}")).as_ptr(), 0, KEY_READ, &mut k) } != 0 {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let mut ty = 0u32;
    let rc = unsafe { RegQueryValueExW(k, w("Debugger").as_ptr(), null_mut(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut len) };
    unsafe { RegCloseKey(k) };
    (rc == 0 && ty == REG_SZ).then(|| String::from_utf16_lossy(&buf[..len as usize / 2]).trim_end_matches('\0').to_string())
}

pub(super) fn ours(v: &str) -> bool {
    v.to_lowercase().ends_with(r"\system32\systray.exe")
}

pub(super) fn shell_blocked() -> bool {
    SHELL_EXES.iter().all(|e| debugger(e).is_some_and(|d| ours(&d)))
}

pub(super) fn shell_set(on: bool) -> Result<String, String> {
    let mut n = 0;
    for exe in SHELL_EXES {
        let key = w(&format!(r"{IFEO}\{exe}"));
        let cur = debugger(exe);
        let rc = if on {
            if cur.as_deref().is_some_and(|d| !ours(d)) {
                continue; // чужой Debugger (отладчик, другая программа): не наш
            }
            let v = w(&noop_debugger());
            let rc = unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), w("Debugger").as_ptr(), REG_SZ, v.as_ptr() as *const _, (v.len() * 2) as u32) };
            // only this session's/user's shell helpers, identity-checked, graceful first
            let targets: Vec<sys::ProcId> = processes().into_iter()
                .filter(|f| f.name.eq_ignore_ascii_case(exe) && !sys::is_protected(&f.name)
                    && sys::session_of(f.id.pid).is_some_and(|s| Some(s) == sys::own_session())
                    && sys::same_user(&f.id))
                .map(|f| f.id).collect();
            sys::close_gracefully(&targets, 1000);
            targets.iter().for_each(|id| { sys::kill_id(id); });
            rc
        } else if cur.as_deref().is_some_and(ours) {
            unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), w("Debugger").as_ptr()) }
        } else {
            continue;
        };
        if rc != 0 {
            return Err(tf!("{exe}: ошибка реестра {rc}", "{exe}: registry error {rc}", ja: "{exe}: レジストリ エラー {rc}", pt: "{exe}: erro de registro {rc}", zh: "{exe}：注册表错误 {rc}", es: "{exe}: error del registro {rc}", de: "{exe}: Registrierungsfehler {rc}", fr: "{exe} : erreur de registre {rc}", tr: "{exe}: kayıt defteri hatası {rc}", tw: "{exe}：登錄檔錯誤 {rc}", uk: "{exe}: помилка реєстру {rc}"));
        }
        n += 1;
    }
    Ok(if on { tf!("заблокировано процессов: {n}", "{n} processes blocked", ja: "{n} 個のプロセスをブロックしました", pt: "{n} processos bloqueados", zh: "已阻止 {n} 个进程", es: "{n} procesos bloqueados", de: "{n} Prozesse blockiert", fr: "{n} processus bloqués", tr: "{n} işlem engellendi", tw: "已封鎖 {n} 個處理程序", uk: "заблоковано процесів: {n}") } else { tf!("разблокировано процессов: {n}", "{n} processes unblocked", ja: "{n} 個のプロセスのブロックを解除しました", pt: "{n} processos desbloqueados", zh: "已解除阻止 {n} 个进程", es: "{n} procesos desbloqueados", de: "{n} Prozesse freigegeben", fr: "{n} processus débloqués", tr: "{n} işlemin engeli kaldırıldı", tw: "已解除封鎖 {n} 個處理程序", uk: "розблоковано процесів: {n}") })
}

