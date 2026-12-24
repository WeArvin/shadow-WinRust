// rs-du [X:] [--top N] [--depth D] [--logical] [--json]
// rs-du [X:] --clean --ask       numbered list by risk, asks what to clean, waits for Enter at the end (used by the topbar menu)
// rs-du [X:] --clean [--apply [--all|--safe]]   list (or delete: default = green+yellow, --all = everything, --safe = green only)
// rs-du [X:] --restore | --purge   bring quarantined files back | empty the quarantine now (it also empties itself after 30 days)
#[macro_use]
extern crate winrust_common;
mod clean;
use winrust_common::mft::*;
// Reads the NTFS MFT (see mft.rs), sums sizes up the parent chain, prints the biggest folders and files. Needs admin (raw volume handle).
// shortcuts: attribute lists / extension records are ignored (very fragmented files are undercounted),
// folder index sizes are not counted; upgrade if numbers drift from Explorer.
use std::{collections::{HashMap, HashSet}, env, fs, io::Write, path::{Path, PathBuf}};

/// Bytes under `p`, not following symlinks/junctions.
fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(p) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_symlink() => 0,
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(_) => fs::symlink_metadata(e.path()).map_or(0, |m| m.len()),
            Err(_) => 0,
        })
        .sum()
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}


fn scan_args<'a>(args: impl IntoIterator<Item = &'a str>) -> Option<(char, usize, usize)> {
    let mut args = args.into_iter();
    let (mut drive, mut top, mut depth) = (None, None, None);
    while let Some(arg) = args.next() {
        match arg {
            "--top" | "--depth" => {
                let value = args.next()?.parse().ok()?;
                (if arg == "--top" { &mut top } else { &mut depth }).get_or_insert(value);
            }
            "--logical" | "--json" | "--clean" | "--apply" | "--ask" | "--all" | "--safe" | "--restore" | "--purge" => {}
            _ => match arg.as_bytes() {
                [c, b':'] | [c, b':', b'\\' | b'/'] if c.is_ascii_alphabetic() && drive.is_none() => drive = Some(c.to_ascii_uppercase() as char),
                _ => return None,
            },
        }
    }
    Some((drive.unwrap_or('C'), top.unwrap_or(20), depth.unwrap_or(2)))
}

fn main() {
    winrust_common::utf8_console();
    let a: Vec<String> = env::args().skip(1).collect();
    let flag = |f: &str| a.iter().any(|x| x == f);
    let Some((drive, top, depth)) = scan_args(a.iter().map(String::as_str)) else {
        eprintln!("rs-du [X:] [--top N] [--depth N] [--logical] [--json] [--clean [--apply | --ask] [--all | --safe] | --restore | --purge]");
        std::process::exit(2);
    };
    let (logical, json) = (flag("--logical"), flag("--json"));
    if flag("--restore") { return clean::restore(drive); }
    if flag("--purge") { return clean::purge(drive, true); }
    let t = std::time::Instant::now();
    let recs = scan(drive).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(1) });
    let tot = totals(&recs, logical);
    if flag("--clean") { clean::clean(&recs, &tot, drive, flag("--apply"), flag("--ask"), flag("--all"), flag("--safe")); return; }
    let mut dirs: Vec<(u32, u64)> = vec![];
    let mut files: Vec<(u32, u64)> = vec![];
    for (&id, &s) in &tot {
        match recs.get(&id) { Some(r) if r.dir && id != ROOT => dirs.push((id, s)), Some(_) if id != ROOT => files.push((id, s)), _ => {} }
    }
    dirs.retain(|&(id, _)| path_of(&recs, id, drive).1 <= depth);
    dirs.sort_by_key(|&(_, s)| std::cmp::Reverse(s));
    files.sort_by_key(|&(_, s)| std::cmp::Reverse(s));
    let rows = |v: &[(u32, u64)]| -> Vec<(String, u64)> { v.iter().take(top).map(|&(id, s)| (path_of(&recs, id, drive).0, s)).collect() };
    let (d, f) = (rows(&dirs), rows(&files));
    if json {
        let j = |v: &[(String, u64)]| v.iter().map(|(p, s)| format!("{{\"path\":\"{}\",\"bytes\":{s}}}", json_escape(p))).collect::<Vec<_>>().join(",");
        println!("{{\"drive\":\"{drive}\",\"folders\":[{}],\"files\":[{}]}}", j(&d), j(&f));
    } else {
        println!("{}", tf!("{drive}: записей {0}, всего {1} ({2}), {3:.2} с", "{drive}: {0} records, {1} total ({2}), {3:.2}s", ja: "{drive}: {0} レコード、合計 {1} ({2})、{3:.2} 秒", pt: "{drive}: {0} registros, {1} no total ({2}), {3:.2}s", zh: "{drive}: {0} 条记录，共 {1}（{2}），{3:.2} 秒", es: "{drive}: {0} registros, {1} en total ({2}), {3:.2}s", de: "{drive}: {0} Einträge, {1} gesamt ({2}), {3:.2} s", fr: "{drive} : {0} enregistrements, {1} au total ({2}), {3 :.2}s", tr: "{drive}: {0} kayıt, toplam {1} ({2}), {3:.2} sn", tw: "{drive}: {0} 筆記錄，總計 {1}（{2}），{3:.2} 秒", uk: "{drive}: записів {0}, усього {1} ({2}), {3:.2} с", recs.len(), human(tot.get(&ROOT).copied().unwrap_or(0)), if logical { t!("логический", "logical", ja: "論理", pt: "lógico", zh: "逻辑大小", es: "lógico", de: "logisch", fr: "logique", tr: "mantıksal", tw: "邏輯大小", uk: "логічний") } else { t!("на диске", "on disk", ja: "ディスク上", pt: "no disco", zh: "占用空间", es: "en disco", de: "auf dem Datenträger", fr: "sur le disque", tr: "diskte", tw: "磁碟佔用", uk: "на диску") }, t.elapsed().as_secs_f32()));
        println!("{}", tf!("\nПапки (глубина <= {depth}):", "\nFolders (depth <= {depth}):", ja: "\nフォルダー (深さ <= {depth}):", pt: "\nPastas (profundidade <= {depth}):", zh: "\n文件夹（深度 <= {depth}）：", es: "\nCarpetas (profundidad <= {depth}):", de: "\nOrdner (Tiefe <= {depth}):", fr: "\nDossiers (profondeur <= {depth}) :", tr: "\nKlasörler (derinlik <= {depth}):", tw: "\n資料夾（深度 <= {depth}）：", uk: "\nТеки (глибина <= {depth}):"));
        for (p, s) in &d { println!("{:>10}  {p}", human(*s)); }
        println!("{}", t!("\nФайлы:", "\nFiles:", ja: "\nファイル:", pt: "\nArquivos:", zh: "\n文件：", es: "\nArchivos:", de: "\nDateien:", fr: "\nFichiers :", tr: "\nDosyalar:", tw: "\n檔案：", uk: "\nФайли:"));
        for (p, s) in &f { println!("{:>10}  {p}", human(*s)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_volume_never_falls_back_to_c() {
        assert_eq!(scan_args(["--json"]), Some(('C', 20, 2)));
        for target in ["d:", r"D:\", "d:/"] {
            assert_eq!(scan_args(["--top", "7", target, "--depth", "0", "--json"]), Some(('D', 7, 0)));
        }
        for target in [r"D:\folder", "1:", "D", r"\\server\share", ""] {
            assert_eq!(scan_args([target]), None);
        }
        assert_eq!(scan_args(["C:", "D:"]), None);
        assert_eq!(scan_args(["--depth", r"D:\"]), None);
    }

    fn record() -> Vec<u8> {
        let mut b = vec![0u8; 1024];
        b[..4].copy_from_slice(b"FILE");
        b[4] = 0x30; b[6] = 3; // usa at 0x30, 3 entries
        b[0x30] = 1; // seq
        b[510] = 1; b[1022] = 1;
        b[0x14] = 0x38; b[0x16] = 1; // first attr, in use
        let mut o = 0x38;
        // $FILE_NAME resident: parent=5, name "ab", Win32
        b[o..o + 4].copy_from_slice(&0x30u32.to_le_bytes());
        b[o + 4] = 0x70; b[o + 0x10..o + 0x14].copy_from_slice(&(0x42u32 + 2 * 2).to_le_bytes()); b[o + 0x14] = 0x18;
        let c = o + 0x18;
        b[c] = 5; b[c + 0x40] = 2; b[c + 0x41] = 1;
        b[c + 0x42..c + 0x46].copy_from_slice(&[b'a', 0, b'b', 0]);
        o += 0x70;
        // $DATA non-resident: alloc 8192, real 5000
        b[o..o + 4].copy_from_slice(&0x80u32.to_le_bytes());
        b[o + 4] = 0x48; b[o + 8] = 1;
        b[o + 0x28..o + 0x30].copy_from_slice(&8192u64.to_le_bytes());
        b[o + 0x30..o + 0x38].copy_from_slice(&5000u64.to_le_bytes());
        o += 0x48;
        b[o..o + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        b[0x18] = (o + 8) as u8; b[0x19] = ((o + 8) >> 8) as u8;
        b
    }

    #[test]
    fn parses_name_parent_sizes() {
        let (_, r) = parse(&mut record()).unwrap();
        assert_eq!((r.name.as_str(), r.parent, r.dir, r.alloc, r.logical), ("ab", 5, false, 8192, 5000));
    }

    #[test]
    fn torn_or_unused_records_are_rejected() {
        let mut b = record();
        b[510] = 9;
        assert!(parse(&mut b).is_none());
        let mut b = record();
        b[0x16] = 0;
        assert!(parse(&mut b).is_none());
    }

    #[test]
    fn wipe_empties_dir_but_keeps_it() {
        // under the checkout, not %TEMP%: a junction anywhere above the temp folder makes the
        // wipe guard refuse the whole tree, which is the guard working, not a test failure
        let d = env::current_dir().unwrap().join(format!("rs-du-test-wipe-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::write(d.join("a/b/f"), [0u8; 100]).unwrap();
        fs::write(d.join("g"), [0u8; 50]).unwrap();
        assert_eq!(dir_size(&d), 150);
        let cutoff = std::time::SystemTime::now();
        // NTFS stamps from the clock tick, which can lag now(): wait past one tick so the
        // fresh file's timestamp is really after the cutoff
        std::thread::sleep(std::time::Duration::from_millis(100));
        fs::write(d.join("fresh"), [0u8; 5]).unwrap(); // written after the scan: must survive (A3-03)
        clean::wipe(&d, cutoff, 0);
        assert!(d.is_dir() && dir_size(&d) == 5 && d.join("fresh").exists(), "{}", d.display());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn decodes_data_runs_with_negative_offsets() {
        let mut b = vec![0u8; 256];
        b[0x14] = 0x38;
        b[0x38..0x3C].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x3C] = 0x48; b[0x40] = 1; b[0x58] = 0x40; // $DATA, non-resident, runlist at +0x40
        b[0x78..0x7F].copy_from_slice(&[0x21, 0x18, 0x34, 0x12, 0x11, 0x08, 0xFE]);
        assert_eq!(data_runs(&b).unwrap(), vec![(0x1234, 24), (0x1232, 8)]);
    }
}
