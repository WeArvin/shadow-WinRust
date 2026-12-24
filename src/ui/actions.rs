use super::{lang::*, layout::*, state::*};
use crate::*;

// ---------- window ----------

/// What a confirmed dialog runs.
#[derive(Clone, Copy)]
pub(crate) enum Act {
    InstallAll,
    Rollback,
    UpdatePicked,
    /// First of two confirmations when purge/debloat are being installed: confirming opens the second.
    CleanupConfirm,
}
pub(crate) struct Dialog {
    pub(super) title: String,
    pub(super) text: String,
    pub(super) ok: String,
    pub(super) danger: bool,
    pub(super) act: Act,
}
thread_local! { pub(crate) static DIALOG: std::cell::RefCell<Option<Dialog>> = const { std::cell::RefCell::new(None) }; }

pub(crate) unsafe fn ask(hwnd: HWND, d: Dialog) {
    DIALOG.set(Some(d));
    HOVER.set(None);
    InvalidateRect(hwnd, null(), 0);
}

pub(crate) unsafe fn close_dialog(hwnd: HWND, run: bool) {
    let Some(d) = DIALOG.take() else { return };
    HOVER.set(None);
    InvalidateRect(hwnd, null(), 0);
    if !run {
        return;
    }
    match d.act {
        Act::CleanupConfirm => {
            // extra explicit confirmation for purge/debloat, separate from the ordinary install dialog
            let (_, add) = diff();
            let cleanup: Vec<usize> = add.into_iter().filter(|&i| cleanup_needs_confirm(PLUGINS[i].name)).collect();
            ask(hwnd, Dialog {
                title: t!("Вы уверены? Это нельзя просто отменить", "Are you sure? This cannot simply be undone", tw: "確定嗎？這無法輕易復原").into(),
                text: tf!("Будет применено: {}. Purge удаляет приложения навсегда, debloat отключает службы и меняет политики Windows. Продолжить?", "About to apply: {}. Purge removes apps for good, debloat disables services and changes Windows policies. Continue?", tw: "即將套用：{}。Purge 會永久移除應用程式，debloat 會停用服務並變更 Windows 原則。繼續嗎？", names(&cleanup)),
                ok: t!("Да, применить", "Yes, apply it", tw: "是，套用").into(),
                danger: true,
                act: Act::InstallAll,
            });
        }
        Act::Rollback => start(hwnd, PLUGINS.len(), rollback),
        Act::InstallAll => {
            let h = hwnd as isize;
            start(hwnd, STARTING, move || apply(h))
        }
        Act::UpdatePicked => {
            let (h, steps) = (hwnd as isize, picked().into_iter().map(|i| (i, true)).collect());
            start(hwnd, STARTING, move || apply_steps(h, steps, true))
        }
    }
}

pub(crate) unsafe fn click(hwnd: HWND, id: usize) {
    if SETTINGS.get().is_some() {
        if id == ID_SWITCH {
            if let Err(e) = set_od_hidden(!od_hidden()) {
                *MSG.lock().unwrap() = (tf!("Ошибка: {e}", "Error: {e}", ja: "エラー: {e}", pt: "Erro: {e}", zh: "错误：{e}", de: "Fehler: {e}", fr: "Erreur : {e}", tr: "Hata: {e}", tw: "錯誤：{e}", uk: "Помилка: {e}"), false);
            }
        } else if id == ID_CANCEL {
            SETTINGS.set(None);
        }
        HOVER.set(None);
        InvalidateRect(hwnd, null(), 0);
        return;
    }
    if id == ID_OK || id == ID_CANCEL {
        return close_dialog(hwnd, id == ID_OK);
    }
    if BUSY.load(Relaxed) {
        return;
    }
    let repaint = || InvalidateRect(hwnd, null(), 0);
    match (PAGE.get(), id) {
        (_, ID_LANG) => {
            open_lang_list(hwnd);
            HOVER.set(None);
            repaint();
        }
        (_, ID_UPDATE) => {
            let _ = Command::new(winrust_common::launch::system_program("explorer.exe")).arg(format!("{}/latest", update::BASE)).spawn();
        }
        (_, ID_SHORTCUTS) => {
            let _ = winrust_common::shortcuts::open_tool(None);
        }
        (0, ID_RECOMMENDED | ID_CUSTOM) => {
            INSTALL_MODE.set(id);
            repaint();
        }
        (0, ID_MAIN) if INSTALL_MODE.get() == ID_CUSTOM => {
            MSG.lock().unwrap().0.clear();
            PAGE.set(1);
            HOVER.set(None);
            repaint();
        }
        (0, ID_MAIN) => {
            // Recommended: only the tools that replace nothing, no questions
            let steps = safe_steps().0.into_iter().map(|i| (i, true)).collect();
            let h = hwnd as isize;
            start(hwnd, STARTING, move || apply_steps(h, steps, false));
        }
        (0, ID_UPD_PAGE) => {
            open_update_page();
            repaint();
        }
        (1, ID_MAIN) if !UPD_ONLY.get() && diff() == (vec![], vec![]) && any_stale() => {
            open_update_page();
            repaint();
        }
        (0, ID_TRY) => {
            // its own process: the trial outlives this window and always puts the taskbar back
            match env::current_exe().and_then(|e| Command::new(e).arg("try").spawn()) {
                Ok(_) => { ShowWindow(hwnd, SW_MINIMIZE); }
                Err(e) => *MSG.lock().unwrap() = (tf!("Ошибка: {e}", "Error: {e}", ja: "エラー: {e}", pt: "Erro: {e}", zh: "错误：{e}", de: "Fehler: {e}", fr: "Erreur : {e}", tr: "Hata: {e}", tw: "錯誤：{e}", uk: "Помилка: {e}"), false),
            }
            repaint();
        }
        (0, ID_ROLLBACK) => ask(hwnd, Dialog {
            title: t!("Удалить WinRust?", "Remove WinRust?", ja: "WinRust を削除しますか?", pt: "Remover a WinRust?", zh: "移除 WinRust？", es: "¿Quitar WinRust?", de: "WinRust entfernen?", fr: "Désinstaller WinRust ?", tr: "WinRust kaldırılsın mı?", tw: "要移除 WinRust 嗎？", uk: "Видалити WinRust?").into(),
            text: t!("Все компоненты будут удалены. Вернутся поиск Windows, стандартный диспетчер задач, панель задач и обычный Проводник.", "All components will be removed. Windows Search, the stock Task Manager, the taskbar and regular Explorer come back.", ja: "すべてのコンポーネントが削除されます。Windows 検索、標準のタスク マネージャー、タスクバー、通常のエクスプローラーが元に戻ります。", pt: "Todos os componentes serão removidos. A Pesquisa do Windows, o Gerenciador de Tarefas padrão, a barra de tarefas e o Explorer comum voltam.", zh: "所有组件都将被移除。Windows 搜索、系统自带的任务管理器、任务栏和常规资源管理器都会恢复。", es: "Se quitarán todos los componentes. Vuelven la Búsqueda de Windows, el Administrador de tareas original, la barra de tareas y el Explorador normal.", de: "Alle Komponenten werden entfernt. Die Windows-Suche, der Standard-Task-Manager, die Taskleiste und der normale Explorer kommen zurück.", fr: "Tous les composants seront supprimés. La recherche Windows, le Gestionnaire des tâches, la barre des tâches et l’Explorateur seront restaurés.", tr: "Tüm bileşenler kaldırılacak. Windows Arama, yerleşik Görev Yöneticisi, görev çubuğu ve normal Explorer geri gelecek.", tw: "所有元件都將被移除。Windows Search、系統內建的工作管理員、工作列與標準檔案總管將會還原。", uk: "Усі компоненти буде видалено. Повернуться пошук Windows, стандартний диспетчер завдань, панель завдань і звичайний Провідник.").into(),
            ok: t!("Удалить всё", "Remove all", ja: "すべて削除", pt: "Remover tudo", zh: "全部移除", es: "Quitar todo", de: "Alles entfernen", fr: "Tout supprimer", tr: "Hepsini kaldır", tw: "全部移除", uk: "Видалити все").into(),
            danger: true,
            act: Act::Rollback,
        }),
        (1, ID_BACK) => {
            UPD_ONLY.set(false);
            PAGE.set(0);
            HOVER.set(None);
            repaint();
        }
        (1, ID_GEAR) => {
            SETTINGS.set(PLUGINS.iter().position(|p| p.settings));
            HOVER.set(None);
            repaint();
        }
        (1, i) if i >= ID_CHECK && UPD_ONLY.get() => {
            let i = i - ID_CHECK;
            if STALE[i].load(Relaxed) {
                PICK[i].fetch_xor(true, Relaxed);
            }
            repaint();
        }
        (1, ID_MAIN) if UPD_ONLY.get() => {
            ask(hwnd, Dialog {
                title: t!("Обновить выбранные?", "Update the selected?", ja: "選択したものを更新しますか?", pt: "Atualizar os selecionados?", zh: "更新所选项目？", tw: "要更新所選項目嗎？", uk: "Оновити вибрані?").into(),
                text: tf!("Будут обновлены из этой версии установщика: {}. Остальные компоненты не трогаются, настройки сохраняются.", "Updated from this installer: {}. The other components are left alone, settings are kept.", ja: "このインストーラーから更新: {}。他のコンポーネントは変更されず、設定は保持されます。", pt: "Atualizados a partir deste instalador: {}. Os outros componentes ficam como estão, as configurações são mantidas.", zh: "将用此安装程序更新：{}。其他组件保持不变，设置会保留。", tw: "將由此安裝程式更新：{}。其他元件保持不變，設定將會保留。", uk: "Буде оновлено з цієї версії інсталятора: {}. Інші компоненти залишаться без змін, налаштування збережуться.", names(&picked())),
                ok: t!("Обновить", "Update", ja: "更新", pt: "Atualizar", zh: "更新", tw: "更新", uk: "Оновити").into(),
                danger: false,
                act: Act::UpdatePicked,
            })
        }
        (1, i) if i >= ID_CHECK => {
            let i = i - ID_CHECK;
            if !locked(i) {
                let on = !SELECTED[i].fetch_xor(true, Relaxed);
                if let Some((other, v)) = linked(PLUGINS[i].name, on) {
                    PLUGINS.iter().position(|p| p.name == other).inspect(|&o| SELECTED[o].store(v, Relaxed));
                }
            }
            repaint();
        }
        (1, ID_MAIN) => {
            let (rm, add) = diff();
            let mut text = String::new();
            if !add.is_empty() {
                text.push_str(&tf!("Будет установлено: {}.", "To be installed: {}.", ja: "インストールされるもの: {}。", pt: "Serão instalados: {}.", zh: "将安装：{}。", es: "Se instalará: {}.", de: "Wird installiert: {}.", fr: "À installer : {}.", tr: "Yüklenecek: {}.", tw: "將安裝：{}。", uk: "Буде встановлено: {}.", names(&add)));
            }
            if !rm.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&tf!("Будет удалено: {} (вернутся стандартные части Windows).", "To be removed: {} (the stock Windows parts come back).", ja: "削除されるもの: {} (Windows 標準の部品が元に戻ります)。", pt: "Serão removidos: {} (as partes originais do Windows voltam).", zh: "将移除：{}（系统自带的 Windows 部件会恢复）。", es: "Se quitará: {} (vuelven las partes originales de Windows).", de: "Wird entfernt: {} (die Standardteile von Windows kommen zurück).", fr: "À supprimer : {} (les composants Windows d’origine seront restaurés).", tr: "Kaldırılacak: {} (Windows'un kendi bileşenleri geri gelir).", tw: "將移除：{}（Windows 原廠元件將會還原）。", uk: "Буде видалено: {} (повернуться стандартні компоненти Windows).", names(&rm)));
            }
            // what the big ones change gets its own warning
            let mut big: Vec<usize> = add.iter().copied().filter(|&i| PLUGINS[i].name == RUST_EXPLORER || !PLUGINS[i].bulk).collect();
            big.sort_by_key(|&i| PLUGINS[i].name != "purge"); // the one that cannot be undone is read first
            for i in big {
                text.push_str(&format!("\n\n{}: {}", PLUGINS[i].title.get(), PLUGINS[i].warn.get()));
            }
            if !add.is_empty() {
                text.push_str(t!("\n\nТочка восстановления создаётся, если включена защита системы.", "\n\nA restore point is made if System Protection is on.", ja: "\n\nシステムの保護が有効なら復元ポイントを作成します。", pt: "\n\nUm ponto de restauração é criado se a Proteção do Sistema estiver ativa.", zh: "\n\n如果已开启系统保护，安装前会创建还原点。", es: "\n\nSe crea un punto de restauración si la Protección del sistema está activada.", de: "\n\nEin Wiederherstellungspunkt wird erstellt, wenn der Systemschutz aktiviert ist.", fr: "\n\nUn point de restauration est créé si la protection du système est activée.", tr: "\n\nSistem Koruması açıksa geri yükleme noktası oluşturulur.", tw: "\n\n如果已開啟系統保護，將會建立還原點。", uk: "\n\nТочка відновлення створюється, якщо увімкнено захист системи."));
            }
            let purge = add.iter().any(|&i| PLUGINS[i].name == "purge");
            let (title, ok, danger) = if purge {
                (t!("Удалить приложения навсегда?", "Remove apps for good?", ja: "アプリを完全に削除しますか?", pt: "Remover os apps de vez?", zh: "永久删除应用？", es: "¿Quitar las aplicaciones para siempre?", de: "Apps dauerhaft entfernen?", fr: "Supprimer définitivement les applications ?", tr: "Uygulamalar kalıcı olarak silinsin mi?", tw: "要永久移除應用程式嗎？", uk: "Видалити програми назавжди?"), t!("Удалить навсегда", "Remove for good", ja: "完全に削除", pt: "Remover de vez", zh: "永久删除", es: "Quitar para siempre", de: "Dauerhaft entfernen", fr: "Supprimer définitivement", tr: "Kalıcı olarak sil", tw: "永久移除", uk: "Видалити назавжди"), true)
            } else if add.is_empty() {
                (t!("Удалить выбранное?", "Remove the selected?", ja: "選択したものを削除しますか?", pt: "Remover os selecionados?", zh: "移除所选项目？", es: "¿Quitar lo seleccionado?", de: "Auswahl entfernen?", fr: "Supprimer les éléments sélectionnés ?", tr: "Seçilenler kaldırılsın mı?", tw: "要移除選取的項目嗎？", uk: "Видалити вибране?"), t!("Удалить", "Remove", ja: "削除", pt: "Remover", zh: "移除", es: "Quitar", de: "Entfernen", fr: "Supprimer", tr: "Kaldır", tw: "移除", uk: "Видалити"), true)
            } else if rm.is_empty() {
                (t!("Установить выбранное?", "Install the selected?", ja: "選択したものをインストールしますか?", pt: "Instalar os selecionados?", zh: "安装所选项目？", es: "¿Instalar lo seleccionado?", de: "Auswahl installieren?", fr: "Installer les éléments sélectionnés ?", tr: "Seçilenler yüklensin mi?", tw: "要安裝選取的項目嗎？", uk: "Установити вибране?"), t!("Установить", "Install", ja: "インストール", pt: "Instalar", zh: "安装", es: "Instalar", de: "Installieren", fr: "Installer", tr: "Yükle", tw: "安裝", ko: "설치", uk: "Установити"), false)
            } else {
                (t!("Применить изменения?", "Apply the changes?", ja: "変更を適用しますか?", pt: "Aplicar as alterações?", zh: "应用更改？", es: "¿Aplicar los cambios?", de: "Änderungen anwenden?", fr: "Appliquer les modifications ?", tr: "Değişiklikler uygulansın mı?", tw: "要套用變更嗎？", uk: "Застосувати зміни?"), t!("Применить", "Apply", ja: "適用", pt: "Aplicar", zh: "应用", es: "Aplicar", de: "Anwenden", fr: "Appliquer", tr: "Uygula", tw: "套用", uk: "Застосувати"), false)
            };
            let act = if add.iter().any(|&i| cleanup_needs_confirm(PLUGINS[i].name)) { Act::CleanupConfirm } else { Act::InstallAll };
            ask(hwnd, Dialog { title: title.into(), text, ok: ok.into(), danger, act });
        }
        (3, ID_DEFAULT_APPS) => {
            // the installer runs elevated: explorer.exe opens Settings as the desktop user; one click there sets the default
            // RegisteredApplications keeps the English name in every UI language
            let uri = winrust_common::settings::default_apps_uri("WinRust Notepad");
            let _ = Command::new(winrust_common::launch::system_program("explorer.exe")).arg(uri).spawn();
        }
        (3, ID_BACK) => {
            reset_selection();
            MSG.lock().unwrap().0.clear();
            PAGE.set(0);
            HOVER.set(None);
            repaint();
        }
        (3, ID_MAIN) => {
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}
