//! Skill panels: the board of every party member as the game shows it, and the spells learned by level.
//!
//! * `syscmn/panel` (12 bytes a tile): what it gives, its price in skill points, points it gives back, story flags.
//! * `ui/panel_3d/panel_<who>` (28 bytes a tile, the first is the start): which tile sits where, its six neighbours,
//!   its symbol, whether it is a secret one, and what the game says when a bonus is learned.
//! * `syscmn/panel_line`: the groups ("Swords") and what belongs to them. A tile whose skill is in none has no title.
//! * `gamecmn/passive_skill` (bonuses), `gamecmn/skill_param` and `gamecmn/spell` (MP), `syscmn/player_spell` (levels).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::SystemTime;

use eframe::egui;

use super::skills_view::View;
use crate::app::ViewerApp;
use crate::data::table_save::{Rescue, TableSave};
use crate::data::tables::TableDoc;
use crate::utils::Dirs;

pub struct Who {
    /// in the names of the board files
    pub file: &'static str,
    /// in the names of the layouts
    pub layout: &'static str,
    pub name: &'static str,
    pub id: u8,
}

const fn who(file: &'static str, layout: &'static str, name: &'static str, id: u8) -> Who {
    Who { file, layout, name, id }
}

pub const PARTY: [Who; 9] = [
    who("hero", "hero", "Hero", 0),
    who("camu", "camu", "Erik", 1),
    who("veronica", "velonica", "Veronica", 2),
    who("sena", "sena", "Serena", 3),
    who("ex_sena", "sena2", "Serena (later)", 27),
    who("sylvia", "sylvia", "Sylvando", 4),
    who("martina", "martina", "Jade", 6),
    who("rou", "rou", "Rab", 5),
    who("graig", "graig", "Hendrik", 7),
];

const PANEL: usize = 0;
const GROUPS: usize = 1;
const LEARN: usize = 2;
const PASSIVE: usize = 3;
const SKILL: usize = 4;
const SPELL: usize = 5;
/// Names and descriptions of skills and spells.
const ACT: usize = 6;
const BOARD: usize = 7;
const DOCS: usize = BOARD + PARTY.len();

/// First row of every one of these tables.
const ROWS: usize = 0x2C;
const PANEL_SIZE: usize = 12;
const TILE_SIZE: usize = 28;
const GROUP_SIZE: usize = 32;
const PASSIVE_SIZE: usize = 16;
const SKILL_SIZE: usize = 776;
const SPELL_SIZE: usize = 256;
const NONE: u16 = 0xFFFF;
/// Skills after this row are items used in battle and other actions.
const REAL_SKILLS: usize = 184;
/// Swords to greatshields.
pub const WEAPONS: u8 = 12;
const POWERS: u16 = 400;
const POWERS_LOST: u16 = 416;
const MEMORY_LOST: u16 = 418;
/// The game's own moments, by the scripts that set their flags (docs/reference/SKILLS.md).
pub const MOMENTS: [(&[u16], &str); 7] = [
    (&[POWERS], "Except while the Hero is without his powers (act 2)"),
    (&[401], "When the Hero gets his powers back (act 2)"),
    (&[406], "When Rab joins again (act 2)"),
    (&[407], "When Jade joins again (act 2)"),
    (&[402], "When Erik gets his memory back (act 2)"),
    (&[404, 403], "When Serena changes (act 2)"),
    (&[405, 408], "At a later point of act 3"),
];

/// When a tile opens, in words. `names`: the flags the user named.
pub fn moment(flag: Option<u16>, names: &std::collections::BTreeMap<i64, String>) -> String {
    let Some(flag) = flag else { return "From the start".into() };
    let game = MOMENTS.iter().find(|m| m.0.contains(&flag)).map(|m| m.1.to_string());
    game.unwrap_or_else(|| names.get(&flag.into()).cloned().unwrap_or_else(|| format!("Flag {flag}")))
}

/// The start in the middle of a board.
pub const START_ICON: u8 = 32;
pub const TOP_LEVEL: u8 = 99;

fn rel(doc: usize) -> String {
    match doc {
        PANEL => "syscmn/panel.json".into(),
        GROUPS => "syscmn/panel_line.json".into(),
        LEARN => "syscmn/player_spell.json".into(),
        PASSIVE => "gamecmn/passive_skill.json".into(),
        SKILL => "gamecmn/skill_param.json".into(),
        SPELL => "gamecmn/spell.json".into(),
        ACT => "gamecmn/battle_act_text.json".into(),
        b => format!("ui/panel_3d/panel_{}.json", PARTY[b - BOARD].file),
    }
}

/// What a tile gives when it is learned.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Give {
    Skill(u8),
    Spell(u8),
    Bonus(u16),
}

impl Give {
    /// Which of the three lists of a group it belongs to.
    fn list(self) -> usize {
        match self {
            Give::Skill(_) => 0,
            Give::Spell(_) => 1,
            Give::Bonus(_) => 2,
        }
    }

    fn id(self) -> u16 {
        match self {
            Give::Skill(i) | Give::Spell(i) => i.into(),
            Give::Bonus(i) => i,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    /// its place in the board file
    pub at: usize,
    /// `None`: the start
    pub panel: Option<usize>,
    /// centre, in the pixels of the game's screen, up is positive
    pub pos: [f32; 2],
    /// the tiles around it
    pub near: Vec<usize>,
    pub secret: bool,
    pub icon: u8,
}

/// What it is about, before, now.
pub type Said = (String, String, String);

#[derive(Default)]
pub struct Changes {
    pub panels: Vec<Said>,
    pub mp: Vec<(&'static str, usize, Said)>,
    pub levels: Vec<Said>,
    /// what a skill needs: row, words
    pub weapons: Vec<(usize, Said)>,
    /// names and descriptions: row of the texts, words
    pub texts: Vec<(usize, Said)>,
}

type Stamp = Option<(PathBuf, SystemTime)>;

fn stamp(root: &Path, rel: &str) -> Stamp {
    let path = crate::data::new_ids::table_path(root, rel);
    let time = std::fs::metadata(&path).ok()?.modified().ok()?;
    Some((path, time))
}

/// How many edits a step made in each table.
type Step = [u8; DOCS];

#[derive(Default)]
pub struct SkillsPanel {
    docs: Vec<TableDoc>,
    retail: Vec<Vec<u8>>,
    /// where the tiles of each board are, by name
    places: Vec<HashMap<String, [f32; 2]>>,
    ui: Vec<String>,
    loaded: bool,
    stamps: Vec<Stamp>,

    undo: Vec<Step>,
    redo: Vec<Step>,
    /// the control the newest step belongs to
    group: Option<egui::Id>,

    /// index in [`PARTY`]
    pub who: usize,
    /// place of the selected tile
    pub tile: Option<usize>,
    pub(crate) view: View,

    save_job: Option<Receiver<Result<String, String>>>,
    pub(crate) status: String,
    pub(super) status_bad: bool,
    pub(crate) root: PathBuf,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |v| u16::from_le_bytes([v[0], v[1]]))
}

fn u32_at(b: &[u8], at: usize) -> usize {
    b.get(at..at + 4).map_or(0, |v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]) as usize)
}

/// Where the pointer at `at` leads.
fn follow(b: &[u8], at: usize) -> Option<usize> {
    // it can lead back, to a text used before
    Some(u32_at(b, at) as i32).filter(|v| *v != 0).and_then(|v| at.checked_add_signed(v as isize)).filter(|t| *t < b.len())
}

fn text_at(b: &[u8], at: usize) -> String {
    let units: Vec<u16> = b.get(at..).unwrap_or_default().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    String::from_utf16_lossy(&units)
}

/// Without the font's own signs, readings and line ends.
fn plain(s: &str) -> String {
    let s: String = crate::data::tables::strip_ruby(s).chars().filter(|c| !is_sign(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub const AMOUNT: &str = "{amount}";
pub const WEAPON: &str = "{weapon}";

fn is_sign(c: char) -> bool {
    ('\u{e000}'..='\u{f8ff}').contains(&c)
}

/// The text of the file as it is typed on the page: `{amount}`, `{weapon}` and, in Japanese, `{ruby:base|reading}`.
fn to_type(raw: &str) -> String {
    let raw = raw.trim_start_matches(is_sign).replace('\r', "").replace("\u{4}\u{8}", AMOUNT).replace("\u{4}\u{5}", WEAPON);
    let mut out = String::new();
    let mut rest = raw.as_str();
    while let Some((before, base, reading, after)) = rest.split_once('\u{1}').and_then(|(b, r)| r.split_once('\u{2}').and_then(|(x, r)| r.split_once('\u{3}').map(|(y, a)| (b, x, y, a)))) {
        out += &format!("{before}{{ruby:{base}|{reading}}}");
        rest = after;
    }
    out + rest
}

fn from_typed(text: &str) -> String {
    let text = text.replace(AMOUNT, "\u{4}\u{8}").replace(WEAPON, "\u{4}\u{5}");
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some((before, base, reading, after)) = rest.split_once("{ruby:").and_then(|(b, r)| r.split_once('}').and_then(|(t, a)| t.split_once('|').map(|(x, y)| (b, x, y, a)))) {
        out += &format!("{before}\u{1}{base}\u{2}{reading}\u{3}");
        rest = after;
    }
    out + rest
}

pub fn all_texts(b: &[u8]) -> Vec<String> {
    (0..u32_at(b, 0x20)).map(|i| follow(b, ROWS + 4 * i).map(|t| text_at(b, t)).unwrap_or_default()).collect()
}

/// `old` as a number of its own in `text` becomes `new`.
fn swap_number(text: &str, old: i16, new: i16) -> Option<String> {
    let old = old.to_string();
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let at = text.match_indices(&old).map(|m| m.0).find(|at| !digit(text[..*at].chars().next_back()) && !digit(text[at + old.len()..].chars().next()))?;
    Some(format!("{}{new}{}", &text[..at], &text[at + old.len()..]))
}

/// The centres of all pieces of a layout, by name.
fn places(root: &Path, layout: &str) -> HashMap<String, [f32; 2]> {
    fn walk(pane: &serde_json::Value, from: [f32; 2], out: &mut HashMap<String, [f32; 2]>) {
        let v = |i: usize| pane["translate"][i].as_f64().unwrap_or(0.0) as f32;
        let at = [from[0] + v(0), from[1] + v(1)];
        if let Some(n) = pane["name"].as_str() {
            out.insert(n.to_string(), at);
        }
        pane["children"].as_array().into_iter().flatten().for_each(|c| walk(c, at, out));
    }
    let path = root.join("game_assets/layouts/arcs/ui/panel_3d/panel_3d/blyt").join(format!("menu_skill_panel_{layout}_l_3d.bflyt.json"));
    let mut out = HashMap::new();
    let Some(json) = std::fs::read(path).ok().and_then(|d| serde_json::from_slice::<serde_json::Value>(&d).ok()) else { return out };
    match &json["panes"] {
        serde_json::Value::Array(a) => a.iter().for_each(|p| walk(p, [0.0; 2], &mut out)),
        p => walk(p, [0.0; 2], &mut out),
    }
    out
}

impl SkillsPanel {
    pub fn reset(&mut self) {
        *self = Self { who: self.who, tile: self.tile, ..Self::default() };
    }

    pub(super) fn ensure_loaded(&mut self, dirs: &Dirs) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        self.root = dirs.root.clone();
        self.open_tables(dirs);
        let retail = |rel: &str| std::fs::read(dirs.root.join("game_data/packs").join(rel).with_extension("bxon")).unwrap_or_default();
        self.retail = (0..DOCS).map(|d| retail(&rel(d))).collect();
        self.places = PARTY.iter().map(|w| places(&dirs.root, w.layout)).collect();
        self.tile = self.tile.or_else(|| self.tiles(self.who).iter().find(|t| t.panel.is_some()).map(|t| t.at));
    }

    fn open_tables(&mut self, dirs: &Dirs) {
        self.stamps = (0..DOCS).map(|d| stamp(&dirs.root, &rel(d))).collect();
        let docs: Vec<TableDoc> = (0..DOCS).filter_map(|d| TableDoc::open(dirs, &rel(d))).collect();
        let sizes = [(PANEL, PANEL_SIZE), (GROUPS, GROUP_SIZE), (PASSIVE, PASSIVE_SIZE), (SKILL, SKILL_SIZE), (SPELL, SPELL_SIZE), (ACT, 4)];
        let fits = docs.len() == DOCS && sizes.iter().all(|(d, size)| docs[*d].bytes.len() >= ROWS + u32_at(&docs[*d].bytes, 0x20) * size);
        self.docs = if fits { docs } else { vec![] };
        let read = |rel: &str| std::fs::read(crate::data::new_ids::table_path(&dirs.root, rel)).map(|b| all_texts(&b)).unwrap_or_default();
        self.ui = read("gamecmn/ui_text.json");
        (self.undo, self.redo, self.group) = Default::default();
    }

    /// Another page saved one of the tables: show what the mod has now.
    pub(super) fn reread(&mut self, dirs: &Dirs) {
        if self.save_job.is_none() && !self.has_unsaved() && (0..DOCS).any(|d| self.stamps.get(d) != Some(&stamp(&dirs.root, &rel(d)))) {
            self.open_tables(dirs);
        }
    }

    pub fn ready(&self) -> bool {
        !self.docs.is_empty()
    }

    // ------------------------------------------------------------------------------------- reading

    #[cfg(test)]
    pub fn all_bytes(&self) -> Vec<Vec<u8>> {
        self.docs.iter().map(|d| d.bytes.clone()).collect()
    }

    fn b(&self, doc: usize) -> &[u8] {
        self.docs.get(doc).map_or(&[], |d| &d.bytes)
    }

    fn count(&self, doc: usize) -> usize {
        u32_at(self.b(doc), 0x20)
    }

    /// The tiles of a board; the first one is the start.
    pub fn tiles(&self, who: usize) -> Vec<Tile> {
        self.tiles_of(self.b(BOARD + who), who)
    }

    fn tiles_of(&self, b: &[u8], who: usize) -> Vec<Tile> {
        let Some(places) = self.places.get(who) else { return vec![] };
        // the list ends where the pointers of its first tile lead
        let end = b.windows(4).skip(ROWS).position(|w| w == b"&&&&").unwrap_or(0);
        (0..end / TILE_SIZE)
            .filter_map(|at| {
                let r = b.get(ROWS + at * TILE_SIZE..ROWS + (at + 1) * TILE_SIZE)?;
                let panel = Some(u16_at(r, 8)).filter(|p| *p != NONE).map(usize::from);
                let name = follow(b, ROWS + at * TILE_SIZE + 12)?;
                let name: String = b[name..].iter().take_while(|c| **c != 0).map(|c| *c as char).collect();
                let near: Vec<usize> = r[18..24].iter().filter(|n| **n != 0xFF).map(|n| usize::from(*n)).collect();
                // Rab's list ends with an empty one
                (panel.is_some() || at == 0).then_some(Tile { at, panel, pos: *places.get(&name)?, near, secret: r[16] != 0, icon: r[24] })
            })
            .collect()
    }

    pub fn tile_at(&self, who: usize, at: usize) -> Option<Tile> {
        self.tiles(who).into_iter().find(|t| t.at == at)
    }

    fn panel(&self, panel: usize) -> &[u8] {
        self.b(PANEL).get(ROWS + panel * PANEL_SIZE..ROWS + (panel + 1) * PANEL_SIZE).unwrap_or(&[0xFF; PANEL_SIZE])
    }

    pub fn give(&self, panel: usize) -> Give {
        give_of(self.panel(panel))
    }

    /// Price in skill points.
    pub fn cost(&self, panel: usize) -> u8 {
        self.panel(panel)[6]
    }

    /// Skill points it gives when it is learned.
    pub fn points(&self, panel: usize) -> u8 {
        self.panel(panel)[7]
    }

    /// The tile is hidden (Hero) or dark (Erik) until its first flag is on.
    pub fn waits(&self, panel: usize) -> bool {
        u16_at(self.panel(panel), 8) != NONE
    }

    /// The game hides whole groups as well ("Luminary"), with everything in them.
    fn group_waits(&self, row: usize) -> bool {
        tied(self.b(GROUPS), row)
    }

    /// The flag that opens the tile, by itself or with its group.
    pub fn opens(&self, who: usize, panel: usize) -> Option<u16> {
        let group = || self.group(who, self.give(panel)).map_or(NONE, |g| u16_at(self.b(GROUPS), ROWS + g * GROUP_SIZE + 26));
        Some(u16_at(self.panel(panel), 8)).filter(|f| *f != NONE).or_else(|| Some(group()).filter(|f| *f != NONE))
    }

    pub fn retail_opens(&self, panel: usize) -> Option<u16> {
        Some(u16_at(self.retail_panel(panel), 8)).filter(|f| *f != NONE)
    }

    /// Erik's board, while he has lost his memory.
    pub fn closes(&self, panel: usize) -> bool {
        u16_at(self.panel(panel), 10) == MEMORY_LOST
    }

    /// Opens later in the story, by itself or with its group.
    pub fn late(&self, who: usize, panel: usize) -> bool {
        self.waits(panel) || self.group(who, self.give(panel)).is_some_and(|g| self.group_waits(g))
    }

    fn act_text(&self, n: u16) -> String {
        let b = self.b(ACT);
        (usize::from(n) < self.count(ACT)).then(|| follow(b, ROWS + 4 * usize::from(n))).flatten().map(|t| text_at(b, t)).unwrap_or_default()
    }

    fn passive(&self, id: u16) -> usize {
        ROWS + id as usize * PASSIVE_SIZE
    }

    pub fn amount(&self, bonus: u16) -> i16 {
        u16_at(self.b(PASSIVE), self.passive(bonus) + 10) as i16
    }

    /// Some names have the number written into them ("Ice and Wind Resistance +20%").
    pub fn fixed_name(&self, bonus: u16) -> bool {
        let b = self.b(PASSIVE);
        follow(b, self.passive(bonus)).is_some_and(|t| !text_at(b, t).contains("\u{4}\u{8}"))
    }

    /// A text of a bonus with its amount and weapon filled in.
    fn bonus_text(&self, id: u16, at: usize) -> String {
        let b = self.b(PASSIVE);
        let row = self.passive(id);
        let weapon = b.get(row + 9).filter(|w| **w != 0xFF).and_then(|w| self.ui.get(98 + *w as usize)).cloned().unwrap_or_default();
        let raw = follow(b, row + at).map(|t| text_at(b, t)).unwrap_or_default();
        raw.replace("\u{4}\u{8}", &self.amount(id).to_string()).replace("\u{4}\u{5}", &weapon)
    }

    pub fn name(&self, give: Give) -> String {
        let name = plain(&match give {
            Give::Skill(i) => self.act_text(u16_at(self.b(SKILL), ROWS + i as usize * SKILL_SIZE + 656)),
            Give::Spell(i) => self.act_text(u16_at(self.b(SPELL), ROWS + i as usize * SPELL_SIZE + 160)),
            Give::Bonus(i) => self.bonus_text(i, 0),
        });
        if name.is_empty() { "No name".into() } else { name }
    }

    /// The game's description, with its line ends.
    pub fn about(&self, give: Give) -> String {
        let raw = match give {
            Give::Skill(i) => self.act_text(u16_at(self.b(SKILL), ROWS + i as usize * SKILL_SIZE + 690)),
            Give::Spell(i) => self.act_text(u16_at(self.b(SPELL), ROWS + i as usize * SPELL_SIZE + 162)),
            Give::Bonus(i) => self.bonus_text(i, 4),
        };
        crate::data::tables::strip_ruby(&raw).replace('\r', "")
    }

    /// The table and place of the pointer to the name or description.
    fn text_spot(&self, give: Give, about: bool) -> Option<(usize, usize)> {
        let row = match give {
            Give::Skill(i) => u16_at(self.b(SKILL), ROWS + i as usize * SKILL_SIZE + if about { 690 } else { 656 }),
            Give::Spell(i) => u16_at(self.b(SPELL), ROWS + i as usize * SPELL_SIZE + if about { 162 } else { 160 }),
            Give::Bonus(i) => return Some((PASSIVE, self.passive(i) + if about { 4 } else { 0 })),
        };
        (usize::from(row) < self.count(ACT)).then_some((ACT, ROWS + 4 * usize::from(row)))
    }

    /// The name or description to type in: the number and weapon the game fills in are words in braces.
    pub fn typed(&self, give: Give, about: bool) -> Option<String> {
        let (doc, at) = self.text_spot(give, about)?;
        let b = self.b(doc);
        Some(to_type(&text_at(b, follow(b, at)?)))
    }

    pub fn retail_typed(&self, give: Give, about: bool) -> Option<String> {
        let (doc, at) = self.text_spot(give, about)?;
        let b = self.retail.get(doc)?;
        Some(to_type(&text_at(b, follow(b, at)?)))
    }

    /// Other skills on the boards that show the same text.
    pub fn same_text(&self, give: Give, about: bool) -> Vec<String> {
        let Some(spot) = self.text_spot(give, about) else { return vec![] };
        let own = self.name(give);
        let mut out: Vec<String> = self.choices().into_iter().filter(|g| g.list() == give.list() && self.text_spot(*g, about) == Some(spot)).map(|g| self.name(g)).filter(|n| *n != own).collect();
        out.dedup();
        out
    }

    fn mp_at(give: Give) -> Option<(usize, usize)> {
        match give {
            Give::Skill(i) => Some((SKILL, ROWS + i as usize * SKILL_SIZE + 748)),
            Give::Spell(i) => Some((SPELL, ROWS + i as usize * SPELL_SIZE + 238)),
            Give::Bonus(_) => None,
        }
    }

    pub fn mp(&self, give: Give) -> Option<u8> {
        let (doc, at) = Self::mp_at(give)?;
        self.b(doc).get(at).copied()
    }

    pub fn retail_mp(&self, give: Give) -> Option<u8> {
        let (doc, at) = Self::mp_at(give)?;
        self.retail.get(doc)?.get(at).copied()
    }

    fn weapon_at(give: Give) -> Option<usize> {
        if let Give::Skill(i) = give { Some(ROWS + i as usize * SKILL_SIZE + 660) } else { None }
    }

    /// What has to be equipped to use a skill, see [`Self::weapons`]. `None`: not a skill.
    pub fn weapon(&self, give: Give) -> Option<u8> {
        self.b(SKILL).get(Self::weapon_at(give)?).copied()
    }

    pub fn retail_weapon(&self, give: Give) -> Option<u8> {
        self.retail.get(SKILL)?.get(Self::weapon_at(give)?).copied()
    }

    /// "Swords", as the game calls them; empty when nothing is needed.
    pub fn weapon_name(&self, weapon: u8) -> &str {
        if weapon >= WEAPONS { "" } else { self.ui.get(98 + weapon as usize).map_or("", |s| s.as_str()) }
    }

    /// The skill needs a weapon the character has no group of skills for. The first groups are the weapons, in order.
    pub fn strange_weapon(&self, who: usize, give: Give) -> Option<&str> {
        let w = self.weapon(give).filter(|w| *w < 10)?;
        let b = self.b(GROUPS);
        let has = (0..self.count(GROUPS)).map(|row| ROWS + row * GROUP_SIZE).any(|at| b[at + 24] == PARTY[who].id && b[at + 25] == w);
        (!has).then(|| self.weapon_name(w))
    }

    /// The same skill can be listed once more for another character ("Hymn of Fire").
    fn twins(&self, give: Give) -> Vec<Give> {
        let Give::Skill(i) = give else { return vec![give] };
        let name = |i: usize| u16_at(self.b(SKILL), ROWS + i * SKILL_SIZE + 656);
        let mp = self.mp(give);
        (0..REAL_SKILLS.min(self.count(SKILL))).filter(|n| name(*n) == name(i as usize)).map(|n| Give::Skill(n as u8)).filter(|g| self.mp(*g) == mp).collect()
    }

    /// The groups of a character: row and name. Those the game does not show on the board are left out.
    pub fn groups(&self, who: usize) -> Vec<(usize, String)> {
        let b = self.b(GROUPS);
        (0..self.count(GROUPS))
            .map(|row| (row, ROWS + row * GROUP_SIZE))
            .filter(|(_, at)| b[at + 24] == PARTY[who].id && b[at + 30] == 0)
            .map(|(row, at)| (row, self.ui.get(131 + b[at + 25] as usize).cloned().unwrap_or_default()))
            .collect()
    }

    /// Skills, spells and bonuses of a group.
    fn lists(&self, row: usize) -> [Vec<u16>; 3] {
        lists_of(self.b(GROUPS), row)
    }

    pub fn group(&self, who: usize, give: Give) -> Option<usize> {
        self.groups(who).into_iter().map(|g| g.0).find(|row| self.lists(*row)[give.list()].contains(&give.id()))
    }

    /// What the game says when a bonus is learned.
    pub fn words(&self, who: usize, at: usize) -> Option<String> {
        words_of(self.b(BOARD + who), at)
    }

    /// Everywhere this is on a board.
    pub fn users(&self, give: Give) -> Vec<(usize, usize)> {
        let of = |who: usize| self.tiles(who).into_iter().filter(|t| t.panel.is_some_and(|p| self.give(p) == give)).map(move |t| (who, t.at)).collect::<Vec<_>>();
        (0..PARTY.len()).flat_map(of).collect()
    }

    /// The boards with this tile: the two of Serena share some.
    fn boards_with(&self, panel: usize) -> Vec<(usize, usize)> {
        (0..PARTY.len()).flat_map(|w| self.tiles(w).into_iter().filter(|t| t.panel == Some(panel)).map(move |t| (w, t.at)).collect::<Vec<_>>()).collect()
    }

    /// The other board that shows the same tile.
    pub fn shared_with(&self, who: usize, panel: usize) -> Option<&'static str> {
        self.boards_with(panel).into_iter().find(|b| b.0 != who).map(|b| PARTY[b.0].name)
    }

    /// Everything a tile can give: what is on a board or learned by level, and every bonus.
    pub fn choices(&self) -> Vec<Give> {
        let mut out = BTreeSet::new();
        for row in 0..self.count(GROUPS) {
            let [skills, spells, _] = self.lists(row);
            out.extend(skills.iter().map(|i| Give::Skill(*i as u8)).chain(spells.iter().map(|i| Give::Spell(*i as u8))));
        }
        out.extend((0..self.count(LEARN)).flat_map(|c| self.learned_row(c)).map(|(_, s)| Give::Spell(s)));
        out.extend((0..self.count(PASSIVE)).map(|i| Give::Bonus(i as u16)));
        let named = |g: &Give| self.name(*g) != "No name";
        // one of each skill
        let mut out: Vec<Give> = out.into_iter().filter(named).filter(|g| self.twins(*g).first() == Some(g)).collect();
        out.sort_by_key(|g| (g.list(), self.name(*g)));
        out
    }

    fn learned_row(&self, row: usize) -> Vec<(u8, u8)> {
        learned_of(self.b(LEARN), row)
    }

    pub fn retail_learned(&self, who: usize) -> Vec<(u8, u8)> {
        self.retail.get(LEARN).map(|b| learned_of(b, PARTY[who].id as usize)).unwrap_or_default()
    }

    /// (level, spell), in the order the game lists them.
    pub fn learned(&self, who: usize) -> Vec<(u8, u8)> {
        self.learned_row(PARTY[who].id as usize)
    }

    // ------------------------------------------------------------------------------------- the unchanged game

    fn retail_panel(&self, panel: usize) -> &[u8] {
        self.retail.get(PANEL).and_then(|b| b.get(ROWS + panel * PANEL_SIZE..ROWS + (panel + 1) * PANEL_SIZE)).unwrap_or(&[])
    }

    pub fn retail_tiles(&self, who: usize) -> Vec<Tile> {
        self.retail.get(BOARD + who).map(|b| self.tiles_of(b, who)).unwrap_or_default()
    }

    /// Who has this in the unchanged game, on the board or by level.
    pub fn owners(&self, give: Give) -> Vec<usize> {
        let level = |w: usize| self.retail.get(LEARN).is_some_and(|b| matches!(give, Give::Spell(s) if learned_of(b, PARTY[w].id as usize).iter().any(|l| l.1 == s)));
        let twins: Vec<Give> = self.twins(give);
        let board = |w: usize| self.retail_tiles(w).iter().filter_map(|t| t.panel).any(|p| self.retail_panel(p).first().is_some() && twins.contains(&give_of(self.retail_panel(p))));
        (0..PARTY.len()).filter(|w| level(*w) || board(*w)).collect()
    }

    pub fn retail_cost(&self, panel: usize) -> Option<i64> {
        self.retail_panel(panel).get(6).map(|v| i64::from(*v))
    }

    pub fn retail_points(&self, panel: usize) -> Option<i64> {
        self.retail_panel(panel).get(7).map(|v| i64::from(*v))
    }

    pub fn retail_amount(&self, bonus: u16) -> i16 {
        self.retail.get(PASSIVE).map_or(0, |b| u16_at(b, self.passive(bonus) + 10) as i16)
    }

    /// `was`: the tiles of this board in the unchanged game.
    pub fn is_changed(&self, who: usize, t: &Tile, was: &[Tile]) -> bool {
        let Some(p) = t.panel else { return false };
        let bonus = if let Give::Bonus(i) = self.give(p) { self.amount(i) != self.retail_amount(i) } else { false };
        let words = || self.retail.get(BOARD + who).is_some_and(|b| words_of(b, t.at) != self.words(who, t.at));
        !was.contains(t) || self.retail_panel(p) != self.panel(p) || bonus || words()
    }

    /// What the mod changes, in words: skill panels, MP costs (with table and row), spells by level.
    pub fn changes_of(root: &Path) -> Changes {
        let dirs = Dirs::at(root.to_path_buf());
        let (mut now, mut old) = (SkillsPanel::default(), SkillsPanel::default());
        now.ensure_loaded(&dirs);
        old.ensure_loaded(&dirs);
        let mut out = Changes::default();
        if !now.ready() || !old.ready() || old.retail.iter().any(|b| b.is_empty()) {
            return out;
        }
        let retail = std::mem::take(&mut old.retail);
        old.docs.iter_mut().zip(retail).for_each(|(d, b)| d.bytes = b);

        let flags = super::editor::level_events::flag_names(root);
        let mut seen = BTreeSet::new();
        for (who, w) in PARTY.iter().enumerate() {
            let name = w.name;
            let was = old.tiles(who);
            for t in now.tiles(who) {
                let (Some(b), Some(n)) = (was.iter().find(|b| b.at == t.at), t.panel) else { continue };
                let gives = now.name(now.give(n));
                if let Some(o) = b.panel.filter(|o| *o != n) {
                    let first = old.name(old.give(o));
                    out.panels.push((format!("{name}: place of {first}"), first, gives.clone()));
                }
                let yes = |s: bool| if s { "yes" } else { "no" }.to_string();
                if b.secret != t.secret {
                    out.panels.push((format!("{name}, {gives}: secret tile"), yes(b.secret), yes(t.secret)));
                }
                if !seen.insert(n) {
                    continue;
                }
                let mut say = |what: &str, a: String, b: String| {
                    if a != b {
                        out.panels.push((format!("{name}, {gives}: {what}"), a, b));
                    }
                };
                let (og, ng) = (old.give(n), now.give(n));
                if og != ng {
                    say("on the tile", old.name(og), now.name(ng));
                }
                let points = |v: u8| format!("{v} point{}", if v == 1 { "" } else { "s" });
                say("price", points(old.cost(n)), points(now.cost(n)));
                say("refund of skill points", old.points(n).to_string(), now.points(n).to_string());
                say("opens", moment(old.opens(who, n), &flags), moment(now.opens(who, n), &flags));
                let group = |p: &Self, g| p.group(who, g).and_then(|r| p.groups(who).into_iter().find(|x| x.0 == r)).map_or("none".into(), |g| g.1);
                say("group", group(&old, og), group(&now, ng));
                // the same tile, wherever it was before
                if let Some(o) = was.iter().find(|o| o.panel == Some(n)) {
                    if o.icon != t.icon {
                        say("symbol", (o.icon + 1).to_string(), (t.icon + 1).to_string());
                    }
                    let same = !matches!(ng, Give::Bonus(i) if old.amount(i) != now.amount(i));
                    if og == ng && same && let (Some(a), Some(b)) = (old.words(who, o.at), now.words(who, t.at)) {
                        say("text when learned", plain(&a), plain(&b));
                    }
                }
            }
            let list = |p: &Self| p.learned(who).iter().map(|(l, s)| (*s, *l)).collect::<Vec<_>>();
            let (a, b) = (list(&old), list(&now));
            for (s, l) in b.iter().filter(|x| !a.contains(x)) {
                let before = a.iter().find(|x| x.0 == *s && !b.contains(x)).map_or("not learned".into(), |x| format!("level {}", x.1));
                out.levels.push((format!("{name}: {}", now.name(Give::Spell(*s))), before, format!("level {l}")));
            }
            for (s, l) in a.iter().filter(|x| !b.iter().any(|y| y.0 == x.0)) {
                out.levels.push((format!("{name}: {}", old.name(Give::Spell(*s))), format!("level {l}"), "not learned".into()));
            }
        }
        for i in 0..now.count(PASSIVE) as u16 {
            if now.amount(i) != old.amount(i) {
                let name = old.name(Give::Bonus(i));
                out.panels.push((format!("Bonus {name}: amount"), old.amount(i).to_string(), now.amount(i).to_string()));
            }
            for (about, what) in [(false, "name"), (true, "description")] {
                let (a, b) = (old.typed(Give::Bonus(i), about), now.typed(Give::Bonus(i), about));
                if a != b {
                    let words = |t: Option<String>| plain(&t.unwrap_or_default());
                    out.panels.push((format!("Bonus {}: {what}", old.name(Give::Bonus(i))), words(a), words(b)));
                }
            }
        }
        for i in 0..now.count(SKILL).min(REAL_SKILLS) as u8 {
            let give = Give::Skill(i);
            if let Some((a, b)) = old.weapon(give).zip(now.weapon(give)).filter(|(a, b)| a != b) {
                let word = |w: u8| Some(now.weapon_name(w)).filter(|n| !n.is_empty()).unwrap_or("nothing").to_string();
                out.weapons.push((i.into(), (format!("{} needs", now.name(give)), word(a), word(b))));
            }
        }
        let changed: Vec<u16> = (0..now.count(ACT) as u16).filter(|r| now.act_text(*r) != old.act_text(*r)).collect();
        if !changed.is_empty() {
            let all: Vec<Give> = (0..now.count(SKILL).min(255) as u8).map(Give::Skill).chain((0..now.count(SPELL).min(255) as u8).map(Give::Spell)).collect();
            for r in changed {
                let spot = Some((ACT, ROWS + 4 * usize::from(r)));
                let of = |about: bool| all.iter().find(|g| old.text_spot(**g, about) == spot).map(|g| old.name(*g));
                let what = match (of(false), of(true)) {
                    (Some(n), _) => format!("{n}: name"),
                    (None, Some(n)) => format!("{n}: description"),
                    (None, None) => "Text in battle".into(),
                };
                out.texts.push((r.into(), (what, plain(&old.act_text(r)), plain(&now.act_text(r)))));
            }
        }
        for (doc, table) in [(SKILL, "skill_param"), (SPELL, "spell")] {
            for i in 0..now.count(doc).min(255) as u8 {
                let give = if doc == SKILL { Give::Skill(i) } else { Give::Spell(i) };
                if let Some((a, b)) = old.mp(give).zip(now.mp(give)).filter(|(a, b)| a != b) {
                    out.mp.push((table, i.into(), (now.name(give), format!("{a} MP"), format!("{b} MP"))));
                }
            }
        }
        out
    }

    // ------------------------------------------------------------------------------------- editing

    /// One change, whatever tables it touches, as one undo step. While the same control is in use its changes stay one
    /// step: `change` starts again from what was there before.
    fn edit(&mut self, group: Option<egui::Id>, change: impl FnOnce(&mut Self)) {
        if group.is_some() && group == self.group && let Some(last) = self.undo.pop() {
            self.replay(&last, true);
        }
        let before: Vec<usize> = self.docs.iter().map(|d| d.edit_count()).collect();
        change(self);
        let step: Step = std::array::from_fn(|i| self.docs.get(i).map_or(0, |d| (d.edit_count() - before[i]) as u8));
        self.group = group;
        if step != [0; DOCS] {
            self.undo.push(step);
            self.redo.clear();
        }
    }

    fn replay(&mut self, step: &Step, back: bool) {
        for (d, n) in self.docs.iter_mut().zip(step) {
            for _ in 0..*n {
                if back { d.undo() } else { d.redo() };
            }
        }
    }

    pub fn step(&mut self, back: bool) {
        self.group = None;
        let from = if back { &mut self.undo } else { &mut self.redo };
        if let Some(step) = from.pop() {
            self.replay(&step, back);
            if back { self.redo.push(step) } else { self.undo.push(step) }
        }
    }

    /// The control of the newest step is no longer in use.
    pub(super) fn settle(&mut self, control: Option<egui::Id>) {
        if self.group.is_some() && self.group != control {
            self.group = None;
        }
    }

    fn put(&mut self, doc: usize, at: usize, new: &[u8]) {
        if let Some(d) = self.docs.get_mut(doc) {
            d.write_raw(at, new, vec![]);
        }
    }

    fn put_panel(&mut self, panel: usize, at: usize, new: &[u8]) {
        self.put(PANEL, ROWS + panel * PANEL_SIZE + at, new);
    }

    pub fn set_cost(&mut self, panel: usize, cost: u8, c: Option<egui::Id>) {
        self.edit(c, |p| p.put_panel(panel, 6, &[cost]));
    }

    pub fn set_points(&mut self, panel: usize, points: u8, c: Option<egui::Id>) {
        self.edit(c, |p| p.put_panel(panel, 7, &[points]));
    }

    pub fn set_mp(&mut self, give: Give, mp: u8, c: Option<egui::Id>) {
        self.edit(c, |p| {
            for (doc, at) in p.twins(give).into_iter().filter_map(Self::mp_at) {
                p.put(doc, at, &[mp]);
            }
        });
    }

    pub fn set_weapon(&mut self, give: Give, weapon: u8) {
        self.edit(None, |p| {
            for at in p.twins(give).into_iter().filter_map(Self::weapon_at) {
                p.put(SKILL, at, &[weapon]);
            }
        });
    }

    /// The same symbol on every board with the tile.
    pub fn set_icon(&mut self, panel: usize, icon: u8) {
        self.edit(None, |p| p.write_icon(panel, icon));
    }

    fn write_icon(&mut self, panel: usize, icon: u8) {
        for (w, at) in self.boards_with(panel) {
            self.put(BOARD + w, ROWS + at * TILE_SIZE + 24, &[icon]);
        }
    }

    pub fn set_secret(&mut self, who: usize, at: usize, secret: bool) {
        self.edit(None, |p| p.put(BOARD + who, ROWS + at * TILE_SIZE + 16, &[secret.into()]));
    }

    /// Opens the tile once a story flag is on; `None`: from the start.
    pub fn set_opens(&mut self, panel: usize, flag: Option<u16>) {
        self.edit(None, |p| {
            // the second flag closes the tile while it is on: the Hero without his powers, Erik without his memory
            let second = match (flag, u16_at(p.retail_panel(panel), 10)) {
                (Some(POWERS), _) => POWERS_LOST,
                (_, MEMORY_LOST) => MEMORY_LOST,
                _ => NONE,
            };
            let first = flag.unwrap_or(NONE);
            p.put_panel(panel, 8, &[first.to_le_bytes(), second.to_le_bytes()].concat());
            p.tie_groups(panel);
        });
    }

    /// A group that is hidden hides a tile that is not: it is freed with the first tile that opens at another time, and
    /// tied again with the last.
    fn tie_groups(&mut self, panel: usize) {
        // the game's own later flags in a group (401 in the Luminary) go with the group's
        let fits = |p: &Self, n: usize, flag: u16| {
            let first = u16_at(p.panel(n), 8);
            first == flag || (first != NONE && Some(first) == p.retail_opens(n))
        };
        for (who, _) in self.boards_with(panel) {
            let Some(row) = self.group(who, self.give(panel)) else { continue };
            let at = ROWS + row * GROUP_SIZE + 26;
            let was: Vec<u8> = self.retail[GROUPS].get(at..at + 4).map(<[u8]>::to_vec).unwrap_or_default();
            let Some(flag) = tied(&self.retail[GROUPS], row).then(|| u16_at(&was, 0)) else { continue };
            if !fits(self, panel, flag) {
                if self.group_waits(row) {
                    self.put(GROUPS, at, &[0xFF; 4]);
                }
            } else if self.tiles(who).iter().filter_map(|t| t.panel).filter(|n| self.group(who, self.give(*n)) == Some(row)).all(|n| fits(self, n, flag)) {
                self.put(GROUPS, at, &was);
            }
        }
    }

    pub fn set_amount(&mut self, bonus: u16, amount: i16, c: Option<egui::Id>) {
        self.edit(c, |p| {
            let old = p.amount(bonus);
            p.put(PASSIVE, p.passive(bonus) + 10, &amount.to_le_bytes());
            for (w, at) in p.users(Give::Bonus(bonus)) {
                if let Some(new) = p.words(w, at).and_then(|t| swap_number(&t, old, amount)) {
                    p.write_words(w, at, Some(&new));
                }
            }
        });
    }

    pub fn set_text(&mut self, give: Give, about: bool, text: &str, c: Option<egui::Id>) {
        let Some((doc, at)) = self.text_spot(give, about) else { return };
        self.edit(c, |p| {
            let b = p.b(doc);
            let was = follow(b, at).map(|t| text_at(b, t)).unwrap_or_default();
            if to_type(&was) == text {
                return;
            }
            // the original text is still in the file: going back leaves nothing behind
            if p.retail_typed(give, about).as_deref() == Some(text) && let Some(old) = p.retail[doc].get(at..at + 4).map(<[u8]>::to_vec) {
                p.put(doc, at, &old);
                if p.typed(give, about).as_deref() == Some(text) {
                    return;
                }
            }
            // a sign of the game's font in front of the name stays
            let sign: String = was.chars().take_while(|c| is_sign(*c)).collect();
            let mut new = format!("{sign}{}", from_typed(text));
            if was.contains('\r') {
                new = new.replace('\n', "\r\n");
            }
            let Some(d) = p.docs.get_mut(doc) else { return };
            let mut tail = vec![b'@'; d.bytes.len().next_multiple_of(4) - d.bytes.len()];
            // the sign in front of every text of the game's files
            tail.extend(b"&&&&");
            let ptr = (d.bytes.len() + tail.len() - at) as u32;
            tail.extend(new.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
            while tail.len() % 4 != 0 {
                tail.push(b'@');
            }
            d.write_raw(at, &ptr.to_le_bytes(), tail);
        });
    }

    pub fn set_words(&mut self, who: usize, at: usize, text: &str, c: Option<egui::Id>) {
        self.edit(c, |p| p.write_words(who, at, Some(text)));
    }

    fn write_words(&mut self, who: usize, at: usize, text: Option<&str>) {
        if self.words(who, at).as_deref() == text {
            return;
        }
        let Some(d) = self.docs.get_mut(BOARD + who) else { return };
        let head = ROWS + at * TILE_SIZE;
        let Some(text) = text else {
            d.write_raw(head, &[0; 8], vec![]);
            return;
        };
        let mut tail = vec![b'@'; d.bytes.len().next_multiple_of(4) - d.bytes.len()];
        let from = d.bytes.len() + tail.len();
        // {one text, 8 on, filler, nothing, nothing, the text 8 on, filler}
        for word in [1u32, 8, 0x2626_2626, 0, 0, 8, 0x2626_2626] {
            tail.extend(word.to_le_bytes());
        }
        tail.extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        while tail.len() % 4 != 0 {
            tail.push(b'@');
        }
        let ptr = (from - (head + 4)) as u32;
        d.write_raw(head, &[1u32.to_le_bytes(), ptr.to_le_bytes()].concat(), tail);
    }

    fn write_lists(&mut self, row: usize, lists: [Vec<u16>; 3]) {
        let old = self.lists(row);
        for (k, list) in lists.into_iter().enumerate() {
            if list == old[k] {
                continue;
            }
            let Some(d) = self.docs.get_mut(GROUPS) else { return };
            let head = ROWS + row * GROUP_SIZE + 8 * k;
            let bytes: Vec<u8> = if k == 2 { list.iter().flat_map(|i| i.to_le_bytes()).collect() } else { list.iter().map(|i| *i as u8).collect() };
            if let Some(from) = follow(&d.bytes, head + 4).filter(|_| list.len() == old[k].len()) {
                d.write_raw(from, &bytes, vec![]);
                continue;
            }
            write_list(d, head, list.len(), &bytes);
        }
    }

    /// Puts something into a group of a character, in the place of `old` if no tile gives that any more.
    fn regroup(&mut self, who: usize, old: Option<Give>, new: Give, row: usize) {
        for (r, _) in self.groups(who) {
            let mut lists = self.lists(r);
            if r != row {
                lists[new.list()].retain(|i| *i != new.id());
            }
            let gone = old.filter(|o| *o != new && !self.tiles(who).iter().any(|t| t.panel.is_some_and(|p| self.give(p) == *o)));
            if let Some(at) = gone.and_then(|o| Some((o.list(), lists[o.list()].iter().position(|i| *i == o.id())?))) {
                if r == row && at.0 == new.list() && !lists[at.0].contains(&new.id()) {
                    lists[at.0][at.1] = new.id();
                } else {
                    lists[at.0].remove(at.1);
                }
            }
            if r == row && !lists[new.list()].contains(&new.id()) {
                lists[new.list()].push(new.id());
            }
            self.write_lists(r, lists);
        }
    }

    pub fn set_group(&mut self, who: usize, give: Give, row: usize) {
        self.edit(None, |p| p.regroup(who, None, give, row));
    }

    /// The tile gives something else. Symbol, group and the text of a bonus follow.
    pub fn set_give(&mut self, panel: usize, new: Give) {
        let old = self.give(panel);
        if old != new {
            self.edit(None, |p| p.write_give(panel, old, new));
        }
    }

    fn write_give(&mut self, panel: usize, old: Give, new: Give) {
        let boards = self.boards_with(panel);
        let groups: Vec<_> = boards.iter().map(|(w, _)| self.group(*w, new).or(self.group(*w, old)).or(self.groups(*w).first().map(|g| g.0))).collect();
        let like = self.users(new).first().copied();
        let (skill, spell, bonus) = match new {
            Give::Skill(i) => (i, 0xFF, NONE),
            Give::Spell(i) => (0xFF, i, NONE),
            Give::Bonus(i) => (0xFF, 0xFF, i),
        };
        self.put_panel(panel, 0, &[new.list() as u8, skill, spell]);
        self.put_panel(panel, 4, &bonus.to_le_bytes());
        let icon = like.and_then(|(w, at)| self.tile_at(w, at)).map(|t| t.icon);
        if let Some(i) = icon {
            self.write_icon(panel, i);
        }
        let words = matches!(new, Give::Bonus(_)).then(|| like.and_then(|(w, at)| self.words(w, at)).unwrap_or_else(|| format!("{}!", self.name(new))));
        for ((w, at), group) in boards.into_iter().zip(groups) {
            self.write_words(w, at, words.as_deref());
            if let Some(row) = group {
                self.regroup(w, Some(old), new, row);
            }
        }
    }

    /// Two tiles trade places. What belongs to the place stays: secret or not, and when it opens.
    pub fn swap(&mut self, who: usize, a: usize, b: usize) {
        if a != b {
            self.edit(None, |p| p.write_swap(who, a, b));
        }
    }

    fn write_swap(&mut self, who: usize, a: usize, b: usize) {
        let (Some(ta), Some(tb)) = (self.tile_at(who, a), self.tile_at(who, b)) else { return };
        let (Some(pa), Some(pb)) = (ta.panel, tb.panel) else { return };
        let (wa, wb) = (self.words(who, a), self.words(who, b));
        for (at, panel, icon) in [(a, pb, tb.icon), (b, pa, ta.icon)] {
            let head = ROWS + at * TILE_SIZE;
            self.put(BOARD + who, head + 8, &(panel as u16).to_le_bytes());
            self.put(BOARD + who, head + 24, &[icon]);
        }
        self.write_words(who, a, wb.as_deref());
        self.write_words(who, b, wa.as_deref());
        let flags = |p: &Self, n: usize| p.panel(n)[8..12].to_vec();
        let (fa, fb) = (flags(self, pa), flags(self, pb));
        if fa != fb {
            self.put_panel(pa, 8, &fb);
            self.put_panel(pb, 8, &fa);
        }
    }

    /// The tile as the unchanged game has it. A tile that was moved goes back first.
    pub fn original(&mut self, who: usize, at: usize) {
        self.edit(None, |p| {
            let Some(was) = p.retail_tiles(who).into_iter().find(|t| t.at == at) else { return };
            let Some(panel) = was.panel else { return };
            if let Some(now) = p.tiles(who).into_iter().find(|t| t.panel == Some(panel)).filter(|t| t.at != at) {
                p.write_swap(who, now.at, at);
            }
            let row = p.retail_panel(panel).to_vec();
            let old = p.give(panel);
            let new = give_of(&row);
            if old != new {
                p.write_give(panel, old, new);
            }
            p.put_panel(panel, 0, &row);
            if let Give::Bonus(i) = new {
                p.put(PASSIVE, p.passive(i) + 10, &p.retail_amount(i).to_le_bytes());
            }
            p.put(BOARD + who, ROWS + at * TILE_SIZE + 16, &[was.secret.into()]);
            p.write_icon(panel, was.icon);
            let words = words_of(&p.retail[BOARD + who], at);
            for (w, at) in p.boards_with(panel) {
                p.write_words(w, at, words.as_deref());
                let home = p.groups(w).into_iter().map(|g| g.0).find(|g| lists_of(&p.retail[GROUPS], *g)[new.list()].contains(&new.id()));
                if let Some(row) = home {
                    p.regroup(w, None, new, row);
                }
                p.tie_groups(panel);
            }
        });
    }

    /// New list of spells learned by level; sorted by level, as the game's are.
    pub fn set_learned(&mut self, who: usize, mut list: Vec<(u8, u8)>, c: Option<egui::Id>) {
        list.sort_by_key(|l| l.0);
        self.edit(c, |p| {
            let head = ROWS + PARTY[who].id as usize * 8;
            let bytes: Vec<u8> = list.iter().flat_map(|l| [l.0, l.1]).collect();
            let same = p.learned(who).len() == list.len();
            let Some(d) = p.docs.get_mut(LEARN) else { return };
            match follow(&d.bytes, head + 4).filter(|_| same) {
                Some(from) => d.write_raw(from, &bytes, vec![]),
                None => write_list(d, head, list.len(), &bytes),
            }
        });
    }

    // ------------------------------------------------------------------------------------- saving

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn steps(&self) -> usize {
        self.undo.len()
    }

    pub fn has_unsaved(&self) -> bool {
        self.docs.iter().any(|d| d.unsaved())
    }

    pub(crate) fn rescue(&self) -> Vec<Rescue> {
        self.docs.iter().filter_map(|d| d.rescue()).collect()
    }

    pub(crate) fn put_back(&mut self, dirs: &Dirs, t: &Rescue) -> Result<(), String> {
        self.ensure_loaded(dirs);
        let mut done = Err("the table does not open".to_string());
        self.edit(None, |p| {
            if let Some(d) = p.docs.iter_mut().find(|d| d.rel == t.rel) {
                done = d.put_back(t);
            }
        });
        done
    }

    pub(super) fn start_save(&mut self, root: &Path) {
        let saves: Vec<TableSave> = self.docs.iter().filter(|d| d.unsaved()).map(|d| d.save()).collect();
        if saves.is_empty() || self.save_job.is_some() {
            return;
        }
        if let Some(e) = saves.iter().find_map(|s| s.write_copy(root).err()) {
            (self.status, self.status_bad) = (e, true);
            return;
        }
        self.group = None;
        let (tx, rx) = std::sync::mpsc::channel();
        self.save_job = Some(rx);
        (self.status, self.status_bad) = ("Saving the skills\u{2026}".into(), false);
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let run = saves.into_iter().try_for_each(|s| {
                let rel = s.rel.clone();
                s.run(&root).map(|_| ()).map_err(|e| format!("{rel}: {e}"))
            });
            let _ = tx.send(run.map(|()| "Saved to the mod".into()));
        });
    }

    pub fn save_error(&self) -> Option<&str> {
        self.status_bad.then_some(self.status.as_str())
    }

    pub fn saving(&self) -> bool {
        self.save_job.is_some()
    }

    /// True when a save just reached the mod.
    pub(crate) fn poll_save(&mut self) -> bool {
        let Some(done) = crate::ui::quit::finished(&mut self.save_job) else { return false };
        self.status_bad = done.is_err();
        self.status = done.unwrap_or_else(|e| e);
        if !self.status_bad {
            self.stamps = (0..DOCS).map(|d| stamp(&self.root, &rel(d))).collect();
        }
        !self.status_bad
    }
}

fn learned_of(b: &[u8], row: usize) -> Vec<(u8, u8)> {
    let at = ROWS + row * 8;
    let Some(from) = follow(b, at + 4) else { return vec![] };
    (0..u32_at(b, at)).filter_map(|i| Some((*b.get(from + 2 * i)?, *b.get(from + 2 * i + 1)?))).collect()
}

fn lists_of(b: &[u8], row: usize) -> [Vec<u16>; 3] {
    std::array::from_fn(|k| {
        let at = ROWS + row * GROUP_SIZE + 8 * k;
        let Some(from) = follow(b, at + 4) else { return vec![] };
        (0..u32_at(b, at)).map(|i| if k == 2 { u16_at(b, from + 2 * i) } else { b.get(from + i).copied().unwrap_or(0).into() }).collect()
    })
}

/// The story decides whether the game shows a group.
fn tied(b: &[u8], row: usize) -> bool {
    let at = ROWS + row * GROUP_SIZE + 26;
    b.len() >= at + 4 && u16_at(b, at) != NONE
}

fn give_of(p: &[u8]) -> Give {
    match p[0] {
        0 => Give::Skill(p[1]),
        1 => Give::Spell(p[2]),
        _ => Give::Bonus(u16_at(p, 4)),
    }
}

fn words_of(b: &[u8], at: usize) -> Option<String> {
    let head = ROWS + at * TILE_SIZE;
    let list = follow(b, head + 4).filter(|_| u32_at(b, head) == 1)?;
    follow(b, list + 20).map(|t| text_at(b, t).replace('\r', ""))
}

/// A new list at the end of the table for the {count, pointer} at `head`.
fn write_list(d: &mut TableDoc, head: usize, n: usize, bytes: &[u8]) {
    if n == 0 {
        d.write_raw(head, &[0; 8], vec![]);
        return;
    }
    let mut tail = vec![b'@'; d.bytes.len().next_multiple_of(4) - d.bytes.len()];
    let ptr = (d.bytes.len() + tail.len() - (head + 4)) as u32;
    tail.extend(bytes);
    while tail.len() % 4 != 0 {
        tail.push(b'@');
    }
    d.write_raw(head, &[(n as u32).to_le_bytes(), ptr.to_le_bytes()].concat(), tail);
}

pub fn save_active(app: &mut ViewerApp) {
    let root = app.dirs.root.clone();
    app.panels.skills.start_save(&root);
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    // out of the app while it is drawn: the game's font needs both
    let mut p = std::mem::take(&mut app.panels.skills);
    super::skills_view::page(app, &mut p, ui);
    app.panels.skills = p;
}
