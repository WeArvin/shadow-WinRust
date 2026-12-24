use super::layout::*;
use crate::*;

thread_local! {
    pub(super) static PAGE: Cell<u8> = const { Cell::new(0) }; // 0 options, 1 components, 2 working, 3 done
    pub(super) static INSTALL_MODE: Cell<usize> = const { Cell::new(ID_RECOMMENDED) };
    pub(super) static REMOVING_ALL: Cell<bool> = const { Cell::new(false) }; // the job is "remove WinRust"
    pub(super) static UPD_ONLY: Cell<bool> = const { Cell::new(false) }; // the custom page picks components to update, nothing is added or removed (#539)
}

/// Ticks of the "update selected" mode, apart from SELECTED: leaving the mode keeps the install / remove choice as it was.
pub(super) static PICK: [std::sync::atomic::AtomicBool; PLUGINS.len()] = [const { std::sync::atomic::AtomicBool::new(false) }; PLUGINS.len()];

/// What "update selected" can refresh: installed components whose files differ from this installer, not the extras (debloat and purge would run again).
pub(super) fn open_update_page() {
    UPD_ONLY.set(true);
    updatable().for_each(|i| PICK[i].store(STALE[i].load(Relaxed), Relaxed));
    MSG.lock().unwrap().0.clear();
    PAGE.set(1);
    HOVER.set(None);
}

pub(super) fn updatable() -> impl Iterator<Item = usize> {
    ready().filter(|&i| INSTALLED[i].load(Relaxed))
}

/// Whether an installed component differs from the copy this installer carries: what the Update page offers (#1411).
pub(super) fn any_stale() -> bool {
    updatable().any(|i| STALE[i].load(Relaxed))
}

/// The picked components, in install order: only those that are really outdated.
pub(super) fn picked() -> Vec<usize> {
    updatable().filter(|&i| STALE[i].load(Relaxed) && PICK[i].load(Relaxed)).collect()
}
/// What the last job did, (plugin, install?, error) in order: the done page lists it.
pub(crate) static RESULTS: Mutex<Vec<(usize, bool, Option<String>)>> = Mutex::new(Vec::new());

/// Installable components, in install order (topbar comes before rust-explorer, which needs it).
pub(crate) fn ready() -> impl Iterator<Item = usize> {
    (0..PLUGINS.len()).filter(|&i| PLUGINS[i].actions.is_some() && PLUGINS[i].bulk)
}

/// On request only (command line `install debloat` or its box here), never part of "install everything".
pub(crate) fn extras() -> impl Iterator<Item = usize> {
    (0..PLUGINS.len()).filter(|&i| PLUGINS[i].actions.is_some() && !PLUGINS[i].bulk)
}

/// Every component the window can install, in install order: the components, then the extras.
pub(crate) fn rows() -> impl Iterator<Item = usize> {
    ready().chain(extras())
}

/// What the button would do now: (to remove, to install).
pub(crate) fn diff() -> (Vec<usize>, Vec<usize>) {
    plan(&rows().collect::<Vec<_>>(), |i| INSTALLED[i].load(Relaxed), |i| SELECTED[i].load(Relaxed))
}

/// The custom page starts as the system is, so a tick there is a change the user makes. The first page starts on
/// "Recommended" while that has something to add.
pub(crate) fn reset_selection() {
    UPD_ONLY.set(false);
    PICK.iter().for_each(|p| p.store(false, Relaxed));
    for i in rows() {
        SELECTED[i].store(INSTALLED[i].load(Relaxed), Relaxed);
    }
    INSTALL_MODE.set(if safe_steps().1 { ID_CUSTOM } else { ID_RECOMMENDED });
}

/// "Recommended": (the tools that replace nothing still to add, or the installed ones and true when none is missing).
pub(super) fn safe_steps() -> (Vec<usize>, bool) {
    safe_plan(ready().map(|i| (i, PLUGINS[i].name, INSTALLED[i].load(Relaxed))))
}

/// The running job's steps, (plugin, install?) in order: the progress page reads it.
pub(crate) static STEPS: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());


/// A section's caption on the custom page.
pub(super) fn group_name(g: u8) -> &'static str {
    match g {
        SHELL => t!("Оболочка: панель задач и Проводник", "Shell: the taskbar and Explorer", ja: "シェル: タスクバーとエクスプローラー", pt: "Shell: barra de tarefas e Explorer", zh: "外壳：任务栏和资源管理器", tw: "殼層：工作列與檔案總管", uk: "Оболонка: панель завдань і Провідник"),
        REPLACE => t!("Замены программ Windows", "Replacements for Windows programs", ja: "Windows プログラムの置き換え", pt: "Substitutos de programas do Windows", zh: "替换 Windows 程序", tw: "取代 Windows 內建程式", uk: "Заміни програм Windows"),
        APPS => t!("Программы, которые ничего не меняют в Windows", "Apps that change nothing in Windows", ja: "Windows を何も変更しないアプリ", pt: "Apps que não mudam nada no Windows", zh: "不更改 Windows 的程序", tw: "不更動 Windows 設定的應用程式", uk: "Програми, які нічого не змінюють у Windows"),
        _ => t!("Очистка Windows: только по вашему выбору", "Windows clean-up: only when you choose", ja: "Windows のクリーンアップ: 選択したときのみ", pt: "Limpeza do Windows: só quando você escolher", zh: "Windows 清理：仅在手动选择时", tw: "Windows 清理：僅在您選擇時執行", uk: "Очищення Windows: лише за вашим вибором"),
    }
}

/// The status line (the last job's message, a language switch) or `fallback`, wrapped over two lines above the footer.
pub(super) unsafe fn note(ui: &Ui, fallback: &str) {
    let (m, ok) = MSG.lock().unwrap().clone();
    let (m, fg) = if m.is_empty() { (fallback.to_string(), DIM) } else if ok { (m, GOOD) } else { (m, BAD) };
    ui.text(&m, [X0, NOTE_Y, X1, FOOT_Y - 8.0], 12.0, 400, fg, DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS);
}

pub(super) fn names(v: &[usize]) -> String {
    v.iter().map(|&i| PLUGINS[i].title.get()).collect::<Vec<_>>().join(", ")
}


/// Runs `job` off the UI thread; its Ok/Err text becomes the status line and the done page follows. `which` = plugin
/// index, n = rollback.
pub(crate) fn start(hwnd: HWND, which: usize, job: impl FnOnce() -> Result<String, String> + Send + 'static) {
    JOB.store(which, Relaxed);
    BUSY.store(true, Relaxed);
    REMOVING_ALL.set(which == PLUGINS.len());
    RESULTS.lock().unwrap().clear();
    SHOW_DEFAULT.set(None);
    MSG.lock().unwrap().0.clear();
    HOVER.set(None);
    PAGE.set(2);
    unsafe {
        SetTimer(hwnd, 1, 40, None); // the progress page animates while it waits
        InvalidateRect(hwnd, null(), 0);
    }
    let h = hwnd as isize;
    thread::spawn(move || {
        *MSG.lock().unwrap() = match job() {
            Ok(m) => (m, true),
            Err(e) => (tf!("Ошибка: {e}", "Error: {e}", ja: "エラー: {e}", pt: "Erro: {e}", zh: "错误：{e}", de: "Fehler: {e}", fr: "Erreur : {e}", tr: "Hata: {e}", tw: "錯誤：{e}", uk: "Помилка: {e}"), false),
        };
        refresh();
        BUSY.store(false, Relaxed);
        unsafe { PostMessageW(h as HWND, WM_DONE, 0, 0) };
    });
}

/// The job ended (WM_DONE): the done page.
pub(crate) unsafe fn finished(hwnd: HWND) {
    KillTimer(hwnd, 1);
    PAGE.set(3);
    InvalidateRect(hwnd, null(), 0);
}

/// The custom page's job: removes what was unticked, installs what was ticked, nothing else. A failed step does not
/// stop independent others, but a dependent step is skipped (A1-01); the failures are listed at the end.
pub(crate) fn apply(h: isize) -> Result<String, String> {
    let (rm, add) = diff();
    // diff() lists removals in reverse install order already: rust-explorer before topbar, else rs-shell restarts the bar or starts an Explorer that never becomes the shell (#324)
    apply_steps(h, rm.iter().map(|&i| (i, false)).chain(add.iter().map(|&i| (i, true))).collect(), false)
}

pub(super) fn apply_steps(h: isize, steps: Vec<(usize, bool)>, update: bool) -> Result<String, String> {
    *STEPS.lock().unwrap() = steps.clone();
    let (mut added, mut removed, mut failed, mut warned) = (Vec::new(), Vec::new(), Vec::new(), false);
    let mut failed_steps: Vec<(&str, bool)> = Vec::new(); // A1-01: a dependent step does not run after its prerequisite failed
    for (i, install) in steps {
        JOB.store(i, Relaxed);
        unsafe { InvalidateRect(h as HWND, null(), 0) };
        let r = match blocked_by(PLUGINS[i].name, install, &failed_steps) {
            Some(dep) => Err(tf!("пропущено: шаг {dep} не удался", "skipped: the {dep} step failed", tw: "已略過：{dep} 步驟失敗")),
            None if install => install_plugin(i),
            None => uninstall_plugin(i),
        };
        match r {
            Ok(_) => {
                warned |= !WARN.lock().unwrap().is_empty(); // each step clears the list first
                if install { added.push(PLUGINS[i].title.get()) } else { removed.push(PLUGINS[i].title.get()) }
                RESULTS.lock().unwrap().push((i, install, None));
            }
            Err(e) => {
                failed_steps.push((PLUGINS[i].name, install));
                failed.push(format!("{}: {e}", PLUGINS[i].title.get()));
                RESULTS.lock().unwrap().push((i, install, Some(e)));
            }
        }
        refresh();
    }
    STEPS.lock().unwrap().clear();
    let mut done = vec![];
    if !added.is_empty() {
        done.push(format!("{} {}", if update { t!("Обновлено:", "Updated:", ja: "更新:", pt: "Atualizados:", zh: "已更新：", es: "Actualizado:", de: "Aktualisiert:", fr: "Mis à jour :", tr: "Güncellendi:", tw: "已更新：", uk: "Оновлено:") } else { t!("Установлено:", "Installed:", ja: "インストール:", pt: "Instalados:", zh: "已安装：", es: "Instalado:", de: "Installiert:", fr: "Installé :", tr: "Yüklendi:", tw: "已安裝：", uk: "Установлено:") }, added.join(", ")));
    }
    if !removed.is_empty() {
        done.push(format!("{} {}", t!("Удалено:", "Removed:", ja: "削除:", pt: "Removidos:", zh: "已移除：", es: "Quitado:", de: "Entfernt:", fr: "Supprimé :", tr: "Kaldırıldı:", tw: "已移除：", uk: "Видалено:"), removed.join(", ")));
    }
    let done = done.join(". ");
    if !failed.is_empty() {
        return Err(format!("{}.{}", failed.join("; "), if done.is_empty() { String::new() } else { format!(" {done}.") }));
    }
    let note = if warned { t!(" Есть предупреждения (см. %ProgramData%\\plugin-launcher\\install.log).", " There are warnings (see %ProgramData%\\plugin-launcher\\install.log).", ja: " 警告があります (%ProgramData%\\plugin-launcher\\install.log を参照)。", pt: " Há avisos (veja %ProgramData%\\plugin-launcher\\install.log).", zh: " 有警告（见 %ProgramData%\\plugin-launcher\\install.log）。", es: " Hay advertencias (consulta %ProgramData%\\plugin-launcher\\install.log).", de: " Es gibt Warnungen (siehe %ProgramData%\\plugin-launcher\\install.log).", fr: " Il y a des avertissements (voir %ProgramData%\\plugin-launcher\\install.log).", tr: " Uyarılar var (bkz. %ProgramData%\\plugin-launcher\\install.log).", tw: " 發生警告（請參閱 %ProgramData%\\plugin-launcher\\install.log）。", uk: " Є попередження (див. %ProgramData%\\plugin-launcher\\install.log).") } else { "" };
    Ok(format!("{done}.{note}"))
}

/// A purge that has run stays on: unticking it would only delete purge.exe, the apps do not come back.
pub(super) fn locked(i: usize) -> bool {
    PLUGINS[i].name == "purge" && INSTALLED[i].load(Relaxed)
}
