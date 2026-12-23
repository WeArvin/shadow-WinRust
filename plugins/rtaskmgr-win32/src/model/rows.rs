use crate::{data::*, suspect};
use std::collections::HashMap;
use super::{Row, dec, fmt_cpu, fmt_disk_ru, fmt_mem_ru, fmt_net_ru};

/// Описание/имя для отображения: описание файла, если известно, иначе имя без «.exe».
pub(super) fn friendly(d: &Data, p: &Proc) -> String {
    if let Some(r) = p.exe.as_deref().and_then(|e| d.res.get(e)) {
        if !r.desc.is_empty() {
            return r.desc;
        }
    }
    p.name.strip_suffix(".exe").or_else(|| p.name.strip_suffix(".EXE")).unwrap_or(&p.name).to_string()
}

pub(super) fn svc_display(d: &Data, pid: u32) -> Option<String> {
    let name = d.svc_pids.get(&pid)?.first()?.clone();
    Some(d.svcs.iter().find(|s| s.name == name).map_or(name, |s| s.display.clone()))
}

pub(super) fn child_name(d: &Data, p: &Proc) -> String {
    if p.name.eq_ignore_ascii_case("svchost.exe") {
        if let Some(s) = svc_display(d, p.pid) {
            return tf!("Узел службы: {s}", "Service host: {s}", ja: "サービス ホスト: {s}", pt: "Host de serviço: {s}", zh: "服务主机：{s}", es: "Host de servicio: {s}", de: "Dienst-Host: {s}", fr: "Hôte de service : {s}", tr: "Hizmet ana bilgisayarı: {s}", tw: "服務主機：{s}", uk: "Вузол служби: {s}");
        }
    }
    if let Some(t) = &p.title {
        return t.clone();
    }
    friendly(d, p)
}

pub(super) fn tip_for(procs: &[&Proc], group: bool) -> String {
    let mut by_text: Vec<(u8, String, Vec<u32>)> = vec![];
    for p in procs {
        for r in &p.reasons {
            match by_text.iter_mut().find(|e| e.1 == r.text) {
                Some(e) => e.2.push(p.pid),
                None => by_text.push((r.sev, r.text.clone(), vec![p.pid])),
            }
        }
    }
    if by_text.is_empty() {
        return String::new();
    }
    by_text.sort_by_key(|e| std::cmp::Reverse(e.0));
    let total = by_text.len();
    let mut s = String::from(t!("Почему помечено:", "Why flagged:", ja: "フラグが付いた理由:", pt: "Por que foi sinalizado:", zh: "标记原因：", es: "Por qué se marcó:", de: "Grund der Markierung:", fr: "Pourquoi signalé :", tr: "İşaretlenme nedeni:", tw: "標記原因：", uk: "Чому позначено:"));
    for (sev, t, pids) in by_text.into_iter().take(6) {
        let who = if pids.len() > 1 { tf!(" (процессов: {})", " (processes: {})", ja: " (プロセス: {})", pt: " (processos: {})", zh: " （进程数：{}）", es: " (procesos: {})", de: " (Prozesse: {})", fr: " (processus : {})", tr: " (işlemler: {})", tw: " （處理程序數：{}）", uk: " (процесів: {})", pids.len()) } else if group && procs.len() > 1 { format!(" [PID {}]", pids[0]) } else { String::new() };
        s += &format!("\n{} — {t}{who}", suspect::sev_word(sev));
    }
    if total > 6 {
        s += &tf!("\n… и ещё причин: {}", "\n… and {} more reasons", ja: "\n… ほか {} 件の理由", pt: "\n… e mais {} motivos", zh: "\n…以及另外 {} 个原因", es: "\n… y {} motivos más", de: "\n… und {} weitere Gründe", fr: "\n… et {} autres raisons", tr: "\n· ve {} neden daha", tw: "\n…以及另外 {} 個原因", uk: "\n… і ще причин: {}", total - 6);
    }
    s
}

pub(super) fn proc_row(d: &Data, key: String, depth: u8, name: String, members: &[&Proc], expandable: bool, expanded: bool) -> Row {
    let cpu: f32 = members.iter().map(|p| p.cpu).sum();
    let mem: u64 = members.iter().map(|p| p.mem).sum();
    let disk: f64 = members.iter().map(|p| p.disk).sum();
    let net: f64 = members.iter().map(|p| p.net).sum();
    let gpu: f32 = members.iter().map(|p| p.gpu).fold(0.0, f32::max);
    let sev = members.iter().flat_map(|p| p.reasons.iter()).map(|r| r.sev).max().unwrap_or(0);
    let status = if members.iter().all(|p| d.suspended.contains(&(p.pid, p.start))) {
        t!("Приостановлен", "Suspended", ja: "中断中", pt: "Suspenso", zh: "已挂起", es: "Suspendido", de: "Angehalten", fr: "Suspendu", tr: "Askıya alınmış", tw: "已暫停", uk: "Призупинено")
    } else if members.iter().all(|p| d.efficiency.contains(&(p.pid, p.start))) {
        t!("Эффективность", "Efficiency", ja: "効率", pt: "Eficiência", zh: "能效", es: "Eficiencia", de: "Effizienz", fr: "Efficacité", tr: "Verimlilik", tw: "效率", uk: "Ефективність")
    } else {
        ""
    };
    let etw = d.etw.is_some();
    Row {
        key,
        depth,
        expandable,
        expanded,
        icon_path: members.iter().find_map(|p| p.exe.clone()),
        cells: vec![name, status.into(), fmt_cpu(cpu), fmt_mem_ru(mem), fmt_disk_ru(disk), fmt_net_ru(net, etw), if gpu >= 0.05 { format!("{}%", dec(gpu as f64, 0)) } else { "0%".into() }, suspect::label(sev).to_string()],
        heat: vec![None, None, Some((cpu as f64, 40.0)), Some((mem as f64, 1.5e9)), Some((disk, 5e6)), Some((net, 5e6)), Some((gpu as f64, 40.0)), None],
        sortv: vec![f64::NAN, f64::NAN, cpu as f64, mem as f64, disk, net, gpu as f64, sev as f64],
        sev,
        tip: tip_for(members, members.len() > 1),
        pids: members.iter().map(|p| p.pid).collect(),
        header: false,
        aux: String::new(),
    }
}


pub(super) fn matches(d: &Data, p: &Proc, q: &str) -> bool {
    p.name.to_lowercase().contains(q)
        || p.pid.to_string() == q
        || friendly(d, p).to_lowercase().contains(q)
        || p.exe.as_deref().and_then(|e| d.res.get(e)).is_some_and(|r| r.company.to_lowercase().contains(q))
        || p.title.as_deref().is_some_and(|t| t.to_lowercase().contains(q))
}

pub(super) fn is_webview(p: &Proc) -> bool {
    p.name.eq_ignore_ascii_case("msedgewebview2.exe")
}

/// WebView2 processes are counted with the app that embeds them, not in one "msedgewebview2" pile: the parent chain
/// up to the first other program. Without a living parent the process stays on its own.
pub(super) fn host_of<'a>(by_pid: &HashMap<u32, &'a Proc>, mut p: &'a Proc) -> &'a Proc {
    // shortcut: a reused parent PID is believed; compare start times if a wrong group is ever seen
    for _ in 0..8 {
        match by_pid.get(&p.ppid) {
            Some(&parent) if is_webview(p) => p = parent,
            _ => break,
        }
    }
    p
}


/// A section of the Processes page: its heading (with the number of processes) and then its rows; nothing when the section is empty.
pub(super) fn section(title: &str, key: &str, n: usize, rows: Vec<Row>) -> Vec<Row> {
    if rows.is_empty() {
        return vec![];
    }
    let head = Row { key: key.into(), header: true, cells: vec![format!("{title} ({n})")], ..Default::default() };
    std::iter::once(head).chain(rows).collect()
}

/// The row to land on when the keys point at `t`: `t` itself, or the nearest one that is not a heading (in the direction
/// of travel, else the other way). `t` stays when every row is a heading.
pub fn skip_header(rows: &[Row], t: usize, down: bool) -> usize {
    let ahead = if down { (t..rows.len()).find(|&i| !rows[i].header) } else { (0..=t.min(rows.len().saturating_sub(1))).rev().find(|&i| !rows[i].header) };
    ahead.or_else(|| if down { (0..t).rev().find(|&i| !rows[i].header) } else { (t + 1..rows.len()).find(|&i| !rows[i].header) }).unwrap_or(t)
}

pub(super) fn cmp_cells(a: &Row, b: &Row, ci: usize) -> std::cmp::Ordering {
    let (x, y) = (a.sortv.get(ci).copied().unwrap_or(f64::NAN), b.sortv.get(ci).copied().unwrap_or(f64::NAN));
    if x.is_nan() || y.is_nan() {
        a.cells.get(ci).map(|s| s.to_lowercase()).cmp(&b.cells.get(ci).map(|s| s.to_lowercase()))
    } else {
        x.total_cmp(&y)
    }
}

pub(super) fn sort_pairs(v: &mut [(Row, Vec<Row>)], sort: (usize, bool)) {
    let (ci, desc) = sort;
    let ord = |a: &Row, b: &Row| {
        let o = cmp_cells(a, b, ci);
        if desc { o.reverse() } else { o }
    };
    v.sort_by(|a, b| ord(&a.0, &b.0));
    for (_, kids) in v.iter_mut() {
        kids.sort_by(|a, b| ord(a, b));
    }
}

/// Keeps the rows in the order the user is looking at (and pointing at / selecting) while the numbers keep
/// refreshing, so the list does not jump under the cursor every tick. Rows that appeared meanwhile go right
/// after their group head (keys are `group#pid`) or, for brand-new groups, at the end.
pub fn keep_order(rows: Vec<Row>, order: &[String]) -> Vec<Row> {
    let pos: HashMap<&str, usize> = order.iter().enumerate().map(|(i, k)| (k.as_str(), i)).collect();
    let tail = (order.len() * 2) as f64 + 2.0;
    let mut ranked: Vec<(f64, usize, Row)> = rows
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let rank = if let Some(&p) = pos.get(r.key.as_str()) {
                p as f64 * 2.0
            } else if let Some(&p) = r.key.split_once('#').and_then(|(parent, _)| pos.get(parent)) {
                p as f64 * 2.0 + 1.0
            } else {
                tail
            };
            (rank, i, r)
        })
        .collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, r)| r).collect()
}

