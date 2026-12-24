//! Окно приложения: состояние интерфейса, раскладка, события, меню и действия.
use crate::{data::*, draw::*, model::*, store, sys, ui::*};
use native_windows_gui as nwg;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    time::Instant,
};
use winapi::um::winuser::*;

mod actions;
mod clicks;
mod keyboard;
mod layout;
mod lifecycle;
mod menus;
mod mouse;
mod row_actions;

pub use menus::set_menu_theme;
#[cfg(test)]
pub use row_actions::descendants;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Btn {
    RunTask,
    EndTask,
    Efficiency,
    More,
    SvcStart,
    SvcStop,
    StartEnable,
    StartDisable,
    RuleDelete,
    BoostOn,
    BoostOff,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    None,
    NavToggle,
    Nav(usize),
    Button(Btn),
    Header(usize),
    /// Граница колонки i (между i-1 и i) — тянется мышью.
    ColResize(usize),
    /// Кнопки окна «Запустить новую задачу».
    RunOk,
    RunCancel,
    RunBrowse,
    RunPanel,
    Row(usize),
    Chevron(usize),
    VBar,
    PerfItem(usize),
    Setting(usize),
}

#[derive(Clone)]
pub struct Lay {
    pub client: R,
    pub nav: R,
    pub nav_toggle: R,
    pub nav_items: Vec<R>,
    pub band: R,
    pub title: R,
    pub search: R,
    pub buttons: Vec<(R, Btn, &'static str, char)>,
    pub body: R,
    pub header: R,
    pub rows_area: R,
    pub col_x: Vec<i32>,
    pub vbar: R,
    pub perf_list: R,
    pub perf_items: Vec<R>,
    pub perf_main: R,
    pub perf_content_h: f64,
    pub perf_last_bottom: i32,
    pub setting_cards: Vec<(R, SettingId)>,
    /// Окно «Запустить новую задачу»: панель, поле ввода (настоящий контрол поверх), кнопки.
    pub run_panel: R,
    pub run_label: R,
    pub run_input: R,
    pub run_ok: R,
    pub run_cancel: R,
    pub run_browse: R,
}

pub struct Ui {
    pub page: Page,
    pub nav_open: bool,
    pub th: Theme,
    pub rows: Vec<Row>,
    pub sel: Option<String>,
    /// Row order held while the pointer is over the list or a row is selected (see `keep_order`).
    pub hold: Option<Vec<String>>,
    pub hover_list: bool,
    pub expanded: HashSet<String>,
    pub sorts: HashMap<Page, (usize, bool)>,
    pub search: String,
    pub hit: Hit,
    pub mouse: (i32, i32),
    pub scroll: f64,
    pub drag: Option<(i32, f64)>,
    pub perf_sel: PerfKind,
    pub toast: Option<(String, Instant)>,
    pub tip: Option<(String, (i32, i32))>,
    pub lay: Option<Lay>,
    pub last_click: Option<(Instant, String)>,
    /// Перетаскивание границы колонки: (граница i, x нажатия, ширина колонки i-1 в начале).
    pub col_drag: Option<(usize, i32, f64)>,
    /// Открыто ли окно «Запустить новую задачу» (текст живёт в настоящем поле ввода).
    pub run: bool,
}

impl Ui {
    pub fn sort_of(&self, p: Page) -> (usize, bool) {
        self.sorts.get(&p).copied().unwrap_or_else(|| default_sort(p))
    }
    pub fn page_has_search(&self) -> bool {
        matches!(self.page, Page::Processes | Page::Users | Page::Details | Page::Services | Page::Startup | Page::History | Page::Rules)
    }
    pub fn has_table(&self) -> bool {
        self.page_has_search() || self.page == Page::Boost
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    RunTask,
    EndTask,
    EndTree,
    Efficiency,
    Suspend(bool),
    Prio(u32),
    Affinity(bool),
    OpenDir,
    CopyCmd,
    RuleLower,
    RuleNotify,
    RulePriority(u32),
    RuleToggle,
    RuleDelete,
    SvcStart,
    SvcStop,
    StartEnable,
    StartDisable,
    BoostOn,
    BoostOff,
    Export,
    SetTheme(u8),
    ToggleTray,
    ToggleAutostart,
    ToggleEtw,
    ToggleGpuTemp,
    ShowWindow,
    RelaunchAdmin,
    Exit,
    Toggle,
    Go(Page),
    /// Страница «Производительность», ЦП: вид графика (0 общий, 1 логические процессоры, 2 узлы NUMA).
    CpuGraph(u8),
    ToggleKernelTimes,
    ToggleSummary,
    RefreshNow,
    SetSpeed(u8),
    CopyPerf,
}

/// `Ui::last_click` key of a click on the Performance graph (double-click there toggles the graph summary view).
pub(super) const PERF_GRAPH: &str = "\0perf-graph";

pub enum MI {
    Item(&'static str, Act),
    Check(&'static str, Act, bool),
    /// Переключатель из набора: помечается точкой, а не галочкой («Изменить график на»).
    Radio(&'static str, Act, bool),
    /// Недоступный (серый) пункт, как «Узлы NUMA».
    Dim(&'static str),
    Sep,
    Sub(&'static str, Vec<MI>),
}

pub struct App {
    pub win: nwg::Window,
    pub search: nwg::TextInput,
    /// Поле ввода окна «Запустить новую задачу»: настоящий контрол, виден только пока окно открыто.
    pub run_input: nwg::TextInput,
    #[allow(dead_code, deprecated)] // owned only to stay alive: dropping it stops the 1 s refresh
    pub timer: nwg::Timer,
    pub tray: nwg::TrayNotification,
    #[allow(dead_code)] // the tray and the window keep using these handles: they must outlive them
    pub tray_icon: nwg::Icon,
    #[allow(dead_code)]
    pub icon_big: nwg::Icon,
    pub data: RefCell<Data>,
    pub ui: RefCell<Ui>,
    pub fonts: Fonts,
    pub scale: f64,
    pub edit_brush: Cell<isize>,
    pub search_rect: Cell<R>,
    pub run_rect: Cell<R>,
    pub last_tick: Cell<Instant>,
}

pub(super) fn layout_log_path() -> Option<&'static std::ffi::OsString> {
    static P: std::sync::OnceLock<Option<std::ffi::OsString>> = std::sync::OnceLock::new();
    // only for autotests, and never elevated: the variable names a file to overwrite
    P.get_or_init(|| std::env::var_os("RTASKMGR_LAYOUT_LOG").filter(|_| !sys::is_admin())).as_ref()
}

pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Ширина колонки: заданная перетаскиванием границы или по умолчанию (0 — «всё оставшееся место»).
pub fn col_width(cfg: &store::Settings, page: Page, i: usize, default: f64) -> f64 {
    if default == 0.0 {
        return 0.0; // гибкая колонка всегда занимает остаток — её ширину не запоминаем
    }
    cfg.colw.get(&(page as usize)).and_then(|v| v.get(i)).copied().filter(|w| *w > 0.0).map_or(default, |w| w.clamp(COL_MIN, COL_MAX))
}

pub(super) fn page_buttons(p: Page) -> Vec<(Btn, &'static str, char)> {
    match p {
        Page::Processes => vec![(Btn::RunTask, t!("Запустить новую задачу", "Run new task", ja: "新しいタスクの実行", pt: "Executar nova tarefa", zh: "运行新任务", es: "Ejecutar nueva tarea", de: "Neuen Task ausführen", fr: "Exécuter une nouvelle tâche", tr: "Yeni görev çalıştır", tw: "執行新工作", uk: "Запустити нове завдання"), '\u{E710}'), (Btn::EndTask, t!("Снять задачу", "End task", ja: "タスクの終了", pt: "Finalizar tarefa", zh: "结束任务", es: "Finalizar tarea", de: "Task beenden", fr: "Terminer la tâche", tr: "Görevi sonlandır", tw: "結束工作", uk: "Зняти завдання"), '\u{E711}'), (Btn::Efficiency, t!("Режим эффективности", "Efficiency mode", ja: "効率モード", pt: "Modo de eficiência", zh: "能效模式", es: "Modo de eficiencia", de: "Effizienzmodus", fr: "Mode d’efficacité", tr: "Verimlilik modu", tw: "效率模式", uk: "Режим ефективності"), '\u{E945}'), (Btn::More, "", '\u{E712}')],
        Page::Users => vec![(Btn::EndTask, t!("Снять задачу", "End task", ja: "タスクの終了", pt: "Finalizar tarefa", zh: "结束任务", es: "Finalizar tarea", de: "Task beenden", fr: "Terminer la tâche", tr: "Görevi sonlandır", tw: "結束工作", uk: "Зняти завдання"), '\u{E711}'), (Btn::More, "", '\u{E712}')],
        Page::Details => vec![(Btn::RunTask, t!("Запустить новую задачу", "Run new task", ja: "新しいタスクの実行", pt: "Executar nova tarefa", zh: "运行新任务", es: "Ejecutar nueva tarea", de: "Neuen Task ausführen", fr: "Exécuter une nouvelle tâche", tr: "Yeni görev çalıştır", tw: "執行新工作", uk: "Запустити нове завдання"), '\u{E710}'), (Btn::EndTask, t!("Снять задачу", "End task", ja: "タスクの終了", pt: "Finalizar tarefa", zh: "结束任务", es: "Finalizar tarea", de: "Task beenden", fr: "Terminer la tâche", tr: "Görevi sonlandır", tw: "結束工作", uk: "Зняти завдання"), '\u{E711}'), (Btn::More, "", '\u{E712}')],
        Page::Services => vec![(Btn::SvcStart, t!("Запустить", "Start", ja: "開始", pt: "Iniciar", zh: "启动", es: "Iniciar", de: "Starten", fr: "Démarrer", tr: "Başlat", tw: "啟動", uk: "Запустити"), '\u{E768}'), (Btn::SvcStop, t!("Остановить", "Stop", ja: "停止", pt: "Parar", zh: "停止", es: "Detener", de: "Beenden", fr: "Arrêter", tr: "Durdur", tw: "停止", uk: "Зупинити"), '\u{E71A}'), (Btn::More, "", '\u{E712}')],
        Page::Startup => vec![(Btn::StartEnable, t!("Включить", "Enable", ja: "有効にする", pt: "Ativar", zh: "启用", es: "Habilitar", de: "Aktivieren", fr: "Activer", tr: "Etkinleştir", tw: "啟用", uk: "Увімкнути"), '\u{E73E}'), (Btn::StartDisable, t!("Отключить", "Disable", ja: "無効にする", pt: "Desativar", zh: "禁用", es: "Deshabilitar", de: "Deaktivieren", fr: "Désactiver", tr: "Devre dışı bırak", tw: "停用", uk: "Вимкнути"), '\u{E711}'), (Btn::More, "", '\u{E712}')],
        Page::Rules => vec![(Btn::RuleDelete, t!("Удалить правило", "Delete rule", ja: "ルールを削除", pt: "Excluir regra", zh: "删除规则", es: "Eliminar regla", de: "Regel löschen", fr: "Supprimer la règle", tr: "Kuralı sil", tw: "刪除規則", uk: "Видалити правило"), '\u{E74D}'), (Btn::More, "", '\u{E712}')],
        Page::History => vec![(Btn::More, "", '\u{E712}')],
        Page::Boost => vec![(Btn::BoostOn, t!("Включить", "Enable", ja: "有効にする", pt: "Ativar", zh: "启用", es: "Habilitar", de: "Aktivieren", fr: "Activer", tr: "Etkinleştir", tw: "啟用", uk: "Увімкнути"), '\u{E73E}'), (Btn::BoostOff, t!("Выключить", "Disable", ja: "無効にする", pt: "Desativar", zh: "禁用", es: "Deshabilitar", de: "Deaktivieren", fr: "Désactiver", tr: "Devre dışı bırak", tw: "停用", uk: "Вимкнути"), '\u{E711}')],
        _ => vec![],
    }
}


#[cfg(test)]
mod tests {
    #[test]
    fn update_speed_matches_the_windows_choices() {
        use super::App;
        assert_eq!(App::speed_ms(0), Some(500)); // высокая
        assert_eq!(App::speed_ms(1), Some(1000)); // обычная
        assert_eq!(App::speed_ms(2), Some(4000)); // низкая
        assert_eq!(App::speed_ms(3), None); // приостановлено: такта нет вовсе
    }

    #[test]
    fn theme_changes_only_in_system_mode() {
        for dark in [true, false] {
            assert!(follows_changed_theme(2, dark, || !dark));
            assert!(!follows_changed_theme(2, dark, || dark));
            for manual in [0, 1] {
                assert!(!follows_changed_theme(manual, dark, || unreachable!()));
            }
        }
    }

    use super::*;
    use super::lifecycle::follows_changed_theme;
    use super::menus::priority_rule_name;
    use super::row_actions::tree_parents;

    #[test]
    fn priority_rule_selection_requires_one_noncritical_executable() {
        let proc = |pid, name: &str| Proc {
            pid, start: 0, ppid: 0, name: name.into(), exe: None, cpu: 0.0, avg: 0.0,
            mem: 0, commit: 0, disk: 0.0, net: 0.0, gpu: 0.0,
            reasons: vec![], title: None, user: String::new(),
        };
        let procs = vec![proc(1, "App.EXE"), proc(2, "app.exe"), proc(3, "other.exe"), proc(4, "LSASS.EXE")];
        assert_eq!(priority_rule_name(&procs, &[1, 2]).as_deref(), Some("app.exe"));
        assert_eq!(priority_rule_name(&procs, &[1, 3]), None);
        assert_eq!(priority_rule_name(&procs, &[1, 99]), None);
        assert_eq!(priority_rule_name(&procs, &[4]), None);
        assert_eq!(priority_rule_name(&procs, &[]), None);
    }

    #[test]
    fn end_tree_skips_critical_and_reused_parent_pids() {
        // 2 настоящий ребёнок 1; 3 старше «родителя» (PID переиспользован); 4 критичный, 5 под ним
        let procs = [(2, 1, "a.exe"), (3, 1, "old.exe"), (4, 1, "CSRSS.EXE"), (5, 4, "b.exe")];
        let start = |p: u32| match p { 1 => 100, 3 => 50, _ => 200 + p as u64 };
        let mut got = descendants(&tree_parents(procs.into_iter(), start), &[1]);
        got.sort();
        assert_eq!(got, vec![1, 2]);
    }

    #[test]
    fn descendants_collects_all_once() {
        let parents = HashMap::from([(2, 1), (3, 2), (4, 1), (9, 8)]);
        let mut got = descendants(&parents, &[1]);
        got.sort();
        assert_eq!(got, vec![1, 2, 3, 4]);
        assert_eq!(descendants(&parents, &[9]), vec![9]);
    }
}
