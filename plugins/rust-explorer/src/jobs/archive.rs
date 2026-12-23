use super::*;
use super::volume::{seek_penalty};
use super::walk::{Entry, JobProduct, free_name, link_list, spawn, walk_reporting};
use std::{fs, path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering::Relaxed}}};
use winrust_common::{t, tf};

// ---------- ZIP / 7z ----------

/// Files at most this big are compressed on worker threads in memory; bigger ones are streamed by the writer itself.
const PAR_MAX: u64 = 64 << 20;

pub fn zip(h: isize, from: Vec<PathBuf>, dest: PathBuf) -> bool {
    let what = tf!("Упаковка {}", "Packing {}", ja: "{} を圧縮中", pt: "Compactando {}", zh: "正在压缩 {}", es: "Comprimiendo {}", de: "{} wird gepackt", fr: "Création de l’archive {}", tr: "{} paketleniyor", tw: "正在壓縮 {}", uk: "Пакування {}", dest.file_name().unwrap_or_default().to_string_lossy());
    spawn(h, what, move |p| {
        let r = zip_now(&from, &dest, p).inspect_err(|_| _ = fs::remove_file(&dest));
        if p.cancelled() { return Ok(JobProduct::None); }
        match r {
            // The archive exists but folder links were left out of it (A2-04): keep it, say so.
            Ok(Some(warning)) => Ok(JobProduct::Warning(warning)),
            Ok(None) => Ok(JobProduct::Invalidate),
            Err(e) => Err(e.into()),
        }
    })
}

/// Archive name of an entry: forward slashes, as ZIP wants.
pub(super) fn zip_name(rel: &Path) -> String {
    rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// Packs `from` into `dest`; Ok(Some(warning)) when folder links/junctions were left out of the
/// archive (A2-04) — the archive is kept, but it is not the complete tree and must not pass as one.
pub(super) fn zip_now(from: &[PathBuf], dest: &Path, p: &Progress) -> Result<Option<String>, String> {
    use crate::zipx::{self, Prepared, Writer};
    let mut entries = vec![];
    let mut skipped_links = Vec::new();
    for src in from {
        let name = src.file_name().ok_or_else(|| format!("{}: no name", src.display()))?;
        walk_reporting(src, PathBuf::from(name), &mut entries, None, &mut skipped_links).map_err(|e| format!("{}: {e}", src.display()))?;
    }
    entries.retain(|e| e.0 != dest); // packing the folder the archive is written into
    p.total_files.store(entries.iter().filter(|e| e.2.is_some()).count() as u64, Relaxed);
    p.total_bytes.store(entries.iter().filter_map(|e| e.2).sum(), Relaxed);
    let file = fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut w = Writer::new(std::io::BufWriter::with_capacity(1 << 20, file));
    let err = |e: &dyn std::fmt::Display, path: &Path| format!("{}: {e}", path.display());
    for (src, rel, size) in &entries {
        if size.is_none() {
            w.add_dir(&zip_name(rel), zipx::dos_time(src)).map_err(|e| err(&e, src))?;
        }
    }
    let small: Vec<&Entry> = entries.iter().filter(|e| e.2.is_some_and(|s| s <= PAR_MAX)).collect();
    let hdd = from.iter().any(|p| seek_penalty(p)) || seek_penalty(dest);
    let threads = if hdd { 1 } else { std::thread::available_parallelism().map_or(4, |n| n.get()) };
    let next = AtomicU64::new(0);
    let (tx, rx) = std::sync::mpsc::sync_channel::<Result<Prepared, String>>(threads * 2); // bounded: memory stays small
    let written: Result<(), String> = std::thread::scope(|s| {
        for _ in 0..threads {
            let tx = tx.clone();
            let (small, next) = (&small, &next);
            s.spawn(move || {
                while let Some(e) = small.get(next.fetch_add(1, Relaxed) as usize) {
                    if !p.wait() { break; }
                    let r = zipx::prepare(zip_name(&e.1), &e.0).map_err(|x| format!("{}: {x}", e.0.display()));
                    if tx.send(r).is_err() {
                        break; // the writer gave up
                    }
                }
            });
        }
        drop(tx);
        for r in rx {
            if !p.wait() {
                return Err(t!("Отменено", "Cancelled", ja: "キャンセルされました", pt: "Cancelado", zh: "已取消", es: "Cancelado", de: "Abgebrochen", fr: "Annulé", tr: "İptal edildi", tw: "已取消", uk: "Скасовано").to_string());
            }
            let f = r?;
            let n = f.uncompressed_size();
            w.add_prepared(f).map_err(|e| e.to_string())?;
            p.bytes.fetch_add(n, Relaxed);
            p.files.fetch_add(1, Relaxed);
        }
        Ok(())
    });
    written?;
    for (src, rel, _) in entries.iter().filter(|e| e.2.is_some_and(|s| s > PAR_MAX)) {
        if !p.wait() { return Err(t!("Отменено", "Cancelled", ja: "キャンセルされました", pt: "Cancelado", zh: "已取消", es: "Cancelado", de: "Abgebrochen", fr: "Annulé", tr: "İptal edildi", tw: "已取消", uk: "Скасовано").to_string()); }
        p.set_current(rel);
        w.add_stream(zip_name(rel), src, |n| { p.bytes.fetch_add(n, Relaxed); p.wait() }).map_err(|e| err(&e, src))?;
        p.files.fetch_add(1, Relaxed);
    }
    w.finish().map_err(|e| err(&e, dest))?;
    Ok((!skipped_links.is_empty()).then(|| tf!("Архив создан, но ссылки на папки в него не вошли ({}):\n{}\nАрхив неполный: содержимое целей ссылок не упаковано.", "The archive was created, but {} folder link(s) were left out of it:\n{}\nThe archive is incomplete: the link targets' contents were not packed.", ja: "アーカイブを作成しましたが、{} 件のフォルダー リンクは含まれていません:\n{}\nアーカイブは不完全です。リンク先の内容は含まれていません。", pt: "O arquivo foi criado, mas {} link(s) de pasta ficaram de fora:\n{}\nO arquivo está incompleto: o conteúdo dos destinos dos links não foi incluído.", zh: "压缩包已创建，但 {} 个文件夹链接未包含在内：\n{}\n压缩包不完整：链接目标的内容未打包。", es: "El archivo se creó, pero {} vínculo(s) a carpetas quedaron fuera:\n{}\nEl archivo está incompleto: el contenido de los destinos no se incluyó.", de: "Das Archiv wurde erstellt, aber {} Ordnerverknüpfung(en) wurden ausgelassen:\n{}\nDas Archiv ist unvollständig: die Inhalte der Linkziele wurden nicht gepackt.", fr: "L’archive a été créée, mais {} lien(s) de dossier en ont été exclus :\n{}\nL’archive est incomplète : le contenu des cibles n’a pas été inclus.", tr: "Arşiv oluşturuldu, ancak {} klasör bağlantısı dışında bırakıldı:\n{}\nArşiv eksik: bağlantı hedeflerinin içeriği paketlenmedi.", tw: "壓縮檔已建立，但 {} 個資料夾連結未包含在內：\n{}\n壓縮檔不完整：連結目標的內容未打包。", uk: "Архів створено, але посилання на теки до нього не увійшли ({}):\n{}\nАрхів неповний: вміст цілей посилань не упаковано.", skipped_links.len(), link_list(&skipped_links))))
}

pub fn is_archive(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("7z"))
}

/// Unpacks each archive into a new folder named after it, next to it.
pub fn extract(h: isize, archives: Vec<PathBuf>, dir: PathBuf) -> bool {
    let what = tf!("Распаковка {}", "Extracting {}", ja: "{} を展開中", pt: "Extraindo {}", zh: "正在解压 {}", es: "Extrayendo {}", de: "{} wird entpackt", fr: "Extraction de {}", tr: "{} çıkarılıyor", tw: "正在解壓縮 {}", uk: "Розпакування {}", archives.iter().map(|a| a.file_name().unwrap_or_default().to_string_lossy()).collect::<Vec<_>>().join(", "));
    spawn(h, what, move |p| {
        p.total_files.store(archives.len() as u64, Relaxed);
        for a in &archives {
            if !p.wait() { return Ok(JobProduct::None); }
            p.set_current(a);
            let stem = a.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let out = free_name(&dir, &stem, true);
            let r = extract_with(a, &out, p);
            if r.is_err() && p.cancelled() {
                let _ = fs::remove_dir_all(&out); // the folder is the one just made for this archive
                return Ok(JobProduct::None);
            }
            r.map_err(|e| format!("{}: {e}", a.display()))?;
            p.files.fetch_add(1, Relaxed);
        }
        Ok(JobProduct::Invalidate)
    })
}

/// Takes the chosen things of a browsed archive out into `out`, a folder that does not exist yet.
pub fn extract_names(h: isize, archive: PathBuf, names: Vec<String>, out: PathBuf) -> bool {
    let what = tf!("Распаковка {}", "Extracting {}", ja: "{} を展開中", pt: "Extraindo {}", zh: "正在解压 {}", es: "Extrayendo {}", de: "{} wird entpackt", fr: "Extraction de {}", tr: "{} çıkarılıyor", tw: "正在解壓縮 {}", uk: "Розпакування {}", archive.file_name().unwrap_or_default().to_string_lossy());
    spawn(h, what, move |p| {
        p.set_current(&archive);
        let r = crate::zipx::extract_some_with(&archive, &names, &out, |t| _ = p.total_bytes.fetch_add(t, Relaxed), |n| { p.bytes.fetch_add(n, Relaxed); p.wait() });
        if r.is_err() && p.cancelled() {
            let _ = fs::remove_dir_all(&out); // made just now, for this
            return Ok(JobProduct::None);
        }
        r.map_err(|e| format!("{}: {e}", archive.display()))?;
        Ok(JobProduct::Invalidate)
    })
}

/// A 7z entry's data that stops when the job is cancelled (and waits while it is paused).
struct Stoppable<'a>(&'a mut dyn std::io::Read, &'a Progress);

impl std::io::Read for Stoppable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // not `Interrupted`: io::copy would just try again
        if !self.1.wait() { return Err(std::io::Error::other("cancelled")); }
        self.0.read(buf)
    }
}

/// Entry names that would land outside `out` are refused (zip-slip).
#[cfg(test)]
pub(super) fn extract_one(archive: &Path, out: &Path) -> Result<(), String> {
    extract_with(archive, out, &Progress::new(String::new()))
}

fn extract_with(archive: &Path, out: &Path, p: &Progress) -> Result<(), String> {
    if !p.wait() { return Err(t!("Отменено", "Cancelled", ja: "キャンセルされました", pt: "Cancelado", zh: "已取消", es: "Cancelado", de: "Abgebrochen", fr: "Annulé", tr: "İptal edildi", tw: "已取消", uk: "Скасовано").to_string()); }
    let is7z = archive.extension().is_some_and(|e| e.eq_ignore_ascii_case("7z"));
    if is7z {
        let r = sevenz_rust2::decompress_file_with_extract_fn(archive, out, |entry, data, path| {
            if !p.wait() { return Ok(false); }
            sevenz_rust2::default_entry_extract_fn(entry, &mut Stoppable(data, p), path)
        });
        if p.cancelled() { return Err("cancelled".into()); }
        return r.map_err(|e| e.to_string());
    }
    crate::zipx::extract(archive, out, |t| _ = p.total_bytes.fetch_add(t, Relaxed), |n| { p.bytes.fetch_add(n, Relaxed); p.wait() })
}
