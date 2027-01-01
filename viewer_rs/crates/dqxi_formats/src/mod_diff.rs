//! What the mod changes in code, line by line: the functions of the program as assembly, scripts as readable source.
//! "Before" is the game version the mod is made on, not the retail game, so a translation's own patches are not in it.

use crate::paths::Shown;
use std::collections::BTreeMap;
use std::path::Path;

use crate::code_edit;
use crate::game_version as gv;
use crate::pack::Pack;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Same,
    Gone,
    New,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub mark: Mark,
    /// address, or number of the line in the new text (in the old one when it is gone)
    pub at: String,
    /// the same in the old text, for a line both have
    pub was_at: String,
    pub text: String,
}

/// One changed function or script with all of its lines.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    pub name: String,
    /// first address and size of a function
    pub place: Option<(u32, usize)>,
    /// `place` is a function, not just data
    pub function: bool,
    /// the mod added it
    pub added: bool,
    /// the game's function in whose space an added one stands
    pub instead_of: Option<String>,
    pub lines: Vec<Line>,
    pub gone: usize,
    pub new: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Line(usize),
    /// so many unchanged lines are left out
    Gap(usize),
}

impl Diff {
    fn new(name: String, place: Option<(u32, usize)>, lines: Vec<Line>) -> Diff {
        let count = |m| lines.iter().filter(|l| l.mark == m).count();
        Diff { gone: count(Mark::Gone), new: count(Mark::New), name, place, function: false, added: false, instead_of: None, lines }
    }

    /// The changed lines with `around` unchanged ones before and after them.
    pub fn rows(&self, around: usize) -> Vec<Row> {
        let n = self.lines.len();
        let mut keep = vec![false; n];
        for (i, _) in self.lines.iter().enumerate().filter(|(_, l)| l.mark != Mark::Same) {
            keep[i.saturating_sub(around)..(i.saturating_add(around).saturating_add(1)).min(n)].fill(true);
        }
        let mut out = Vec::new();
        for (i, k) in keep.into_iter().enumerate() {
            match out.last_mut() {
                _ if k => out.push(Row::Line(i)),
                Some(Row::Gap(g)) => *g += 1,
                _ => out.push(Row::Gap(1)),
            }
        }
        out
    }

    /// The way `git diff` writes it.
    pub fn text(&self, rows: &[Row]) -> String {
        let mut out = format!("--- {0}\n+++ {0}\n", self.name);
        for r in rows {
            out += &match r {
                Row::Gap(n) => format!("@@ {n} unchanged @@\n"),
                Row::Line(i) => {
                    let l = &self.lines[*i];
                    let sign = match l.mark {
                        Mark::Same => ' ',
                        Mark::Gone => '-',
                        Mark::New => '+',
                    };
                    // the number of a line would keep others from using it as a patch
                    if self.place.is_some() { format!("{sign}{}  {}\n", l.at, l.text) } else { format!("{sign}{}\n", l.text) }
                }
            };
        }
        out
    }
}

struct Func {
    address: u32,
    size: usize,
    name: String,
    mode: String,
    /// only the mod has it
    new: bool,
    /// the function that was here
    instead_of: Option<String>,
}

/// "bl #0x104dc0" -> "bl #0x104dc0  ; Gfx_PresentFrame"
fn with_target(insn: &str, funcs: &[Func], own: u32) -> String {
    let name = || {
        let (op, to) = insn.split_once(' ')?;
        let to = u32::from_str_radix(to.trim().strip_prefix("#0x").filter(|_| op.starts_with('b'))?, 16).ok()?;
        let f = &funcs[funcs.partition_point(|f| f.address <= to).checked_sub(1)?];
        let inside = to < f.address + f.size as u32 && f.address != own;
        inside.then(|| if to == f.address { f.name.clone() } else { format!("in {}", f.name) })
    };
    name().map_or_else(|| insn.to_string(), |n| format!("{insn}  ; {n}"))
}

/// Address -> instruction, from lines like "00104DC0  f84f2de9  push {r3, lr}".
fn by_address(list: Vec<String>, funcs: &[Func], own: u32) -> BTreeMap<u32, (String, String)> {
    let one = |l: String| {
        let at = u32::from_str_radix(l.get(..8)?, 16).ok()?;
        let (bytes, insn) = l.get(10..)?.split_once(' ')?;
        Some((at, (bytes.to_string(), with_target(insn.trim(), funcs, own))))
    };
    list.into_iter().filter_map(one).collect()
}

fn words(code: &[u8], from: usize, to: usize) -> BTreeMap<u32, (String, String)> {
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    (from..to).step_by(4).map(|i| {
        let b = &code[i..(i + 4).min(code.len())];
        let value = b.iter().rev().fold(0u32, |v, b| v << 8 | *b as u32);
        (gv::BASE + i as u32, (hex(b), format!(".word 0x{value:08X}")))
    }).collect()
}

/// The functions of the game, to show single instructions of them.
pub struct Places(Vec<Func>);

impl Places {
    pub fn load(root: &Path) -> Places {
        let mut all: Vec<Func> = gv::functions(root)
            .into_iter()
            .map(|f| Func { address: f.address, size: f.size.max(4) as usize, name: f.name, mode: f.mode, new: false, instead_of: None })
            .collect();
        all.sort_by_key(|f| f.address);
        Places(all)
    }

    /// The function at this address.
    pub fn at(&self, address: u32) -> Option<usize> {
        let i = self.0.partition_point(|f| f.address <= address).checked_sub(1)?;
        (address < self.0[i].address + self.0[i].size as u32).then_some(i)
    }

    pub fn name(&self, i: usize) -> &str {
        &self.0[i].name
    }

    /// First address, size and whether the instructions are short, in order.
    pub(crate) fn all(&self) -> impl Iterator<Item = (u32, u32, bool)> + '_ {
        self.0.iter().map(|f| (f.address, f.size as u32, f.mode == "thumb"))
    }

    /// First address and size.
    pub fn place(&self, i: usize) -> (u32, u32) {
        (self.0[i].address, self.0[i].size as u32)
    }

    pub fn is_thumb(&self, i: usize) -> bool {
        self.0[i].mode == "thumb"
    }

    /// Address of a word -> what it says, for a function, or for `from..to` (positions in the code) outside of one.
    pub fn text(&self, code: &[u8], function: Option<usize>, from: usize, to: usize) -> BTreeMap<u32, String> {
        let list = match function.map(|i| &self.0[i]) {
            Some(f) => gv::disasm_range(code, f.address, f.size, &f.mode).map(|l| by_address(l, &self.0, f.address)).unwrap_or_default(),
            None => words(code, from.min(code.len()), to.min(code.len())),
        };
        let mut out: BTreeMap<u32, String> = BTreeMap::new();
        for (at, (_, text)) in list {
            // two short instructions fit into one word
            out.entry(at & !3).and_modify(|t| *t = format!("{t}; {text}")).or_insert(text);
        }
        out
    }
}

/// Code does not move when it is changed, so lines belong together by their address.
fn compare(name: String, place: (u32, usize), was: BTreeMap<u32, (String, String)>, now: BTreeMap<u32, (String, String)>) -> Diff {
    let mut all: Vec<u32> = was.keys().chain(now.keys()).copied().collect();
    all.sort_unstable();
    all.dedup();
    let mut lines = Vec::new();
    let mut new: Vec<Line> = Vec::new();
    let line = |mark, at: u32, l: &(String, String)| Line { mark, at: format!("{at:08X}"), was_at: format!("{at:08X}"), text: format!("{:<8}  {}", l.0, l.1) };
    for at in all {
        let (a, b) = (was.get(&at), now.get(&at));
        match (a, b) {
            (Some(a), Some(b)) if a.0 == b.0 => {
                lines.append(&mut new);
                lines.push(line(Mark::Same, at, b));
            }
            _ => {
                lines.extend(a.map(|l| line(Mark::Gone, at, l)));
                new.extend(b.map(|l| line(Mark::New, at, l)));
            }
        }
    }
    lines.append(&mut new);
    Diff::new(name, Some(place), lines)
}

/// Every function the mod changes, and changed places that belong to none, by address.
pub fn program(root: &Path) -> Result<Vec<Diff>, String> {
    let file = root.join("mod/code/code.bin");
    if !file.is_file() {
        return Ok(Vec::new());
    }
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.shown()));
    let (was, now) = (read(&gv::code_path(root, None))?, read(&file)?);
    let text = |f: &serde_json::Map<String, serde_json::Value>, k: &str| f.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let number = |f: &serde_json::Map<String, serde_json::Value>, k: &str| f.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
    let mut funcs: Vec<Func> = code_edit::catalogue(root)
        .iter()
        .map(|f| Func { address: number(f, "address") as u32, size: number(f, "size").max(4) as usize, name: text(f, "name"), mode: text(f, "mode"), new: false, instead_of: None })
        .collect();
    add_new(&mut funcs, &was, &now);
    program_of(&funcs, &was, &now)
}

/// The functions a mod added, which are in no list: behind the game's code, or in the space of old ones.
fn add_new(funcs: &mut Vec<Func>, was: &[u8], now: &[u8]) {
    use crate::program;
    let list: Vec<program::Func> = funcs.iter().map(|f| program::Func { address: f.address, size: f.size as u32, thumb: f.mode == "thumb" }).collect();
    let (all, found) = program::complete(now, &list, program::DATA_START);
    let before = program::complete(was, &list, program::DATA_START).1;
    let old_at = |a: u32| list.iter().find(|o| o.address < a && a < o.end()).map(|o| o.address);
    let changed = |a: u32| program::word(was, a & !3) != program::word(now, a & !3);
    for f in all.iter().filter(|f| found.binary_search(&f.address).is_ok() && before.binary_search(&f.address).is_err() && changed(f.address)) {
        // the old one ends here now
        let old = old_at(f.address).and_then(|a| funcs.iter_mut().find(|o| o.address == a));
        let instead_of = old.map(|o| {
            o.size = o.size.min((f.address - o.address) as usize);
            o.name.clone()
        });
        // up to the free space behind it
        let end = (f.address..f.end()).step_by(4).rev().find(|a| program::word(now, *a) != 0).map_or(f.address + 4, |a| a + 4);
        funcs.push(Func { address: f.address, size: (end - f.address) as usize, name: format!("New function {}", program::no_name(f.address)), mode: if f.thumb { "thumb" } else { "arm" }.into(), new: true, instead_of });
    }
    funcs.sort_by_key(|f| f.address);
}

fn program_of(funcs: &[Func], was: &[u8], now: &[u8]) -> Result<Vec<Diff>, String> {
    let mut changed: Vec<usize> = Vec::new();
    let mut loose: Vec<(usize, usize)> = Vec::new();
    for (s, e) in gv::runs(was, now, 0) {
        // a run can go on in the next function
        let mut at = s;
        while at < e {
            let a = gv::BASE + at as u32;
            let next = funcs.partition_point(|f| f.address <= a);
            let end = funcs.get(next).map_or(e, |f| e.min((f.address - gv::BASE) as usize));
            match next.checked_sub(1).filter(|i| a < funcs[*i].address + funcs[*i].size as u32) {
                Some(i) => {
                    if changed.last() != Some(&i) {
                        changed.push(i);
                    }
                    at = end.min((funcs[i].address - gv::BASE) as usize + funcs[i].size);
                }
                None => {
                    let (from, to) = (at & !3, end.next_multiple_of(4));
                    match loose.last_mut() {
                        Some((_, b)) if from <= *b + 32 && funcs.get(next).is_none_or(|f| f.address >= a) => *b = to,
                        _ => loose.push((from, to)),
                    }
                    at = end;
                }
            }
        }
    }
    let mut out = Vec::new();
    for i in changed {
        let f = &funcs[i];
        let list = |code| Ok::<_, String>(by_address(gv::disasm_range(code, f.address, f.size, &f.mode)?, funcs, f.address));
        // what stood in its place has nothing to do with it
        let was = if f.new { BTreeMap::new() } else { list(was)? };
        out.push(Diff { function: true, added: f.new, instead_of: f.instead_of.clone(), ..compare(f.name.clone(), (f.address, f.size), was, list(now)?) });
    }
    for (from, to) in loose {
        let (a, b) = (from.saturating_sub(16), (to + 16).min(was.len().min(now.len())));
        out.push(compare("Data of the program".into(), (gv::BASE + from as u32, to - from), words(was, a, b), words(now, a, b)));
    }
    out.sort_by_key(|d| d.place);
    Ok(out)
}

/// A script (`part`: "xyz.cnut") of a pack, as readable source.
pub fn script(root: &Path, file: &str, part: &str) -> Result<Diff, String> {
    let source = |base: &str| {
        let path = root.join(base).join(file);
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.shown()))?;
        let pack = Pack::parse(&data).map_err(|e| format!("{file}: {e}"))?;
        let e = pack.entries.iter().find(|e| e.name == part).ok_or_else(|| format!("{part} is not in {file}"))?;
        Ok::<_, String>(crate::squirrel::decompile_func(&crate::cnut::parse(pack.data(e))?).0)
    };
    // most packs hold one script, called "script"
    let name = match part.trim_end_matches(".cnut") {
        "script" => file.trim_end_matches(".pack"),
        n => n,
    };
    Ok(texts(name, &source("game_data/romfs")?, &source("mod/romfs")?))
}

/// Two texts, line by line.
pub fn texts(name: &str, was: &str, now: &str) -> Diff {
    let (a, b): (Vec<&str>, Vec<&str>) = (was.lines().collect(), now.lines().collect());
    let mut lines = Vec::new();
    let mut new = Vec::new();
    let line = |mark, i: usize, was: usize, text: &str| Line { mark, at: (i + 1).to_string(), was_at: (was + 1).to_string(), text: text.replace('\t', "    ") };
    let (mut i, mut j) = (0, 0);
    for (x, y) in common(&a, &b).into_iter().chain([(a.len(), b.len())]) {
        lines.extend((i..x).map(|i| line(Mark::Gone, i, i, a[i])));
        new.extend((j..y).map(|j| line(Mark::New, j, j, b[j])));
        lines.append(&mut new);
        if y < b.len() && x < a.len() {
            lines.push(line(Mark::Same, y, x, b[y]));
        }
        (i, j) = (x + 1, y + 1);
    }
    Diff::new(name.into(), None, lines)
}

/// Words, numbers and single signs with where they begin; no spaces.
fn words_of(line: &str) -> Vec<(usize, &str)> {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let mut out: Vec<(usize, &str)> = Vec::new();
    let mut from = None;
    for (i, c) in line.char_indices() {
        if part(c) {
            from.get_or_insert(i);
            continue;
        }
        out.extend(from.take().map(|f| (f, &line[f..i])));
        if !c.is_whitespace() {
            out.push((i, &line[i..i + c.len_utf8()]));
        }
    }
    out.extend(from.map(|f| (f, &line[f..])));
    out
}

/// How much of two lines is the same, from 0 to 1, without looking at the order.
pub fn alike(a: &str, b: &str) -> f32 {
    let sorted = |l| {
        let mut w: Vec<&str> = words_of(l).into_iter().map(|w| w.1).collect();
        w.sort_unstable();
        w
    };
    let (a, b) = (sorted(a), sorted(b));
    let (mut i, mut j, mut n) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => (i, j, n) = (i + 1, j + 1, n + 1),
        }
    }
    n as f32 / a.len().max(b.len()).max(1) as f32
}

/// From here on two lines count as one that was changed.
pub const ALIKE: f32 = 0.5;

pub type Parts = Vec<std::ops::Range<usize>>;

/// The words of each line that the other one does not have. `None` when the lines have little in common.
pub fn changed_parts(was: &str, now: &str) -> Option<(Parts, Parts)> {
    if alike(was, now) < ALIKE {
        return None;
    }
    let (a, b) = (words_of(was), words_of(now));
    fn texts<'a>(w: &[(usize, &'a str)]) -> Vec<&'a str> {
        w.iter().map(|w| w.1).collect()
    }
    let same = common(&texts(&a), &texts(&b));
    let parts = |line: &str, all: &[(usize, &str)], keep: Vec<usize>| {
        let mut out: Parts = Vec::new();
        for (_, (at, w)) in all.iter().enumerate().filter(|(i, _)| keep.binary_search(i).is_err()) {
            match out.last_mut() {
                Some(p) if line[p.end..*at].trim().is_empty() => p.end = at + w.len(),
                _ => out.push(*at..at + w.len()),
            }
        }
        out
    };
    Some((parts(was, &a, same.iter().map(|s| s.0).collect()), parts(now, &b, same.iter().map(|s| s.1).collect())))
}

/// The lines both have, in order (Myers). Beyond `MOST` changed lines the middle counts as replaced.
pub fn common(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    const MOST: usize = 3000;
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (x, y) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut out: Vec<(usize, usize)> = (0..head).map(|i| (i, i)).collect();
    out.extend(middle(x, y, MOST).into_iter().map(|(i, j)| (i + head, j + head)));
    out.extend((0..tail).map(|i| (a.len() - tail + i, b.len() - tail + i)));
    out
}

fn middle(a: &[&str], b: &[&str], most: usize) -> Vec<(usize, usize)> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    if n == 0 || m == 0 {
        return Vec::new();
    }
    let most = most.min((n + m) as usize) as isize;
    let mid = most + 1;
    let mut far = vec![0isize; 2 * mid as usize + 1];
    // how far each diagonal had come before step d: only -d..=d can differ from zero
    let mut steps: Vec<Vec<isize>> = Vec::new();
    let down = |far: &dyn Fn(isize) -> isize, d: isize, k: isize| k == -d || (k != d && far(k - 1) < far(k + 1));
    for d in 0..=most {
        steps.push(far[(mid - d - 1).max(0) as usize..=(mid + d + 1).min(2 * mid) as usize].to_vec());
        for k in (-d..=d).step_by(2) {
            let mut x = if down(&|k| far[(mid + k) as usize], d, k) { far[(mid + k + 1) as usize] } else { far[(mid + k - 1) as usize] + 1 };
            while x < n && x - k < m && a[x as usize] == b[(x - k) as usize] {
                x += 1;
            }
            far[(mid + k) as usize] = x;
            if x < n || x - k < m {
                continue;
            }
            // the way back
            let mut out = Vec::new();
            let (mut x, mut k) = (n, k);
            for d in (0..=d).rev() {
                let s = &steps[d as usize];
                let at = |k: isize| s[(k + d + 1) as usize];
                let went_down = down(&at, d, k);
                let (from_k, start) = if went_down { (k + 1, at(k + 1)) } else { (k - 1, at(k - 1) + 1) };
                let start = if d == 0 { 0 } else { start };
                while x > start {
                    x -= 1;
                    out.push((x as usize, (x - k) as usize));
                }
                if d > 0 {
                    x = at(from_k);
                    k = from_k;
                }
            }
            out.reverse();
            return out;
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(d: &Diff) -> String {
        d.lines.iter().map(|l| format!("{}{}", match l.mark { Mark::Same => ' ', Mark::Gone => '-', Mark::New => '+' }, l.text)).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn texts_are_compared_line_by_line() {
        assert_eq!(marks(&texts("t", "a\nb\nc\nd", "a\nx\nc\nd\ne")), " a|-b|+x| c| d|+e");
        let d = texts("t", "a\nb", "a\nx\nb");
        assert_eq!((d.lines[2].was_at.as_str(), d.lines[2].at.as_str()), ("2", "3"));
        assert_eq!(marks(&texts("t", "", "a")), "+a");
        assert_eq!(marks(&texts("t", "a", "")), "-a");
        assert_eq!(marks(&texts("t", "a\nb", "a\nb")), " a| b");
    }

    #[test]
    fn only_the_words_that_differ_are_marked() {
        let show = |a: &str, b: &str| changed_parts(a, b).map(|(x, y)| (x.into_iter().map(|r| a[r].to_string()).collect::<Vec<_>>(), y.into_iter().map(|r| b[r].to_string()).collect::<Vec<_>>()));
        let one = |a: &str, b: &str| Some((vec![a.to_string()], vec![b.to_string()]));
        assert_eq!(show("  f(&a->f_fc,&b->f_3960000,0x300000,4);", "  f(&a->f_fc,&b->f_3960000,0x2e0000,4);"), one("0x300000", "0x2e0000"));
        assert_eq!(show("0326a0e3  mov r2, #0x300000", "2e28a0e3  mov r2, #0x2e0000").unwrap().1, ["2e28a0e3", "0x2e0000"]);
        assert_eq!(show("x = a;", "x = a + b;"), Some((vec![], vec!["+ b".into()])));
        assert_eq!(show("push {r4, lr}", "vadd.f32 s0, s0, s12"), None);
        assert_eq!(show("name = \"\u{e4}b\";", "name = \"\u{f6}b\";"), one("\u{e4}b", "\u{f6}b"));
    }

    /// Both texts can be made again from the lines, and nothing that is common is missed.
    #[test]
    fn no_line_is_lost() {
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            (seed >> 16) % n
        };
        for _ in 0..400 {
            let mut make = || (0..next(14)).map(|_| ["a", "b", "c", "d"][next(4) as usize]).collect::<Vec<_>>();
            let (a, b) = (make(), make());
            let d = texts("t", &a.join("\n"), &b.join("\n"));
            let side = |not| d.lines.iter().filter(|l| l.mark != not).map(|l| l.text.as_str()).collect::<Vec<_>>();
            assert_eq!((side(Mark::New), side(Mark::Gone)), (a.clone(), b.clone()));
            let mut best = vec![vec![0; b.len() + 1]; a.len() + 1];
            for i in 0..a.len() {
                for j in 0..b.len() {
                    best[i + 1][j + 1] = if a[i] == b[j] { best[i][j] + 1 } else { best[i][j + 1].max(best[i + 1][j]) };
                }
            }
            assert_eq!(d.lines.iter().filter(|l| l.mark == Mark::Same).count(), best[a.len()][b.len()], "{a:?} {b:?}");
        }
    }

    #[test]
    fn functions_are_compared_by_address() {
        let f = |address, name: &str| Func { address, size: 16, name: name.into(), mode: "arm".into(), new: false, instead_of: None };
        let funcs = [f(gv::BASE, "First"), f(gv::BASE + 16, "Second")];
        // nop; nop; nop; bx lr, twice, then data
        let mut was: Vec<u8> = [0xE1A00000u32, 0xE1A00000, 0xE1A00000, 0xE12FFF1E].repeat(2).iter().flat_map(|w| w.to_le_bytes()).collect();
        was.extend([0u8; 64]);
        let mut now = was.clone();
        now[4..8].copy_from_slice(&0xEB000001u32.to_le_bytes()); // bl 0x100010
        now[60] = 0x11;
        let d = program_of(&funcs, &was, &now).unwrap();
        assert_eq!(d.iter().map(|d| (d.name.as_str(), d.gone, d.new)).collect::<Vec<_>>(), [("First", 1, 1), ("Data of the program", 1, 1)]);
        assert_eq!(d[0].place, Some((gv::BASE, 16)));
        assert!(d[0].lines[2].text.ends_with("bl #0x100010  ; Second"), "{:?}", d[0].lines);
        assert_eq!(d[0].rows(0), [Row::Gap(1), Row::Line(1), Row::Line(2), Row::Gap(2)]);
        assert_eq!(d[0].rows(usize::MAX).len(), 5);
        assert!(d[0].text(&d[0].rows(0)).contains("\n@@ 1 unchanged @@\n-00100004  0000a0e1  mov r0, r0\n+00100004  010000eb  bl #0x100010  ; Second\n"), "{}", d[0].text(&d[0].rows(0)));
        assert!(d[1].lines.iter().any(|l| l.mark == Mark::New && l.text == "11000000  .word 0x00000011"), "{:?}", d[1].lines);
    }

    /// Prints the changes of a real project: `DQXI_ROOT=... cargo test -p dqxi_formats -- --ignored --nocapture code_of_a_project`.
    #[test]
    #[ignore]
    fn code_of_a_project() {
        let root = std::path::PathBuf::from(std::env::var("DQXI_ROOT").unwrap());
        let t = std::time::Instant::now();
        for d in program(&root).unwrap() {
            println!("{} {:x?} -{} +{}", d.name, d.place, d.gone, d.new);
            println!("{}", d.text(&d.rows(2)).lines().take(14).collect::<Vec<_>>().join("\n"));
        }
        println!("{:?}", t.elapsed());
    }
}
