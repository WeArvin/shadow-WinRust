use crate::*;

/// Compact file index. A file's slot is its MFT record number (the low 48 bits of the FRN; the sequence
/// number is dropped), so lookup is a plain Vec index. Names live in one byte arena instead of one
/// String each. ~12 bytes per slot + the name bytes, about a third of a HashMap<u64, (u64, String)>.
/// A hard-linked file has several names in several folders (A3-12): the first name takes the slot,
/// every extra name is a `Link` row, so each link is searchable under its own path.
#[derive(Clone, Copy, Default)]
#[repr(C, packed(2))] // 10 bytes, not 12: ~3 MB less per 1.6 M slots (the snapshot file keeps its 12-byte slots)
pub(crate) struct Ent {
    pub(crate) parent: u32, // parent's record number
    pub(crate) off: u32,    // name offset in the arena
    pub(crate) len: u16,    // name length in bytes; 0 = slot unused
}

const _: () = assert!(size_of::<Ent>() == 10);

/// One extra hard-link name of a record whose first name sits in `ents[rec]`.
#[derive(Clone, Copy)]
pub(crate) struct Link {
    pub(crate) rec: u32,
    pub(crate) parent: u32,
    pub(crate) off: u32,
    pub(crate) len: u16,
}

#[derive(Default)]
pub(crate) struct Index {
    pub(crate) ents: Vec<Ent>,
    pub(crate) links: Vec<Link>,
    pub(crate) arena: Vec<u8>,
    live: usize, // live names: primary slots plus links
    pub(crate) garbage: usize, // arena bytes owned by deleted/renamed entries
}

pub(crate) const MAGIC: &[u8; 8] = b"RSIDX002"; // v2 carries hard-link names; a v1 snapshot is rebuilt, not trusted
pub(crate) const REC_MASK: u64 = (1 << 48) - 1;
pub(crate) const MAX_REC: usize = 1 << 28; // ignore absurd record numbers rather than allocating for them

impl Index {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn len(&self) -> usize {
        self.live
    }

    fn push_name(&mut self, name: &str) -> (u32, u16) {
        if self.arena.capacity() - self.arena.len() < name.len() {
            self.arena.reserve_exact(1 << 20);
        }
        let off = self.arena.len() as u32;
        self.arena.extend_from_slice(name.as_bytes());
        (off, name.len() as u16)
    }

    fn maybe_compact(&mut self) {
        // a dead name is kept until it is an eighth of the arena (was a third: ~4 MB held for nothing on a busy disk)
        if self.garbage > (2 << 20) && self.garbage * 8 > self.arena.len() {
            self.compact();
        }
    }

    /// Add one name of a record. A second, different (parent, name) is another hard link, not a rename:
    /// renames arrive as an old-name removal plus this insert (see the journal tail).
    pub(crate) fn insert(&mut self, frn: u64, parent: u64, name: &str) {
        let rec = (frn & REC_MASK) as usize;
        let parent = (parent & REC_MASK) as u32;
        if rec >= MAX_REC || name.is_empty() || name.len() > u16::MAX as usize {
            return;
        }
        if rec >= self.ents.len() {
            // grow in fixed chunks: after shrink() a doubling Vec would double the whole index
            if rec >= self.ents.capacity() {
                self.ents.reserve_exact(rec + 1 - self.ents.len() + (1 << 16));
            }
            self.ents.resize(rec + 1, Ent::default());
        }
        let slot = self.ents[rec];
        if slot.len > 0 {
            if slot.parent == parent && self.name(&slot) == name {
                return; // already the primary name
            }
            if self.links.iter().any(|l| l.rec as usize == rec && l.parent == parent && self.link_name(l) == name) {
                return; // already a known link
            }
            let (off, len) = self.push_name(name);
            self.links.push(Link { rec: rec as u32, parent, off, len });
        } else {
            let (off, len) = self.push_name(name);
            self.ents[rec] = Ent { parent, off, len };
        }
        self.live += 1;
        self.maybe_compact();
    }

    /// Drop every name of a record (the file itself is gone).
    pub(crate) fn remove(&mut self, frn: u64) {
        let rec = (frn & REC_MASK) as usize;
        if let Some(e) = self.ents.get_mut(rec) {
            if e.len > 0 {
                self.garbage += e.len as usize;
                e.len = 0;
                self.live -= 1;
            }
        }
        let dropped: Vec<usize> = self.links.iter().filter(|l| l.rec as usize == rec).map(|l| l.len as usize).collect();
        self.garbage += dropped.iter().sum::<usize>();
        self.live -= dropped.len();
        self.links.retain(|l| l.rec as usize != rec);
    }

    /// Drop one name of a record: a deleted or renamed-away link. Other links stay searchable,
    /// and a surviving link is promoted into the slot when the primary name goes.
    pub(crate) fn remove_name(&mut self, frn: u64, parent: u64, name: &str) {
        let rec = (frn & REC_MASK) as usize;
        let parent = (parent & REC_MASK) as u32;
        if let Some(i) = self.links.iter().position(|l| l.rec as usize == rec && l.parent == parent && self.link_name(l) == name) {
            self.garbage += self.links[i].len as usize;
            self.links.swap_remove(i);
            self.live -= 1;
            return;
        }
        let Some(slot) = self.ents.get(rec).copied() else { return };
        if slot.len == 0 || slot.parent != parent || self.name(&slot) != name {
            return;
        }
        self.garbage += slot.len as usize;
        self.live -= 1;
        match self.links.iter().position(|l| l.rec as usize == rec) {
            Some(i) => {
                let l = self.links.swap_remove(i);
                self.ents[rec] = Ent { parent: l.parent, off: l.off, len: l.len };
            }
            None => self.ents[rec].len = 0,
        }
    }

    /// Make a record's names exactly `names` (reconcile after a hard-link change, where the journal
    /// alone does not say whether a link was added or removed).
    pub(crate) fn set_names(&mut self, frn: u64, names: &[(u32, String)]) {
        self.remove(frn);
        for (parent, name) in names {
            self.insert(frn, u64::from(*parent), name);
        }
    }

    pub(crate) fn name(&self, e: &Ent) -> &str {
        // SAFETY: the arena only ever receives bytes of a &str, and (off, len) always span one whole name.
        unsafe { std::str::from_utf8_unchecked(&self.arena[e.off as usize..e.off as usize + e.len as usize]) }
    }

    fn link_name(&self, l: &Link) -> &str {
        // SAFETY: same arena invariant as `name`.
        unsafe { std::str::from_utf8_unchecked(&self.arena[l.off as usize..l.off as usize + l.len as usize]) }
    }

    /// (parent record, name) of a live record's primary name.
    pub(crate) fn get(&self, rec: u32) -> Option<(u32, &str)> {
        self.ents.get(rec as usize).filter(|e| e.len > 0).map(|e| (e.parent, self.name(e)))
    }

    /// `f(record number, parent record, name)` over every live name, links included, split across
    /// all cores for the slots; results keep record order, link rows follow in insertion order.
    pub(crate) fn par_filter_map<T: Send>(&self, f: impl Fn(u32, u32, &str) -> Option<T> + Sync) -> Vec<T> {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
        let chunk = self.ents.len().div_ceil(threads).max(1);
        let mut out: Vec<T> = std::thread::scope(|s| {
            let f = &f;
            let jobs: Vec<_> = self
                .ents
                .chunks(chunk)
                .enumerate()
                .map(|(ci, c)| {
                    s.spawn(move || {
                        let live = c.iter().enumerate().filter(|(_, e)| e.len > 0);
                        live.filter_map(|(i, e)| f((ci * chunk + i) as u32, e.parent, self.name(e))).collect::<Vec<T>>()
                    })
                })
                .collect();
            jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
        });
        out.extend(self.links.iter().filter_map(|l| f(l.rec, l.parent, self.link_name(l))));
        out
    }

    pub(crate) fn compact(&mut self) {
        let mut arena = Vec::with_capacity(self.arena.len() - self.garbage);
        for e in self.ents.iter_mut().filter(|e| e.len > 0) {
            let s = e.off as usize;
            let off = arena.len() as u32;
            arena.extend_from_slice(&self.arena[s..s + e.len as usize]);
            e.off = off;
        }
        for l in self.links.iter_mut() {
            let s = l.off as usize;
            let off = arena.len() as u32;
            arena.extend_from_slice(&self.arena[s..s + l.len as usize]);
            l.off = off;
        }
        self.arena = arena;
        self.garbage = 0;
    }

    /// Snapshot file: header, then the slots, then the link rows, then the name arena.
    /// `jid`/`usn` = the journal position the snapshot is consistent with, so a later run can
    /// replay only what changed since.
    pub(crate) fn write_to(&self, w: &mut impl Write, jid: u64, usn: i64) -> io::Result<()> {
        w.write_all(MAGIC)?;
        for v in [jid, usn as u64, self.ents.len() as u64, self.arena.len() as u64, self.live as u64, self.links.len() as u64] {
            w.write_all(&v.to_le_bytes())?;
        }
        for e in &self.ents {
            w.write_all(&e.parent.to_le_bytes())?;
            w.write_all(&e.off.to_le_bytes())?;
            w.write_all(&e.len.to_le_bytes())?;
            w.write_all(&[0, 0])?;
        }
        for l in &self.links {
            w.write_all(&l.rec.to_le_bytes())?;
            w.write_all(&l.parent.to_le_bytes())?;
            w.write_all(&l.off.to_le_bytes())?;
            w.write_all(&l.len.to_le_bytes())?;
            w.write_all(&[0, 0])?;
        }
        w.write_all(&self.arena)
    }

    /// Inverse of write_to. None for anything that is not a fully consistent snapshot: the arena is read
    /// back through `from_utf8_unchecked`, so every live name is re-validated here.
    pub(crate) fn read_from(b: &[u8]) -> Option<(Index, u64, i64)> {
        const HEADER: usize = 8 + 6 * 8;
        if b.len() < HEADER || &b[..8] != MAGIC {
            return None;
        }
        let num = |i: usize| u64::from_le_bytes(b[8 + i * 8..16 + i * 8].try_into().unwrap());
        let (jid, usn, n_ents, arena_len, live, n_links) =
            (num(0), num(1) as i64, num(2) as usize, num(3) as usize, num(4) as usize, num(5) as usize);
        if n_ents > MAX_REC || n_links > MAX_REC || b.len() != HEADER + n_ents * 12 + n_links * 16 + arena_len {
            return None;
        }
        let arena = b[HEADER + n_ents * 12 + n_links * 16..].to_vec();
        let (mut ents, mut seen, mut used) = (Vec::with_capacity(n_ents), 0usize, 0usize);
        for c in b[HEADER..HEADER + n_ents * 12].as_chunks::<12>().0 {
            let e = Ent { parent: u32::from_le_bytes(c[0..4].try_into().unwrap()), off: u32::from_le_bytes(c[4..8].try_into().unwrap()), len: u16::from_le_bytes(c[8..10].try_into().unwrap()) };
            if e.len > 0 {
                let name = arena.get(e.off as usize..e.off as usize + e.len as usize)?;
                std::str::from_utf8(name).ok()?;
                seen += 1;
                used += e.len as usize;
            }
            ents.push(e);
        }
        let mut links = Vec::with_capacity(n_links);
        for c in b[HEADER + n_ents * 12..HEADER + n_ents * 12 + n_links * 16].as_chunks::<16>().0 {
            let l = Link {
                rec: u32::from_le_bytes(c[0..4].try_into().unwrap()),
                parent: u32::from_le_bytes(c[4..8].try_into().unwrap()),
                off: u32::from_le_bytes(c[8..12].try_into().unwrap()),
                len: u16::from_le_bytes(c[12..14].try_into().unwrap()),
            };
            if l.len == 0 || l.rec as usize >= MAX_REC {
                return None;
            }
            let name = arena.get(l.off as usize..l.off as usize + l.len as usize)?;
            std::str::from_utf8(name).ok()?;
            seen += 1;
            used += l.len as usize;
            links.push(l);
        }
        (seen == live).then(|| (Index { ents, links, arena, live, garbage: arena_len.saturating_sub(used) }, jid, usn))
    }

    /// Drop the slack left by growth; call once after the initial scan.
    pub(crate) fn shrink(&mut self) {
        self.compact();
        self.ents.shrink_to_fit();
        self.links.shrink_to_fit();
        self.arena.shrink_to_fit();
    }
}
