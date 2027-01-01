//! The changes of the mod in words, by the thing they change: a level, a monster, an item. The files they are in do not
//! matter to a reader; [`Card::files`] keeps them for the tooltip.

use crate::ui::panels::shopkeeper::Own;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use dqxi_formats::change_rows::{self, Names, Row, Value};
use dqxi_formats::edits::{self, Edit, Loaded};
use dqxi_formats::merge_code::{self, CodePart};
use dqxi_formats::table::Schemas;

use crate::ui::code_changes::Of;
use crate::ui::panels::level_kind::readable_level;

/// Kinds of things, in the order they are listed.
pub const GROUPS: [(&str, &str); 10] = [
    ("Levels", "level"),
    ("Monsters", "monster"),
    ("Monster groups and battles", "group"),
    ("Items", "item"),
    ("Characters", "character"),
    ("Chests and finds", "chest or find"),
    ("Quests, skills and other lists", "entry"),
    ("Texts and stories", "text or script"),
    ("The game's code", "function"),
    ("Other pictures, models and sounds", "file"),
];
const LEVELS: usize = 0;
const MONSTERS: usize = 1;
const BATTLES: usize = 2;
const ITEMS: usize = 3;
const PEOPLE: usize = 4;
const FINDS: usize = 5;
const LISTS: usize = 6;
pub const STORY: usize = 7;
/// every function is a line here
pub const PROGRAM: usize = 8;
const FILES: usize = 9;

/// (index of the record, index of its edit or the whole record)
pub type Source = (usize, Option<usize>);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub what: String,
    pub was: Option<String>,
    pub now: Option<String>,
    /// what has to be taken back to undo only this line
    pub undo: Vec<Source>,
    /// it can be shown line by line
    pub code: Option<Of>,
    /// what this is, in a sentence
    pub about: String,
    /// how much of it is different
    pub much: String,
}

#[derive(Clone, Debug, Default)]
pub struct Card {
    pub group: usize,
    pub name: String,
    pub lines: Vec<Line>,
    pub undo: BTreeSet<Source>,
    pub files: BTreeSet<String>,
    /// a part of it cannot be undone alone
    pub stuck: Option<&'static str>,
}

impl Card {
    /// "Level, price and look"
    pub fn summary(&self) -> String {
        let mut names: Vec<String> = Vec::new();
        if let Some(was) = self.lines.iter().find(|l| l.what == "Name").and_then(|l| l.was.clone()) {
            return format!("instead of {was}");
        }
        if self.group == BATTLES && self.lines.iter().any(|l| l.what.starts_with("Monster")) {
            return "Who appears, how many and how often".into();
        }
        if self.group == PROGRAM {
            return String::new();
        }
        for l in &self.lines {
            if !names.contains(&l.what) {
                names.push(l.what.clone());
            }
        }
        let more = names.len().saturating_sub(3);
        names.truncate(3);
        for n in names.iter_mut().skip(1) {
            let mut c = n.chars();
            if let Some(first) = c.next().filter(|_| !n.contains(": ") && !n.starts_with("HP") && !n.starts_with("MP") && !n.starts_with("2D") && !n.starts_with("3D")) {
                *n = first.to_lowercase().chain(c).collect();
            }
        }
        let list = names.join(", ");
        if more > 0 { format!("{list} and {more} more") } else { list }
    }

    pub fn matches(&self, search: &str) -> bool {
        let has = |s: &str| s.to_lowercase().contains(search);
        has(&self.name) || self.files.iter().any(|f| has(f)) || self.lines.iter().any(|l| has(&l.what) || has(&l.about) || l.was.as_deref().is_some_and(has) || l.now.as_deref().is_some_and(has))
    }
}

/// What the names come from; read off the UI thread.
#[derive(Default)]
struct Words {
    names: Names,
    schemas: Option<Schemas>,
    areas: BTreeMap<String, String>,
    chests: serde_json::Value,
    people: serde_json::Value,
    looks: serde_json::Value,
    models: BTreeMap<String, String>,
    shops: BTreeMap<usize, String>,
    keepers: Vec<Own>,
}

impl Words {
    fn load(root: &Path) -> Words {
        let json = |p: &str| std::fs::read(root.join("game_assets").join(p)).ok().and_then(|d| serde_json::from_slice::<serde_json::Value>(&d).ok()).unwrap_or_default();
        let schemas = Schemas::load(root).ok();
        let mut w = Words {
            names: schemas.as_ref().map(|s| change_rows::names(root, s)).unwrap_or_default(),
            schemas,
            areas: serde_json::from_value(json("maps/area_names.json")).unwrap_or_default(),
            chests: dqxi_formats::editor_index::chest_users(root).map(Into::into).unwrap_or_default(),
            people: json("maps/npc_usage.json"),
            looks: json("maps/entity_models.json")["npc_tables"].take(),
            models: serde_json::from_value(json("models/model_names.json")).unwrap_or_default(),
            shops: Default::default(),
            keepers: crate::ui::panels::shopkeeper::read(root),
        };
        for o in &w.keepers {
            let region = (o.region - 1).to_string();
            let look = w.looks[&region][usize::try_from(o.like).unwrap_or(usize::MAX)].clone();
            if let (Some(l), Ok(id)) = (w.looks.get_mut(&region).and_then(|r| r.as_array_mut()), usize::try_from(o.id)) && id < l.len() {
                l[id] = look;
            }
            if let Some(p) = w.people.get_mut(&region).and_then(|r| r.as_object_mut()) {
                p.insert(o.id.to_string(), serde_json::json!([o.level]));
            }
        }
        w
    }

    fn item(&self, n: usize) -> String {
        if n == 0xFFFF { "nothing".into() } else { self.names.items.get(n).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| format!("item {n}")) }
    }

    fn monster(&self, n: usize) -> String {
        if n == 0xFFFF { "nobody".into() } else { self.names.monsters.get(n).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| format!("Monster {n}")) }
    }

    fn area(&self, code: &str) -> String {
        self.areas.get(code).cloned().unwrap_or_else(|| code.to_string())
    }
}

/// How a field of a table is called on the pages of the editor.
fn field_words(table: &str, field: &str) -> String {
    let (base, n) = match field.rsplit_once('_') {
        Some((b, n)) if n.parse::<u32>().is_ok() => (b, format!(" {n}")),
        _ => (field, String::new()),
    };
    let known = match (table, base) {
        ("enemy_base", "family_id" | "variant" | "model" | "monster_family") if base != "monster_family" => "Look",
        ("enemy_base", "monster_family") => "Family",
        ("enemy_base", "scale") => "Size",
        (_, "resist") => "Resistances",
        (_, "battle_multiplier") => "Size and position in battle",
        (_, "head_bone" | "focus_bone" | "body_bone" | "root_bone" | "hit_bone") => "Where hits and effects show",
        (_, "aura") => "Glow",
        (_, "exp") => "Experience",
        (_, "hp") => "HP",
        (_, "mp") => "MP",
        (_, "max_hp") => "Extra HP",
        (_, "max_mp") => "Extra MP",
        (_, "drop_common") => "Common drop",
        (_, "drop_rare") => "Rare drop",
        (_, "drop_common_rate") => "Chance of the common drop",
        (_, "drop_rare_rate") => "Chance of the rare drop",
        ("enemy_battleAction", "slot" | "ai_prob_table" | "actions_min" | "actions_max" | "multi_action_chance") => "What it does in battle",
        ("item", "battle_model" | "field_model" | "model_variant") => "Look",
        ("item", "effect_1_id" | "effect_1_val" | "effect_2_id" | "effect_2_val" | "effect_3_id" | "effect_3_val" | "effect_4_id" | "effect_4_val") => "Special effects",
        ("item", "equip_mask") => "Who can wear it",
        ("item", "group" | "item_kind" | "equip_slot") => "Kind of item",
        ("item", "buy_price") => "Price in shops",
        ("item", "sell_price") => "Price when sold",
        ("encount_table", "monster") => return format!("Monster{n}"),
        ("encount_table", _) => "How many, how often and when",
        ("shop", "talk_style") => "What the shopkeeper says",
        ("shop", "item") => "For sale",
        ("shop", "act_2_shop" | "act_3_shop") => "Goods of a later act",
        ("npc_list", "model" | "model_variant") => "Look",
        ("npc_list", "word" | "param" | "byte") => "Behaviour",
        ("item", "icon") => "Picture in menus",
        ("scenario_battle", "battle_zone") => "Place of the battle",
        ("fixed_drop_param" | "glitter_drop_param", "item") => "Holds",
        ("fixed_drop_param", "count") => "How many",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let s = field.replace('_', " ");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

const LOOK_ONLY: [&str; 13] = [
    "Look", "Resistances", "Size and position in battle", "Where hits and effects show", "Glow", "What it does in battle", "Special effects", "Who can wear it", "Kind of item",
    "How many, how often and when", "Behaviour", "Picture in menus", "Place of the battle",
];

fn short(s: &str) -> String {
    let one = s.replace("{CR}", " ").split_whitespace().collect::<Vec<_>>().join(" ");
    if one.is_empty() {
        "nothing".into()
    } else if one.chars().count() > 140 {
        format!("{}\u{2026}", one.chars().take(140).collect::<String>())
    } else {
        one
    }
}

const PANELS: &str = "Skill panels";
const MP_COSTS: &str = "MP costs and weapons of skills";
const SKILL_TEXTS: &str = "Names and descriptions of skills";
const SPELL_LEVELS: &str = "Spells learned by level";

const SHOP_LINES: &str = "What shopkeepers say";

struct Deck<'a> {
    list: &'a [Loaded],
    w: Words,
    cards: BTreeMap<(usize, String), Card>,
}

impl Deck<'_> {
    fn card(&mut self, group: usize, name: &str, record: usize) -> &mut Card {
        let path = self.list[record].record.path().trim_end_matches(".json").to_string();
        let c = self.cards.entry((group, name.to_string())).or_insert_with(|| Card { group, name: name.into(), ..Default::default() });
        c.files.insert(path);
        c
    }

    /// One line; the same one twice is kept once.
    fn put(&mut self, group: usize, name: &str, sources: &[Source], line: Line) {
        let c = self.card(group, name, sources[0].0);
        c.undo.extend(sources.iter().copied());
        match c.lines.iter_mut().find(|l| l.what == line.what && l.was == line.was && l.now == line.now) {
            Some(l) => l.undo.extend(line.undo),
            None => c.lines.push(line),
        }
    }

    fn say(&mut self, group: usize, name: &str, record: usize, what: &str) {
        self.put(group, name, &[(record, None)], Line { what: what.into(), ..Default::default() });
    }

    fn rows(&mut self, i: usize, rows: &[Row]) -> bool {
        let list = self.list;
        let r = &list[i].record;
        let table = r.part.as_deref().unwrap_or("").trim_end_matches(".bxon").to_string();
        for row in rows {
            let n = row.row;
            let now_of = |f: &str| row.values.iter().find(|v| v.field == f).and_then(|v| v.now.clone()).filter(|t| !t.is_empty());
            let (group, name) = match table.as_str() {
                "item" | "battle_item" => (ITEMS, self.w.item(n)),
                "enemy_base" | "enemy_battle" | "enemy_battleAction" => (MONSTERS, self.w.monster(n)),
                "enemy_category" => match self.w.names.families.get(&n) {
                    Some(m) => (MONSTERS, self.w.monster(*m)),
                    None => (MONSTERS, format!("Kind of monster {n}")),
                },
                "encount_table" => (BATTLES, format!("Monster group {n}")),
                "scenario_battle" => (BATTLES, format!("Story battle {n}")),
                "fixed_drop_param" | "glitter_drop_param" => {
                    let what = if table.starts_with("fixed") { "Chest or pot" } else { "Sparkly spot" };
                    let level = self.w.chests[n.to_string()][0].as_str().filter(|_| table.starts_with("fixed"));
                    (FINDS, match level {
                        Some(l) => format!("{what} {n} in {}", readable_level(l, false)),
                        None => format!("{what} {n}"),
                    })
                }
                "shop" => (LISTS, self.w.shops.get(&n).map_or_else(|| format!("Shop {n}"), |t| format!("Shop: {t}"))),
                "npc_list" => (PEOPLE, self.person_key(i, n)),
                "level_map" => match crate::ui::panels::editor::map_name(n as i64) {
                    Some(l) => (LEVELS, readable_level(&l, false)),
                    None => (LEVELS, format!("Level {n}")),
                },
                _ => {
                    let title = self.title(i).unwrap_or_else(|| words(&table));
                    let own = ["name", "display_name", "summary"].iter().find_map(|f| now_of(f));
                    let name = own.or_else(|| r.edits.iter().find(|e| e.row == Some(n)).and_then(|e| e.name.clone()));
                    (LISTS, match name {
                        Some(name) => format!("{title}: {}", short(&name)),
                        None => format!("{title}: entry {n}"),
                    })
                }
            };
            if row.edits.is_empty() && row.values.is_empty() {
                continue;
            }
            let all: Vec<Source> = if row.edits.is_empty() { vec![(i, None)] } else { row.edits.iter().map(|e| (i, Some(*e))).collect() };
            let mut lines: Vec<Line> = Vec::new();
            if row.new {
                lines.push(Line { what: "New".into(), now: row.copy_of.filter(|_| table == "item" || table == "enemy_base").map(|c| format!("made from {}", if table == "item" { self.w.item(c) } else { self.w.monster(c) })), ..Default::default() });
            }
            for v in &row.values {
                let line = self.line(&table, v, |f| r.edits.iter().position(|e| e.row == Some(n) && e.field.as_deref() == Some(f)).map(|e| (i, Some(e))));
                match lines.iter_mut().find(|l| l.what == line.what && l.was == line.was && l.now == line.now) {
                    Some(l) => l.undo.extend(line.undo),
                    None => lines.push(line),
                }
            }
            if row.unknown > 0 {
                let what = match table.as_str() {
                    "level_map" => "Level settings",
                    "enemy_category" => "Look",
                    "npc_list" => "Behaviour",
                    "enemy_battleAction" => "What it does in battle",
                    _ => "Other settings",
                };
                lines.push(Line { what: what.into(), ..Default::default() });
            }
            if lines.is_empty() {
                // the same texts at another place of the file
                continue;
            }
            for l in lines {
                self.put(group, &name, &all, l);
            }
            let c = self.card(group, &name, i);
            if row.shared {
                c.stuck = Some("This change also reaches into the entry next to it, so it cannot be undone alone");
            }
        }
        true
    }

    fn title(&self, i: usize) -> Option<String> {
        let r = &self.list[i].record;
        let name = format!("{}/{}.json", r.file.trim_end_matches(".pack"), r.part.as_deref()?.trim_end_matches(".bxon"));
        Some(self.w.schemas.as_ref()?.get(&name)?.entry.get("title")?.as_str()?.to_string())
    }

    fn line(&self, table: &str, v: &Value, source: impl Fn(&str) -> Option<Source>) -> Line {
        let what = field_words(table, &v.field);
        let undo = source(&v.field).into_iter().collect();
        if LOOK_ONLY.contains(&what.as_str()) {
            return Line { what, undo, ..Default::default() };
        }
        let base = v.field.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches('_');
        let show = |t: &Option<String>| {
            t.as_ref().map(|t| match (base, t.parse::<usize>()) {
                ("item" | "reward_item" | "drop_common" | "drop_rare", Ok(n)) => self.w.item(n),
                ("monster" | "enemy", Ok(n)) => self.w.monster(n),
                ("drop_common_rate" | "drop_rare_rate", Ok(n)) => crate::ui::panels::monsters::DROP_RATE_LABELS.get(n).map_or_else(|| t.clone(), |l| l.to_string()),
                _ => short(t),
            })
        };
        Line { what, was: show(&v.was), now: show(&v.now), undo, ..Default::default() }
    }

    /// The name and, behind a tab, the number, as several people can have one name.
    fn person_key(&self, i: usize, n: usize) -> String {
        format!("{}\t{n}", self.person(i, n))
    }

    /// Never by what they say, only by the name tag the mod gives them.
    fn person(&self, i: usize, n: usize) -> String {
        let r = &self.list[i].record;
        let region = r.file.rsplit('/').next().and_then(|f| f.trim_start_matches('r').trim_end_matches(".pack").parse::<usize>().ok()).unwrap_or(0);
        // the lists count the areas from 0, the files from 1
        let region = region.saturating_sub(1).to_string();
        let tag = self.list.iter().filter(|l| l.record.file == r.file).flat_map(|l| &l.record.edits).filter(|e| e.character == Some(n) && e.place.is_none()).find_map(|e| speaker(e.now.as_ref()?));
        let animal = self.w.looks[&region][n].as_str().is_some_and(|m| m.starts_with("ani"));
        let who = tag.unwrap_or_else(|| format!("{} {n}", if animal { "Animal" } else { "Person" }));
        match self.w.people[&region][n.to_string()][0].as_str() {
            Some(l) => format!("{who} in {}", readable_level(l, false)),
            None => who,
        }
    }

    fn talks(&mut self, i: usize) {
        let list = self.list;
        let r = &list[i].record;
        let book = r.part.as_deref().is_some_and(|p| p.starts_with("book"));
        for (k, e) in r.edits.iter().enumerate() {
            let Some(n) = e.character else {
                self.bytes(i, k, e);
                continue;
            };
            let (group, name) = if book { (STORY, format!("Book {n}")) } else { (PEOPLE, self.person_key(i, n)) };
            let line = match (&e.place, &e.now) {
                (Some(_), now) => Line { what: "Text".into(), was: e.was.as_ref().and_then(|v| v.as_str()).map(short), now: now.as_ref().and_then(|v| v.as_str()).map(short), ..Default::default() },
                (None, now) => {
                    let mut said = Vec::new();
                    texts(now.as_ref().unwrap_or(&serde_json::Value::Null), &mut said);
                    Line { what: "New conversation".into(), now: Some(short(&said.join(" / "))).filter(|_| !said.is_empty()), ..Default::default() }
                }
            };
            self.put(group, &name, &[(i, Some(k))], Line { undo: vec![(i, Some(k))], ..line });
        }
    }

    /// A change that is only known as bytes, in a file that belongs to nothing else.
    fn bytes(&mut self, i: usize, k: usize, e: &Edit) {
        let r = &self.list[i].record;
        let title = self.title(i).unwrap_or_else(|| words(r.inner.as_deref().or(r.part.as_deref()).unwrap_or(&r.file)));
        if let Some(t) = e.now.as_ref().and_then(|v| v.as_str()).filter(|_| e.place.is_some()) {
            let line = Line { what: "Text".into(), was: e.was.as_ref().and_then(|v| v.as_str()).map(short), now: Some(short(t)), undo: vec![(i, Some(k))], ..Default::default() };
            return self.put(STORY, &title, &[(i, Some(k))], line);
        }
        self.put(LISTS, &title, &[(i, Some(k))], Line { what: "Details".into(), ..Default::default() });
    }

    fn level(&mut self, i: usize, level: &str) {
        let list = self.list;
        let r = &list[i].record;
        let name = readable_level(level, false);
        if r.part.as_deref() == Some("level3d.bxon") && !r.edits.is_empty() {
            let mut other = false;
            for (k, e) in r.edits.iter().enumerate().filter(|(_, e)| !e.is_second(&r.edits)) {
                match e.what.as_ref().filter(|_| e.kind.is_some()) {
                    Some(w) => {
                        let mut c = w.chars();
                        let what: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
                        let show = |v: &Option<serde_json::Value>| v.as_ref().map(|v| v.as_f64().map_or_else(|| v.to_string(), |f| ((f * 100.0).round() / 100.0).to_string()));
                        self.put(LEVELS, &name, &[(i, None)], Line { what, was: show(&e.was), now: show(&e.now), undo: vec![(i, Some(k))], ..Default::default() });
                    }
                    None => other = true,
                }
            }
            if other {
                self.say(LEVELS, &name, i, "Objects, characters and monsters in it");
            }
            return;
        }
        let what = match (r.file.split('/').next().unwrap_or(""), r.part.as_deref()) {
            ("level3d", _) => "Objects, characters and monsters in it",
            ("level2d", Some("leveldmap.bxon")) => "2D version: tiles and walls",
            ("level2d", _) => "2D version: objects and characters",
            _ => "2D version: tile pictures",
        };
        self.say(LEVELS, &name, i, what);
    }

    fn file(&mut self, i: usize) {
        let r = &self.list[i].record;
        let file = r.file.clone();
        let stem = file.rsplit('/').next().unwrap_or(&file).split('.').next().unwrap_or("").to_string();
        let base = ["_h", "_l", "_fld", "_btl", "_3d", "_2d"].iter().find_map(|e| stem.strip_suffix(e)).unwrap_or(&stem).to_string();
        let is_level = |s: &str| s.len() == 9 && s.as_bytes()[4] == b'_';
        if let Some(l) = file.strip_prefix("3d/bg/").and(is_level(&base).then_some(&base)) {
            return self.say(LEVELS, &readable_level(l, false), i, "3D room: its model, walls or light");
        }
        if file.starts_with("ui/map/") && is_level(&base) {
            return self.say(LEVELS, &readable_level(&base, false), i, "Map on the bottom screen");
        }
        if file.starts_with("3d/") {
            let what = if file.contains("/motion/") { "Movements" } else { "3D model" };
            // several monsters can share a model: the one the mod changes is meant
            let of: Vec<usize> = self.w.names.monster_models.range(base.clone()..).take_while(|(k, _)| k.starts_with(&base)).flat_map(|(_, m)| m.clone()).collect();
            let own = |m: &&usize| self.list.iter().any(|l| l.record.part.as_deref() == Some("enemy_base.bxon") && l.record.edits.iter().any(|e| e.row == Some(**m)));
            if let Some(m) = of.iter().find(own).or(of.first()).copied() {
                return self.say(MONSTERS, &self.w.monster(m), i, what);
            }
            if let Some(n) = self.w.names.item_models.get(&base).copied() {
                return self.say(ITEMS, &self.w.item(n), i, what);
            }
            let kind = if base.starts_with("cha") || base.starts_with("ani") { "Character model" } else if base.starts_with('m') { "Monster model" } else { "3D model" };
            let name = self.w.models.get(&base).map_or_else(|| format!("{kind} {base}"), |n| format!("{n} ({kind})"));
            return self.say(FILES, &name, i, what);
        }
        if file.starts_with("ui/item/") && let Some(n) = self.w.names.item_models.get(&stem).copied() {
            return self.say(ITEMS, &self.w.item(n), i, "Picture in menus");
        }
        if let Some(area) = file.strip_prefix("script/") {
            let area = area.trim_end_matches(".pack");
            if let Some(part) = r.part.clone().filter(|p| p.ends_with(".cnut")) {
                let what = if part == "script.cnut" { "What happens there".into() } else { format!("Script {}", part.trim_end_matches(".cnut")) };
                return self.put(STORY, &format!("Script of {}", self.w.area(area)), &[(i, None)], Line { what, undo: vec![(i, None)], code: Some(Of::Script(file, part)), ..Default::default() });
            }
            return self.say(STORY, &format!("Script of {}", self.w.area(area)), i, "What happens there");
        }
        if r.part.as_deref() == Some("ui_map_param.bxon") {
            return self.say(LISTS, "Bottom-screen maps", i, "Names, sizes and positions of the maps");
        }
        if let Some(t) = r.part.as_deref().filter(|p| p.ends_with(".bxon")).map(|p| self.title(i).unwrap_or_else(|| words(p))) {
            if r.part.as_deref() == Some("shop_msg.bxon") {
                return self.say(LISTS, SHOP_LINES, i, "Lines of your own");
            }
            return self.say(LISTS, &t, i, "Details");
        }
        let (name, what) = match file.split('/').next().unwrap_or("") {
            "2d" => (format!("2D picture {stem}"), "Picture"),
            "ui" => (format!("Screen or menu {stem}"), "Picture or layout"),
            "sound" => (format!("Sound {stem}"), "Sound"),
            _ => (file.clone(), "File"),
        };
        self.say(FILES, &name, i, what);
    }

    /// Skill panels, MP costs and spells by level. The tables of the panels belong together: they go back together.
    /// `true` for the records it has put into words.
    fn skills(&mut self, root: &Path) -> Vec<bool> {
        let list = self.list;
        let part = |i: usize| (list[i].record.file.as_str(), list[i].record.part.as_deref().unwrap_or("").trim_end_matches(".bxon"));
        let only = |i: usize, fields: &[&str]| !list[i].record.edits.is_empty() && list[i].record.edits.iter().all(|e| e.field.as_deref().is_some_and(|f| fields.contains(&f)));
        let ours: Vec<Option<&str>> = (0..list.len())
            .map(|i| match part(i) {
                ("syscmn.pack", "panel" | "panel_line") => Some(PANELS),
                ("ui/panel_3d.pack", p) if p.starts_with("panel_") && p != "panel_icon_conv" => Some(PANELS),
                ("gamecmn.pack", "passive_skill") if only(i, &["effect_value", "effect_flag", "name", "description"]) => Some(PANELS),
                ("syscmn.pack", "player_spell") => Some(SPELL_LEVELS),
                ("gamecmn.pack", "battle_act_text") if !list[i].record.edits.is_empty() && list[i].record.edits.iter().all(|e| text_row(e).is_some()) => Some(SKILL_TEXTS),
                ("gamecmn.pack", "skill_param") if only(i, &["+0x2EC.u32", "+0x294.u32"]) => Some(MP_COSTS),
                ("gamecmn.pack", "spell") if only(i, &["+0xEC.u32"]) => Some(MP_COSTS),
                _ => None,
            })
            .collect();
        if ours.iter().all(|o| o.is_none()) {
            return vec![false; list.len()];
        }
        let said = crate::ui::panels::skills::SkillsPanel::changes_of(root);
        let all = |name: &str| -> Vec<Source> { (0..list.len()).filter(|i| ours[*i] == Some(name)).map(|i| (i, None)).collect() };
        for (name, lines) in [(PANELS, said.panels), (SPELL_LEVELS, said.levels)] {
            let sources = all(name);
            if sources.is_empty() {
                continue;
            }
            for (i, _) in &sources {
                self.card(LISTS, name, *i);
            }
            let lines = if lines.is_empty() { vec![Line { what: "Details".into(), ..Default::default() }] } else { lines.into_iter().map(|(what, was, now)| Line { what, was: Some(was), now: Some(now), undo: vec![], ..Default::default() }).collect() };
            for l in lines {
                self.put(LISTS, name, &sources, l);
            }
        }
        for (i, _) in all(MP_COSTS).into_iter().chain(all(SKILL_TEXTS)) {
            let (table, card) = (part(i).1, ours[i].unwrap_or(MP_COSTS));
            for (k, e) in list[i].record.edits.iter().enumerate() {
                let of = if card == SKILL_TEXTS {
                    said.texts.iter().find(|m| Some(m.0) == text_row(e)).map(|m| m.1.clone())
                } else if e.field.as_deref() == Some("+0x294.u32") {
                    said.weapons.iter().find(|m| Some(m.0) == e.row).map(|m| m.1.clone())
                } else {
                    said.mp.iter().find(|m| m.0 == table && Some(m.1) == e.row).map(|m| m.2.clone())
                };
                let undo = vec![(i, Some(k))];
                let line = match of {
                    Some((what, was, now)) => Line { what, was: Some(was), now: Some(now), undo: undo.clone(), ..Default::default() },
                    None => Line { what: "Details".into(), undo: undo.clone(), ..Default::default() },
                };
                self.put(LISTS, card, &undo, line);
            }
        }
        ours.iter().map(|o| o.is_some()).collect()
    }

    /// A character with a shop of its own goes only after the level that uses it, and its shop only after both.
    fn own_shops(&mut self) {
        for o in std::mem::take(&mut self.w.keepers) {
            let file = format!("param/region/r{:03}.pack", o.region);
            let Some(i) = self.list.iter().position(|l| l.record.file == file) else { continue };
            let used = self.list.iter().any(|l| edits::level_of(&l.record.file) == Some(o.level.as_str()));
            let person = (PEOPLE, self.person_key(i, o.id as usize));
            let shop = o.shop.and_then(|s| Some((LISTS, format!("Shop: {}", self.w.shops.get(&s)?))));
            let there = self.cards.contains_key(&person);
            if used && let Some(c) = self.cards.get_mut(&person) {
                c.stuck = Some("The level still uses this character: undo the level first");
            }
            if there && let Some(c) = shop.and_then(|s| self.cards.get_mut(&s)) {
                c.stuck = Some("A character still opens this shop: undo the character first");
            }
        }
    }

    fn code(&mut self, root: &Path, i: usize) {
        let l = &self.list[i];
        if l.record.edits.is_empty() {
            return self.put(PROGRAM, "The whole program", &[(i, None)], Line { what: "Shows every difference".into(), code: Some(Of::Program(None)), ..Default::default() });
        }
        let shop = |k: usize| l.record.edits[k].range().is_some_and(|r| dqxi_formats::shop_talk::in_reader(r.start + dqxi_formats::codebin::BASE as usize));
        if (0..l.record.edits.len()).any(shop) {
            self.say(LISTS, SHOP_LINES, i, "Lines of your own");
            self.card(LISTS, SHOP_LINES, i).stuck = Some("Delete your own lines on the Shops page");
        }
        let parts = match merge_code::parts(root, l) {
            Ok(p) => p,
            Err(e) => return self.put(PROGRAM, CHANGED, &[(i, None)], Line { what: "Shows every difference".into(), about: e, code: Some(Of::Program(None)), ..Default::default() }),
        };
        for p in parts.iter().filter(|p| !p.edits.iter().all(|k| shop(*k))) {
            let sources: Vec<Source> = p.edits.iter().map(|k| (i, Some(*k))).collect();
            let (card, line) = part(p);
            self.put(PROGRAM, card, &sources, line);
        }
    }
}

const CHANGED: &str = "Functions of the game that work differently";
const OWN: &str = "New code that the mod brings along";
const VALUES: &str = "Values of the program";

/// One function in words, and the card it belongs on.
fn part(p: &CodePart) -> (&'static str, Line) {
    let code = Some(Of::Program(Some(p.at)));
    let n = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    if p.own {
        let users = match &p.used_by[..] {
            [] => "other code of the mod".to_string(),
            [a] => a.clone(),
            [all @ .., last] => format!("{} and {last}", all.join(", ")),
        };
        let about = if p.name.is_empty() { "It is behind the game's own code.".to_string() } else { format!("It uses the space of {}, a function the game has twice or does not need.", p.name) };
        return (OWN, Line { what: format!("Used by {users}"), about, much: n(p.changed, "instruction"), code, ..Default::default() });
    }
    if p.name.is_empty() {
        return (VALUES, Line { what: format!("At 0x{:08X}", p.at), much: n(p.changed, "value"), code, ..Default::default() });
    }
    let mut about = if p.about.is_empty() { "Nobody has written down yet what it does.".to_string() } else { p.about.clone() };
    if p.leads {
        about = format!("Goes on in the mod's own code. {about}");
    }
    (CHANGED, Line { what: p.name.clone(), about, much: format!("{} of {} instructions", p.changed, p.size.max(p.changed)), code, ..Default::default() })
}

/// The row of a text in a file that only holds texts: "row[12].0 text".
fn text_row(e: &Edit) -> Option<usize> {
    e.place.as_deref()?.strip_prefix("row[")?.split_once(']')?.0.parse().ok()
}

/// "enemy_action_array.bxon" in words.
fn words(part: &str) -> String {
    match part.rsplit('/').next().unwrap_or(part).split('.').next().unwrap_or(part) {
        "enemy_action_array" => "Skills monsters choose from".into(),
        "field_material" => "Ground and surface materials".into(),
        "level_map" => "List of levels".into(),
        s => {
            let s = s.replace('_', " ");
            let mut c = s.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    }
}

fn speaker(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::Object(o) => o.get("speaker").and_then(|s| s.as_str()).filter(|s| !s.trim().is_empty()).map(str::to_string).or_else(|| o.values().find_map(speaker)),
        serde_json::Value::Array(a) => a.iter().find_map(speaker),
        _ => None,
    }
}

fn texts(v: &serde_json::Value, out: &mut Vec<String>) {
    match v {
        serde_json::Value::Object(o) => o.iter().for_each(|(k, v)| match v.as_str() {
            Some(t) if k == "text" && !t.trim().is_empty() => out.push(t.into()),
            _ => texts(v, out),
        }),
        serde_json::Value::Array(a) => a.iter().for_each(|v| texts(v, out)),
        _ => {}
    }
}

pub fn cards(root: &Path, list: &[Loaded]) -> Vec<Card> {
    let mut d = Deck { list, w: Words::load(root), cards: BTreeMap::new() };
    if list.iter().any(|l| l.record.part.as_deref() == Some("shop.bxon")) {
        d.w.shops = crate::ui::panels::shops::ShopsPanel::titles(root);
    }
    let done = d.skills(root);
    for (i, l) in list.iter().enumerate().filter(|(i, _)| !done[*i]) {
        let r = &l.record;
        let talks = r.part.as_deref().is_some_and(|p| p.ends_with("_ie.bxon")) && !r.edits.is_empty();
        if r.file == "code.bin" {
            d.code(root, i);
        } else if let Some(level) = edits::level_of(&r.file).map(str::to_string) {
            d.level(i, &level);
        } else if talks {
            d.talks(i);
        } else {
            let rows = d.w.schemas.as_ref().and_then(|s| change_rows::changed(root, s, l)).filter(|_| r.part.as_deref() != Some("ui_map_param.bxon"));
            let known = r.part.as_deref().is_some_and(|p| ["enemy_category.bxon", "level_map.bxon", "npc_list.bxon"].contains(&p)) || d.title(i).is_some();
            match rows {
                Some(rows) if known => _ = d.rows(i, &rows),
                _ if r.edits.iter().any(|e| e.place.is_some()) => r.edits.iter().enumerate().for_each(|(k, e)| d.bytes(i, k, e)),
                _ => d.file(i),
            }
        }
    }
    d.own_shops();
    // who is in a monster group says more than its number
    let mut out: Vec<Card> = d.cards.into_values().collect();
    let people: Vec<String> = out.iter().filter_map(|c| c.name.split_once('\t').map(|(n, _)| n.to_string())).collect();
    for c in &mut out {
        if let Some((name, n)) = c.name.clone().split_once('\t') {
            let twice = people.iter().filter(|p| *p == name).count() > 1;
            c.name = if twice { format!("{name} (character {n})") } else { name.into() };
        }
        c.lines.sort_by_key(|l| l.what != "Name");
        if c.group == BATTLES {
            let who: Vec<&str> = c.lines.iter().filter(|l| l.what.starts_with("Monster")).filter_map(|l| l.now.as_deref()).filter(|n| *n != "nobody").collect();
            if !who.is_empty() {
                c.name = format!("{} ({})", who.join(", "), c.name.to_lowercase());
            }
        }
        c.stuck = c.stuck.or_else(|| c.undo.iter().find_map(|(r, e)| edits::fixed(&list[*r].record, e.map(|e| &list[*r].record.edits[e]))));
    }
    out.sort_by(|a, b| (a.group, a.name.to_lowercase()).cmp(&(b.group, b.name.to_lowercase())));
    out
}

/// "4 levels, 6 monsters and 1 item"
pub fn counted(cards: &[Card]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (g, (_, one)) in GROUPS.iter().enumerate() {
        let of = cards.iter().filter(|c| c.group == g);
        let n = if g == PROGRAM { of.map(|c| c.lines.len()).sum() } else { of.count() };
        let (one, many) = match *one {
            "entry" => ("other entry", "other entries".to_string()),
            "text or script" => ("text or script", "texts and scripts".into()),
            "group" => ("monster group", "monster groups".into()),
            "chest or find" => ("chest", "chests".into()),
            "file" => ("other file", "other files".into()),
            "function" => ("place in the game's code", "places in the game's code".into()),
            o => (o, format!("{o}s")),
        };
        if n > 0 {
            parts.push(format!("{n} {}", if n == 1 { one } else { &many }));
        }
    }
    match parts.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prints the list for a real project: `DQXI_ROOT=... cargo test -- --ignored --nocapture my_changes`.
    #[test]
    #[ignore]
    fn my_changes_of_a_project() {
        let root = std::path::PathBuf::from(std::env::var("DQXI_ROOT").unwrap());
        crate::ui::panels::editor::load_entities(&root);
        let t = std::time::Instant::now();
        let list = cards(&root, &edits::list(&root).unwrap());
        println!("{:?}  Your mod changes {}.", t.elapsed(), counted(&list));
        for c in list {
            println!("[{}] {} -- {}{}", GROUPS[c.group].0, c.name, c.summary(), c.stuck.map_or(String::new(), |s| format!("  !! {s}")));
            for l in c.lines.iter().take(9) {
                println!("      {} : {:?} -> {:?} {} | {} | {}", l.what, l.was, l.now, l.undo.len(), l.much, l.about);
            }
        }
    }
}
