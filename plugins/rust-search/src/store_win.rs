//! The mod store window: its own window (Start's banner, `mods` in the search card), drawn by hand like the search card
//! in the WinRust style. A title bar to drag, a search box (just type), tabs (all / checked / installed), a two-column
//! grid of mod cards with Install / Remove, and links to the mods folder and to "make your own".
//! Lives in rs-launcher's process: installing goes through the same flow as before (download → show what it does →
//! confirm → save, `mod_got`), and the hotkeys stay registered on the launcher's own window.
use super::*;
use windows_sys::Win32::Graphics::GdiPlus::{CombineModeReplace, GdipSetClipRectI};
use winrust_common::{mods::{self, Entry}, t, tf};

// logical pixels, multiplied by the screen scale when drawn
const SW: i32 = 940;
const SH: i32 = 700;
const TITLE_H: i32 = 44;
const SIDE: i32 = 32;
const GRID_TOP: i32 = 186;
const FOOT_H: i32 = 54;
const CARD_H: i32 = 166;
const GAP: i32 = 16;
const TAB_W: i32 = 168;

const F_TITLE: usize = 0;
const F_NAME: usize = 1;
const F_BODY: usize = 2;
const F_SMALL: usize = 3;
const F_ICON: usize = 4;
const F_GLYPH: usize = 5;
const F_BUTTON: usize = 6;

const WM_STORE_DATA: u32 = WM_APP + 20; // lParam = Box<Option<Vec<(Entry, bool)>>> from the catalog thread

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Close,
    Min,
    Search,
    Tab(u8),
    Card(usize),   // index into the visible list
    Button(usize), // its Install / Remove button
    Logs(usize),     // an installed script mod's log
    Settings(usize), // its settings file (once the mod has made one)
    Folder,
    Howto,
    NewMod,
    Issue,
}

/// One card of the grid: a catalog entry or a mod the user put in the mods folder by hand.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Mod(usize),   // index into the catalog list
    Local(usize), // index into Store's hand-added mods
}

#[derive(Default)]
struct Store {
    hwnd: isize,
    main: isize,
    scale: f32,
    fonts: Vec<isize>,
    list: Option<Option<Vec<(Entry, bool)>>>, // None: loading; Some(None): no connection
    local: Vec<Local>,                       // mods in the mods folder that no catalog entry lists
    filter: String,
    tab: u8,
    scroll: i32,
    hover: Option<Hit>,
    busy: Option<String>, // the file being downloaded
}
thread_local!(static S: RefCell<Store> = RefCell::new(Store::default()));

// short borrows only: Win32 calls re-enter the window proc
fn ss<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    S.with(|s| f(&mut s.borrow_mut()))
}

/// Which catalog entries show: the search text matches the name, description or author; the tab picks all / checked /
/// installed. Checked mods first, otherwise the catalog's order.
pub fn visible(list: &[(Entry, bool)], filter: &str, tab: u8, installed: impl Fn(&str) -> bool) -> Vec<usize> {
    let f = filter.trim().to_lowercase();
    let mut v: Vec<usize> = (0..list.len())
        .filter(|&i| {
            let (e, ok) = &list[i];
            let hit = f.is_empty() || [&e.name, &e.desc, &e.author].iter().any(|s| s.to_lowercase().contains(&f));
            hit && match tab {
                1 => *ok,
                2 => installed(&e.file),
                _ => true,
            }
        })
        .collect();
    v.sort_by_key(|&i| !list[i].1);
    v
}

/// Card `k` of the grid (logical px): two columns.
pub fn card_rect(k: usize, scroll: i32) -> (i32, i32, i32, i32) {
    let cw = (SW - 2 * SIDE - GAP) / 2;
    let (col, row) = ((k % 2) as i32, (k / 2) as i32);
    let l = SIDE + col * (cw + GAP);
    let t = GRID_TOP + row * (CARD_H + GAP) - scroll;
    (l, t, l + cw, t + CARD_H)
}

fn max_scroll(n: usize) -> i32 {
    let rows = n.div_ceil(2) as i32;
    (rows * (CARD_H + GAP) - GAP + 8 - (SH - FOOT_H - GRID_TOP)).max(0)
}

fn button_rect((_, _, r, b): (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    (r - 18 - 128, b - 18 - 34, r - 18, b - 18)
}

/// The small round buttons left of Install / Remove: 0 the log, 1 the settings.
fn tool_rect(card: (i32, i32, i32, i32), k: i32) -> (i32, i32, i32, i32) {
    let b = button_rect(card);
    let r = b.0 - 10 - k * 44;
    (r - 34, b.1, r, b.3)
}

/// Where an installed mod keeps its own files (script.rs).
fn ctx_of(file: &str) -> Option<script::Ctx> {
    let stem = file.strip_suffix(".rhai")?;
    Some(script::Ctx { name: stem.to_string(), dir: mods::dir()? })
}

/// A mod in the mods folder that no catalog entry lists: the user added it by hand, so the store knows nothing
/// about it beyond its file.
#[derive(Clone, PartialEq, Debug)]
struct Local {
    file: String,
    name: String, // what the mod calls itself (a script's `// name:`), else the file name without its extension
    script: bool,
}

impl Local {
    fn matches(&self, f: &str) -> bool {
        f.is_empty() || self.name.to_lowercase().contains(f) || self.file.to_lowercase().contains(f)
    }
}

/// What the user added by hand: the files of the mods folder (`file name, the name it gives itself`) that no catalog
/// entry lists, by name. File names are compared as Windows does, ignoring case.
fn local_mods(files: &[(String, Option<String>)], catalog: &[(Entry, bool)]) -> Vec<Local> {
    let mut v: Vec<Local> = files
        .iter()
        .filter(|(f, _)| !catalog.iter().any(|(e, _)| e.file.eq_ignore_ascii_case(f)))
        .map(|(f, n)| Local {
            file: f.clone(),
            name: n.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| f.rsplit_once('.').map_or(f.as_str(), |(stem, _)| stem).to_string()),
            script: f.to_ascii_lowercase().ends_with(".rhai"),
        })
        .collect();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.file.cmp(&b.file)));
    v
}

/// The mods folder as `(file name, the name the mod gives itself)`: the same files the runtime loads.
fn scan_files() -> Vec<(String, Option<String>)> {
    let Some(d) = mods::dir() else { return vec![] };
    fs::read_dir(d)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let file = p.file_name()?.to_string_lossy().into_owned();
            let ext = p.extension()?.to_string_lossy().to_ascii_lowercase();
            if ext != "txt" && ext != "rhai" {
                return None;
            }
            let name = (ext == "rhai").then(|| fs::read_to_string(&p).ok().and_then(|t| script::header(&t, "name").map(|n| mods::clean_display(n, 64)))).flatten();
            Some((file, name))
        })
        .collect()
}

/// Reads the mods folder again: a mod installed or removed while the window is open changes the list.
fn rescan() {
    let files = scan_files();
    ss(|s| {
        s.local = match &s.list {
            Some(Some(l)) => local_mods(&files, l),
            _ => vec![], // no catalog to compare with: nothing can be called local yet
        }
    });
}

/// Opens a text file of a mod in Notepad (a .log / .ini / .rhai may have no app of its own), making it first if needed.
unsafe fn edit(path: &std::path::Path, default: &str) {
    if !path.exists() {
        let _ = fs::create_dir_all(path.parent().unwrap());
        let _ = fs::write(path, default);
    }
    ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(&crate::run::past_alias("notepad.exe")).as_ptr(), wide(&format!("\"{}\"", path.display())).as_ptr(), null(), SW_SHOWNORMAL);
}

/// "New mod": the template as a new file in the mods folder, open in Notepad. It loads the next time the card opens.
unsafe fn new_mod() {
    let Some(d) = mods::dir() else { return };
    let p = (1..100).map(|i| d.join(if i == 1 { "my-mod.rhai".to_string() } else { format!("my-mod-{i}.rhai") })).find(|p| !p.exists());
    if let Some(p) = p {
        edit(&p, script::TEMPLATE);
    }
}

fn shown() -> Vec<Row> {
    ss(|s| {
        let Some(Some(l)) = &s.list else { return vec![] };
        let mut v: Vec<Row> = visible(l, &s.filter, s.tab, mods::installed).into_iter().map(Row::Mod).collect();
        if s.tab == 2 {
            // after the catalog's mods: the ones the user added by hand
            let f = s.filter.trim().to_lowercase();
            v.extend(s.local.iter().enumerate().filter(|(_, m)| m.matches(&f)).map(|(i, _)| Row::Local(i)));
        }
        v
    })
}

/// Everything clickable, logical px; later entries win.
fn hits() -> Vec<((i32, i32, i32, i32), Hit)> {
    let mut v = vec![((SW - 92, 0, SW - 46, TITLE_H), Hit::Min), ((SW - 46, 0, SW, TITLE_H), Hit::Close), ((SW - SIDE - 280, 62, SW - SIDE, 102), Hit::Search)];
    for i in 0..3u8 {
        let l = SIDE + i as i32 * (TAB_W + 10);
        v.push(((l, 130, l + TAB_W, 166), Hit::Tab(i)));
    }
    let scroll = ss(|s| s.scroll);
    let rows = shown();
    for k in 0..rows.len() {
        let r = card_rect(k, scroll);
        if r.3 < GRID_TOP || r.1 > SH - FOOT_H {
            continue;
        }
        v.push((r, Hit::Card(k)));
        if !matches!(rows[k], Row::Mod(_)) {
            continue; // a local mod has nothing to install, remove or update from the store
        }
        v.push((button_rect(r), Hit::Button(k)));
        if let Some(c) = tools_of(rows[k]) {
            v.push((tool_rect(r, 0), Hit::Logs(k)));
            if c.settings_file().exists() {
                v.push((tool_rect(r, 1), Hit::Settings(k)));
            }
        }
    }
    v.push(((SIDE - 6, SH - FOOT_H + 8, SIDE + 160, SH - 8), Hit::Folder));
    v.push(((SIDE + 172, SH - FOOT_H + 8, SIDE + 380, SH - 8), Hit::Howto));
    v.push(((SIDE + 392, SH - FOOT_H + 8, SIDE + 560, SH - 8), Hit::NewMod));
    v.push(((SIDE + 572, SH - FOOT_H + 8, SIDE + 760, SH - 8), Hit::Issue));
    v
}

/// The installed script mod of a visible card, if it is one: it gets the log / settings buttons.
fn tools_of(row: Row) -> Option<script::Ctx> {
    let Row::Mod(i) = row else { return None };
    let file = ss(|s| s.list.as_ref()?.as_ref()?.get(i).map(|e| e.0.file.clone()))?;
    mods::installed(&file).then(|| ctx_of(&file)).flatten()
}

fn hit_at(x: i32, y: i32) -> Option<Hit> {
    let s = ss(|s| s.scale);
    let (x, y) = ((x as f32 / s) as i32, (y as f32 / s) as i32);
    let in_grid = (GRID_TOP..SH - FOOT_H).contains(&y);
    hits().into_iter().rev().find(|((l, t, r, b), h)| x >= *l && x < *r && y >= *t && y < *b && (in_grid || !matches!(h, Hit::Card(_) | Hit::Button(_)))).map(|(_, h)| h)
}


#[path = "store_win/paint.rs"]
mod paint;
#[path = "store_win/wnd.rs"]
mod wnd;
pub use wnd::{open, refresh};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_and_tabs() {
        let e = |f: &str, n: &str, a: &str| Entry { file: f.into(), name: n.into(), desc: "does things".into(), author: a.into() };
        let l = vec![(e("a.txt", "Alpha", "bob"), false), (e("b.rhai", "Beta", "ann"), true), (e("c.txt", "Gamma", "ann"), false)];
        assert_eq!(visible(&l, "", 0, |_| false), vec![1, 0, 2], "checked first, then catalog order");
        assert_eq!(visible(&l, "ANN", 0, |_| false), vec![1, 2], "author matches");
        assert_eq!(visible(&l, "", 1, |_| false), vec![1]);
        assert_eq!(visible(&l, "", 2, |f| f == "c.txt"), vec![2]);
    }

    #[test]
    fn hand_added_mods_are_local() {
        let e = |f: &str| Entry { file: f.into(), ..Default::default() };
        let f = |n: &str, t: Option<&str>| (n.to_string(), t.map(str::to_string));
        let cat = [(e("terminal.txt"), false), (e("date-stamp.rhai"), true)];
        let l = local_mods(&[f("date-stamp.rhai", None), f("my-mod.rhai", Some("My mod")), f("notes.txt", None), f("Terminal.TXT", None)], &cat);
        assert_eq!(l.iter().map(|x| (x.name.as_str(), x.script)).collect::<Vec<_>>(), vec![("My mod", true), ("notes", false)], "catalog files left out, by name, case-insensitive");
        assert!(local_mods(&[], &cat).is_empty());
        assert_eq!(local_mods(&[f("a.txt", Some(""))], &[]).len(), 1, "no catalog: everything in the folder is local, an empty name falls back to the file");
    }

    #[test]
    fn grid() {
        let (a, b) = (card_rect(0, 0), card_rect(1, 0));
        assert_eq!(a.1, b.1, "two per row");
        assert!(a.2 < b.0 && b.2 <= SW - SIDE);
        assert_eq!(card_rect(2, 0).1, GRID_TOP + CARD_H + GAP);
        assert_eq!(max_scroll(2), 0);
        assert!(max_scroll(20) > 0);
        let br = button_rect(a);
        assert!(br.0 > a.0 && br.2 < a.2 && br.3 < a.3);
    }
}
