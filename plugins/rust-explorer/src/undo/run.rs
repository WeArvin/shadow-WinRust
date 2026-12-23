use crate::*;
use super::{OPERATING, STACK, UndoAction, Take, drain_pending, steps::{copy_forward, move_back, move_forward, not_found_text, recreate_created, remove_created}};

pub(super) struct UndoOutcome {
    pub(super) remaining: Option<UndoAction>,
    pub(super) completed: Option<UndoAction>,
    pub(super) error: Option<String>,
}

pub(super) fn done(completed: UndoAction) -> UndoOutcome { UndoOutcome { remaining: None, completed: Some(completed), error: None } }
pub(super) fn noop() -> UndoOutcome { UndoOutcome { remaining: None, completed: None, error: None } }
pub(super) fn cancelled(remaining: UndoAction) -> UndoOutcome { UndoOutcome { remaining: Some(remaining), completed: None, error: None } }
pub(super) fn failed(remaining: UndoAction, error: String) -> UndoOutcome { UndoOutcome { remaining: Some(remaining), completed: None, error: Some(error) } }

/// The redo record for a restored bin item: same record, but `orig` is where restore really put it.
fn redo_item(it: &recycle::Item, restored: PathBuf) -> recycle::Item {
    let mut done = it.clone();
    done.orig = restored;
    done
}

fn perform_undo(h: HWND, action: &UndoAction) -> UndoOutcome {
    match action {
        UndoAction::Rename { from, to } => {
            let name = match from.file_name() {
                Some(n) => n.to_string_lossy().into_owned(),
                None => return failed(action.clone(), from.display().to_string()),
            };
            if fs::symlink_metadata(to).is_err() { return failed(action.clone(), not_found_text(to)); }
            match sh::rename(h, to, &name) {
                sh::Outcome::Done => done(action.clone()),
                sh::Outcome::Cancelled => cancelled(action.clone()),
                sh::Outcome::Failed(e) => failed(action.clone(), e),
            }
        }
        UndoAction::Recycle(items) => {
            let mut completed = Vec::new();
            let mut remaining = Vec::new();
            let mut failed_text = Vec::new();
            for it in items {
                match recycle::restore(it) {
                    // Redo must recycle the file restore actually put back: when a newer file took the
                    // original name, restore lands at "name (2).ext" and that, not the newer file at
                    // `orig`, is what a redo may delete (A2-01).
                    Ok(restored) => completed.push(redo_item(it, restored)),
                    Err(e) => {
                        failed_text.push(format!("{}: {e}", it.orig.display()));
                        remaining.push(it.clone());
                    }
                }
            }
            UndoOutcome {
                remaining: (!remaining.is_empty()).then_some(UndoAction::Recycle(remaining)),
                completed: (!completed.is_empty()).then_some(UndoAction::Recycle(completed)),
                error: (!failed_text.is_empty()).then(|| tf!("Не удалось восстановить:\n{}", "Couldn't restore:\n{}", ja: "元に戻せませんでした:\n{}", pt: "Não foi possível restaurar:\n{}", zh: "无法还原：\n{}", es: "No se pudo restaurar:\n{}", de: "Konnte nicht wiederhergestellt werden:\n{}", fr: "Impossible de restaurer :\n{}", tr: "Geri yüklenemedi:\n{}", tw: "無法還原：\n{}", ko: "복원할 수 없습니다:\n{}", uk: "Не вдалося відновити:\n{}", failed_text.join("\n"))),
            }
        }
        UndoAction::Created { path, dir: _ } => match remove_created(path) {
            Ok(()) => done(action.clone()),
            Err(e) => failed(action.clone(), e),
        },
        UndoAction::Move(pairs) => move_back(h, pairs),
        UndoAction::Copy(pairs) => {
            let before: Vec<(PathBuf, PathBuf)> = pairs.iter().filter(|(_, dst)| fs::symlink_metadata(dst).is_ok()).cloned().collect();
            if before.is_empty() { return noop(); }
            let dests: Vec<PathBuf> = before.iter().map(|(_, dst)| dst.clone()).collect();
            let outcome = jobs::recycle_modal(h as isize, &dests).outcome;
            let completed: Vec<(PathBuf, PathBuf)> = before.iter().filter(|(_, dst)| fs::symlink_metadata(dst).is_err()).cloned().collect();
            let remaining: Vec<(PathBuf, PathBuf)> = before.iter().filter(|(_, dst)| fs::symlink_metadata(dst).is_ok()).cloned().collect();
            let error = match outcome { sh::Outcome::Failed(e) => Some(e), _ => None };
            UndoOutcome {
                remaining: (!remaining.is_empty()).then_some(UndoAction::Copy(remaining)),
                completed: (!completed.is_empty()).then_some(UndoAction::Copy(completed)),
                error,
            }
        }
        UndoAction::Layout { before, .. } => match layouts::apply_snapshot(before) {
            Ok(()) => done(action.clone()),
            Err(e) => failed(action.clone(), e),
        },
    }
}

fn perform_redo(h: HWND, action: &UndoAction) -> UndoOutcome {
    match action {
        UndoAction::Rename { from, to } => {
            let name = match to.file_name() {
                Some(n) => n.to_string_lossy().into_owned(),
                None => return failed(action.clone(), to.display().to_string()),
            };
            if fs::symlink_metadata(from).is_err() { return failed(action.clone(), not_found_text(from)); }
            match sh::rename(h, from, &name) {
                sh::Outcome::Done => done(action.clone()),
                sh::Outcome::Cancelled => cancelled(action.clone()),
                sh::Outcome::Failed(e) => failed(action.clone(), e),
            }
        }
        UndoAction::Recycle(items) => {
            let paths: Vec<PathBuf> = items.iter().map(|it| it.orig.clone()).collect();
            let r = jobs::recycle_modal(h as isize, &paths);
            let fresh = r.fresh;
            let remaining: Vec<recycle::Item> = items.iter().filter(|it| {
                !r.deleted.iter().any(|p| pins::same_path(p, &it.orig)) && !fresh.iter().any(|n| pins::same_path(&n.orig, &it.orig))
            }).cloned().collect();
            let error = match r.outcome { sh::Outcome::Failed(e) => Some(e), _ => None };
            UndoOutcome {
                remaining: (!remaining.is_empty()).then_some(UndoAction::Recycle(remaining)),
                completed: (!fresh.is_empty()).then_some(UndoAction::Recycle(fresh)),
                error,
            }
        }
        UndoAction::Created { path, dir } => match recreate_created(path, *dir) {
            Ok(()) => done(action.clone()),
            Err(e) => failed(action.clone(), e),
        },
        UndoAction::Move(pairs) => move_forward(h, pairs),
        UndoAction::Copy(pairs) => copy_forward(h, pairs),
        UndoAction::Layout { after, .. } => match layouts::apply_snapshot(after) {
            Ok(()) => done(action.clone()),
            Err(e) => failed(action.clone(), e),
        },
    }
}

fn unsupported_text() -> &'static str {
    t!("Это действие нельзя отменить", "This action can't be undone", ja: "この操作は元に戻せません", pt: "Esta ação não pode ser desfeita", zh: "此操作无法撤销", es: "Esta acción no se puede deshacer", de: "Diese Aktion kann nicht rückgängig gemacht werden", fr: "Cette action ne peut pas être annulée", tr: "Bu işlem geri alınamaz", tw: "此操作無法復原", ko: "이 작업은 실행 취소할 수 없습니다", uk: "Цю дію не можна скасувати")
}

fn wait_text() -> &'static str {
    t!("Дождитесь окончания текущей операции", "Wait for the current file operation to finish", ja: "現在のファイル操作が終わるまでお待ちください", pt: "Aguarde o término da operação de arquivo atual", zh: "请等待当前文件操作完成", es: "Espere a que termine la operación de archivo actual", de: "Warten Sie, bis der aktuelle Dateivorgang beendet ist", fr: "Attendez la fin de l’opération de fichier en cours", tr: "Mevcut dosya işleminin bitmesini bekleyin", tw: "請等待目前的檔案操作完成", ko: "현재 파일 작업이 끝날 때까지 기다리세요", uk: "Дочекайтеся завершення поточної операції")
}

/// Ctrl+Z: undo the last operation recorded by this window.
pub(crate) fn undo_last(h: HWND) {
    if jobs::busy() {
        warn(h, wait_text());
        return;
    }
    if OPERATING.replace(true) { return; }
    match STACK.with_borrow_mut(|s| s.take()) {
        Take::Empty => {}
        Take::Unsupported => {
            STACK.with_borrow_mut(|s| s.items.clear()); // an unsupported operation cleared the history already
            warn(h, unsupported_text());
        }
        Take::Action { index, generation, action } => {
            let outcome = perform_undo(h, &action);
            if let Some(remaining) = outcome.remaining {
                // Keep a failed/partial action at its old position rather than pushing it over newer history.
                STACK.with_borrow_mut(|s| s.restore(index, generation, remaining));
            }
            if let Some(completed) = outcome.completed {
                STACK.with_borrow_mut(|s| s.push_redo(completed));
            }
            if let Some(text) = outcome.error {
                warn(h, &text);
            }
            reload(h);
        }
    }
    OPERATING.set(false);
    drain_pending();
}

/// Ctrl+Y: redo the last undone operation, as long as no new operation has replaced the redo history.
pub(crate) fn redo_last(h: HWND) {
    if jobs::busy() {
        warn(h, wait_text());
        return;
    }
    if OPERATING.replace(true) { return; }
    match STACK.with_borrow_mut(|s| s.take_redo()) {
        Take::Empty | Take::Unsupported => {}
        Take::Action { index, generation, action } => {
            let outcome = perform_redo(h, &action);
            if let Some(remaining) = outcome.remaining {
                STACK.with_borrow_mut(|s| s.restore_redo(index, generation, remaining));
            }
            if let Some(completed) = outcome.completed {
                STACK.with_borrow_mut(|s| s.push_undo(completed));
            }
            if let Some(text) = outcome.error {
                warn(h, &text);
            }
            reload(h);
        }
    }
    OPERATING.set(false);
    drain_pending();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redo_recycles_the_restored_copy_not_the_newer_file_at_the_old_name() {
        // A2-01: report.txt was deleted, a newer report.txt took its name, undo restores the old
        // one as "report (2).txt"; the redo record must point at the restored copy.
        let d = std::env::temp_dir().join(format!("rx-undo-redo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("report.txt"), "newer").unwrap();
        fs::write(d.join("$Rreport.txt"), "older").unwrap();
        fs::write(d.join("$Ireport.txt"), "info").unwrap();
        let it = recycle::Item {
            info: d.join("$Ireport.txt"), data: d.join("$Rreport.txt"), orig: d.join("report.txt"),
            size: 5, deleted: 1, dir: false, icon: -1,
        };
        let restored = recycle::restore(&it).unwrap();
        assert_eq!(restored, d.join("report (2).txt"));
        assert_eq!(redo_item(&it, restored).orig, d.join("report (2).txt"), "redo deletes the restored file, never the newer one");
        assert_eq!(fs::read_to_string(d.join("report.txt")).unwrap(), "newer");
        let _ = fs::remove_dir_all(&d);
    }
}
