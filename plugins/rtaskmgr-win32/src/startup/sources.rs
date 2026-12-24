use std::{fs, path::PathBuf, ptr::null_mut};
use winapi::shared::minwindef::HKEY;
use winapi::um::{
    winnt::{KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_EXPAND_SZ, REG_SZ},
    winreg::*,
};
use super::{Item, SERVICE, TASK, from_utf16_bytes, open, w};


pub(super) fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Текст первого элемента `<tag>` внутри `xml`.
pub(super) fn tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let rest = &xml[xml.find(&open)? + open.len()..];
    Some(&rest[..rest.find(&format!("</{tag}>"))?])
}

/// (команда, включена) из XML задачи; None — задача не запускается при входе или загрузке, или не запускает программу.
pub fn parse_task(xml: &str) -> Option<(String, bool)> {
    let triggers = tag(xml, "Triggers")?;
    if !triggers.contains("<LogonTrigger") && !triggers.contains("<BootTrigger") {
        return None;
    }
    let exec = tag(xml, "Exec")?;
    let cmd = xml_unescape(tag(exec, "Command")?.trim());
    let args = tag(exec, "Arguments").map(|a| xml_unescape(a.trim())).unwrap_or_default();
    let quoted = if cmd.contains(' ') && !cmd.starts_with('"') { format!("\"{cmd}\"") } else { cmd };
    let enabled = !tag(xml, "Settings").is_some_and(|s| s.contains("<Enabled>false</Enabled>"));
    Some((if args.is_empty() { quoted } else { format!("{quoted} {args}") }, enabled))
}

pub(super) fn decode_task_file(b: &[u8]) -> String {
    match b {
        [0xFF, 0xFE, rest @ ..] => from_utf16_bytes(rest),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(b).into_owned(),
    }
}

/// Файлы задач лежат в System32\Tasks (читает только администратор); папка \Microsoft — сама Windows, её не показываем.
pub(super) fn tasks() -> Vec<Item> {
    let root = PathBuf::from(winrust_common::launch::system_program("schtasks.exe"))
        .parent().map(|d| d.join("Tasks"));
    let Some(root) = root else { return vec![] };
    let mut out = vec![];
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                if dir != root || !e.file_name().eq_ignore_ascii_case("Microsoft") {
                    stack.push(p);
                }
            } else if let Some((command, enabled)) = fs::read(&p).ok().and_then(|b| parse_task(&decode_task_file(&b))) {
                let rel = p.strip_prefix(&root).map(|r| format!("\\{}", r.display())).unwrap_or_default();
                out.push(Item { name: rel, command, source: TASK, enabled });
            }
        }
    }
    out
}

// ---------- службы ----------

pub(super) const SERVICES_KEY: &str = r"SYSTEM\CurrentControlSet\Services";
/// Службы, отключённые здесь (Start 2 → 3): имя значения = имя службы.
pub(super) const SVC_OFF: &str = r"SOFTWARE\WinRust\rtaskmgr\StartupSvc";

pub(super) fn create(r: HKEY, path: &str) -> Option<HKEY> {
    let mut k: HKEY = null_mut();
    (unsafe { RegCreateKeyExW(r, w(path).as_ptr(), 0, null_mut(), 0, KEY_SET_VALUE, null_mut(), &mut k, null_mut()) } == 0).then_some(k)
}

pub(super) fn dword(k: HKEY, name: &str) -> Option<u32> {
    let mut v = 0u32;
    let mut len = 4u32;
    let mut ty = 0u32;
    let rc = unsafe { RegQueryValueExW(k, w(name).as_ptr(), null_mut(), &mut ty, &mut v as *mut u32 as *mut u8, &mut len) };
    (rc == 0 && ty == REG_DWORD).then_some(v)
}

fn sz(k: HKEY, name: &str) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    let mut len = buf.len() as u32;
    let mut ty = 0u32;
    let rc = unsafe { RegQueryValueExW(k, w(name).as_ptr(), null_mut(), &mut ty, buf.as_mut_ptr(), &mut len) };
    (rc == 0 && (ty == REG_SZ || ty == REG_EXPAND_SZ)).then(|| from_utf16_bytes(&buf[..len as usize]))
}

fn subkeys(r: HKEY, path: &str) -> Vec<String> {
    let Some(k) = open(r, path, KEY_READ) else { return vec![] };
    let mut out = vec![];
    for i in 0.. {
        let mut name = [0u16; 256];
        let mut n = name.len() as u32;
        if unsafe { RegEnumKeyExW(k, i, name.as_mut_ptr(), &mut n, null_mut(), null_mut(), null_mut(), null_mut()) } != 0 {
            break;
        }
        out.push(String::from_utf16_lossy(&name[..n as usize]));
    }
    unsafe { RegCloseKey(k) };
    out
}

/// Имена всех значений ключа (любого типа).
fn value_names(k: HKEY) -> Vec<String> {
    let mut out = vec![];
    for i in 0.. {
        let mut name = [0u16; 512];
        let mut n = name.len() as u32;
        if unsafe { RegEnumValueW(k, i, name.as_mut_ptr(), &mut n, null_mut(), null_mut(), null_mut(), null_mut()) } != 0 {
            break;
        }
        out.push(String::from_utf16_lossy(&name[..n as usize]));
    }
    out
}

/// Сторонняя ли служба: программа не из папки Windows и не svchost.
pub fn third_party_image(image: &str) -> bool {
    let i = image.to_lowercase();
    !(i.is_empty() || i.contains("\\windows\\") || i.starts_with("system32") || i.starts_with("\\systemroot") || i.starts_with("%systemroot%") || i.contains("svchost.exe"))
}

pub(super) fn services() -> Vec<Item> {
    let ours = open(HKEY_LOCAL_MACHINE, SVC_OFF, KEY_READ).map_or(vec![], |k| {
        let v = value_names(k);
        unsafe { RegCloseKey(k) };
        v
    });
    let mut out = vec![];
    for name in subkeys(HKEY_LOCAL_MACHINE, SERVICES_KEY) {
        let Some(k) = open(HKEY_LOCAL_MACHINE, &format!(r"{SERVICES_KEY}\{name}"), KEY_READ) else { continue };
        let (start, ty, image) = (dword(k, "Start"), dword(k, "Type").unwrap_or(0), sz(k, "ImagePath").unwrap_or_default());
        unsafe { RegCloseKey(k) };
        let mine = ours.iter().any(|o| o.eq_ignore_ascii_case(&name));
        if ty & 0x30 == 0 || !third_party_image(&image) || !(start == Some(2) || mine && start == Some(3)) {
            continue;
        }
        out.push(Item { name, command: image, source: SERVICE, enabled: start == Some(2) });
    }
    out
}

// ---------- журнал загрузки ----------

