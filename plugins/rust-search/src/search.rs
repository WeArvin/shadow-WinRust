use crate::*;

pub(crate) const SHOW: usize = 100;

#[cfg(test)]
pub(crate) fn full_path(idx: &Index, drive: char, rec: u32) -> String {
    match idx.get(rec) {
        Some((parent, name)) => full_path_from(idx, drive, parent, name),
        None => format!("{drive}:\\"),
    }
}

/// Path of one specific name of a record: a hard link lives in its own folder (A3-12).
pub(crate) fn full_path_from(idx: &Index, drive: char, mut parent: u32, name: &str) -> String {
    let mut parts = vec![name];
    // depth cap guards against cycles in a corrupt index
    while let Some((up, up_name)) = idx.get(parent) {
        parts.push(up_name);
        parent = up;
        if parts.len() > 256 {
            break;
        }
    }
    parts.reverse();
    format!("{drive}:\\{}", parts.join("\\"))
}

/// Case-insensitive `name.contains(t)` for an already-lowercase `t`. Names are scanned millions of times
/// per query, so the ASCII case (nearly all names) must not allocate.
pub(crate) fn contains_ci(name: &str, t: &str) -> bool {
    if name.is_ascii() {
        // Lowercasing an ASCII name cannot introduce a non-ASCII term.
        if !t.is_ascii() { return false; }
        let (h, n) = (name.as_bytes(), t.as_bytes());
        if n.is_empty() {
            return true;
        }
        if n.len() > h.len() {
            return false;
        }
        // hand-rolled: the first-byte test rejects almost every position without a call
        'at: for i in 0..=h.len() - n.len() {
            if h[i].to_ascii_lowercase() != n[0] {
                continue;
            }
            for j in 1..n.len() {
                if h[i + j].to_ascii_lowercase() != n[j] {
                    continue 'at;
                }
            }
            return true;
        }
        false
    } else {
        name.to_lowercase().contains(t)
    }
}

/// A record the user's exclusions hide: its path's names are compared on the way up to the root, no String is built.
#[cfg(test)]
pub(crate) fn excluded(idx: &Index, drive: char, rec: u32, rules: &[Exclude]) -> bool {
    match idx.get(rec) {
        Some((parent, name)) => excluded_from(idx, drive, parent, name, rules),
        None => false,
    }
}

/// Exclusion check for one specific name of a record, under its own folder (A3-12).
pub(crate) fn excluded_from(idx: &Index, drive: char, mut parent: u32, name: &str, rules: &[Exclude]) -> bool {
    let mut names = Vec::with_capacity(16);
    names.push(name);
    while let Some((up, up_name)) = idx.get(parent) {
        names.push(up_name);
        parent = up;
        if names.len() > 256 {
            break;
        }
    }
    names.reverse();
    rules.iter().any(|r| r.hides(drive, &names))
}

/// A leading `*` anchors a nonempty suffix to the end of the file name; plain terms match anywhere.
pub(crate) fn term_matches(name: &str, t: &str) -> bool {
    match t.strip_prefix('*').filter(|e| !e.is_empty()) {
        Some(e) if !e.is_ascii() => !name.is_ascii() && name.to_lowercase().ends_with(e),
        Some(e) => name.len() >= e.len() && name.as_bytes()[name.len() - e.len()..].eq_ignore_ascii_case(e.as_bytes()),
        None => contains_ci(name, t),
    }
}

/// Ranked paths (exact name, then name starts with first term, then the rest; shorter names first) and total hit count.
/// Paths under `rules` (the user's search-exclude.txt) are not hits at all, so they cannot fill the 100 rows.
pub(crate) fn query(idx: &Index, drive: char, terms: &[String], rules: &[Exclude]) -> (Vec<String>, usize) {
    query_page(idx, drive, terms, rules, 0)
}

/// Rank one fixed-size candidate block at a time. The record number breaks ties, so a stable index
/// gives disjoint pages even when the parallel scan returns the same candidates in a different order.
pub(crate) fn query_page(idx: &Index, drive: char, terms: &[String], rules: &[Exclude], offset: usize) -> (Vec<String>, usize) {
    // Launchable entries are candidates first so a name-length cut cannot drop them behind data files or folders.
    // a hit carries its own parent and name: hard links of one record are separate paths (A3-12)
    let mut hits: Vec<(u8, u8, usize, u32, u32, String)> = idx.par_filter_map(|rec, parent, n| {
        if !terms.iter().all(|t| term_matches(n, t)) || (!rules.is_empty() && excluded_from(idx, drive, parent, n, rules)) {
            return None;
        }
        let lower = n.to_lowercase(); // only for the few hits
        let stem = strip_app_ext(&lower);
        let rank = if stem == terms[0] || lower == terms[0] { 0 } else if lower.starts_with(&terms[0]) { 1 } else { 2 };
        Some((!is_launchable_ext(&lower) as u8, rank, stem.len(), rec, parent, n.to_string()))
    });
    let total = hits.len();
    if offset >= total { return (Vec::new(), total); }
    // Preserve the original first 1,000 candidates and their ordering. Deep pages need only
    // one more partition, never the full paths of all earlier matches.
    const CAND: usize = 10 * SHOW;
    let start = offset / CAND * CAND;
    if start != 0 { hits.select_nth_unstable(start); }
    let block = &mut hits[start..];
    if block.len() > CAND { block.select_nth_unstable(CAND - 1); }
    // Ties: OS component stores (WinSxS, WindowsApps) last, then shorter paths first.
    let mut paths: Vec<(u8, u8, u8, usize, String)> = block.iter().take(CAND)
        .map(|(_, rank, _, _, parent, name)| {
            let rank = *rank;
            let p = full_path_from(idx, drive, *parent, name);
            let l = p.to_lowercase();
            let tier = path_tier(&l);
            let junk = JUNK.iter().any(|j| l.contains(j)) as u8;
            (tier, rank, junk, p.len(), p)
        })
        .collect();
    paths.sort_unstable();
    (paths.into_iter().skip(offset - start).take(SHOW).map(|t| t.4).collect(), total)
}

pub(crate) const JUNK: [&str; 2] = ["\\winsxs\\", "\\windowsapps\\"];

pub(crate) fn render(idx: &Index, drive: char, terms: &[String], rules: &[Exclude]) -> String {
    // A colon cannot occur in a Windows file name. Keep the existing line protocol and exclusions.
    let (offset, terms) = match terms.first().and_then(|t| t.strip_prefix("page:")) {
        Some(n) => {
            let Some(offset) = n.parse::<usize>().ok().and_then(|p| p.checked_sub(1)).and_then(|p| p.checked_mul(SHOW))
                else { return String::new() };
            (offset, &terms[1..])
        }
        None => (0, terms),
    };
    if terms.is_empty() { return String::new(); }
    let (paths, total) = query_page(idx, drive, terms, rules, offset);
    let mut out = paths.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    let remaining = total.saturating_sub(offset + paths.len());
    if remaining > 0 {
        out += &format!("... {remaining} more (page:{})\n", offset / SHOW + 2);
    }
    out
}

/// The reply to a content search's request `\u{2}folder\u{2}ext,ext`: every file under the folder with one of those
/// extensions. Names only: the client reads them with its own rights.
pub(crate) fn list_files(idx: &Index, drive: char, request: &str, rules: &[Exclude]) -> String {
    let (folder, exts) = request.split_once(LIST).unwrap_or((request, ""));
    let folder = format!("{}\\", folder.trim_end_matches('\\').to_lowercase());
    let exts: Vec<&str> = exts.split(',').collect();
    let paths = idx.par_filter_map(|_rec, parent, n| {
        let (_, ext) = n.rsplit_once('.')?;
        if !exts.iter().any(|e| ext.eq_ignore_ascii_case(e)) || excluded_from(idx, drive, parent, n, rules) {
            return None;
        }
        let p = full_path_from(idx, drive, parent, n);
        p.to_lowercase().starts_with(&folder).then_some(p)
    });
    format!("{LIST}ok\n{}", paths.join("\n"))
}

