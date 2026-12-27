//! How party members look: `gamecmn/player_visual_param.bxon` (type `PlayerVisualParam`).
//!
//! A row per character with 22 looks of 16 bytes. Look 0 is the normal one; the game
//! (`Party_ResolveAppearanceVariantIndex`, 0x0023D078) wears the first of looks 1..=21 that has an outfit whose
//! pieces are all equipped. A look without outfits is only used by the story.

use crate::merge::Clash;

pub const LOOKS: usize = 22;
pub const NONE: u16 = 0xFFFF;
const LOOK: usize = 16;

pub const HEAD: u8 = 2;
pub const BODY: u8 = 3;
/// either accessory slot
pub const ACCESSORY: u8 = 4;

/// One piece of an outfit: any of these items (rows of `syscmn/item`) in this slot.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Piece {
    pub slot: u8,
    pub items: Vec<u16>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// outfits that give this look: all pieces of one of them
    pub outfits: Vec<Vec<Piece>>,
    /// row of `res_model3d`, and the letter after its name (0 = a)
    pub model: u16,
    pub letter: u8,
    /// row of `res_model2d` and its letter
    pub sprite: u16,
    pub sprite_letter: u8,
    /// the weapon and shield are not shown on the back
    pub hide_weapon: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look { outfits: Vec::new(), model: NONE, letter: 0, sprite: NONE, sprite_letter: 0, hide_weapon: false }
    }
}

impl Look {
    pub fn is_free(&self) -> bool {
        self.outfits.is_empty() && self.model == NONE && self.sprite == NONE
    }

    pub fn uses(&self, item: u16) -> bool {
        self.outfits.iter().flatten().any(|p| p.items.contains(&item))
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Costumes(pub Vec<Vec<Look>>);

fn u16at(d: &[u8], o: usize) -> Result<u16, String> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(|| "the look table is cut off".into())
}

fn u32at(d: &[u8], o: usize) -> Result<usize, String> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize).ok_or_else(|| "the look table is cut off".into())
}

/// `{count, pointer}` at `o`: (count, start); the pointer counts from itself.
fn list(d: &[u8], o: usize) -> Result<(usize, usize), String> {
    let (n, to) = (u32at(d, o)?, u32at(d, o + 4)?);
    if n > 1000 {
        return Err("the look table has an impossible list".into());
    }
    Ok((n, (o + 4).wrapping_add(to)))
}

/// (characters, row size, first row)
fn shape(d: &[u8]) -> Result<(usize, usize, usize), String> {
    let (count, size, root, _) = crate::table_extend::geometry(d)?;
    if d.get(0x0C..0x1D) != Some(b"PlayerVisualParam") || size < LOOKS * LOOK {
        return Err("not the table of party member looks".into());
    }
    Ok((count, size, root))
}

impl Costumes {
    pub fn parse(d: &[u8]) -> Result<Costumes, String> {
        let (count, size, root) = shape(d)?;
        let mut rows = Vec::with_capacity(count);
        for c in 0..count {
            let mut looks = Vec::with_capacity(LOOKS);
            for k in 0..LOOKS {
                looks.push(look(d, root + c * size + k * LOOK)?);
            }
            rows.push(looks);
        }
        Ok(Costumes(rows))
    }

    /// `base` with these looks. Changed outfits go to the end of the file, everything else stays where it is.
    pub fn write(&self, base: &[u8]) -> Result<Vec<u8>, String> {
        let old = Costumes::parse(base)?;
        let (_, size, root) = shape(base)?;
        if old.0.len() != self.0.len() || self.0.iter().any(|l| l.len() != LOOKS) {
            return Err("the look table has another shape".into());
        }
        let mut out = base.to_vec();
        for (c, (was, now)) in old.0.iter().zip(&self.0).enumerate() {
            for (k, (w, n)) in was.iter().zip(now).enumerate() {
                if w == n {
                    continue;
                }
                let at = root + c * size + k * LOOK;
                if w.outfits != n.outfits {
                    put_outfits(&mut out, at, &n.outfits);
                }
                out[at + 8..at + 10].copy_from_slice(&n.model.to_le_bytes());
                out[at + 10] = n.letter;
                out[at + 12..at + 14].copy_from_slice(&n.sprite.to_le_bytes());
                out[at + 14] = n.sprite_letter;
                out[at + 15] = n.hide_weapon as u8;
            }
        }
        if Costumes::parse(&out)? != *self {
            return Err("the look table does not read back".into());
        }
        Ok(out)
    }

    /// The look of `character` that wins over look `k` whenever `k` would be worn.
    pub fn hidden_by(&self, character: usize, k: usize) -> Option<usize> {
        let looks = self.0.get(character)?;
        let mine = looks.get(k)?;
        if mine.outfits.is_empty() {
            return None;
        }
        let covers = |a: &[Piece], b: &[Piece]| {
            a.iter().all(|p| b.iter().any(|q| q.slot == p.slot && !q.items.is_empty() && q.items.iter().all(|i| p.items.contains(i))))
        };
        (1..k).find(|&e| mine.outfits.iter().all(|b| looks[e].outfits.iter().any(|a| covers(a, b))))
    }
}

fn look(d: &[u8], at: usize) -> Result<Look, String> {
    let mut outfits = Vec::new();
    let (n, sets) = list(d, at)?;
    for s in 0..n {
        let (m, pieces) = list(d, sets + 8 * s)?;
        let mut outfit = Vec::new();
        for p in 0..m {
            let o = pieces + 12 * p;
            let (len, ids) = list(d, o)?;
            let items = (0..len).map(|i| u16at(d, ids + 2 * i)).collect::<Result<_, _>>()?;
            outfit.push(Piece { slot: *d.get(o + 8).ok_or("the look table is cut off")?, items });
        }
        outfits.push(outfit);
    }
    Ok(Look {
        outfits,
        model: u16at(d, at + 8)?,
        letter: u16at(d, at + 10)? as u8,
        sprite: u16at(d, at + 12)?,
        sprite_letter: u16at(d, at + 14)? as u8,
        hide_weapon: u16at(d, at + 14)? >> 8 != 0,
    })
}

/// A new block at the end of the file; `field` points at it.
fn block(d: &mut Vec<u8>, field: usize, data: &[u8]) -> usize {
    pad(d);
    d.extend_from_slice(crate::bxon::MARK);
    let at = d.len();
    d.extend_from_slice(data);
    pad(d);
    d[field..field + 4].copy_from_slice(&((at - field) as u32).to_le_bytes());
    at
}

fn pad(d: &mut Vec<u8>) {
    while !d.len().is_multiple_of(4) {
        d.push(b'@');
    }
}

fn put_outfits(d: &mut Vec<u8>, at: usize, outfits: &[Vec<Piece>]) {
    let counts = |n: usize| (n as u32).to_le_bytes();
    d[at..at + 4].copy_from_slice(&counts(outfits.len()));
    if outfits.is_empty() {
        d[at + 4..at + 8].fill(0);
        return;
    }
    let mut raw = Vec::new();
    for o in outfits {
        raw.extend(counts(o.len()));
        raw.extend([0; 4]);
    }
    let sets = block(d, at + 4, &raw);
    for (s, outfit) in outfits.iter().enumerate().filter(|(_, o)| !o.is_empty()) {
        let mut raw = Vec::new();
        for p in outfit {
            raw.extend(counts(p.items.len()));
            raw.extend([0, 0, 0, 0, p.slot, b'@', b'@', b'@']);
        }
        let pieces = block(d, sets + 8 * s + 4, &raw);
        for (i, p) in outfit.iter().enumerate().filter(|(_, p)| !p.items.is_empty()) {
            let raw: Vec<u8> = p.items.iter().flat_map(|i| i.to_le_bytes()).collect();
            block(d, pieces + 12 * i + 4, &raw);
        }
    }
}

/// The user's looks on a new patch; Err when they changed something else in the table.
pub(crate) fn merge(was: &[u8], edit: &[u8], now: &[u8], clash: &mut Vec<Clash>) -> Result<Vec<u8>, String> {
    let ((cw, sw, rw), (ce, se, re), (cn, sn, _)) = (shape(was)?, shape(edit)?, shape(now)?);
    if (cw, sw, rw) != (ce, se, re) || (cw, sw) != (cn, sn) {
        return Err("the table has another shape".into());
    }
    let looks = LOOKS * LOOK;
    let rows = rw..rw + cw * sw;
    let same = |i: usize| rows.contains(&i) && (i - rw) % sw < looks || was[i] == edit[i];
    if edit.len() < was.len() || !(0..was.len()).all(same) {
        return Err("something other than a look changed".into());
    }
    let (w, e, mut n) = (Costumes::parse(was)?, Costumes::parse(edit)?, Costumes::parse(now)?);
    let mut found = Vec::new();
    for c in 0..cw {
        for k in 0..LOOKS {
            let (w, e, n) = (&w.0[c][k], &e.0[c][k], &mut n.0[c][k]);
            if w == e || n == e {
                continue;
            }
            if n != w {
                found.push(Clash::new(format!("look {k} of party member {c}")));
            }
            *n = e.clone();
        }
    }
    let out = n.write(now)?;
    clash.extend(found);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Option<Vec<u8>> {
        let root = std::env::var("DQXI_PROJECT_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../..").into());
        std::fs::read(root.join("game_data/packs/gamecmn/player_visual_param.bxon")).ok()
    }

    #[test]
    fn the_bunny_suit_is_a_set_of_three() {
        let Some(d) = table() else { return };
        let t = Costumes::parse(&d).unwrap();
        let bunny = &t.0[6][9];
        let slots: Vec<(u8, u16)> = bunny.outfits[0].iter().map(|p| (p.slot, p.items[0])).collect();
        assert_eq!((bunny.outfits.len(), slots), (1, vec![(BODY, 1485), (HEAD, 1777), (ACCESSORY, 2361)]));
        assert_eq!(t.write(&d).unwrap(), d, "unchanged looks change nothing");
    }

    #[test]
    fn edited_looks_read_back_and_leave_the_rest_alone() {
        let Some(d) = table() else { return };
        let mut t = Costumes::parse(&d).unwrap();
        t.0[6][9].outfits[0].truncate(1); // the suit alone is enough
        t.0[6][10].outfits.clear();
        let free = t.0[0].iter().position(Look::is_free).unwrap();
        t.0[0][free] = Look { outfits: vec![vec![Piece { slot: HEAD, items: vec![5] }], vec![]], model: 15, letter: 3, sprite: 0, sprite_letter: 1, hide_weapon: true };
        let out = t.write(&d).unwrap();
        assert_eq!(Costumes::parse(&out).unwrap(), t);
        let (_, size, root) = shape(&d).unwrap();
        assert_eq!(shape(&out).unwrap(), shape(&d).unwrap());
        let changed: std::collections::BTreeSet<usize> = (0..d.len()).filter(|&i| d[i] != out[i]).map(|i| (i - root) / size * 100 + (i - root) % size / LOOK).collect();
        assert_eq!(changed.into_iter().collect::<Vec<_>>(), vec![free, 609, 610]);
        // a second save on the first one
        t.0[6][9].letter = 1;
        assert_eq!(Costumes::parse(&t.write(&out).unwrap()).unwrap(), t);
    }

    #[test]
    fn looks_survive_a_patch_update() {
        let Some(was) = table() else { return };
        let base = Costumes::parse(&was).unwrap();
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        mine.0[6][9].outfits[0].truncate(1);
        mine.0[1][4].letter = 2;
        theirs.0[2][3].letter = 1;
        theirs.0[1][4].letter = 3;
        let mut clash = Vec::new();
        let out = crate::merge::member("player_visual_param.bxon", &was, &mine.write(&was).unwrap(), &theirs.write(&was).unwrap(), &mut clash).unwrap();
        let got = Costumes::parse(&out).unwrap();
        assert_eq!((&got.0[6][9], got.0[1][4].letter, got.0[2][3].letter, clash.len()), (&mine.0[6][9], 2, 1, 1));
    }

    #[test]
    fn a_look_behind_a_simpler_one_is_never_worn() {
        let Some(d) = table() else { return };
        let mut t = Costumes::parse(&d).unwrap();
        for c in 0..t.0.len() {
            for k in 1..LOOKS {
                assert_eq!(t.hidden_by(c, k), None, "the game's own looks: {c} {k}");
            }
        }
        let suit = t.0[6][9].outfits[0][0].clone();
        t.0[6][1].outfits = vec![vec![suit]];
        assert_eq!(t.hidden_by(6, 9), Some(1));
        assert_eq!(t.hidden_by(6, 10), None);
    }
}
