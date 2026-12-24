use super::*;

// ---------------------------------------------------------------- the host: what the sandbox may reach

/// A window as scripts see it.
#[derive(Clone, Debug, Default)]
pub struct Win {
    pub hwnd: i64,
    pub title: String,
    pub app: String,
    pub pid: i64,
}

/// The desktop side of the API. rs-launcher implements it on Win32; tests and `--check` use `NullHost`.
pub trait Host: Send + Sync {
    fn open(&self, target: &str);
    fn say(&self, title: &str, text: &str);
    fn copy(&self, text: &str);
    fn paste(&self) -> String;
    fn now(&self) -> String;
    fn windows(&self) -> Vec<Win>;
    fn active(&self) -> Option<Win>;
    /// focus, close, minimize, maximize, restore, snap (side in `arg`), move (`nums` = x, y, w, h)
    fn win_op(&self, hwnd: i64, op: &str, arg: &str, nums: [i64; 4]) -> bool;
    fn cpu(&self) -> f64;
    fn ram(&self) -> f64;
    fn battery(&self) -> i64;
    /// play_pause, next, previous, volume_up, volume_down, mute
    fn media(&self, op: &str);
    fn keys(&self, combo: &str) -> bool;
    fn type_text(&self, text: &str);
    fn fetch(&self, url: &str) -> Option<String>;
}

/// Does nothing: for `--check` and the store's check before installing.
pub struct NullHost;
impl Host for NullHost {
    fn open(&self, _: &str) {}
    fn say(&self, _: &str, _: &str) {}
    fn copy(&self, _: &str) {}
    fn paste(&self) -> String {
        String::new()
    }
    fn now(&self) -> String {
        "2026-01-01 00:00:00".into()
    }
    fn windows(&self) -> Vec<Win> {
        vec![]
    }
    fn active(&self) -> Option<Win> {
        None
    }
    fn win_op(&self, _: i64, _: &str, _: &str, _: [i64; 4]) -> bool {
        false
    }
    fn cpu(&self) -> f64 {
        0.0
    }
    fn ram(&self) -> f64 {
        0.0
    }
    fn battery(&self) -> i64 {
        -1
    }
    fn media(&self, _: &str) {}
    fn keys(&self, _: &str) -> bool {
        false
    }
    fn type_text(&self, _: &str) {}
    fn fetch(&self, _: &str) -> Option<String> {
        None
    }
}

/// What `open()` may open once the permission allows it (see `Perms::may_open`): web pages, Windows settings
/// pages, shell folders, existing folders and documents. Never a program or a script: a script mod must not
/// run code outside the sandbox, so document types are an allowlist. The old blocklist missed rdp, msix,
/// scf, chm, iso, theme, inf, xll and the macro templates (dotm/xltm/potm...), and a symlink named doc.txt
/// pointing at cmd.exe passed it by name.
pub fn may_open(t: &str) -> bool {
    let t = t.trim();
    let l = t.to_ascii_lowercase();
    if l.starts_with("https://") || l.starts_with("http://") || l.starts_with("ms-settings:") {
        return true;
    }
    if let Some(folder) = l.strip_prefix("shell:") {
        // a folder's name only: shell:System\cmd.exe and shell:AppsFolder\... start programs
        return !folder.is_empty() && folder.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ');
    }
    // no UNC (merely looking at it logs on to that server) and no stream names (ADS)
    let slash = |c: &&u8| matches!(**c, b'\\' | b'/');
    if l.as_bytes().iter().take(2).filter(slash).count() == 2 || l.get(2..).is_some_and(|r| r.contains(':')) {
        return false;
    }
    // no component with a trailing dot/space/tab: Win32 strips those, so the name checked here would not
    // be the name Windows opens (`cmd.exe `, `dir \file.txt`)
    if t.split(['\\', '/']).any(|part| part.ends_with(['.', ' ', '\t']) && !matches!(part, "." | "..")) {
        return false;
    }
    let p = std::path::Path::new(t);
    if !p.is_absolute() {
        return false;
    }
    // resolve links, junctions and `..` the way Windows will, then judge the real target
    let Ok(real) = p.canonicalize() else { return false };
    if real.is_dir() {
        return true;
    }
    // documents and media only: no html/svg/xml (script), no macro-enabled Office formats, no installers,
    // disk images, shortcuts or anything else with an active association
    const DOCS: &[&str] = &[
        "txt", "md", "log", "csv", "tsv", "json", "toml", "yaml", "yml", "ini", "cfg", "conf", "pdf", "rtf", "doc", "docx", "dotx", "xls", "xlsx", "xltx", "ppt", "pptx", "potx", "odt", "ods", "odp", "epub", "mobi", "png", "jpg", "jpeg", "gif", "bmp", "webp", "avif", "ico", "tif", "tiff", "heic", "heif", "psd", "xcf", "mp3", "wav", "flac", "ogg", "opus", "m4a", "aac", "mp4", "mkv", "webm", "avi", "mov", "wmv", "mpg", "mpeg", "zip", "7z", "rar", "tar", "gz", "bz2", "xz", "zst", "ttf", "otf",
    ];
    real.is_file() && real.extension().is_some_and(|e| DOCS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str()))
}

// ---------------------------------------------------------------- permissions

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Perms {
    pub clipboard: bool,
    pub windows: bool,
    pub system: bool,
    pub keyboard: bool,
    pub search: bool,            // read every search-card query (A4-02)
    pub widget: bool,            // show text on the bar (A4-02)
    pub open: bool,              // folders, documents, Settings and shell pages
    pub open_hosts: Vec<String>, // hosts whose pages `open` may show
    pub net: Vec<String>,        // hosts `fetch` may reach
}

/// `// permissions: clipboard, windows, open, open:example.com other.org, net:api.example.com` from the head comment.
pub fn perms_of(src: &str) -> Perms {
    let mut p = Perms::default();
    let Some(line) = header(src, "permissions") else { return p };
    let mut hosts = 0; // 1: bare hosts belong to net:, 2: to open:, until the next named permission
    for w in line.split([',', ' ']).map(str::trim).filter(|w| !w.is_empty()) {
        let w = w.to_ascii_lowercase();
        match w.split_once(':') {
            Some(("net", h)) => {
                hosts = 1;
                if !h.is_empty() {
                    p.net.push(h.to_string());
                }
            }
            Some(("open", h)) => {
                hosts = 2;
                if !h.is_empty() {
                    p.open_hosts.push(h.to_string());
                }
            }
            _ if w == "clipboard" => (p.clipboard, hosts) = (true, 0),
            _ if w == "windows" => (p.windows, hosts) = (true, 0),
            _ if w == "system" => (p.system, hosts) = (true, 0),
            _ if w == "keyboard" => (p.keyboard, hosts) = (true, 0),
            _ if w == "search" => (p.search, hosts) = (true, 0),
            _ if w == "widget" => (p.widget, hosts) = (true, 0),
            _ if w == "open" => (p.open, hosts) = (true, 0),
            _ if hosts == 1 && w.contains('.') => p.net.push(w),
            _ if hosts == 2 && w.contains('.') => p.open_hosts.push(w),
            _ => hosts = 0,
        }
    }
    p
}

impl Perms {
    /// May this mod open `t`? Opening needs a declared permission: a web page only on a host declared in
    /// `open:host` (or a `net:` host, once opening itself is declared), anything local only with the bare
    /// `open`. Ungated, open() was an exfiltration channel around the net: allowlist: a mod with clipboard
    /// or windows permission could leak what it read through a URL (A4-01).
    pub fn may_open(&self, t: &str) -> bool {
        if !may_open(t) {
            return false;
        }
        let l = t.trim().to_ascii_lowercase();
        if l.starts_with("https://") || l.starts_with("http://") {
            let declared = self.open || !self.open_hosts.is_empty();
            return declared && web_host(t).is_some_and(|h| self.open_hosts.contains(&h) || self.net.contains(&h));
        }
        self.open
    }

    /// One line per permission, in words, for the store's install dialog.
    pub fn describe(&self) -> Vec<String> {
        let mut v = vec![];
        if self.clipboard {
            v.push(t!("буфер обмена: читать и менять", "clipboard: read and change", ja: "クリップボード: 読み取りと変更", pt: "área de transferência: ler e alterar", zh: "剪贴板：读取和修改", es: "portapapeles: leer y cambiar", de: "Zwischenablage: lesen und ändern", fr: "presse-papiers : lire et modifier", tr: "pano: oku ve değiştir", tw: "剪貼簿：讀取與修改", uk: "буфер обміну: читати та змінювати").to_string());
        }
        if self.windows {
            v.push(t!("окна: видеть, переключать, двигать и закрывать", "windows: see, switch, move and close", ja: "ウィンドウ: 表示、切り替え、移動、閉じる", pt: "janelas: ver, alternar, mover e fechar", zh: "窗口：查看、切换、移动和关闭", es: "ventanas: ver, cambiar, mover y cerrar", de: "Fenster: ansehen, wechseln, verschieben und schließen", fr: "fenêtres : afficher, basculer, déplacer et fermer", tr: "pencereler: gör, değiştir, taşı ve kapat", tw: "視窗：檢視、切換、移動與關閉", uk: "вікна: бачити, перемикати, переміщувати й закривати").to_string());
        }
        if self.system {
            v.push(t!("система: процессор, память, батарея, громкость и музыка", "system: CPU, memory, battery, volume and media", ja: "システム: CPU、メモリ、バッテリー、音量、メディア", pt: "sistema: CPU, memória, bateria, volume e mídia", zh: "系统：CPU、内存、电池、音量和媒体", es: "sistema: CPU, memoria, batería, volumen y multimedia", de: "System: CPU, Arbeitsspeicher, Akku, Lautstärke und Medien", fr: "système : processeur, mémoire, batterie, volume et médias", tr: "sistem: CPU, bellek, pil, ses ve medya", tw: "系統：CPU、記憶體、電池、音量與媒體", uk: "система: процесор, пам'ять, батарея, гучність і медіа").to_string());
        }
        if self.keyboard {
            v.push(t!("клавиатура: нажимать клавиши и печатать текст; сокращения следят за набираемым текстом", "keyboard: press keys and type text; text expansions watch what you type", ja: "キーボード: キー入力と文字入力、テキスト展開", pt: "teclado: pressionar teclas e digitar texto, expansões", zh: "键盘：按键和输入文字、文本扩展", es: "teclado: pulsar teclas, escribir texto y expansiones de texto", de: "Tastatur: Tasten drücken und Text eingeben, Textkürzel", fr: "clavier : appuyer sur des touches, saisir du texte et développer du texte", tr: "klavye: tuşlara bas, yazı yaz, metin genişlet", tw: "鍵盤：按鍵與輸入文字；文字擴展會監看您輸入的文字", uk: "клавіатура: натискати клавіші та вводити текст, скорочення").to_string());
        }
        if self.search {
            v.push(t!("поиск: читать текст, который вы вводите в поиске", "search: read the text you type in the search card", tw: "搜尋：讀取您在搜尋卡中輸入的文字").to_string());
        }
        if self.widget {
            v.push(t!("панель: показывать свой текст на панели задач", "bar: show its own text on the taskbar", tw: "工作列：在工作列上顯示自身文字").to_string());
        }
        if self.open {
            v.push(t!("открывать: папки, документы и страницы настроек", "open: folders, documents and Settings pages", tw: "開啟：資料夾、文件與設定頁面").to_string());
        }
        if !self.open_hosts.is_empty() {
            v.push(tf!("открывать страницы только на: {}", "open pages only on: {}", tw: "僅開啟以下網站的頁面：{}", self.open_hosts.join(", ")));
        }
        if !self.net.is_empty() {
            v.push(tf!("сеть: только {}", "network: only {}", ja: "ネットワーク: {} のみ", pt: "rede: apenas {}", zh: "网络：仅 {}", es: "red: solo {}", de: "Netzwerk: nur {}", fr: "réseau : uniquement {}", tr: "ağ: yalnızca {}", tw: "網路：僅限 {}", uk: "мережа: лише {}", self.net.join(", ")));
        }
        v
    }
}

/// One mod's open()/say() budget: at most 10 of each per rolling minute, shared by every block of the mod.
/// A timer or event loop must not stack modal boxes or browser windows without bound (A4-02); the excess
/// is dropped, not queued.
#[derive(Default)]
pub struct Pace {
    open: std::sync::Mutex<Vec<std::time::Instant>>,
    say: std::sync::Mutex<Vec<std::time::Instant>>,
}

impl Pace {
    pub fn allow_open(&self) -> bool {
        Self::allow(&self.open)
    }
    pub fn allow_say(&self) -> bool {
        Self::allow(&self.say)
    }
    fn allow(slot: &std::sync::Mutex<Vec<std::time::Instant>>) -> bool {
        let now = std::time::Instant::now();
        let mut hits = slot.lock().unwrap();
        hits.retain(|t| now.duration_since(*t).as_secs() < 60);
        if hits.len() >= 10 {
            return false;
        }
        hits.push(now);
        true
    }
}

pub(super) fn need(ok: bool, perm: &str) -> Res<()> {
    if ok {
        Ok(())
    } else {
        Err(tf!("нужно разрешение «{perm}»: добавьте в шапку мода строку // permissions: {perm}", "the permission \"{perm}\" is needed: add // permissions: {perm} to the mod's head comment", ja: "権限「{perm}」が必要です: MOD の先頭コメントに // permissions: {perm} を追加してください", pt: "é preciso a permissão \"{perm}\": adicione // permissions: {perm} ao comentário inicial do mod", zh: "需要权限“{perm}”：在模组开头注释里加上 // permissions: {perm}", es: "hace falta el permiso \"{perm}\": añade // permissions: {perm} al comentario inicial del mod", de: "Die Berechtigung „{perm}“ ist erforderlich: Fügen Sie // permissions: {perm} zum Kopfkommentar des Mods hinzu", fr: "l’autorisation « {perm} » est requise : ajoutez // permissions : {perm} au commentaire d’en-tête du mod", tr: "\"{perm}\" izni gerekiyor: modun başındaki yoruma // permissions: {perm} ekle", tw: "需要「{perm}」權限：請在模組開頭註解加入 // permissions: {perm}", uk: "потрібен дозвіл «{perm}»: додайте в заголовок мода рядок // permissions: {perm}").into())
    }
}

/// The host of an https URL, lower case.
pub(super) fn url_host(url: &str) -> Option<String> {
    host_of(url.strip_prefix("https://")?)
}

/// The host of an http(s) URL, lower case. The scheme's case is ignored, as may_open ignores it.
fn web_host(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    host_of(lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"))?)
}

fn host_of(rest: &str) -> Option<String> {
    let host = rest.split(['/', '?', '#']).next()?;
    // no user@, \ or %xx: nothing curl or the browser could read differently than this does
    let (host, port) = host.split_once(':').unwrap_or((host, ""));
    (!host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) && port.chars().all(|c| c.is_ascii_digit())).then(|| host.to_ascii_lowercase())
}

