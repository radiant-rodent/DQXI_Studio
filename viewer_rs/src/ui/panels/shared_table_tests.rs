//! The Tables page and a specialised page can edit the same table; saving one must keep what the other saved.
//! Drives the real pages in a temporary project, without a window.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::tables::TablesPanel;
use crate::data::tables::{Field, FieldType, TableDoc, Value};
use crate::utils::Dirs;

struct Project(Dirs);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}

impl Project {
    /// A project with one retail pack, its extracted tables and the field names; `None` without game data.
    fn new(name: &str, pack: &str) -> Option<Project> {
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
        let root = std::env::temp_dir().join(format!("dqxi_shared_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let packs = real.join("game_data/packs").join(pack);
        let mut files: Vec<PathBuf> = vec![format!("game_data/romfs/{pack}.pack").into(), "tools/table_schemas.json".into()];
        for f in std::fs::read_dir(packs).ok()?.flatten().filter(|f| f.path().is_file()) {
            files.push(Path::new("game_data/packs").join(pack).join(f.file_name()));
        }
        for f in files {
            let to = root.join(&f);
            std::fs::create_dir_all(to.parent()?).ok()?;
            std::fs::copy(real.join(&f), to).ok()?;
        }
        Some(Project(Dirs { root, ..Dirs::detect() }))
    }

    fn root(&self) -> &Path {
        &self.0.root
    }

    fn open(&self, rel: &str) -> TableDoc {
        TableDoc::open(&self.0, rel).unwrap()
    }

    /// The Tables page with `rel` open.
    fn tables(&self, rel: &str) -> TablesPanel {
        let mut t = TablesPanel::default();
        t.doc = Some(self.open(rel));
        t
    }

    /// The table as it is in the mod's pack (not the mirror).
    fn in_mod(&self, rel: &str) -> TableDoc {
        let (pack, member) = dqxi_formats::modfs::pack_of(rel);
        let pk = dqxi_formats::pack::Pack::parse(&std::fs::read(self.root().join("mod/romfs").join(pack)).unwrap()).unwrap();
        let mut doc = self.open(rel);
        doc.bytes = pk.data(pk.entries.iter().find(|e| e.name == member).unwrap()).to_vec();
        doc
    }
}

fn field(d: &TableDoc, name: &str) -> Field {
    d.field(name).unwrap_or_else(|| panic!("no field {name}")).clone()
}

fn set(d: &mut Option<TableDoc>, row: usize, name: &str, v: i64) {
    let d = d.as_mut().unwrap();
    let f = field(d, name);
    d.set(row, &f, &Value::Int(v)).unwrap();
}

fn set_text(d: &mut Option<TableDoc>, row: usize, name: &str, v: &str) {
    let d = d.as_mut().unwrap();
    let f = field(d, name);
    d.set(row, &f, &Value::Text(v.into())).unwrap();
}

fn int(d: &TableDoc, row: usize, name: &str) -> i64 {
    match d.value(row, &field(d, name)) {
        Value::Int(v) => v,
        _ => panic!("{name} is no number"),
    }
}

fn text(d: &TableDoc, row: usize, name: &str) -> String {
    d.text_value(row, &field(d, name))
}

/// A 4-byte column of a table without field names.
fn word(offset: usize) -> Field {
    Field { name: "word".into(), offset, ty: FieldType::U32, read_only: false, range: None, labels: vec![], reference: None, confidence: String::new(), why: String::new() }
}

macro_rules! finish {
    ($($page:expr),+) => {$({
        let until = Instant::now() + Duration::from_secs(60);
        while $page.saving() {
            $page.poll_save();
            assert!(Instant::now() < until, "a save hangs");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!($page.save_error().map(|e| e.to_string()), None);
    })+};
}

const ITEM: &str = "syscmn/item.json";

#[test]
fn items_and_tables_saved_together_keep_both() {
    let Some(p) = Project::new("items", "syscmn") else { return };
    let (mut items, mut tables) = (super::items::ItemsPanel::default(), p.tables(ITEM));
    items.doc = Some(p.open(ITEM));
    // same row, neighbouring fields, and new texts of different length on both sides
    set(&mut items.doc, 5, "attack", 321);
    set_text(&mut items.doc, 5, "name", "Sword of the first page");
    set(&mut tables.doc, 5, "defence", 77);
    set_text(&mut tables.doc, 6, "name", "Shield");
    set_text(&mut tables.doc, 5, "description", "Written by the second page");
    items.start_save(p.root());
    tables.start_save(p.root());
    finish!(items, tables);
    let check = |attack: i64| {
        let m = p.in_mod(ITEM);
        assert_eq!((int(&m, 5, "attack"), int(&m, 5, "defence")), (attack, 77));
        assert_eq!([text(&m, 5, "name"), text(&m, 6, "name"), text(&m, 5, "description")], ["Sword of the first page", "Shield", "Written by the second page"]);
    };
    check(321);
    // later saves of either page, which still hold what they read at the start
    set(&mut items.doc, 5, "attack", 400);
    items.start_save(p.root());
    finish!(items);
    check(400);
    set(&mut tables.doc, 7, "buy_price", 1234);
    tables.start_save(p.root());
    finish!(tables);
    check(400);
    let m = p.in_mod(ITEM);
    assert_eq!(int(&m, 7, "buy_price"), 1234);
    // everything else is untouched
    let retail = p.open(ITEM).row_count();
    assert_eq!(m.row_count(), retail);
}

#[test]
fn taking_an_edit_back_reaches_the_mod() {
    let Some(p) = Project::new("back", "syscmn") else { return };
    let before = int(&p.open(ITEM), 5, "attack");
    let (mut items, mut tables) = (super::items::ItemsPanel::default(), p.tables(ITEM));
    items.doc = Some(p.open(ITEM));
    set(&mut items.doc, 5, "attack", 321);
    set_text(&mut items.doc, 5, "name", "First name");
    items.start_save(p.root());
    finish!(items);
    set(&mut tables.doc, 6, "attack", 55);
    tables.start_save(p.root());
    finish!(tables);
    set(&mut items.doc, 5, "attack", before);
    // the undone text and the next one lie at the same place of the page's copy
    assert!(items.doc.as_mut().unwrap().undo() && items.doc.as_mut().unwrap().undo());
    set(&mut items.doc, 5, "attack", before);
    set_text(&mut items.doc, 5, "name", "Other name");
    items.start_save(p.root());
    finish!(items);
    let m = p.in_mod(ITEM);
    assert_eq!((int(&m, 5, "attack"), int(&m, 6, "attack")), (before, 55));
    assert_eq!(text(&m, 5, "name"), "Other name");
}

#[test]
fn monsters_and_tables_keep_both() {
    let Some(p) = Project::new("monsters", "gamecmn") else { return };
    let rel = "gamecmn/enemy_base.json";
    let (mut mon, mut tables) = (super::monsters::MonstersPanel::default(), p.tables(rel));
    mon.base = Some(p.open(rel));
    set(&mut mon.base, 3, "level", 42);
    set(&mut tables.doc, 3, "variant", 5);
    set(&mut tables.doc, 4, "level", 43);
    mon.start_save(p.root());
    finish!(mon);
    tables.start_save(p.root());
    finish!(tables);
    let m = p.in_mod(rel);
    assert_eq!((int(&m, 3, "level"), int(&m, 3, "variant"), int(&m, 4, "level")), (42, 5, 43));
}

#[test]
fn monster_sizes_and_tables_keep_both() {
    let Some(p) = Project::new("sizes", "gamecmn") else { return };
    let rel = "gamecmn/enemy_category.json";
    let mut mon = super::monsters::MonstersPanel::default();
    mon.ensure_loaded(&p.0);
    let mut tables = p.tables(rel);
    let doc = tables.doc.as_mut().unwrap();
    doc.set(2, &word(0x44), &Value::Int(2.5f32.to_bits() as i64)).unwrap();
    let at = 0x2C + 2 * doc.row_size + 0x38;
    mon.category_bytes[at..at + 4].copy_from_slice(&1.5f32.to_le_bytes());
    tables.start_save(p.root());
    finish!(tables);
    mon.start_save(p.root());
    finish!(mon);
    let m = p.in_mod(rel);
    assert_eq!([m.value(2, &word(0x38)), m.value(2, &word(0x44))], [1.5f32, 2.5].map(|f| Value::Int(f.to_bits() as i64)));
}

#[test]
fn quests_and_tables_keep_both() {
    let Some(p) = Project::new("quests", "gamecmn") else { return };
    let rel = "gamecmn/quest_param.json";
    let (mut quests, mut tables) = (super::quests::QuestsPanel::default(), p.tables(rel));
    quests.param_doc = Some(p.open(rel));
    set(&mut tables.doc, 2, "reward_count", 7);
    set(&mut quests.param_doc, 2, "reward_item", 11);
    tables.start_save(p.root());
    finish!(tables);
    quests.start_save(p.root());
    finish!(quests);
    let m = p.in_mod(rel);
    assert_eq!((int(&m, 2, "reward_item"), int(&m, 2, "reward_count")), (11, 7));
}

#[test]
fn title_conditions_and_tables_keep_both() {
    let Some(p) = Project::new("titles", "gamecmn") else { return };
    let rel = "gamecmn/achievement.json";
    let (mut titles, mut tables) = (super::titles::TitlesPanel::default(), p.tables(rel));
    titles.doc = Some(p.open(rel));
    set_text(&mut tables.doc, 4, "display_name", "A title from the Tables page");
    titles.set_conditions(3, &[(1, 500), (2, 600)]);
    tables.start_save(p.root());
    finish!(tables);
    titles.start_save(p.root());
    finish!(titles);
    let m = p.in_mod(rel);
    assert_eq!(text(&m, 4, "display_name"), "A title from the Tables page");
    titles.doc = Some(m);
    assert_eq!(titles.read_conditions(3).iter().map(|c| (c.1, c.2)).collect::<Vec<_>>(), [(1, 500), (2, 600)]);
}

#[test]
fn recipes_and_tables_keep_both() {
    let Some(p) = Project::new("recipes", "gamecmn") else { return };
    let rel = "gamecmn/recipe.json";
    let mut recipes = super::recipes::RecipesPanel::default();
    recipes.ensure_loaded(&p.0);
    let mut tables = p.tables(rel);
    // the first result of recipe 5 on the Tables page, its pearls and ingredients on the Recipes page
    tables.doc.as_mut().unwrap().set(5, &word(0), &Value::Int(0x0001_0021)).unwrap();
    recipes.recipes[5].rework_pearls = 33;
    recipes.recipes[5].ingredients = vec![(1, 2), (3, 4), (5, 6)];
    tables.start_save(p.root());
    finish!(tables);
    recipes.start_save(p.root());
    finish!(recipes);
    // and once more from the Tables page, whose copy has the old layout
    tables.doc.as_mut().unwrap().set(6, &word(0), &Value::Int(0x0001_0022)).unwrap();
    tables.start_save(p.root());
    finish!(tables);
    let m = p.in_mod(rel);
    assert_eq!([m.value(5, &word(0)), m.value(6, &word(0))], [Value::Int(0x0001_0021), Value::Int(0x0001_0022)]);
    let mut again = super::recipes::RecipesPanel::default();
    again.ensure_loaded(&p.0);
    assert!(again.recipes[5].rework_pearls == 33 && again.recipes[5].ingredients == [(1, 2), (3, 4), (5, 6)], "the recipe edits are gone");
}

#[test]
fn costumes_and_tables_keep_both() {
    let Some(p) = Project::new("costumes", "gamecmn") else { return };
    let rel = super::items_costume::REL;
    let (mut items, mut tables) = (super::items::ItemsPanel::default(), p.tables(rel));
    items.costume.ensure(p.root());
    let mut look = items.costume.look((0, 1));
    look.model = 12;
    items.costume.set_look((0, 1), look);
    let doc = tables.doc.as_mut().unwrap();
    doc.set(1, &word(8), &Value::Int(0x4000_0017)).unwrap();
    tables.start_save(p.root());
    finish!(tables);
    items.start_save(p.root());
    finish!(items);
    let m = dqxi_formats::costume::Costumes::parse(&p.in_mod(rel).bytes).unwrap();
    assert_eq!((m.0[0][1].model, m.0[1][0].model), (12, 0x17));
}

const LEVEL: &str = "b002_101a";
const COLOURS: &str = "gamecmn/level_3dBGTime.json";
const HERO_COLOURS: &str = "gamecmn/level_3dCharaTime.json";
const GROUPS: &str = "gamecmn/encount_table.json";
const CHESTS: &str = "fieldcmn/fixed_drop_param.json";
const SPARKLES: &str = "fieldcmn/glitter_drop_param.json";

/// A project in which a level can be saved to the mod.
fn level_project(name: &str) -> Option<Project> {
    let p = Project::new(name, "gamecmn")?;
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
    for f in [
        "game_data/romfs/fieldcmn.pack".to_string(),
        "game_data/packs/fieldcmn/fixed_drop_param.bxon".into(),
        "game_data/packs/fieldcmn/glitter_drop_param.bxon".into(),
        format!("game_data/romfs/level3d/{LEVEL}.pack"),
        format!("game_data/packs/level3d/{LEVEL}/level3d.bxon"),
    ] {
        let to = p.root().join(&f);
        std::fs::create_dir_all(to.parent()?).ok()?;
        std::fs::copy(real.join(&f), to).ok()?;
    }
    p.draft(&format!("{LEVEL}.json"), serde_json::json!({"edits": [], "ops": []}));
    Some(p)
}

impl Project {
    fn draft(&self, name: &str, v: serde_json::Value) {
        let dir = self.root().join("editor_projects");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), v.to_string()).unwrap();
    }

    /// Save to mod of the level, as the Level Editor runs it.
    fn save_level(&self) {
        let project = self.root().join(format!("editor_projects/{LEVEL}.json")).to_string_lossy().into_owned();
        let args = ["replace", "--family", "map", "--asset", LEVEL, "--file", &project, "--stage"].map(String::from);
        let out = dqxi_formats::asset_replace::run(self.root(), &args).unwrap();
        let v = serde_json::to_value(&out.result).unwrap();
        assert_eq!(v["ok"], true, "{v}");
    }

    /// Changes one 4-byte value on the Tables page and saves.
    fn edit_word(&self, rel: &str, row: usize, offset: usize, v: u32) {
        let mut t = self.tables(rel);
        t.doc.as_mut().unwrap().set(row, &word(offset), &Value::Int(v as i64)).unwrap();
        t.start_save(self.root());
        finish!(t);
    }

    fn word_in_mod(&self, rel: &str, row: usize, offset: usize) -> u32 {
        match self.in_mod(rel).value(row, &word(offset)) {
            Value::Int(v) => v as u32,
            _ => unreachable!(),
        }
    }
}

/// The three floats at `offset` of the first row, as the original game has them.
fn colour(p: &Project, rel: &str, offset: usize) -> [f32; 3] {
    let d = std::fs::read(p.root().join("game_data/packs").join(rel).with_extension("bxon")).unwrap();
    std::array::from_fn(|k| f32::from_le_bytes(d[0x2C + offset + 4 * k..][..4].try_into().unwrap()))
}

#[test]
fn level_saves_keep_colours_of_the_tables_page() {
    let Some(p) = level_project("colours") else { return };
    // preset 1, phase 2: the level changes the main ambient light and the hero's; its draft holds the whole phase
    let (bg, hero) = ((72 + 2 * 18) * 4, (24 + 2 * 6) * 4);
    let entry = |amb: [f32; 3], hero_amb: [f32; 3]| {
        serde_json::json!({"entries": [{"preset": 1, "phase": 2,
            "bg_main_amb": amb, "bg_main_dif": colour(&p, COLOURS, bg + 12),
            "bg_area_amb": colour(&p, COLOURS, bg + 24), "bg_area_dif": colour(&p, COLOURS, bg + 36),
            "chara_amb": hero_amb, "chara_dif": colour(&p, HERO_COLOURS, hero + 12)}]})
    };
    // the Tables page: another colour of the same phase, one the level view does not have, and another preset
    p.edit_word(COLOURS, 0, bg + 12, 0.25f32.to_bits());
    p.edit_word(COLOURS, 0, bg + 48, 0.125f32.to_bits());
    p.edit_word(COLOURS, 0, 4 * 72 * 4, 0.75f32.to_bits());
    p.edit_word(HERO_COLOURS, 0, hero + 16, 0.375f32.to_bits());
    let tables_kept = || {
        let got = [(COLOURS, bg + 12), (COLOURS, bg + 48), (COLOURS, 4 * 72 * 4), (HERO_COLOURS, hero + 16)].map(|(r, o)| f32::from_bits(p.word_in_mod(r, 0, o)));
        assert_eq!(got, [0.25, 0.125, 0.75, 0.375], "colours of the Tables page");
    };
    let level = |rel: &str, o: usize| f32::from_bits(p.word_in_mod(rel, 0, o));
    p.draft("day_cycle.json", entry([0.5, 0.6, 0.7], [0.1, 0.2, 0.3]));
    p.save_level();
    assert_eq!((level(COLOURS, bg), level(HERO_COLOURS, hero + 8)), (0.5, 0.3));
    tables_kept();
    // one colour goes back to the original
    p.draft("day_cycle.json", entry([0.5, 0.6, 0.7], colour(&p, HERO_COLOURS, hero)));
    p.save_level();
    assert_eq!((level(COLOURS, bg), level(HERO_COLOURS, hero + 8)), (0.5, colour(&p, HERO_COLOURS, hero)[2]));
    tables_kept();
    // all of them do: the draft is gone
    std::fs::remove_file(p.root().join("editor_projects/day_cycle.json")).unwrap();
    p.save_level();
    assert_eq!(level(COLOURS, bg), colour(&p, COLOURS, bg)[0]);
    tables_kept();
}

#[test]
fn level_saves_keep_loot_and_monster_groups_of_the_tables_page() {
    let Some(p) = level_project("loot") else { return };
    let retail = p.open(CHESTS);
    let half = |row: usize, o: usize| u16::from_le_bytes(retail.row_bytes(row).unwrap()[o..o + 2].try_into().unwrap());
    let groups = p.open(GROUPS);
    let id = u32::from_le_bytes(groups.row_bytes(9).unwrap()[0x5C..0x60].try_into().unwrap()).to_string();
    // Tables: gold and coins of chest row 72, another row, another sparkly spot, two values of two monster groups
    p.edit_word(CHESTS, 72, 4, 0x0007_0064);
    p.edit_word(CHESTS, 80, 0, 0x0003_0011);
    p.edit_word(SPARKLES, 30, 0, 0x400F_0022);
    let mut t = p.tables(GROUPS);
    set(&mut t.doc, 9, "monster_6", 77);
    set(&mut t.doc, 10, "monster_1", 78);
    t.start_save(p.root());
    finish!(t);
    let tables_kept = || {
        assert_eq!([p.word_in_mod(CHESTS, 72, 4), p.word_in_mod(CHESTS, 80, 0), p.word_in_mod(SPARKLES, 30, 0)], [0x0007_0064, 0x0003_0011, 0x400F_0022]);
        let m = p.in_mod(GROUPS);
        assert_eq!((int(&m, 9, "monster_6"), int(&m, 10, "monster_1")), (77, 78));
    };
    // the level: item and count of chest row 72 (its draft has the whole row), a sparkly spot, the first monster of group 9
    let slots: Vec<serde_json::Value> = (0..6)
        .map(|s| {
            let r = &groups.row_bytes(9).unwrap()[s * 10..s * 10 + 10];
            let monster = if s == 0 { 5 } else { u16::from_le_bytes([r[0], r[1]]) };
            serde_json::json!({"monster": monster, "min": r[2].max(1), "max": r[3].max(1), "cond": if r[4..8] == [0; 4] { [1, 0, 0, 0] } else { [r[4], r[5], r[6], r[7]] }, "weight": r[8]})
        })
        .collect();
    let mut rows = serde_json::Map::new();
    rows.insert(id, serde_json::json!({"slots": slots}));
    p.draft("encounter_tables.json", serde_json::json!({"rows": rows}));
    p.draft("loot_tables.json", serde_json::json!({
        "fixed_drop_param": {"72": {"item": 9, "count": 4, "gold": half(72, 4), "coins": half(72, 6)}},
        "glitter_drop_param": {"31": {"item": 12}}}));
    p.save_level();
    let m = p.in_mod(GROUPS);
    assert_eq!((p.word_in_mod(CHESTS, 72, 0), p.word_in_mod(SPARKLES, 31, 0) as u16, int(&m, 9, "monster_1")), (0x0004_0009, 12, 5));
    tables_kept();
    // the level takes everything back
    p.draft("encounter_tables.json", serde_json::json!({"rows": {}}));
    std::fs::remove_file(p.root().join("editor_projects/loot_tables.json")).unwrap();
    p.save_level();
    let m = p.in_mod(GROUPS);
    assert_eq!(p.word_in_mod(CHESTS, 72, 0), half(72, 0) as u32 | (half(72, 2) as u32) << 16);
    assert_eq!(int(&m, 9, "monster_1"), int(&groups, 9, "monster_1"));
    tables_kept();
}
