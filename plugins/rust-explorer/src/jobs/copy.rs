use super::*;
use super::volume::{copy_file, io_threads, long_path, mtime_tolerance};
use super::walk::{Entry, folder_link_in, free_name_beside, is_folder_link, link_list, path_inside, walk_reporting};
use std::{fs, path::{Path, PathBuf}, sync::{Mutex, atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}}};
use winrust_common::{t, tf};

/// Outcome of a copy that did not fail: finished, cancelled and rolled back (the destination is as it was), or a
/// multi-item move cancelled during its final delete phase.
#[derive(Debug)]
pub(super) enum Copied {
    Done(Vec<(PathBuf, PathBuf)>),
    /// Copied, but folder links/junctions were left out (A2-04): the pairs are undoable as a copy,
    /// and the warning must be shown instead of plain success. A move never returns this: it
    /// refuses to delete the source when links were skipped.
    DoneSkipping(Vec<(PathBuf, PathBuf)>, String),
    Cancelled,
    /// A move cancelled after the copy finished: `moved` items were already removed from the source and stay at the
    /// destination; every other item is still at its source and its destination copy was removed again.
    PartiallyMoved(Vec<(PathBuf, PathBuf)>),
}

/// Removes whatever a cancelled copy already made at the destination tops.
fn rollback_tops(tops: &[(PathBuf, PathBuf)]) {
    for (_, dst) in tops {
        if let Ok(m) = fs::symlink_metadata(dst) {
            let _ = if m.is_dir() { fs::remove_dir_all(dst) } else { fs::remove_file(dst) };
        }
    }
}

/// Removes the sources of a cross-volume move whose copy phase finished, one top-level item at a time.
/// Only what was copied is removed: a file that arrived or grew during the copy stays, with its folders.
/// Cancel (and Pause) are checked before each top-level item, so a move with several items stops at the next item
/// boundary. On cancel the items already removed from the source stay moved at the destination (and are returned
/// as undoable), while the remaining items stay at their source and the copies made for them at the destination are
/// removed again, so nothing stays duplicated.
fn finish_move(tops: &[(PathBuf, PathBuf)], entries: &[Entry], p: &Progress) -> Result<Copied, String> {
    finish_move_with(tops, entries, p, || p.wait())
}

/// `remove_file` / `remove_dir` that also takes read-only items.
#[allow(clippy::permissions_set_readonly_false)] // Windows only: it clears the read-only attribute
pub(super) fn remove_entry(p: &Path, dir: bool) -> std::io::Result<()> {
    let remove = || if dir { fs::remove_dir(p) } else { fs::remove_file(p) };
    remove().or_else(|e| {
        if e.kind() != std::io::ErrorKind::PermissionDenied { return Err(e); }
        let mut perm = fs::symlink_metadata(p)?.permissions();
        perm.set_readonly(false);
        fs::set_permissions(p, perm)?;
        remove()
    })
}

/// The source no longer matches its copy, so a move must not delete it (A2-02): another size, a
/// modification time the copy does not carry (exact, bar the destination filesystem's own rounding),
/// or different contents. The content comparison is what catches a same-size in-place rewrite during
/// the copy and a torn read of a file being written; it reads both files once more, which is the
/// price of deleting the only other copy. Anything unreadable counts as changed: keep the source.
pub(super) fn changed_since_copy(src: &Path, copy: &Path) -> bool {
    let Ok(a) = fs::metadata(src) else { return false };
    let Ok(b) = fs::metadata(copy) else { return true };
    if a.len() != b.len() {
        return true;
    }
    let apart = match (a.modified(), b.modified()) {
        (Ok(x), Ok(y)) => x.duration_since(y).unwrap_or_else(|e| e.duration()),
        _ => return true, // no times to compare: do not guess
    };
    apart > mtime_tolerance(copy) || !same_content(src, copy)
}

/// Byte-for-byte equality of two files of (already checked) equal size; false on any read error.
fn same_content(a: &Path, b: &Path) -> bool {
    use std::io::Read;
    let (Ok(mut fa), Ok(mut fb)) = (fs::File::open(a), fs::File::open(b)) else { return false };
    // Fill each buffer before comparing: a short read (a network volume) is not a difference.
    fn fill(f: &mut fs::File, buf: &mut [u8]) -> Option<usize> {
        let mut n = 0;
        while n < buf.len() {
            match f.read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(_) => return None,
            }
        }
        Some(n)
    }
    let (mut ba, mut bb) = ([0u8; 64 << 10], [0u8; 64 << 10]);
    loop {
        match (fill(&mut fa, &mut ba), fill(&mut fb, &mut bb)) {
            (Some(0), Some(0)) => return true,
            (Some(na), Some(nb)) if na == nb && ba[..na] == bb[..nb] => {}
            _ => return false,
        }
    }
}

/// Removes from the source what was copied to `dst`; what could not be removed goes into `left`.
fn remove_copied(root: &Path, dst: &Path, entries: &[Entry], left: &mut Vec<(PathBuf, std::io::Error)>) {
    // A skipped descendant splits a top-level move into smaller complete subtrees.
    // Match source paths, including when the destination got a free name.
    for (src, _, size) in entries.iter().rev() {
        let Ok(relative) = src.strip_prefix(root) else { continue };
        let copy = if relative.as_os_str().is_empty() { dst.to_owned() } else { dst.join(relative) };
        let r = if size.is_some() && changed_since_copy(src, &copy) {
            Err(std::io::Error::other(t!("файл изменился во время копирования", "the file changed while it was being copied", ja: "コピー中にファイルが変更されました", pt: "o arquivo mudou durante a cópia", zh: "文件在复制过程中发生了变化", es: "el archivo cambió durante la copia", de: "die Datei wurde während des Kopierens geändert", fr: "le fichier a changé pendant la copie", tr: "dosya kopyalanırken değişti", tw: "檔案在複製期間已變更", uk: "файл змінився під час копіювання")))
        } else {
            remove_entry(src, size.is_none())
        };
        if let Err(e) = r {
            if e.kind() != std::io::ErrorKind::NotFound { left.push((src.clone(), e)); }
        }
    }
}

pub(super) fn finish_move_with(tops: &[(PathBuf, PathBuf)], entries: &[Entry], p: &Progress, mut wait: impl FnMut() -> bool) -> Result<Copied, String> {
    let mut left = Vec::new();
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (i, (src, dst)) in tops.iter().enumerate() {
        if !wait() {
            rollback_tops(&tops[i..]);
            return Ok(if moved.is_empty() { Copied::Cancelled } else { Copied::PartiallyMoved(moved) });
        }
        p.set_current(src);
        remove_copied(src, dst, entries, &mut left);
        moved.push((src.clone(), dst.clone()));
    }
    if let Some((path, e)) = left.first() {
        return Err(tf!("Скопировано, но не удалось удалить {}: {}", "Copied, but {} could not be removed: {}", ja: "コピーしましたが、{} を削除できませんでした: {}", pt: "Copiado, mas não foi possível remover {}: {}", zh: "已复制，但无法删除 {}：{}", es: "Copiado, pero no se pudo eliminar {}: {}", de: "Kopiert, aber {} konnte nicht entfernt werden: {}", fr: "Copié, mais impossible de supprimer {} : {}", tr: "Kopyalandı, ancak {} kaldırılamadı: {}", tw: "已複製，但無法刪除 {}：{}", uk: "Скопійовано, але не вдалося видалити {}: {}", path.display(), e));
    }
    Ok(Copied::Done(moved))
}

fn keep_attributes(src: &Path, dst: &Path) {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    let Ok(m) = fs::metadata(src) else { return };
    let marks = m.file_attributes() & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);
    if marks != 0 {
        unsafe { SetFileAttributesW(long_path(dst).as_ptr(), marks) };
    }
}

pub(super) fn copy_now(from: &[PathBuf], to: &Path, then_delete: bool, p: &Progress) -> Result<Copied, (String, bool)> {
    let mutated = AtomicBool::new(false);
    let result = (|| -> Result<Copied, String> {
    let mut entries = vec![];
    let mut skipped_links = Vec::new();
    let mut tops = Vec::new();
    let mut taken = std::collections::HashSet::new();
    if then_delete {
        let to_c = fs::canonicalize(to).map_err(|e| format!("{}: {e}", to.display()))?;
        for src in from {
            let src_c = fs::canonicalize(src).map_err(|e| format!("{}: {e}", src.display()))?;
            if path_inside(&to_c, &src_c) {
                return Err(tf!("Нельзя переместить {} в себя или свою подпапку", "Cannot move {} into itself or its subfolder", ja: "{} を自身またはサブフォルダーに移動できません", pt: "Não é possível mover {} para dentro de si mesmo ou de uma subpasta", zh: "无法将 {} 移动到其自身或其子文件夹中", es: "No se puede mover {} dentro de sí mismo o de una subcarpeta", de: "{} kann nicht in sich selbst oder einen Unterordner verschoben werden", fr: "Impossible de déplacer {} dans lui-même ou un sous-dossier", tr: "{} kendisinin veya alt klasörünün içine taşınamaz", tw: "無法將 {} 移動至其自身或其子資料夾中", uk: "Не можна перемістити {} до себе або у свою підтеку", src.display()));
            }
        }
    }
    for src in from {
        if !p.wait() { return Ok(Copied::Cancelled); }
        let name = src.file_name().ok_or_else(|| format!("{}: no name", src.display()))?.to_string_lossy().into_owned();
        let top = free_name_beside(to, &name, src.is_dir(), &mut taken);
        tops.push((src.clone(), top.clone()));
        walk_reporting(src, PathBuf::from(top.file_name().unwrap()), &mut entries, Some(&p.cancel), &mut skipped_links).map_err(|e| format!("{}: {e}", src.display()))?;
        if !p.wait() { return Ok(Copied::Cancelled); }
    }
    p.total_files.store(entries.iter().filter(|e| e.2.is_some()).count() as u64, Relaxed);
    p.total_bytes.store(entries.iter().filter_map(|e| e.2).sum(), Relaxed);
    for (_, rel, size) in &entries {
        if !p.wait() {
            rollback_tops(&tops);
            return Ok(Copied::Cancelled);
        }
        if size.is_none() {
            fs::create_dir_all(to.join(rel)).map_err(|e| format!("{}: {e}", to.join(rel).display()))?;
            mutated.store(true, Relaxed);
        }
    }
    let mut files: Vec<&Entry> = entries.iter().filter(|e| e.2.is_some()).collect();
    files.sort_by_key(|e| std::cmp::Reverse(e.2)); // big ones first: the small ones fill the gaps at the end
    let threads = io_threads(from, Some(to));
    let separate_ssds = threads == 8; // io_threads gives 8 only when both ends are different SSDs
    let next = AtomicU64::new(0);
    let errors: Mutex<Vec<String>> = Mutex::new(vec![]);
    let skipped = Mutex::new(std::collections::HashSet::new());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                background_io(); // the copy threads themselves, not only the job thread, must yield the disks
                while p.wait() {
                    let Some(e) = files.get(next.fetch_add(1, Relaxed) as usize) else { break; };
                    if !p.wait() { break; }
                    p.set_current(&e.1);
                    let dst = to.join(&e.1);
                    match p.run_item(&e.0, || copy_file(&e.0, &dst, e.2.unwrap(), separate_ssds, p)) {
                        Ok(true) => {
                            mutated.store(true, Relaxed);
                            _ = p.files.fetch_add(1, Relaxed);
                        }
                        Ok(false) => {
                            skipped.lock().unwrap_or_else(|e| e.into_inner()).insert(e.0.clone());
                            p.total_bytes.fetch_sub(e.2.unwrap(), Relaxed);
                            p.total_files.fetch_sub(1, Relaxed);
                        }
                        Err(_) if p.cancelled() => {
                            let _ = fs::remove_file(&dst); // CopyFileEx stopped in the middle: no half file left behind
                        }
                        Err(err) => {
                            if fs::symlink_metadata(&dst).is_ok() { mutated.store(true, Relaxed); } // a partial file may remain
                            errors.lock().unwrap_or_else(|e| e.into_inner()).push(format!("{}: {err}", e.0.display()));
                        }
                    }
                }
            });
        }
    });
    if p.cancelled() {
        rollback_tops(&tops);
        return Ok(Copied::Cancelled);
    }
    let errors = errors.into_inner().unwrap();
    if !errors.is_empty() {
        let more = if errors.len() > 5 { tf!("\n… и ещё {}", "\n… and {} more", ja: "\n… ほか {} 件", pt: "\n… e mais {}", zh: "\n… 还有 {} 个", es: "\n… y {} más", de: "\n… und {} weitere", fr: "\n… et {} de plus", tr: "\n… ve {} tane daha", tw: "\n… 還有 {} 個", uk: "\n… і ще {}", errors.len() - 5) } else { String::new() };
        let kept = if then_delete { t!("\nИз источника ничего не удалено.", "\nNothing was deleted from the source.", ja: "\nコピー元からは何も削除されていません。", pt: "\nNada foi excluído da origem.", zh: "\n源位置未删除任何内容。", es: "\nNo se eliminó nada del origen.", de: "\nAus der Quelle wurde nichts gelöscht.", fr: "\nRien n’a été supprimé de la source.", tr: "\nKaynaktan hiçbir şey silinmedi.", tw: "\n來源未刪除任何項目。", uk: "\nІз джерела нічого не видалено.") } else { "" };
        return Err(tf!("Не скопировано файлов: {}\n{}{}{}", "{} file(s) were not copied:\n{}{}{}", ja: "{} 個のファイルをコピーできませんでした:\n{}{}{}", pt: "{} arquivo(s) não copiado(s):\n{}{}{}", zh: "{} 个文件未复制：\n{}{}{}", es: "{} archivo(s) sin copiar:\n{}{}{}", de: "{} Datei(en) nicht kopiert:\n{}{}{}", fr: "{} fichier(s) non copié(s) :\n{}{}{}", tr: "{} dosya kopyalanmadı:\n{}{}{}", tw: "{} 個檔案未複製：\n{}{}{}", uk: "Не скопійовано файлів: {}\n{}{}{}", errors.len(), errors[..errors.len().min(5)].join("\n"), more, kept));
    }
    let skipped = skipped.into_inner().unwrap();
    tops.retain(|(src, _)| !skipped.contains(src));
    if then_delete {
        if !p.wait() {
            rollback_tops(&tops);
            return Ok(Copied::Cancelled);
        }
        // Folder links found by the walk, plus any that appeared while copying: a move that left
        // one behind must not delete the source and call the incomplete copy the whole thing.
        if skipped_links.is_empty() {
            if let Some(l) = entries.iter().filter(|e| e.2.is_none()).find_map(|e| folder_link_in(&e.0)).or_else(|| from.iter().find(|s| is_folder_link(s)).cloned()) {
                skipped_links.push(l);
            }
        }
        if !skipped_links.is_empty() {
            return Err(tf!("Скопировано, но ссылки на папки не переносятся ({}):\n{}", "Copied, but {} folder link(s) are not moved:\n{}", ja: "コピーしましたが、{} 件のフォルダー リンクは移動されません:\n{}", pt: "Copiado, mas {} link(s) de pasta não são movidos:\n{}", zh: "已复制，但 {} 个文件夹链接不会移动：\n{}", es: "Copiado, pero {} vínculo(s) a carpetas no se mueven:\n{}", de: "Kopiert, aber {} Ordnerverknüpfung(en) werden nicht verschoben:\n{}", fr: "Copié, mais {} lien(s) de dossier ne sont pas déplacés :\n{}", tr: "Kopyalandı, ancak {} klasör bağlantısı taşınmaz:\n{}", tw: "已複製，但 {} 個資料夾連結不會移動：\n{}", uk: "Скопійовано, але посилання на теки не переносяться ({}):\n{}", skipped_links.len(), link_list(&skipped_links)) + t!("\nИз источника ничего не удалено.", "\nNothing was deleted from the source.", ja: "\nコピー元からは何も削除されていません。", pt: "\nNada foi excluído da origem.", zh: "\n源位置未删除任何内容。", es: "\nNo se eliminó nada del origen.", de: "\nAus der Quelle wurde nichts gelöscht.", fr: "\nRien n’a été supprimé de la source.", tr: "\nKaynaktan hiçbir şey silinmedi.", tw: "\n來源未刪除任何項目。", uk: "\nІз джерела нічого не видалено."));
        }
    }
    // hidden / system / read-only marks of the folders (files keep theirs through CopyFileExW)
    for (src, rel, _) in entries.iter().filter(|e| e.2.is_none()) {
        keep_attributes(src, &to.join(rel));
    }
    if then_delete {
        if !skipped.is_empty() {
            // Keep every ancestor of a skipped file. Only complete siblings may be
            // removed from the source or recorded as a move for Undo.
            let keep: std::collections::HashSet<_> = skipped.iter().flat_map(|p| p.ancestors()).collect();
            tops.retain(|(src, _)| !keep.contains(src.as_path()));
            for (src, rel, _) in &entries {
                if !keep.contains(src.as_path()) && src.parent().is_some_and(|parent| keep.contains(parent))
                    && rel.components().count() > 1 {
                    tops.push((src.clone(), to.join(rel)));
                }
            }
        }
        return finish_move(&tops, &entries, p);
    }
    if !skipped_links.is_empty() {
        let warning = tf!("Скопировано, но ссылки на папки не скопированы ({}):\n{}\nКопия неполная: содержимое целей ссылок не скопировано.", "Copied, but {} folder link(s) were not copied:\n{}\nThe copy is incomplete: the link targets' contents were not copied.", ja: "コピーしましたが、{} 件のフォルダー リンクはコピーされませんでした:\n{}\nコピーは不完全です。リンク先の内容はコピーされていません。", pt: "Copiado, mas {} link(s) de pasta não foram copiados:\n{}\nA cópia está incompleta: o conteúdo dos destinos dos links não foi copiado.", zh: "已复制，但 {} 个文件夹链接未复制：\n{}\n副本不完整：链接目标的内容未复制。", es: "Copiado, pero {} vínculo(s) a carpetas no se copiaron:\n{}\nLa copia está incompleta: el contenido de los destinos no se copió.", de: "Kopiert, aber {} Ordnerverknüpfung(en) wurden nicht kopiert:\n{}\nDie Kopie ist unvollständig: die Inhalte der Linkziele wurden nicht kopiert.", fr: "Copié, mais {} lien(s) de dossier n’ont pas été copiés :\n{}\nLa copie est incomplète : le contenu des cibles n’a pas été copié.", tr: "Kopyalandı, ancak {} klasör bağlantısı kopyalanmadı:\n{}\nKopya eksik: bağlantı hedeflerinin içeriği kopyalanmadı.", tw: "已複製，但 {} 個資料夾連結未複製：\n{}\n副本不完整：連結目標的內容未複製。", uk: "Скопійовано, але посилання на теки не скопійовано ({}):\n{}\nКопія неповна: вміст цілей посилань не скопійовано.", skipped_links.len(), link_list(&skipped_links));
        return Ok(Copied::DoneSkipping(tops, warning));
    }
    Ok(Copied::Done(tops))
    })();
    result.map_err(|message| (message, mutated.load(Relaxed)))
}
