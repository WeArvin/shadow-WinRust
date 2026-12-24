use crate::*;

pub(crate) static CHECKED: std::sync::Mutex<Option<HashMap<String, String>>> = std::sync::Mutex::new(None);

/// The store's catalog with each mod's "checked by a moderator" mark, downloaded at most every 10 minutes (each keystroke
/// asks again). Worker threads only. A missing or wrongly signed verified list just leaves every mod unchecked.
pub(crate) fn store_catalog() -> Option<Vec<(winrust_common::mods::Entry, bool)>> {
    use winrust_common::mods;
    static CACHE: std::sync::Mutex<Option<(Instant, Vec<mods::Entry>)>> = std::sync::Mutex::new(None);
    let cached = CACHE.lock().unwrap().as_ref().filter(|(at, _)| at.elapsed().as_secs() < 600).map(|(_, l)| l.clone());
    let list = match cached {
        Some(l) => l,
        None => {
            let l = mods::catalog()?;
            let signed = mods::fetch(&format!("{}verified.txt", mods::STORE))
                .zip(mods::fetch(&format!("{}verified.sig", mods::STORE)))
                .and_then(|(t, s)| signed::verified(t.as_bytes(), &s, signed::KEY))
                .unwrap_or_default();
            *CHECKED.lock().unwrap() = Some(signed.into_iter().map(|(h, f)| (f, h)).collect());
            *CACHE.lock().unwrap() = Some((Instant::now(), l.clone()));
            l
        }
    };
    let checked = CHECKED.lock().unwrap().clone().unwrap_or_default();
    let local = mods::local(&list); // mods put in the folder by hand: listed too, so they do not look uninstalled (#808)
    Some(list.into_iter().map(|e| { let ok = checked.contains_key(&e.file); (e, ok) }).chain(local.into_iter().map(|e| (e, false))).collect())
}

// A mod file downloaded by a worker thread: lParam = Box<(file name, checked mark of its row, text or None)>.
pub(crate) const WM_MODGOT: u32 = WM_APP + 10;

/// Mods never run with administrator rights (`load_mods` refuses them): installing one from an elevated
/// card would run its startup commands and script top level as admin, and removing one would delete
/// from the wrong profile (A4-13). True when the caller must stop, after saying why.
fn mods_refused_elevated() -> bool {
    if !winrust_common::proc::elevated() {
        return false;
    }
    note(winrust_common::t!("Моды не работают с правами администратора: запустите поиск с обычными правами.", "Mods do not run with administrator rights: start the search card with normal rights.", tw: "模組不會以系統管理員權限執行：請以一般權限啟動搜尋卡。"), MB_ICONWARNING);
    true
}

/// Store: shows what the downloaded mod is and does and saves it when the user agrees. A mod marked as checked must be
/// byte for byte the copy the moderator signed; scripts must compile. Startup programs and the script's top level run at once.
pub(crate) unsafe fn mod_got(h: HWND, file: &str, checked: bool, text: Option<String>) {
    use winrust_common::{mods, t, tf};
    store_win::refresh(); // the download is over: the store's button stops saying "Downloading"
    if mods_refused_elevated() {
        return;
    }
    let Some(text) = text else {
        return note(&tf!("Не удалось скачать мод {file}. Проверьте подключение к интернету.", "Could not download the mod {file}. Check the internet connection.", ja: "MOD {file} をダウンロードできませんでした。インターネット接続を確認してください。", pt: "Não foi possível baixar o mod {file}. Verifique a conexão com a internet.", zh: "无法下载模组 {file}。请检查网络连接。", es: "No se pudo descargar el mod {file}. Revisa la conexión a internet.", de: "Der Mod {file} konnte nicht heruntergeladen werden. Prüfen Sie die Internetverbindung.", fr: "Impossible de télécharger le mod {file}. Vérifiez votre connexion Internet.", tr: "{file} modu indirilemedi. İnternet bağlantını kontrol et.", tw: "無法下載模組 {file}。請檢查網路連線。", uk: "Не вдалося завантажити мод {file}. Перевірте підключення до інтернету."), MB_ICONERROR);
    };
    if checked && CHECKED.lock().unwrap().as_ref().and_then(|c| c.get(file).cloned()) != Some(signed::sha256_hex(text.as_bytes())) {
        return note(&tf!("Мод {file} изменён после проверки модератором и не будет установлен.", "The mod {file} changed after the moderator checked it and will not be installed.", ja: "MOD {file} はモデレーターの確認後に変更されているため、インストールしません。", pt: "O mod {file} mudou depois da verificação do moderador e não será instalado.", zh: "模组 {file} 在审核后被修改过，不会安装。", es: "El mod {file} cambió después de que el moderador lo revisara y no se instalará.", de: "Der Mod {file} wurde nach der Prüfung durch den Moderator geändert und wird nicht installiert.", fr: "Le mod {file} a été modifié après sa vérification par un modérateur et ne sera pas installé.", tr: "{file} modu, moderatörün incelemesinden sonra değişmiş; yüklenmeyecek.", tw: "模組 {file} 在審核人員檢查後已遭修改，因此不會安裝。", uk: "Мод {file} змінено після перевірки модератором, тому його не буде встановлено."), MB_ICONERROR);
    }
    let mark = if checked {
        t!("✓ Проверено модератором WinRust", "✓ Checked by a WinRust moderator", ja: "✓ WinRust モデレーターが確認済み", pt: "✓ Verificado por um moderador da WinRust", zh: "✓ 已由 WinRust 审核员审核", es: "✓ Revisado por un moderador de WinRust", de: "✓ Von einem WinRust-Moderator geprüft", fr: "✓ Vérifié par un modérateur WinRust", tr: "✓ WinRust moderatörü tarafından kontrol edildi", tw: "✓ 已由 WinRust 審核人員檢查", uk: "✓ Перевірено модератором WinRust")
    } else {
        t!("⚠ Не проверено модератором: ставьте, только если доверяете автору", "⚠ Not checked by a moderator: install only if you trust the author", ja: "⚠ モデレーター未確認: 作者を信頼できる場合のみインストールしてください", pt: "⚠ Não verificado por um moderador: instale só se confiar no autor", zh: "⚠ 未经审核：仅在信任作者时安装", es: "⚠ Sin revisar por un moderador: instálalo solo si confías en el autor", de: "⚠ Nicht von einem Moderator geprüft: Installieren Sie ihn nur, wenn Sie dem Autor vertrauen", fr: "⚠ Non vérifié par un modérateur : installez-le uniquement si vous faites confiance à son auteur", tr: "⚠ Moderatör kontrolünden geçmedi: yalnızca yazara güveniyorsan yükle", tw: "⚠ 未經審核人員檢查：僅在信任作者時安裝", uk: "⚠ Не перевірено модератором: установлюйте, лише якщо довіряєте автору")
    };
    let body = if file.ends_with(".rhai") {
        let (perms, registers) = match script::check(&text) {
            Ok(sc) => (sc.perms.describe(), registrations(&sc)),
            Err(e) => return note(&tf!("Мод {file} содержит ошибку:\n{e}", "The mod {file} has an error:\n{e}", ja: "MOD {file} にエラーがあります:\n{e}", pt: "O mod {file} tem um erro:\n{e}", zh: "模组 {file} 有错误：\n{e}", es: "El mod {file} tiene un error:\n{e}", de: "Der Mod {file} enthält einen Fehler:\n{e}", fr: "Le mod {file} contient une erreur :\n{e}", tr: "{file} modunda hata var:\n{e}", tw: "模組 {file} 發生錯誤：\n{e}", uk: "Мод {file} містить помилку:\n{e}"), MB_ICONERROR),
        };
        // cleaned and capped: a spoofed name or a wall of description must not hide the permissions (A4-12)
        let head = |k, max| mods::clean_display(script::header(&text, k).unwrap_or(""), max);
        let can = if perms.is_empty() {
            t!("Разрешений не просит: только свои хоткеи, команды и уведомления.", "Asks for no permissions: only its own hotkeys, commands and messages.", ja: "権限は不要です: 自分のホットキー、コマンド、通知のみ。", pt: "Não pede permissões: só os próprios atalhos, comandos e mensagens.", zh: "不需要任何权限：只有自己的快捷键、命令和提示。", es: "No pide permisos: solo sus propios atajos, comandos y mensajes.", de: "Verlangt keine Berechtigungen: nur eigene Hotkeys, Befehle und Meldungen.", fr: "Ne demande aucune autorisation : uniquement ses propres raccourcis clavier, commandes et messages.", tr: "İzin istemiyor: yalnızca kendi kısayolları, komutları ve mesajları.", tw: "不需要任何權限：僅使用自身的快速鍵、命令與訊息。", uk: "Дозволів не запитує: лише власні гарячі клавіші, команди та сповіщення.").to_string()
        } else {
            tf!("Просит разрешения:\n• {}", "Asks for:\n• {}", ja: "必要な権限:\n• {}", pt: "Pede permissão para:\n• {}", zh: "需要的权限：\n• {}", es: "Pide:\n• {}", de: "Verlangt:\n• {}", fr: "Demande les autorisations suivantes :\n• {}", tr: "İstenen izinler:\n · {}", tw: "要求權限：\n• {}", uk: "Запитує дозволи:\n• {}", perms.join("\n• "))
        };
        tf!("{}\nАвтор: {}\n{}\n\n{can}{registers}\n\nСкрипт-мод работает в песочнице WinRust: не запускает программы и не трогает ваши файлы.", "{}\nAuthor: {}\n{}\n\n{can}{registers}\n\nScript mods run in the WinRust sandbox: they cannot start programs or touch your files.", ja: "{}\n作者: {}\n{}\n\n{can}{registers}\n\nスクリプト MOD は WinRust のサンドボックスで動作し、プログラムの起動やファイルへのアクセスはできません。", pt: "{}\nAutor: {}\n{}\n\n{can}{registers}\n\nMods de script rodam na sandbox da WinRust: não iniciam programas nem mexem nos seus arquivos.", zh: "{}\n作者：{}\n{}\n\n{can}{registers}\n\n脚本模组在 WinRust 沙盒中运行：不能启动程序，也碰不到你的文件。", es: "{}\nAutor: {}\n{}\n\n{can}{registers}\n\nLos mods de script se ejecutan en el entorno aislado de WinRust: no pueden abrir programas ni tocar tus archivos.", de: "{}\nAutor: {}\n{}\n\n{can}{registers}\n\nSkript-Mods laufen in der WinRust-Sandbox: Sie können keine Programme starten und Ihre Dateien nicht anfassen.", fr: "{}\nAuteur : {}\n{}\n\n{can}{registers}\n\nLes mods scriptés s’exécutent dans l’environnement isolé de WinRust : ils ne peuvent ni lancer de programmes ni accéder à vos fichiers.", tr: "{}\nYazar: {}\n{}\n\n{can}{registers}\n\nBetik modları WinRust sandbox'ında çalışır: program başlatamaz veya dosyalarına dokunamaz.", tw: "{}\n作者：{}\n{}\n\n{can}{registers}\n\n指令碼模組在 WinRust 沙箱中執行：無法啟動程式，也無法存取您的檔案。", uk: "{}\nАвтор: {}\n{}\n\n{can}{registers}\n\nСкрипт-мод працює в пісочниці WinRust: не запускає програми і не чіпає ваші файли.", head("name", 64), head("author", 64), head("description", 200))
    } else {
        tf!("Он запускает с вашими обычными правами:\n{}", "It runs, with your normal rights:\n{}", ja: "通常の権限で次を実行します:\n{}", pt: "Ele executa, com seus direitos normais:\n{}", zh: "它会以你的普通权限运行：\n{}", es: "Ejecuta, con tus permisos normales:\n{}", de: "Er führt mit Ihren normalen Rechten aus:\n{}", fr: "Il s’exécute avec vos droits habituels :\n{}", tr: "Normal kullanıcı izninle çalışır:\n{}", tw: "它將以您的一般權限執行：\n{}", uk: "Він запускає з вашими звичайними правами:\n{}", mods::consent_lines(&mods::parse(&text)))
    };
    let ask = tf!("Установить мод {file}?\n\n{mark}\n\n{body}", "Install the mod {file}?\n\n{mark}\n\n{body}", ja: "MOD {file} をインストールしますか?\n\n{mark}\n\n{body}", pt: "Instalar o mod {file}?\n\n{mark}\n\n{body}", zh: "安装模组 {file}？\n\n{mark}\n\n{body}", es: "¿Instalar el mod {file}?\n\n{mark}\n\n{body}", de: "Mod {file} installieren?\n\n{mark}\n\n{body}", fr: "Installer le mod {file} ?\n\n{mark}\n\n{body}", tr: "{file} modu yüklensin mi?\n\n{mark}\n\n{body}", tw: "安裝模組 {file}？\n\n{mark}\n\n{body}", uk: "Установити мод {file}?\n\n{mark}\n\n{body}");
    if ask_box(h, &ask, MB_YESNO | if checked { MB_ICONQUESTION } else { MB_ICONWARNING }) != IDYES {
        return;
    }
    match mods::install(file, &text) {
        Ok(new) => {
            load_mods(h);
            run_startups(&new);
        }
        Err(e) => note(&e, MB_ICONERROR),
    }
    store_win::refresh();
}

/// What a script mod registers, for the install dialog: consent used to show only permissions, so a
/// "no permissions" mod could still squat global hotkeys and read every search query unseen (A4-02).
fn registrations(sc: &script::Script) -> String {
    use winrust_common::{t, tf};
    let mut parts = vec![];
    if !sc.hotkeys.is_empty() {
        // capped like every list here: 64 combos would push the permissions out of the dialog (A4-12)
        let mut combos: Vec<String> = sc.hotkeys.iter().take(8).map(|(c, _)| winrust_common::mods::clean_display(c, 32)).collect();
        if sc.hotkeys.len() > 8 {
            combos.push(tf!("и ещё {}", "and {} more", tw: "另有 {}", sc.hotkeys.len() - 8));
        }
        parts.push(tf!("горячие клавиши: {}", "hotkeys: {}", tw: "快速鍵：{}", combos.join(", ")));
    }
    if !sc.commands.is_empty() {
        parts.push(tf!("команд: {}", "commands: {}", tw: "命令：{}", sc.commands.len()));
    }
    if !sc.every.is_empty() || !sc.at.is_empty() {
        parts.push(tf!("таймеров: {}", "timers: {}", tw: "計時器：{}", sc.every.len() + sc.at.len()));
    }
    if !sc.on.is_empty() {
        let names: Vec<&str> = sc.on.iter().map(|(n, _)| n.as_str()).collect();
        parts.push(tf!("события: {}", "events: {}", tw: "事件：{}", names.join(", ")));
    }
    if !sc.widgets.is_empty() {
        parts.push(tf!("виджетов на панели: {}", "bar widgets: {}", tw: "工作列小工具：{}", sc.widgets.len()));
    }
    if !sc.search.is_empty() {
        parts.push(t!("читает текст поиска", "reads the search text", tw: "讀取搜尋文字").to_string());
    }
    if !sc.expand.is_empty() {
        // the triggers themselves, not just a count: consent is to watching for these (A4-08)
        let mut triggers: Vec<String> = sc.expand.iter().take(8).map(|(t, _)| format!("\"{}\"", winrust_common::mods::clean_display(t, 32))).collect();
        if sc.expand.len() > 8 {
            triggers.push(tf!("и ещё {}", "and {} more", tw: "另有 {}", sc.expand.len() - 8));
        }
        parts.push(tf!("сокращения текста: {}", "text expansions: {}", tw: "文字擴展：{}", triggers.join(", ")));
    }
    if parts.is_empty() {
        String::new()
    } else {
        tf!("\nРегистрирует: {}.", "\nRegisters: {}.", tw: "\n註冊：{}。", parts.join(", "))
    }
}

/// The `startup` lines: at the card's own start (logon) and when their mod is installed.
/// Never elevated (A4-13): `load_mods` already refuses mods then, this is the second lock.
pub(crate) unsafe fn run_startups(mods: &[winrust_common::mods::Mod]) {
    if winrust_common::proc::elevated() {
        return;
    }
    for m in mods {
        if let winrust_common::mods::Mod::Startup { cmd, .. } = m {
            run_mod_cmd(cmd);
        }
    }
}

/// A mod's command: a script mod's closure (on a worker thread, so a slow script never freezes the card), else a command line.
pub(crate) unsafe fn run_mod_cmd(cmd: &str) {
    if winrust_common::proc::elevated() {
        return; // a mod's command never runs as admin (A4-13)
    }
    let Some(rest) = cmd.strip_prefix(quick::SCRIPT) else {
        let (file, args) = command_parts(cmd);
        start_cmd(file, args, false, None);
        return;
    };
    let Some((si, which)) = rest.split_once(':') else { return };
    let Some(sc) = si.parse::<usize>().ok().and_then(|i| st(|s| s.scripts.get(i).and_then(|x| x.2.clone()))) else { return };
    let (hot, idx) = (which.starts_with('h'), which[1..].parse::<usize>().unwrap_or(usize::MAX));
    std::thread::spawn(move || {
        let f = if hot { sc.hotkeys.get(idx).map(|x| &x.1) } else { sc.commands.get(idx).map(|x| &x.1) };
        if let Some(Err(e)) = f.map(|f| sc.call(f, ())) {
            note(&winrust_common::tf!("Ошибка в моде: {e}", "Mod error: {e}", ja: "MOD のエラー: {e}", pt: "Erro no mod: {e}", zh: "模组错误：{e}", es: "Error del mod: {e}", de: "Mod-Fehler: {e}", fr: "Erreur du mod : {e}", tr: "Mod hatası: {e}", tw: "模組錯誤：{e}", uk: "Помилка в моді: {e}"), MB_ICONERROR);
        }
    });
}

/// What Enter does on an instant row (quick.rs).
pub(crate) unsafe fn quick_act(h: HWND, act: &str) {
    if let Some((add, checked, file)) = quick::store_act(act) {
        if mods_refused_elevated() {
            return; // no install or remove from an elevated card (A4-13)
        }
        let file = file.to_string();
        if add {
            let hw = h as isize;
            std::thread::spawn(move || {
                let text = winrust_common::mods::fetch(&format!("{}{file}", winrust_common::mods::STORE));
                unsafe { PostMessageW(hw as HWND, WM_MODGOT, 0, Box::into_raw(Box::new((file, checked, text))) as isize) };
            });
        } else {
            let ask = winrust_common::tf!("Удалить мод {file}?", "Remove the mod {file}?", ja: "MOD {file} を削除しますか?", pt: "Remover o mod {file}?", zh: "移除模组 {file}？", es: "¿Quitar el mod {file}?", de: "Mod {file} entfernen?", fr: "Supprimer le mod {file} ?", tr: "{file} modu kaldırılsın mı?", tw: "移除模組 {file}？", uk: "Видалити мод {file}?");
            if ask_box(h, &ask, MB_YESNO | MB_ICONQUESTION) == IDYES {
                if let Err(e) = winrust_common::mods::remove(&file) {
                    note(&e, MB_ICONERROR);
                }
                load_mods(h);
                store_win::refresh();
            }
        }
        return;
    }
    if let Some(text) = act.strip_prefix("copy:") {
        set_clip(text);
    } else if let Some(url) = act.strip_prefix("sopen:") {
        if script::may_open(url) {
            ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(url).as_ptr(), null(), null(), SW_SHOWNORMAL); // a mod's search row: sandbox rules
        }
    } else if let Some(cmd) = act.strip_prefix("run:") {
        run_mod_cmd(cmd);
    } else if let Some(pid) = act.strip_prefix("kill:").and_then(|p| p.parse().ok()) {
        winrust_common::proc::kill(pid);
    } else if act == "store" {
        store_win::open(h);
    } else if act == "issue" {
        issue_win::open(h);
    } else if act == "apps" {
        apps_win::open(h);
    } else if act == "mods" {
        if let Some(d) = winrust_common::mods::dir() {
            let _ = fs::create_dir_all(&d);
            open_path(d.to_string_lossy().into_owned());
        }
    }
}

pub(crate) unsafe fn get_clip() -> String {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    if OpenClipboard(null_mut()) == 0 {
        return String::new();
    }
    let g = GetClipboardData(13); // CF_UNICODETEXT
    let mut s = String::new();
    if !g.is_null() {
        let p = GlobalLock(g as _) as *const u16;
        if !p.is_null() {
            let n = (0..).take_while(|&i| *p.add(i) != 0).count();
            s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            GlobalUnlock(g as _);
        }
    }
    CloseClipboard();
    s
}

pub(crate) unsafe fn set_clip(text: &str) {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    let w = wide(text);
    if OpenClipboard(null_mut()) == 0 {
        return;
    }
    EmptyClipboard();
    let g = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
    if !g.is_null() {
        std::ptr::copy_nonoverlapping(w.as_ptr(), GlobalLock(g) as *mut u16, w.len());
        GlobalUnlock(g);
        if SetClipboardData(13, g as _).is_null() {
            GlobalFree(g); // CF_UNICODETEXT refused: the memory is still ours
        }
    }
    CloseClipboard();
}

// Mod hotkeys: ids from MOD_KEY0 up, re-registered on every open so an edited mod file takes effect without a restart.
