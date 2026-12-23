use crate::sys;
use std::{fs, path::{Path, PathBuf}, ptr::null_mut};
use super::{Id, program_data};

// ---------- профили ----------

/// (имя процесса, аргументы для запуска обратно; None — не запускать: помощник или пакетное приложение, оно встанет само)
type ProcSpec = (&'static str, Option<&'static str>);

const GAME_SVCS: &[&str] = &["wuauserv", "BITS", "DoSvc", "UsoSvc", "Spooler", "WSearch", "DiagTrack", "MapsBroker", "WerSvc"];
pub(super) const GAME_PROCS: &[ProcSpec] = &[
    ("onedrive.exe", Some("/background")),
    ("teams.exe", None),
    ("ms-teams.exe", None),
    ("dropbox.exe", Some("/systemstartup")),
    ("googledrivefs.exe", Some("")),
    ("phoneexperiencehost.exe", None),
    ("widgets.exe", None),
    ("adobecollabsync.exe", None),
    ("creative cloud.exe", None),
];
const WORK_SVCS: &[&str] = &["Steam Client Service", "XblAuthManager", "XblGameSave", "XboxNetApiSvc", "EABackgroundService", "EpicOnlineServices"];
pub(super) const WORK_PROCS: &[ProcSpec] = &[
    ("steam.exe", Some("-silent")),
    ("steamwebhelper.exe", None),
    ("epicgameslauncher.exe", Some("-silent")),
    ("epicwebhelper.exe", None),
    ("battle.net.exe", Some("")),
    ("eadesktop.exe", Some("")),
    ("upc.exe", Some("")),
    ("galaxyclient.exe", Some("")),
    ("overwolf.exe", None),
    ("xboxpcapp.exe", None),
    ("gamebar.exe", None),
    ("gamebarftserver.exe", None),
];

fn profile_file() -> PathBuf {
    program_data().join(r"WinRust\profile.txt")
}

/// Файл профиля: первая строка game/work, дальше `svc|<имя>` (остановлено нами) и `run|<команда>` (закрыто нами).
pub fn parse_profile(text: &str) -> Option<(Id, Vec<String>, Vec<String>)> {
    let mut lines = text.lines();
    let id = match lines.next()?.trim() {
        "game" => Id::Game,
        "work" => Id::Work,
        _ => return None,
    };
    let (mut svcs, mut runs) = (vec![], vec![]);
    for l in lines {
        if let Some(s) = l.strip_prefix("svc|") {
            svcs.push(s.to_string());
        } else if let Some(r) = l.strip_prefix("run|") {
            runs.push(r.to_string());
        }
    }
    Some((id, svcs, runs))
}

pub(super) fn profile_text(id: Id, svcs: &[&str], runs: &[String]) -> String {
    let mut text = format!("{}\n", id.key());
    for s in svcs {
        text += &format!("svc|{s}\n");
    }
    for r in runs {
        text += &format!("run|{r}\n");
    }
    text
}

/// profile.txt лежит в ProgramData, где файл может создать любой, а мы по нему запускаем службы и программы от админа:
/// верим только файлу, которым владеет администратор или SYSTEM (так создаёт его повышенный диспетчер).
pub(super) fn admin_owned(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT}, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, WinBuiltinAdministratorsSid, WinLocalSystemSid},
    };
    let p: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let (mut owner, mut sd): (PSID, PSECURITY_DESCRIPTOR) = (null_mut(), null_mut());
    if unsafe { GetNamedSecurityInfoW(p.as_ptr(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, &mut owner, null_mut(), null_mut(), null_mut(), &mut sd) } != 0 {
        return false;
    }
    let ok = unsafe { IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0 || IsWellKnownSid(owner, WinLocalSystemSid) != 0 };
    unsafe { LocalFree(sd) };
    ok
}

fn read_profile() -> Option<(Id, Vec<String>, Vec<String>)> {
    let f = profile_file();
    if !admin_owned(&f) {
        return None;
    }
    fs::read_to_string(f).ok().and_then(|t| parse_profile(&t))
}

fn write_profile(text: &str) -> Result<(), String> {
    let f = profile_file();
    // чужой файл перезаписывать нельзя: владелец остался бы прежним
    if f.exists() && !admin_owned(&f) {
        fs::remove_file(&f).map_err(|e| e.to_string())?;
    }
    fs::create_dir_all(f.parent().unwrap()).and_then(|_| fs::write(&f, text)).map_err(|e| e.to_string())
}

pub(super) fn active_profile() -> Option<Id> {
    read_profile().map(|p| p.0)
}

/// A running process with its identity, so a profile acts on the process it saw,
/// not on whoever owns the PID later (A3-22/A3-25).
pub(super) struct Found {
    pub id: sys::ProcId,
    pub name: String, // lower case
}

pub(super) fn processes() -> Vec<Found> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Ok(mut s) = System::new() else { return vec![] };
    s.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_exe(UpdateKind::Always));
    s.processes().iter().map(|(pid, p)| {
        let name = p.name().to_string_lossy().to_lowercase();
        Found {
            id: sys::ProcId { pid: pid.as_u32(), start: p.start_time(), name: name.clone(), exe: p.exe().map(|e| e.display().to_string()) },
            name,
        }
    }).collect()
}

/// Only this session's, this user's, unprotected processes may be closed by a profile:
/// another logged-in user's OneDrive/Teams/Steam, and sshd/Tailscale/Unity/Bee in any
/// session, are never touched (A3-25).
fn ours(id: &sys::ProcId) -> bool {
    !sys::is_protected(&id.name)
        && sys::session_of(id.pid).is_some_and(|s| Some(s) == sys::own_session())
        && sys::same_user(id)
}

pub(super) fn profile_on(id: Id, donors: &[sys::ProcId]) -> Result<String, String> {
    if active_profile().is_some() {
        profile_off(donors)?;
    }
    let (svcs, procs) = if id == Id::Game { (GAME_SVCS, GAME_PROCS) } else { (WORK_SVCS, WORK_PROCS) };
    let running: Vec<String> = sys::services().into_iter().filter(|s| s.running).map(|s| s.name).collect();
    let svcs: Vec<&str> = svcs.iter().copied().filter(|s| running.iter().any(|r| r.eq_ignore_ascii_case(s))).collect();
    // (identity, команда для запуска обратно); only our session/user, never protected
    let targets: Vec<(sys::ProcId, Option<String>)> = processes()
        .into_iter()
        .filter_map(|f| {
            let (_, again) = procs.iter().find(|p| p.0 == f.name)?;
            if !ours(&f.id) {
                return None;
            }
            let cmd = again.zip(f.id.exe.clone()).map(|(args, exe)| if args.is_empty() { format!("\"{exe}\"") } else { format!("\"{exe}\" {args}") });
            Some((f.id, cmd))
        })
        .collect();
    let add = |runs: &mut Vec<String>, cmd: &String| {
        if !runs.contains(cmd) {
            runs.push(cmd.clone());
        }
    };
    // файл отмены — до изменений: не записался (или нас прервали), значит, ничего не тронуто без следа
    let mut runs: Vec<String> = vec![];
    targets.iter().filter_map(|t| t.1.as_ref()).for_each(|c| add(&mut runs, c));
    write_profile(&profile_text(id, &svcs, &runs))?;
    let stopped: Vec<&str> = svcs.into_iter().filter(|s| sys::service_ctl(s, false).is_ok()).collect();
    // Graceful close first (unsaved state gets its chance), kill only what is still
    // the same process afterwards.
    let alive_before: Vec<bool> = targets.iter().map(|(id, _)| sys::alive(id)).collect();
    sys::close_gracefully(&targets.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), 2000);
    let mut closed = 0;
    runs.clear();
    for ((id, cmd), was_alive) in targets.iter().zip(&alive_before) {
        if *was_alive && (sys::kill_id(id) || !sys::alive(id)) {
            closed += 1;
            if let Some(c) = cmd {
                add(&mut runs, c);
            }
        }
    }
    write_profile(&profile_text(id, &stopped, &runs))?;
    let stopped = stopped.len();
    Ok(tf!("остановлено служб: {stopped}, закрыто процессов: {closed}", "{stopped} services stopped, {closed} processes closed", ja: "{stopped} 個のサービスを停止、{closed} 個のプロセスを終了しました", pt: "{stopped} serviços parados, {closed} processos fechados", zh: "已停止 {stopped} 个服务，关闭 {closed} 个进程", es: "{stopped} servicios detenidos, {closed} procesos cerrados", de: "{stopped} Dienste beendet, {closed} Prozesse geschlossen", fr: "{stopped} services arrêtés, {closed} processus fermés", tr: "{stopped} hizmet durduruldu, {closed} işlem kapatıldı", tw: "已停止 {stopped} 項服務，關閉 {closed} 個處理程序", uk: "зупинено служб: {stopped}, закрито процесів: {closed}"))
}

pub(super) fn profile_off(donors: &[sys::ProcId]) -> Result<String, String> {
    let f = profile_file();
    let Some((_, svcs, runs)) = read_profile() else {
        return Ok(t!("профиль не был включён", "no profile was on", ja: "オンのプロファイルはありませんでした", pt: "nenhum perfil estava ligado", zh: "当时没有启用任何配置", es: "no había ningún perfil activo", de: "kein Profil war aktiv", fr: "aucun profil n’était activé", tr: "açık profil yoktu", tw: "目前未啟用任何設定檔", uk: "жоден профіль не був увімкнений").into());
    };
    let started = svcs.iter().filter(|s| sys::service_ctl(s, true).is_ok()).count();
    let mut launched = 0;
    for r in &runs {
        if sys::run_unelevated(donors, r) {
            launched += 1;
        } else if !sys::is_admin() {
            if let Some(exe) = r.strip_prefix('"').and_then(|x| x.split('"').next()) {
                // без донора и без повышения: программа запускается с обычными правами, но без аргументов.
                // From an elevated process there is no fallback: the app must not come back as admin.
                launched += winrust_common::launch::program(exe) as usize;
            }
        }
    }
    fs::remove_file(&f).map_err(|e| e.to_string())?;
    Ok(tf!("запущено служб: {started}, программ: {launched}", "{started} services and {launched} programs started again", ja: "{started} 個のサービスと {launched} 個のプログラムを再び起動しました", pt: "{started} serviços e {launched} programas iniciados de novo", zh: "已重新启动 {started} 个服务和 {launched} 个程序", es: "{started} servicios y {launched} programas iniciados de nuevo", de: "{started} Dienste und {launched} Programme wieder gestartet", fr: "{started} services et {launched} programmes redémarrés", tr: "{started} hizmet ve {launched} program yeniden başlatıldı", tw: "已重新啟動 {started} 項服務與 {launched} 個程式", uk: "запущено служб: {started}, програм: {launched}"))
}

