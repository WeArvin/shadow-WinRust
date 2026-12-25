//! The desktop's own logic: icons stay where the user puts them (positions saved per name), dropping one onto a folder
//! icon moves it into the folder, and a host window for Wallpaper Engine (it draws behind the icons).
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;
use std::{cell::{Cell, RefCell}, collections::{HashMap, HashSet}};

pub const SPAWN_WORKERW: u32 = 0x052C; // what wallpaper apps send to "Progman" to get a window behind the icons

struct DragItem {
    cell: (i32, i32),
    icon: (i32, i32),
    sys_idx: i32,
}

struct DragPreview {
    grid: Grid,
    items: Vec<DragItem>,
    taken: HashSet<(i32, i32)>,
}

thread_local! {
    static DRAG_FROM: Cell<Option<(i32, i32)>> = const { Cell::new(None) }; // our own icon drag: where it started (list coords)
    static DROP_AT: Cell<Option<(i32, i32)>> = const { Cell::new(None) }; // ...and where it was dropped (screen coords)
    static PREVIEW: RefCell<Option<DragPreview>> = const { RefCell::new(None) };
    static WORKERW: Cell<isize> = const { Cell::new(0) };
}

/// The live-wallpaper window follows the desktop's size (monitors added, removed or resized).
pub unsafe fn size_workerw(cw: i32, ch: i32) {
    let ww = WORKERW.get() as HWND;
    if !ww.is_null() && IsWindow(ww) != 0 {
        MoveWindow(ww, 0, 0, cw, ch, 1);
    }
}

pub fn pos_file() -> PathBuf {
    PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join(r"rust-explorer\desktop-icons.txt")
}

/// Saved icon positions: name -> (x, y), from the top left of the primary monitor's icon area.
fn saved() -> HashMap<String, (i32, i32)> {
    fs::read_to_string(pos_file()).unwrap_or_default().lines().filter_map(|l| {
        let mut p = l.splitn(3, '\t');
        Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.to_string()))
    }).map(|(x, y, n): (i32, i32, String)| (n, (x, y))).collect()
}

fn names() -> Vec<String> { ST.with_borrow(|st| st.rows.iter().map(|r| r.name.clone()).collect()) }

/// Where the primary monitor's icon area starts in list pixels. Positions are relative to it, so a monitor plugged in on
/// the left or a bar on top does not shift the saved icons.
fn origin() -> (i32, i32) {
    let (vx, vy, ..) = virt();
    (-vx + desk_sides().0 - list_offset().0, -vy + desk_top() - list_offset().1)
}

/// How far right of its cell an icon-view item's position lies: the list view puts the item's icon, not its cell, where
/// it is told, and centres the cell on the icon. Without this the cells of the primary's first column start left of
/// the monitor, and the tile and the label are drawn on the monitor next to it.
pub(super) fn cell_inset(cell_w: i32, icon_w: i32) -> i32 { ((cell_w - icon_w) / 2).max(0) }

fn inset(list: HWND) -> i32 {
    let cell_w = (put(list, LVM_GETITEMSPACING, 0, 0) as u32 & 0xFFFF) as i32;
    let il = put(list, LVM_GETIMAGELIST, LVSIL_NORMAL as usize, 0);
    let (mut iw, mut ih) = (0, 0);
    // no image list yet: the list view sizes its icons like the system does
    if il == 0 || unsafe { ImageList_GetIconSize(il as _, &mut iw, &mut ih) } == 0 { iw = unsafe { GetSystemMetrics(SM_CXICON) }; }
    cell_inset(cell_w, iw)
}

/// The cell an item is on, relative to the primary monitor's icon area.
fn pos(list: HWND, i: usize) -> (i32, i32) {
    let mut p = POINT { x: 0, y: 0 };
    put(list, LVM_GETITEMPOSITION, i, &mut p as *mut _ as isize);
    let o = origin();
    (p.x - o.0 - inset(list), p.y - o.1)
}

fn set_pos(list: HWND, i: usize, (x, y): (i32, i32)) {
    let o = origin();
    let p = POINT { x: x + o.0 + inset(list), y: y + o.1 };
    put(list, LVM_SETITEMPOSITION32, i, &p as *const _ as isize);
}

pub fn snapshot(list: HWND) -> (String, Vec<String>) {
    let names = names();
    if names.is_empty() || put(list, LVM_GETITEMCOUNT, 0, 0) as usize != names.len() { return (String::new(), Vec::new()); }
    let lines: String = names.iter().enumerate().map(|(i, n)| { let (x, y) = pos(list, i); format!("{x}\t{y}\t{n}\n") }).collect();
    (lines, names)
}

pub fn save(list: HWND) {
    let (text, _) = snapshot(list);
    if !text.is_empty() { layouts::persist(list, &text); }
}

// Like relayout, do not pin a temporary fit while a monitor is unavailable.
pub fn temporary_fit(list: HWND, names: &[String]) -> bool {
    let (g, old) = (Grid::of(list), saved());
    let mut taken = HashSet::new();
    names.iter().filter_map(|n| old.get(n)).any(|&p| g.cell(p).is_none_or(|c| !taken.insert(c)))
}

/// The work area of the monitor at `m`; both in desktop window coordinates, (vx, vy) = the virtual screen's corner.
fn work_area(m: RECT, (vx, vy): (i32, i32)) -> RECT {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect};
    let screen = RECT { left: m.left + vx, top: m.top + vy, right: m.right + vx, bottom: m.bottom + vy };
    let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    if unsafe { GetMonitorInfoW(MonitorFromRect(&screen, MONITOR_DEFAULTTONEAREST), &mut mi) } == 0 { return m; }
    let r = mi.rcWork;
    RECT { left: r.left - vx, top: r.top - vy, right: r.right - vx, bottom: r.bottom - vy }
}

/// The icon grid: cell size, and the cells that lie wholly on a monitor, in the order new icons take them.
struct Grid { cx: i32, cy: i32, cells: Vec<(i32, i32)> }

impl Grid {
    fn of(list: HWND) -> Grid {
        let s = put(list, LVM_GETITEMSPACING, 0, 0) as u32;
        let (cx, cy) = (((s & 0xFFFF) as i32).max(1), ((s >> 16) as i32).max(1));
        let (vx, vy, ..) = virt();
        let o = origin();
        let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        // the primary monitor first, without the bar's strips; of the others their work area (topbar has a bar there too)
        let (l, r) = desk_sides();
        let mut areas = vec![(0, 0, sw - l - r, sh - desk_top() - desk_bottom())];
        areas.extend(super::wall::monitors(vx, vy).iter().filter(|m| (m.left, m.top) != (-vx, -vy)).map(|m| {
            let w = work_area(*m, (vx, vy));
            (w.left - o.0 - list_offset().0, w.top - o.1 - list_offset().1, w.right - o.0 - list_offset().0, w.bottom - o.1 - list_offset().1)
        }));
        Grid::new(cx, cy, &areas)
    }
    /// `areas`: (left, top, right, bottom), the primary one first.
    fn new(cx: i32, cy: i32, areas: &[(i32, i32, i32, i32)]) -> Grid {
        let mut cells = vec![];
        for &(l, t, r, b) in areas {
            for c in (l + cx - 1).div_euclid(cx)..r.div_euclid(cx) {
                cells.extend(((t + cy - 1).div_euclid(cy)..b.div_euclid(cy)).map(|row| (c, row)));
            }
        }
        Grid { cx, cy, cells }
    }
    fn nearest(&self, (x, y): (i32, i32)) -> (i32, i32) { ((x + self.cx / 2).div_euclid(self.cx), (y + self.cy / 2).div_euclid(self.cy)) }
    /// Nearest cell to a position; None if it is on no monitor (one was unplugged or got smaller).
    fn cell(&self, p: (i32, i32)) -> Option<(i32, i32)> {
        Some(self.nearest(p)).filter(|c| self.cells.contains(c))
    }
    fn at(&self, (c, r): (i32, i32)) -> (i32, i32) { (c * self.cx, r * self.cy) }
    /// Free cell nearest to `want`; with no wish the first free one going down the columns, like Windows.
    fn free(&self, taken: &HashSet<(i32, i32)>, want: Option<(i32, i32)>) -> (i32, i32) {
        let mut all = self.cells.iter().copied().filter(|c| !taken.contains(c));
        match want {
            Some((wc, wr)) => all.min_by_key(|&(c, r)| (c - wc).pow(2) + (r - wr).pow(2)),
            None => all.next(),
        }
        .unwrap_or((0, 0))
    }
}

/// Assign target cells in selection order. This one function drives both the live drag preview and the final drop,
/// so the painted positions and the committed positions cannot diverge.
fn placed_targets(grid: &Grid, cells: &[(i32, i32)], dx: i32, dy: i32, taken: &mut HashSet<(i32, i32)>) -> Vec<(i32, i32)> {
    cells.iter().map(|&(x, y)| {
        let c = grid.cell((x + dx, y + dy)).filter(|c| !taken.contains(c))
            .unwrap_or_else(|| grid.free(taken, Some(grid.nearest((x + dx, y + dy)))));
        taken.insert(c);
        c
    }).collect()
}

/// Fills the (non-virtual) desktop list with `n` rows and puts every icon on its saved cell, new ones on free cells.
pub fn fill(list: HWND, n: usize) {
    layouts::on_first_fill(list);
    for i in 0..n {
        let mut it: LVITEMW = unsafe { std::mem::zeroed() };
        it.mask = LVIF_TEXT | LVIF_IMAGE;
        it.iItem = i as i32;
        it.pszText = usize::MAX as *mut u16; // LPSTR_TEXTCALLBACKW: text and icon come from LVN_GETDISPINFO
        it.iImage = -1; // I_IMAGECALLBACK
        put(list, LVM_INSERTITEMW, 0, &it as *const _ as isize);
    }
    layout_grid(list, true);
    unsafe { desk_alpha::request_render(list) };
}

pub fn relayout(list: HWND) { layout_grid(list, false); }

fn layout_grid(list: HWND, persist_new: bool) {
    let names = names();
    // not filled yet: saving now would wipe the saved positions
    if names.is_empty() || put(list, LVM_GETITEMCOUNT, 0, 0) as usize != names.len() { return; }
    let (g, old) = (Grid::of(list), saved());
    let mut taken = HashSet::new();
    let mut later = vec![];
    for (i, name) in names.iter().enumerate() {
        match old.get(name).and_then(|&p| g.cell(p)).filter(|c| !taken.contains(c)) {
            Some(c) => { taken.insert(c); set_pos(list, i, g.at(c)); }
            None => later.push(i),
        }
    }
    // a screen not settled yet (boot) must not overwrite the saved layout (#288);
    // an existing but unreadable/empty positions file is a failed load, not "all new":
    // saving the fallback columns would destroy the arranged layout on disk.
    let load_failed = old.is_empty() && pos_file().exists();
    let only_new = !load_failed && !later.is_empty() && later.iter().all(|&i| !old.contains_key(&names[i]));
    for i in later {
        let c = g.free(&taken, None);
        taken.insert(c);
        set_pos(list, i, g.at(c));
    }
    if persist_new && only_new { save(list); }
    unsafe { desk_alpha::request_render(list) };
}

// ---------- moving icons ----------

mod drag;
mod wallpaper;
pub use drag::{drag_end, drag_icon, drag_preview_begin, drag_start, dragging, dropped_here, forget_if_cancelled};
pub(super) use drag::{drag_update_preview_at, hide_preview_ghost};
pub use wallpaper::{check_live, check_work_area, context_key, context_menu, erase, list_offset, place_list, spawn_workerw, work_area_changed, workerw_proc};
#[cfg(test)]
use wallpaper::wallpaper_region;

#[cfg(test)]
mod tests {
    use super::Grid;
    use std::collections::HashSet;

    #[test]
    fn wallpaper_input_leaves_widgets_and_other_displays_alone() {
        use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::{DeleteObject, PtInRegion}};
        let screens = [RECT { left: 0, top: 0, right: 2560, bottom: 1440 }, RECT { left: 4480, top: 0, right: 6400, bottom: 1080 }];
        let widget = RECT { left: 50, top: 40, right: 400, bottom: 300 };
        unsafe {
            let r = super::wallpaper_region(&screens, &[widget]);
            assert!(!r.is_null());
            assert_ne!(PtInRegion(r, 2000, 800), 0);
            assert_ne!(PtInRegion(r, 5000, 800), 0);
            assert_eq!(PtInRegion(r, 3000, 800), 0);
            assert_eq!(PtInRegion(r, 100, 100), 0);
            assert_eq!(PtInRegion(r, 5000, 1200), 0);
            DeleteObject(r);
        }
    }

    #[test]
    fn grid_cells() {
        let g = Grid::new(100, 90, &[(0, 0, 500, 360)]);
        assert_eq!(g.cell((0, 0)), Some((0, 0)));
        assert_eq!(g.cell((149, 44)), Some((1, 0))); // rounds to the nearest cell
        assert_eq!(g.cell((900, 0)), None); // off the grid
        let mut taken: HashSet<_> = [(0, 0), (0, 1)].into();
        assert_eq!(g.free(&taken, None), (0, 2)); // down the first column first
        taken.insert((2, 2));
        assert_eq!(g.free(&taken, Some((2, 2))), (1, 2)); // nearest free to the wish (ties: lowest)
    }

    #[test]
    fn grid_spans_monitors() {
        // primary 200x180, one monitor left of it that does not start on a cell edge
        let g = Grid::new(100, 90, &[(0, 0, 200, 180), (-250, 0, -10, 90)]);
        assert_eq!(g.cell((-200, 0)), Some((-2, 0)));
        assert_eq!(g.cell((-300, 0)), None); // that cell would stick out of the left monitor
        assert_eq!(g.cell((200, 0)), None); // right of the primary there is nothing
        let mut taken = HashSet::new();
        for want in [(0, 0), (0, 1), (1, 0), (1, 1), (-2, 0)] {
            assert_eq!(g.free(&taken, None), want); // the primary fills first
            taken.insert(want);
        }
    }

    #[test]
    fn first_column_tiles_stay_on_the_primary() {
        // a monitor left of the primary: the primary's icon area starts at list x 1920, and nothing clips at that edge
        let left = 1920;
        for (icon, cell) in [(32, 76), (40, 76), (48, 78), (64, 92), (72, 117), (96, 156)] {
            // the list view puts the icon where it is told and centres the tile on it
            let cx = left + super::cell_inset(cell, icon) + icon / 2;
            let (tile, ..) = crate::desk_alpha::compute_tile_rect(cx, 100, icon, cell, 98, 20, 6, 5, 6, 10_000, 10_000);
            assert!(tile.left >= left, "{icon}px icon in a {cell}px cell: tile starts at {}, left of {left}", tile.left);
            assert!(tile.right <= left + cell, "{icon}px icon in a {cell}px cell: tile ends past its cell");
        }
    }
}
