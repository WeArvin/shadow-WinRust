use super::*;

/// Install / Remove on a card. Nothing installs on the click alone (A4-17): the pinned manifest is
/// fetched first, checked against the card (name, category, author, hash), and shown in a confirmation
/// with its version, description, declared permissions and download host. Removal asks too. An
/// elevated card does neither: per-user installs belong to the normal profile (A4-13).
pub(super) unsafe fn button(h: HWND, e: store::IndexEntry) {
    if ss(|s| s.busy) {
        return;
    }
    if winrust_common::proc::elevated() {
        note(t!("Магазин приложений не работает с правами администратора: запустите поиск с обычными правами.", "The app store does not run with administrator rights: start the search card with normal rights.", tw: "應用程式商店不會以系統管理員權限執行：請以一般權限啟動搜尋卡。"), MB_ICONWARNING);
        return;
    }
    if store::is_installed(&e.name) {
        let ask = tf!("Удалить {}?", "Remove {}?", tw: "移除 {}？", winrust_common::mods::clean_display(&e.name, 64));
        if ask_box(h, &ask, MB_YESNO | MB_ICONQUESTION) == IDYES {
            if let Err(err) = store::remove_project(&e.name) {
                ss(|s| s.status = tf!("Не удалось удалить: {err}", "Remove failed: {err}", tw: "移除失敗：{err}"));
            }
            InvalidateRect(h, null(), 0);
        }
        return;
    }
    ss(|s| { s.busy = true; s.status.clear(); });
    InvalidateRect(h, null(), 0);
    let hw = h as isize;
    std::thread::spawn(move || {
        let manifest = store::fetch_manifest(&e.repo, &e.commit);
        unsafe { PostMessageW(hw as HWND, WM_APPS_MANIFEST, 0, Box::into_raw(Box::new((e, manifest))) as isize) };
    });
}

/// WM_APPS_MANIFEST: the manifest is here; confirm with the user, then install on a thread
/// (`install_project` re-fetches and re-checks the pin, deny list and hash before writing).
pub(super) unsafe fn manifest_got(h: HWND, entry: store::IndexEntry, manifest: Option<store::Manifest>) {
    ss(|s| s.busy = false);
    let Some(manifest) = manifest.filter(|m| store::pin_matches(m, &entry, &entry.commit)) else {
        ss(|s| s.status = t!("Не удалось получить манифест проекта или он не совпадает с карточкой", "Could not fetch the project manifest, or it does not match the card", tw: "無法取得專案清單，或清單與卡片不符").to_string());
        InvalidateRect(h, null(), 0);
        return;
    };
    if ask_box(h, &store::confirm_text(&entry, &manifest), MB_YESNO | MB_ICONWARNING) != IDYES {
        InvalidateRect(h, null(), 0);
        return;
    }
    ss(|s| { s.busy = true; s.status.clear(); });
    InvalidateRect(h, null(), 0);
    let hw = h as isize;
    std::thread::spawn(move || {
        let res = store::install_project(&entry);
        unsafe {
            let msg = match res {
                Ok(_) => String::new(),
                Err(err) => tf!("Не удалось установить: {err}", "Install failed: {err}", ja: "インストールに失敗しました: {err}", pt: "Falha na instalação: {err}", zh: "安装失败：{err}", cs: "Instalace selhala: {err}", es: "Error de instalación: {err}", de: "Installation fehlgeschlagen: {err}", fr: "Échec de l’installation : {err}", tr: "Yükleme başarısız: {err}", tw: "安裝失敗：{err}", ko: "설치 실패: {err}", uk: "Не вдалося встановити: {err}"),
            };
            PostMessageW(hw as HWND, WM_APPS_INSTALL_DONE, 0, Box::into_raw(Box::new(msg)) as isize);
        }
    });
}
