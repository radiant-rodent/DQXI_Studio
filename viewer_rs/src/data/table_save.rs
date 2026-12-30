//! Saving a table that several pages may have open. Each page works on its own copy, read at different times, so a save
//! puts only what that page changed into the table the mod has now; what another page saved stays.

use dqxi_formats::paths::Shown;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A page's copy as it last reached the mod; `None` until its first save.
#[derive(Clone, Default)]
pub struct Saved(Arc<Mutex<Option<Vec<u8>>>>);

impl Saved {
    /// The page's copy `now` has something the mod does not. `opened`: the file as the page read it.
    pub fn misses(&self, opened: &[u8], now: &[u8]) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).as_deref().unwrap_or(opened) != now
    }
}

/// The bytes of the value at a position, and whether they may be a pointer (counted from the pointer itself).
pub type Cell = (Range<usize>, bool);

/// Turns the table in the mod (`None`: not in the mod yet) into the one to write.
type Merge = Box<dyn FnOnce(Option<&[u8]>) -> Result<Vec<u8>, String> + Send>;

/// The unsaved edits of a page's table, for the recovery file.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Rescue {
    pub rel: String,
    /// the file as the page read it
    #[serde(with = "hex")]
    pub opened: Vec<u8>,
    /// the page's copy as it last reached the mod
    #[serde(with = "hex")]
    pub last: Vec<u8>,
    #[serde(with = "hex")]
    pub now: Vec<u8>,
}

impl Rescue {
    /// `None` when the mod has everything.
    pub fn new(rel: &str, opened: &[u8], saved: &Saved, now: &[u8]) -> Option<Rescue> {
        let last = saved.0.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(|| opened.to_vec());
        (last != now).then(|| Rescue { rel: rel.into(), opened: opened.to_vec(), last, now: now.to_vec() })
    }

    /// The edits put into `cur`, the table as it is now.
    pub fn onto(&self, cur: &[u8], cell: impl Fn(usize) -> Cell) -> Result<Vec<u8>, String> {
        if cur == self.last {
            return Ok(self.now.clone());
        }
        if cur.get(0x20..0x28) != self.opened.get(0x20..0x28) || cur.len() < self.opened.len() {
            return Err("the table got more or fewer rows since".into());
        }
        apply(cur, self.opened.len(), &self.now, &changes(&self.opened, &self.last, &self.now, cell))
    }
}

mod hex {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
        let digit = |n: u8| char::from(b"0123456789abcdef"[n as usize]);
        s.serialize_str(&b.iter().flat_map(|b| [digit(b >> 4), digit(b & 15)]).collect::<String>())
    }

    pub fn deserialize<'d, D: Deserializer<'d>>(d: D) -> Result<Vec<u8>, D::Error> {
        let t = String::deserialize(d)?;
        let digit = |c: u8| (c as char).to_digit(16).map(|n| n as u8);
        t.as_bytes().chunks(2).map(|p| Some(digit(p[0])? << 4 | digit(*p.get(1)?)?)).collect::<Option<_>>().ok_or_else(|| D::Error::custom("not hex"))
    }
}

pub struct TableSave {
    pub rel: String,
    /// the page's own copy
    pub(crate) bytes: Vec<u8>,
    merge: Merge,
    saved: Saved,
}

impl TableSave {
    /// `opened`: the file as the page read it. `bytes`: its copy now: values changed in place, new texts and lists added
    /// at the end.
    pub fn new(rel: &str, opened: &[u8], bytes: &[u8], saved: &Saved, cell: impl Fn(usize) -> Cell) -> TableSave {
        let last = saved.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let changes = changes(opened, last.as_deref().unwrap_or(opened), bytes, cell);
        let (head, start, own) = (opened.get(0x20..0x28).map(<[u8]>::to_vec), opened.len(), bytes.to_vec());
        let merge = move |cur: Option<&[u8]>| match cur {
            // rows were added or removed since: positions no longer match (modfs refuses to drop added rows)
            Some(cur) if head.is_some() && cur.get(0x20..0x28) == head.as_deref() => apply(cur, start, &own, &changes),
            _ => Ok(own),
        };
        TableSave { rel: rel.into(), bytes: bytes.to_vec(), merge: Box::new(merge), saved: saved.clone() }
    }

    /// For pages that take the whole table apart; `merge` gets the table in the mod, if it has one.
    pub fn with(rel: &str, bytes: Vec<u8>, merge: impl FnOnce(Option<&[u8]>) -> Result<Vec<u8>, String> + Send + 'static) -> TableSave {
        TableSave { rel: rel.into(), bytes, merge: Box::new(merge), saved: Saved::default() }
    }

    /// `build/table_edits/<table>.bxon`: the edited table outside the pack.
    pub fn copy_path(&self, root: &Path) -> PathBuf {
        root.join("build").join("table_edits").join(&self.rel).with_extension("bxon")
    }

    /// Writes the page's copy there, so the edits are on disk even when the pack cannot be rebuilt.
    pub fn write_copy(&self, root: &Path) -> Result<(), String> {
        let out = self.copy_path(root);
        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.shown()))?;
        }
        std::fs::write(&out, &self.bytes).map_err(|e| format!("Cannot write {}: {e}", out.shown()))
    }

    /// Rebuilds the pack in `mod/romfs`; the copy becomes the table as it is in the mod.
    pub fn run(self, root: &Path) -> Result<String, String> {
        let out = self.copy_path(root);
        let merge = self.merge;
        let line = dqxi_formats::modfs::save_mod_with(root, &self.rel, None, |cur| {
            let table = merge(cur)?;
            std::fs::write(&out, &table).map_err(|e| format!("Cannot write {}: {e}", out.shown()))?;
            Ok(table)
        })?;
        *self.saved.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.bytes);
        Ok(line)
    }
}

/// Where the self-relative pointer at `at` leads.
fn target(bytes: &[u8], at: &Range<usize>) -> Option<usize> {
    let v = u32::from_le_bytes(bytes.get(at.clone())?.try_into().ok()?);
    at.start.checked_add(v as usize)
}

/// Values of `now` that differ from `last`, and whether each points into what the page added at the end.
fn changes(opened: &[u8], last: &[u8], now: &[u8], cell: impl Fn(usize) -> Cell) -> Vec<(Range<usize>, bool)> {
    let start = opened.len().min(last.len()).min(now.len());
    // an added text that was undone and replaced has the same pointer but another content
    let replaced = last[start..].iter().zip(&now[start..]).any(|(a, b)| a != b);
    let mut out = Vec::new();
    let mut i = 0;
    while i < start {
        if now[i] == last[i] && !(replaced && now[i] != opened[i]) {
            i += 1;
            continue;
        }
        let (at, pointer) = cell(i);
        let added = pointer && target(now, &at).is_some_and(|t| (start..now.len()).contains(&t));
        if now[i] != last[i] || added {
            i = at.end.max(i + 1);
            out.push((at, added));
        } else {
            i += 1;
        }
    }
    out
}

/// `cur` with the changes of a page whose copy `own` starts with `start` bytes of the file it read.
fn apply(cur: &[u8], start: usize, own: &[u8], changes: &[(Range<usize>, bool)]) -> Result<Vec<u8>, String> {
    let mut out = cur.to_vec();
    let mut moved = 0;
    if changes.iter().any(|c| c.1) {
        while out.len() % 4 != start % 4 {
            out.push(b'@');
        }
        moved = out.len().wrapping_sub(start);
        out.extend_from_slice(&own[start..]);
    }
    for (at, added) in changes {
        if at.end > cur.len() {
            return Err("the table in the mod has another layout; reopen the page and redo the change".into());
        }
        if *added {
            let v = u32::from_le_bytes(own[at.clone()].try_into().map_err(|_| "a pointer is cut off")?);
            out[at.clone()].copy_from_slice(&v.wrapping_add(moved as u32).to_le_bytes());
        } else {
            out[at.clone()].copy_from_slice(&own[at.clone()]);
        }
    }
    Ok(out)
}

/// The rows to write when a page changed `base` into `mine` while the mod has `cur`.
pub fn merge_rows<T: Clone>(base: &[T], mine: &[T], cur: &[T], merge: impl Fn(&T, &T, &T) -> T) -> Vec<T> {
    let mut out: Vec<T> = mine
        .iter()
        .enumerate()
        .map(|(i, m)| match (base.get(i), cur.get(i)) {
            (Some(b), Some(c)) => merge(b, m, c),
            _ => m.clone(),
        })
        .collect();
    // rows only the mod has, unless the page removed them
    if mine.len() >= base.len() {
        out.extend(cur.iter().skip(mine.len()).cloned());
    }
    out
}

/// `mine` where the page changed it, else what the mod has.
pub fn newer<T: PartialEq + Clone>(base: &T, mine: &T, cur: &T) -> T {
    if mine != base { mine.clone() } else { cur.clone() }
}
