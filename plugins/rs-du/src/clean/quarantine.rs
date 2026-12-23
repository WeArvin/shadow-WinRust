use super::{QUAR_DAYS, guard, now, size_of, subdirs};
use crate::*;

fn qroot(drive: char) -> PathBuf { PathBuf::from(format!(r"{}:\.rs-du-quarantine", drive.to_ascii_uppercase())) }

/// The list of quarantined items lives next to rs-du.exe (Program Files, admin-only), not in the quarantine folder: under a
/// drive root any user can create and edit files, and a forged row would make this elevated process delete or move any path.
fn mpath(drive: char) -> PathBuf {
    env::current_exe().expect("exe path").with_file_name(format!("quarantine-{}.tsv", drive.to_ascii_uppercase()))
}

/// Closes the quarantine folder to everyone but administrators and SYSTEM (inherited from a drive root, users could edit it).
// shortcut: a folder a user created before rs-du ever ran stays owned by them; the trusted list above keeps that harmless.
fn lock(root: &Path) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let exe = winrust_common::launch::system_program("icacls.exe"); // absolute System32 path (A3-28)
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg(root).args(["/inheritance:r", "/grant:r", "*S-1-5-32-544:(OI)(CI)F", "*S-1-5-18:(OI)(CI)F", "/Q"]);
        if let Some(d) = Path::new(&exe).parent() { cmd.current_dir(d); }
        let _ = cmd.output();
    });
}

pub(super) fn quarantine(p: &Path, stamp: u64, n: usize) -> bool {
    if !guard::ok(p) {
        return false; // never move through a junction or out of a protected folder
    }
    let drive = p.to_string_lossy().chars().next().unwrap_or('C');
    let root = qroot(drive);
    let dir = root.join(stamp.to_string());
    let to = dir.join(format!("{n}_{}", p.file_name().unwrap_or_default().to_string_lossy()));
    let made = fs::create_dir_all(&dir).is_ok() && guard::no_reparse(&root);
    if made { lock(&root); }
    // the row goes down before the move: a moved file with no row could never be restored. A row whose move failed is
    // dropped by the next purge or restore, its quarantined path does not exist.
    made && fs::OpenOptions::new().append(true).create(true).open(mpath(drive)).and_then(|mut f| writeln!(f, "{stamp}\t{}\t{}", p.display(), to.display()).and_then(|_| f.sync_all())).is_ok()
        && fs::rename(p, &to).is_ok()
}

type Row = (u64, PathBuf, PathBuf); // (when, original path, quarantined path)

/// Rows whose quarantined path is not inside this drive's quarantine folder are dropped: purge deletes that path.
pub(super) fn parse(text: &str, drive: char) -> Vec<Row> {
    let root = qroot(drive);
    text.lines().filter_map(|l| {
        let mut s = l.splitn(3, '\t');
        Some((s.next()?.parse().ok()?, s.next()?.into(), s.next()?.into()))
    }).filter(|r: &Row| r.2.starts_with(&root) && !r.2.components().any(|c| c == std::path::Component::ParentDir)).collect()
}

fn manifest(drive: char) -> (PathBuf, Vec<Row>) {
    let m = mpath(drive);
    let rows = parse(&fs::read_to_string(&m).unwrap_or_default(), drive);
    (m, rows)
}

pub(super) fn save(m: &Path, rows: &[Row]) {
    let tmp = m.with_extension("tmp"); // a cut-off write must not lose the list
    let _ = fs::write(&tmp, rows.iter().map(|(t, a, b)| format!("{t}\t{}\t{}\n", a.display(), b.display())).collect::<String>()).and_then(|_| fs::rename(&tmp, m));
}

/// Removes `p` itself; a junction/symlink at `p` is unlinked, its target is never followed.
pub(super) fn remove(p: &Path) {
    let _ = match fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => fs::remove_file(p).or_else(|_| fs::remove_dir(p)),
        Ok(m) if m.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
        Err(_) => Ok(()),
    };
}

/// Deletes quarantined items older than 30 days (all of them with `all`). This is when the space really comes back.
pub fn purge(drive: char, all: bool) {
    let (m, rows) = manifest(drive);
    let (mut keep, mut freed) = (vec![], 0);
    for r in rows {
        if all || now().saturating_sub(r.0) > QUAR_DAYS * 86400 {
            let before = size_of(&r.2);
            if guard::ok(&r.2) { remove(&r.2); } // a junction swapped into the quarantine is left alone
            freed += before.saturating_sub(size_of(&r.2));
            if !r.2.exists() || !guard::ok(&r.2) { continue; }
        }
        keep.push(r);
    }
    save(&m, &keep);
    for d in subdirs(&qroot(drive), |_| true) { let _ = fs::remove_dir(d); } // only empty ones go
    if freed > 0 { println!("{}", tf!("карантин очищен: освобождено {}", "quarantine emptied: {} freed", ja: "隔離を空にしました: {} を解放", pt: "quarentena esvaziada: {} liberados", zh: "隔离区已清空：释放了 {}", es: "cuarentena vaciada: {} liberados", de: "Quarantäne geleert: {} freigegeben", fr: "quarantaine vidée : {} libérés", tr: "karantina boşaltıldı: {} alan açıldı", tw: "隔離區已清空：已釋放 {}", uk: "карантин очищено: звільнено {}", human(freed))); }
}

/// Puts quarantined items back where they were.
pub fn restore(drive: char) {
    let (m, rows) = manifest(drive);
    let mut keep = vec![];
    for r in rows {
        if !r.2.exists() { continue; }
        if r.1.exists() { println!("{}", tf!("не восстановлено (место занято): {}", "not restored (the place is taken): {}", ja: "復元できません (場所が使われています): {}", pt: "não restaurado (o local está ocupado): {}", zh: "未恢复（原位置已被占用）：{}", es: "no restaurado (el lugar está ocupado): {}", de: "nicht wiederhergestellt (der Ort ist belegt): {}", fr: "non restauré (l’emplacement est occupé) : {}", tr: "geri yüklenmedi (konum dolu): {}", tw: "未還原（原位置已有檔案）：{}", uk: "не відновлено (місце зайняте): {}", r.1.display())); keep.push(r); continue; }
        // do not restore through a junction planted where the original folder was
        let parent_ok = r.1.parent().is_some_and(|d| if d.exists() { guard::no_reparse(d) } else { fs::create_dir_all(d).is_ok() });
        let moved = parent_ok && fs::rename(&r.2, &r.1).is_ok();
        println!("{} {}", if moved { t!("восстановлено", "restored", ja: "復元しました", pt: "restaurado", zh: "已恢复", es: "restaurado", de: "wiederhergestellt", fr: "restauré", tr: "geri yüklendi", tw: "已還原", uk: "відновлено") } else { t!("ОШИБКА", "FAILED", ja: "失敗", pt: "FALHOU", zh: "失败", es: "FALLÓ", de: "FEHLER", fr: "ÉCHEC", tr: "BAŞARISIZ", tw: "失敗", uk: "ПОМИЛКА") }, r.1.display());
        if !moved { keep.push(r); }
    }
    save(&m, &keep);
}

