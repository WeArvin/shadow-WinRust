//! rust-explorer: the file manager that replaces Explorer as folder handler and (with rs-shell) as the shell.
use crate::*;
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, RRF_RT_REG_DWORD,
    RegCloseKey, RegDeleteValueW, RegFlushKey, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};

mod dword_snapshot;
mod service_control;
mod service_state;
use dword_snapshot::{Dword, backup_and_set, restore};
use service_control::{change_start, current_state, ensure_state, is_stopped};
use service_state::{ServiceState, restore_start_and_state};

pub(crate) fn rx_dir() -> PathBuf {
    program_files().join("rust-explorer")
}

// ---------- rust-explorer: file manager + Explorer replacement ----------
//
// Install: our files in Program Files, folders / drives opened from any program go to rust-explorer (HKCU class verbs of the
// installing user), rs-shell --overlay starts at sign-in and, with the ReplaceExplorer switch, ends the shell Explorer once topbar
// and the rust-explorer desktop are on screen. AutoRestartShell is set to 0 so Windows does not bring Explorer back.
// Uninstall puts everything back and starts Explorer again. rs-shell itself hands the session back to Explorer if topbar dies.
pub(crate) const RX_STATE: &str = r"HKLM\SOFTWARE\plugin-launcher\rust-explorer";
pub(crate) const WINLOGON_KEY: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
const RX_SETUP_PENDING: Dword<'static> = (RX_STATE, "SetupPending");
const AUTO_RESTART_SHELL: dword_snapshot::OptionalDwordBackup<'static> = dword_snapshot::OptionalDwordBackup {
    target: (WINLOGON_KEY, "AutoRestartShell"),
    saved: (RX_STATE, "AutoRestartShell"),
    absent: (RX_STATE, "AutoRestartShellAbsent"),
};
const MISSING_AUTO_RESTART_BACKUP: Tr = Tr(
    "нет копии AutoRestartShell: значение оставлено как есть",
    "no AutoRestartShell backup: the value was left in place",
    "AutoRestartShell のバックアップがないため、現在の値を維持しました",
    "não há backup de AutoRestartShell; o valor atual foi mantido",
    "未备份 AutoRestartShell；已保留当前值",
);
pub(crate) const RX_SWITCH: &str = r"HKCU\Software\rs-shell";
pub(crate) const RX_FOLDERS: [&str; 3] = [r"HKCU\Software\Classes\Directory\shell\open", r"HKCU\Software\Classes\Folder\shell\open", r"HKCU\Software\Classes\Drive\shell\open"];

mod folder_backup;
mod folder_bindings;
mod service_trim;

pub(crate) use folder_bindings::rx_folders_bak;
use folder_bindings::{export_folder_binding, folder_verb_exists, our_folder_binding, restore_folder_bindings};
use service_trim::{
    apply_service_trim, restore_service_trim, trim_read, trim_registry_error, trim_subkey,
    trim_write,
};

pub(crate) fn rx_lnk() -> PathBuf {
    program_data().join(r"plugin-launcher\rs-overlay.lnk")
}

fn remove_dword((key, name): Dword<'_>) -> Result<(), String> {
    let subkey = trim_subkey(key);
    let value_name = wide(name);
    let mut handle = null_mut();
    let code = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_SET_VALUE, &mut handle) };
    match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(()),
        ERROR_SUCCESS => {}
        _ => return Err(trim_registry_error(key, name, code)),
    }
    let code = unsafe { RegDeleteValueW(handle, value_name.as_ptr()) };
    unsafe { RegCloseKey(handle) };
    if !matches!(code, ERROR_SUCCESS | ERROR_FILE_NOT_FOUND) {
        return Err(trim_registry_error(key, name, code));
    }
    if trim_read((key, name))?.is_some() {
        return Err(tf!("{key}: не удалось подтвердить удаление {name}", "{key}: could not verify the deletion of {name}", es: "{key}: no se pudo comprobar la eliminación de {name}", de: "{key}: Löschen von {name} konnte nicht überprüft werden", fr: "{key} : impossible de vérifier la suppression de {name}", tr: "{key}: silme işlemi doğrulanamadı {name}", tw: "{key}：無法驗證 {name} 的刪除結果", uk: "{key}: не вдалося підтвердити видалення {name}"));
    }
    Ok(())
}

pub(crate) fn rx_installed() -> bool {
    // An interrupted or damaged installation can still have registry changes to undo.
    rx_dir().join("rust-explorer.exe").is_file()
        || !matches!(AUTO_RESTART_SHELL.load(trim_read), Ok(None))
}

pub(crate) fn rx_install() -> Result<(), String> {
    // Honor a GPO-pinned shell: do not replace Explorer when an administrator has set a custom user interface.
    if winrust_common::policy::shell_is_gpo_managed(&winrust_common::policy::read_shell_policy()) {
        WARN.lock().unwrap().push(t!(
            "оболочка задана политикой (GPO): замена Explorer пропущена",
            "the shell is set by policy (GPO): replacing Explorer was skipped", ja: "シェルはポリシー (GPO) で設定されています: Explorer の置き換えをスキップしました", pt: "o shell é definido por política (GPO): a substituição do Explorer foi ignorada", zh: "shell 由策略 (GPO) 设置：已跳过替换 Explorer", es: "el shell está definido por una política (GPO): se omitió la sustitución del Explorador", de: "die Shell ist durch eine Richtlinie (GPO) festgelegt: das Ersetzen des Explorers wurde übersprungen", fr: "l’interpréteur est défini par une stratégie (GPO) : le remplacement de l’Explorateur a été ignoré", tr: "kabuk bir ilke (GPO) tarafından ayarlanmış: Explorer'ın değiştirilmesi atlandı", tw: "殼層由原則 (GPO) 設定：已跳過取代檔案總管", uk: "оболонку задано політикою (GPO): заміну Провідника пропущено"
        ).into());
        return Ok(());
    }
    // A1-01: existence of topbar.exe is not enough — a failed topbar install can leave the file behind.
    // The bar must be autostarted and actually running before anything here can end Explorer.
    topbar_ready()?;
    // An older installation may already have applied the tweaks without saving the originals.
    let has_snapshot = AUTO_RESTART_SHELL.load(trim_read)?.is_some();
    let setup_pending = trim_read(RX_SETUP_PENDING)? == Some(1);
    let first_setup = setup_pending || (!rx_dir().join("rust-explorer.exe").is_file() && !has_snapshot);
    let mut stopped = false;
    let r = with_payload(&["rust-explorer.exe", "rs-shell.exe"], |d| {
        // an antivirus may delete a freshly unpacked exe: find out before the running copies are stopped
        for n in ["rust-explorer.exe", "rs-shell.exe"] {
            staged(&d.join(n))?;
        }
        for n in ["rs-shell.exe", "rust-explorer.exe"] {
            let _ = run("taskkill", &["/f", "/im", n]); // an update: a running exe cannot be overwritten
        }
        stopped = true;
        fs::create_dir_all(rx_dir()).map_err(|e| e.to_string())?;
        if first_setup && !setup_pending {
            run("reg", &["add", RX_STATE, "/f"])?;
            trim_write(RX_SETUP_PENDING, 1)?;
        }
        let (fm, sh) = (rx_dir().join("rust-explorer.exe"), rx_dir().join("rs-shell.exe"));
        put(&d.join("rust-explorer.exe"), &fm)?;
        put(&d.join("rs-shell.exe"), &sh)?;
        // folders and drives opened by other programs, the desktop, Win+R: rust-explorer. DelegateExecute is emptied on purpose:
        // while it is set, Windows ignores the command and uses Explorer's built-in handler.
        // Another file manager's verbs (Directory Opus, Total Commander) are exported first, once, and imported back on uninstall.
        let sid = &init()?.sid;
        for (i, k) in RX_FOLDERS.iter().enumerate() {
            let bak = rx_folders_bak(i);
            let exists = bak.try_exists().map_err(|e| format!("{}: {e}", bak.display()))?;
            if exists || (folder_verb_exists(sid, k)? && !our_folder_binding(sid, k)?) {
                if !exists {
                    export_folder_binding(&i18n::reg::for_user(k, sid), &bak)?;
                }
                // Check the same format and scope that uninstall requires before replacing a binding.
                let bytes = fs::read(&bak).map_err(|e| format!("{}: {e}", bak.display()))?;
                let verb = k.strip_prefix("HKCU\\").expect("per-user folder binding");
                folder_backup::retarget(&bytes, sid, verb).map_err(|e| format!("{}: {e}", bak.display()))?;
            }
        }
        // Save the baseline after staging the files, immediately before the first shell change.
        if first_setup && !has_snapshot {
            AUTO_RESTART_SHELL.capture(trim_read, trim_write)?;
        }
        for k in RX_FOLDERS {
            let key = i18n::reg::for_user(k, sid);
            let c = format!(r"{key}\command");
            run("reg", &["add", &c, "/ve", "/t", "REG_SZ", "/d", &format!("\"{}\" \"%1\"", fm.display()), "/f"])?;
            run("reg", &["add", &c, "/v", "DelegateExecute", "/t", "REG_SZ", "/d", "", "/f"])?;
        }
        // A logon task starts the overlay right at sign-in; Explorer runs the Run key only after its own startup delay (~20 s of
        // plain Windows on screen). Limited run level: the shell side must never run elevated. Fallback: the Run key.
        let task_ok = user_task("rs-overlay", &sh, "--overlay", false, crate::task::When::Logon).is_ok();
        if task_ok {
            let _ = run("reg", &["delete", RUN_KEY, "/v", "rs-overlay", "/f"]);
        } else {
            WARN.lock().unwrap().push(t!("задача rs-overlay не создана: запуск через Run, с задержкой Windows", "rs-overlay task was not created: it starts via Run, with a Windows startup delay", ja: "rs-overlay タスクを作成できませんでした: Windows の起動遅延付きで Run 経由で起動します", pt: "a tarefa rs-overlay não foi criada: ela inicia pelo Run, com o atraso de inicialização do Windows", zh: "rs-overlay 计划任务未创建：它将通过 Run 启动，会有 Windows 启动延迟", es: "no se creó la tarea rs-overlay: se inicia mediante Run, con el retraso de inicio de Windows", de: "Aufgabe rs-overlay wurde nicht erstellt: Sie startet über Run, mit Windows-Startverzögerung", fr: "la tâche rs-overlay n’a pas été créée : elle démarre via Run, avec un délai au démarrage de Windows", tr: "rs-overlay görevi oluşturulmadı: Bu görev, “Çalıştır” üzerinden başlatılıyor ve Windows’un açılışında bir gecikme yaşanıyor", tw: "未建立 rs-overlay 排程工作：它將透過 Run 機碼啟動，並會有 Windows 啟動延遲", uk: "завдання rs-overlay не створено: запуск через Run, із затримкою Windows").into());
            run("reg", &["add", RUN_KEY, "/v", "rs-overlay", "/t", "REG_SZ", "/d", &format!("\"{}\" --overlay", sh.display()), "/f"])?;
        }
        // on by default, but an update keeps the user's choice: turning it off in the gear menu must survive a reinstall
        if first_setup || winrust_common::reg::get_dword(RX_SWITCH, "ReplaceExplorer").is_none() {
            run("reg", &["add", RX_SWITCH, "/v", "ReplaceExplorer", "/t", "REG_DWORD", "/d", "1", "/f"])?;
        }
        if first_setup || has_snapshot {
            trim_write(AUTO_RESTART_SHELL.target, 0)?;
        } else {
            WARN.lock().unwrap().push(MISSING_AUTO_RESTART_BACKUP.get().into());
        }
        if first_setup {
            apply_service_trim();
            remove_dword(RX_SETUP_PENDING)?;
        }
        // the bar's Start panel and the search list Start Menu shortcuts only: without one rust-explorer has no entry (and no icon) there
        soft(t!("ярлык «Rust Explorer» в меню Пуск не создан", "Start menu shortcut 'Rust Explorer' was not created", ja: "スタート メニューのショートカット「Rust Explorer」を作成できませんでした", pt: "O atalho 'Rust Explorer' do menu Iniciar não foi criado", zh: "开始菜单快捷方式「Rust Explorer」未创建", es: "no se creó el acceso directo «Rust Explorer» del menú Inicio", de: "Die Startmenü-Verknüpfung „Rust Explorer“ wurde nicht erstellt", fr: "le raccourci « Rust Explorer » du menu Démarrer n’a pas été créé", tr: "Başlat menüsünde 'Rust Explorer' oluşturamadım", tw: "未建立「開始」功能表捷徑「Rust Explorer」", uk: "ярлик «Rust Explorer» у меню «Пуск» не створено"), shortcut(&start_lnk("Rust Explorer"), &fm, ""));
        // Start it now, with the user's normal token. The logon task does exactly that (the user's limited token, --overlay);
        // `explorer.exe <shortcut>` is only the fallback: with Explorer not the shell it shows "File system error
        // (-2147219195)" instead of opening the shortcut.
        let lnk = rx_lnk();
        let _ = fs::create_dir_all(lnk.parent().unwrap());
        soft(t!("overlay не запущен сейчас: он стартует при следующем входе", "overlay is not running now: it starts at the next logon", ja: "オーバーレイは現在動作していません: 次回のログオン時に起動します", pt: "o overlay não está em execução agora: ele inicia no próximo logon", zh: "rs-overlay 当前未运行：它会在下次登录时启动", es: "el overlay no está en marcha ahora: se iniciará en el próximo inicio de sesión", de: "overlay läuft derzeit nicht: Es startet bei der nächsten Anmeldung", fr: "la surcouche n’est pas active pour le moment : elle démarrera à la prochaine ouverture de session", tr: "Arayüz şuan çalışmıyor:bir sonraki açışında belki gözükür", tw: "overlay 目前未執行：它將在下次登入時啟動", uk: "overlay зараз не запущено: він стартує під час наступного входу"), shortcut(&lnk, &sh, "--overlay"));
        if !(task_ok && crate::task::run("rs-overlay").is_ok()) {
            let _ = Command::new(winrust_common::launch::system_program("explorer.exe")).arg(&lnk).spawn();
        }
        Ok(())
    });
    // An update that failed after the overlay was stopped (the antivirus took the new rs-shell.exe, a registry write was
    // denied): start the installed one again instead of leaving the session without its desktop until the next sign-in.
    if r.is_err() && stopped && !first_setup && rx_dir().join("rs-shell.exe").is_file() && crate::task::run("rs-overlay").is_err() {
        let _ = Command::new(winrust_common::launch::system_program("explorer.exe")).arg(rx_lnk()).spawn();
    }
    r
}

pub(crate) fn rx_uninstall() -> Result<(), String> {
    let has_snapshot = AUTO_RESTART_SHELL.load(trim_read)?.is_some();
    if !has_snapshot && trim_read(RX_SETUP_PENDING)? == Some(1) {
        // The installer writes the shell associations only after it captures the baseline.
        let dir = rx_dir();
        match fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        }
        return remove_dword(RX_SETUP_PENDING);
    }
    if !has_snapshot && !rx_dir().join("rust-explorer.exe").is_file() {
        return Ok(());
    }
    let service_restore = restore_service_trim();
    // Windows may restart its shell again; our hooks off; then the shell back, unelevated, only if none is running
    if !AUTO_RESTART_SHELL.restore(trim_read, trim_write, remove_dword)? && rx_dir().join("rust-explorer.exe").is_file() {
        WARN.lock().unwrap().push(MISSING_AUTO_RESTART_BACKUP.get().into());
    }
    let _ = run("reg", &["delete", RUN_KEY, "/v", "rs-overlay", "/f"]);
    let _ = crate::task::delete("rs-overlay");
    // Only undo the installer-owned switch. NativeDesktop is a user preference that must survive a reinstall.
    let _ = winrust_common::reg::delete_value(RX_SWITCH, "ReplaceExplorer");
    let folder_restore = restore_folder_bindings();
    for n in ["rs-shell.exe", "rust-explorer.exe"] {
        let _ = run("taskkill", &["/f", "/im", n]);
    }
    winrust_common::settings::ensure_explorer_shell();
    // Hand back the shell even on a failed import. Keep the executable and every export for retry.
    folder_restore?;
    let _ = fs::remove_file(rx_lnk());
    // Complete the shell hand-off even if a service failed to return to its saved state.
    service_restore?;
    let _ = fs::remove_file(start_lnk("Rust Explorer"));
    if crate::task::exists("rs-overlay") {
        return Err(t!("задача rs-overlay не удалена", "the rs-overlay task was not deleted", tw: "rs-overlay 工作未被刪除").into());
    }
    // A1-04: the state key and the folder go last and their failure is reported, not success:
    // leftovers() keys on both, so a retry stays possible and updater_sync keeps the recovery state.
    if i18n::reg::exists(RX_STATE, None) {
        run("reg", &["delete", RX_STATE, "/f"])?;
    }
    match fs::remove_dir_all(rx_dir()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", rx_dir().display())),
    }
}
