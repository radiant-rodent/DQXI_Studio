//! The mod as small edit files: written from the packs, and the packs made from them again.

use dqxi_formats::edits::{self, Side};
use dqxi_formats::{modfs, pack::Pack, table::Schemas, text};
use std::path::{Path, PathBuf};

fn real() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn copy(root: &Path, rel: &str) -> Option<()> {
    let to = root.join(rel);
    std::fs::create_dir_all(to.parent()?).ok()?;
    std::fs::copy(real().join(rel), to).ok()?;
    Some(())
}

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const BANK: &str = "param/region/r010.pack";
const LEVEL: &str = "level3d/b002_101a.pack";

impl Project {
    /// `None` without game data.
    fn new(name: &str) -> Option<Project> {
        let p = Project(std::env::temp_dir().join(format!("dqxi_edits_{name}_{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&p.0);
        for rel in ["tools/table_schemas.json", "game_data/romfs/gamecmn.pack", "game_data/romfs/syscmn.pack", "game_assets/maps/b002_101a/scene.json"] {
            copy(&p.0, rel)?;
        }
        for rel in [BANK, LEVEL] {
            copy(&p.0, &format!("game_data/romfs/{rel}"))?;
        }
        Some(p)
    }

    fn game(&self, pack: &str, member: &str) -> Vec<u8> {
        member_of(&std::fs::read(self.0.join("game_data/romfs").join(pack)).unwrap(), member)
    }

    fn in_mod(&self, pack: &str, member: &str) -> Vec<u8> {
        member_of(&std::fs::read(self.0.join("mod/romfs").join(pack)).unwrap(), member)
    }

    fn stage(&self, pack: &str, member: &str, data: &[u8]) {
        modfs::stage_member(&self.0, pack, member, data, &self.0.join("mod"), None).unwrap();
    }

    fn set(&self, table: &str, row: usize, field: &str, value: i64) {
        let (pack, member) = modfs::pack_of(table);
        let now = self.0.join("mod/romfs").join(&pack);
        let data = if now.is_file() { self.in_mod(&pack, &member) } else { self.game(&pack, &member) };
        let mut t = dqxi_formats::table::Table::new(&Schemas::load(&self.0).unwrap(), table, data).unwrap();
        let f = t.field(field).unwrap().clone();
        t.write(row, &f, &dqxi_formats::table::Val::Int(value)).unwrap();
        self.stage(&pack, &member, &t.raw);
    }

    fn value(&self, table: &str, row: usize, field: &str) -> i64 {
        let (pack, member) = modfs::pack_of(table);
        dqxi_formats::table::Table::new(&Schemas::load(&self.0).unwrap(), table, self.in_mod(&pack, &member)).unwrap().value(row, field).unwrap().as_i64()
    }

    /// Changes the first line that someone says, and adds one more conversation to somebody else.
    fn talk(&self, line: &str) {
        let mut d = self.game(BANK, "npc_ie.bxon");
        let (c, mut model) = (0..200).find_map(|c| text::dump_char(&d, c).ok().filter(|m| !m.get("talks").unwrap().as_list().unwrap().is_empty()).map(|m| (c, m))).unwrap();
        assert!(set_first(&mut model, line));
        d = text::rebuild_char(&d, c, &model).unwrap();
        self.stage(BANK, "npc_ie.bxon", &d);
    }
}

fn set_first(v: &mut dqxi_formats::json::Py, line: &str) -> bool {
    use dqxi_formats::json::Py;
    match v {
        Py::Dict(d) => d.iter_mut().any(|(k, v)| match v {
            Py::Str(s) if k == "text" && !s.is_empty() => {
                *s = line.into();
                true
            }
            v => set_first(v, line),
        }),
        Py::List(l) => l.iter_mut().any(|v| set_first(v, line)),
        _ => false,
    }
}

fn member_of(pack: &[u8], member: &str) -> Vec<u8> {
    let p = Pack::parse(pack).unwrap();
    p.data(p.entries.iter().find(|e| e.name == member).unwrap()).to_vec()
}

fn file(p: &Project, rel: &str) -> String {
    std::fs::read_to_string(p.0.join("mod/edits").join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

#[test]
fn a_table_edit_is_one_readable_line() {
    let Some(p) = Project::new("table") else { return };
    p.set("syscmn/item.json", 3, "buy_price", 77);
    edits::refresh(&p.0).unwrap();
    let text = file(&p, "syscmn.pack/item.bxon.json");
    let line = text.lines().find(|l| l.contains("buy_price")).unwrap_or_else(|| panic!("{text}"));
    assert!(line.contains("\"row\": 3") && line.contains("\"now\": 77") && line.contains("\"was\""), "{line}");
    assert_eq!(text.lines().filter(|l| l.contains("\"now\"")).count(), 1, "{text}");
    // taken back: the file goes
    let was = p.game("syscmn.pack", "item.bxon");
    p.stage("syscmn.pack", "item.bxon", &was);
    edits::refresh(&p.0).unwrap();
    assert!(!p.0.join("mod/edits/syscmn.pack/item.bxon.json").exists());

    // a pack that disappears does not take its edits along
    p.set("syscmn/item.json", 3, "buy_price", 77);
    edits::refresh(&p.0).unwrap();
    std::fs::remove_file(p.0.join("mod/romfs/syscmn.pack")).unwrap();
    assert_eq!(edits::refresh(&p.0).unwrap().outside, ["syscmn.pack"]);
    edits::keep_mod(&p.0).unwrap();
    assert!(edits::list(&p.0).unwrap().is_empty() && edits::refresh(&p.0).unwrap().outside.is_empty());
}

/// Everything in the mod can be made from the edit files alone.
#[test]
fn the_mod_is_built_from_the_edit_files() {
    let Some(p) = Project::new("build") else { return };
    p.set("syscmn/item.json", 3, "buy_price", 77);
    p.talk("Hello there");
    // a level: the position of its first object
    let mut level = p.game(LEVEL, "level3d.bxon");
    level[0xA70..0xA74].copy_from_slice(&12.5f32.to_le_bytes());
    p.stage(LEVEL, "level3d.bxon", &level);
    // rows added to a table, and a change in one of them
    let quests = p.game("gamecmn.pack", "recipe.bxon");
    let mut grown = dqxi_formats::table_extend::append_rows(&quests, 2, 1).unwrap();
    let (rows, size, at, _) = dqxi_formats::table_extend::geometry(&grown).unwrap();
    grown[at + (rows - 1) * size] ^= 1;
    p.stage("gamecmn.pack", "recipe.bxon", &grown);
    // a new file
    std::fs::write(p.0.join("mod/romfs/new.pack"), b"new file").unwrap();
    edits::refresh(&p.0).unwrap();
    assert!(file(&p, &format!("{BANK}/npc_ie.bxon.json")).contains("\"now\": \"Hello there\""));
    let text = file(&p, &format!("{LEVEL}/level3d.bxon.json"));
    assert!(text.contains("position x") && text.contains("12.5"), "{text}");

    let before: Vec<Vec<u8>> = [("syscmn.pack", "item.bxon"), (LEVEL, "level3d.bxon")].iter().map(|(a, b)| p.in_mod(a, b)).collect();
    std::fs::rename(p.0.join("mod/romfs"), p.0.join("away")).unwrap();
    // as after a clone of only the edit files
    let _ = std::fs::remove_dir_all(p.0.join("build"));
    let state = edits::refresh(&p.0).unwrap();
    assert!(!state.outside.is_empty(), "files without their pack are waiting");
    edits::build(&p.0).unwrap();
    let after: Vec<Vec<u8>> = [("syscmn.pack", "item.bxon"), (LEVEL, "level3d.bxon")].iter().map(|(a, b)| p.in_mod(a, b)).collect();
    assert!(before == after);
    assert_eq!(std::fs::read(p.0.join("mod/romfs/new.pack")).unwrap(), b"new file");
    let recipes = p.in_mod("gamecmn.pack", "recipe.bxon");
    assert_eq!(dqxi_formats::table_extend::geometry(&recipes).unwrap().0, rows);
    // and the same edit files come out of it
    let list = |p: &Project| edits::list(&p.0).unwrap().into_iter().map(|l| l.record).collect::<Vec<_>>();
    let was = list(&p);
    let state = edits::refresh(&p.0).unwrap();
    assert!(state.outside.is_empty(), "{:?}", state.outside);
    assert!(list(&p) == was);
}

/// Files that were edited by hand or came from Git are not overwritten.
#[test]
fn an_edit_file_changed_by_hand_waits() {
    let Some(p) = Project::new("hand") else { return };
    p.set("syscmn/item.json", 3, "buy_price", 77);
    edits::refresh(&p.0).unwrap();
    let at = p.0.join("mod/edits/syscmn.pack/item.bxon.json");
    let text = std::fs::read_to_string(&at).unwrap().replace("\"now\": 77", "\"now\": 78");
    std::fs::write(&at, &text).unwrap();
    p.set("syscmn/item.json", 5, "buy_price", 55);
    let state = edits::refresh(&p.0).unwrap();
    assert_eq!(state.outside, ["syscmn.pack"]);
    assert_eq!(std::fs::read_to_string(&at).unwrap(), text);
    edits::build(&p.0).unwrap();
    assert_eq!(p.value("syscmn/item.json", 3, "buy_price"), 78);
    assert!(edits::refresh(&p.0).unwrap().outside.is_empty());
    // the pack that was replaced is kept
    let kept = std::fs::read_dir(p.0.join("build/mod_backup")).unwrap().flatten().any(|d| d.path().join("romfs/syscmn.pack").is_file());
    assert!(kept);
}

#[test]
fn one_edit_is_taken_back() {
    let Some(p) = Project::new("revert") else { return };
    let was = {
        p.set("syscmn/item.json", 3, "buy_price", 77);
        p.set("syscmn/item.json", 5, "buy_price", 55);
        edits::refresh(&p.0).unwrap();
        edits::list(&p.0).unwrap().remove(0).record.edits[0].was.clone().unwrap().as_i64().unwrap()
    };
    let rec = edits::list(&p.0).unwrap().remove(0).record;
    let edit = rec.edits.iter().find(|e| e.row == Some(3)).unwrap().clone();
    edits::revert(&p.0, &rec, Some(&edit)).unwrap();
    assert_eq!((p.value("syscmn/item.json", 3, "buy_price"), p.value("syscmn/item.json", 5, "buy_price")), (was, 55));
    // the whole table: nothing is left of the pack
    let rec = edits::list(&p.0).unwrap().remove(0).record;
    edits::revert(&p.0, &rec, None).unwrap();
    assert!(!p.0.join("mod/romfs/syscmn.pack").exists());
    assert!(edits::list(&p.0).unwrap().is_empty());
}

/// Two mods: what only one of them changed goes in, what both changed is asked.
fn another_mod_is_added(kind: &str) {
    let (Some(mine), Some(theirs)) = (Project::new(&format!("mine_{kind}")), Project::new(&format!("theirs_{kind}"))) else { return };
    mine.set("syscmn/item.json", 3, "buy_price", 77);
    mine.set("syscmn/item.json", 5, "buy_price", 55);
    mine.talk("My line");
    theirs.set("syscmn/item.json", 3, "buy_price", 78);
    theirs.set("syscmn/item.json", 7, "buy_price", 99);
    theirs.talk("Their line");
    let mut level = theirs.game(LEVEL, "level3d.bxon");
    level[0xA70..0xA74].copy_from_slice(&12.5f32.to_le_bytes());
    theirs.stage(LEVEL, "level3d.bxon", &level);
    std::fs::write(theirs.0.join("mod/mod.json"), r#"{"name": "Their mod", "version": "1"}"#).unwrap();
    let zip = mine.0.join("their.zip");
    edits::share(&theirs.0, &zip).unwrap();
    assert!(std::fs::metadata(&zip).unwrap().len() < 20_000, "only the edits are in it");

    let from = match kind {
        "package" => zip,
        "folder" => theirs.0.join("mod"),
        _ => {
            copy_dir(&theirs.0.join("mod/romfs"), &mine.0.join("luma_mod/luma/titles/0004000000000000/romfs"));
            mine.0.join("luma_mod")
        }
    };
    {
        let mut plan = edits::plan(&mine.0, &from).unwrap_or_else(|e| panic!("{}: {e}", from.display()));
        assert_eq!(plan.conflicts.len(), 2, "{from:?}: {:?}", plan.conflicts);
        assert!(plan.problems.is_empty(), "{:?}", plan.problems);
        assert_ne!(mine.value("syscmn/item.json", 7, "buy_price"), 99, "nothing is written before the user agrees");
        let price = plan.conflicts.iter_mut().find(|c| c.file.contains("item")).unwrap();
        assert!(price.mine.contains("77") && price.theirs.contains("78"), "{price:?}");
        price.keep = Side::Theirs;
        let done = edits::install(&mine.0, &plan).unwrap();
        assert!(done.files.iter().any(|f| f == LEVEL));
        let v = |row| mine.value("syscmn/item.json", row, "buy_price");
        assert_eq!((v(3), v(5), v(7)), (78, 55, 99));
        assert!(mine.in_mod(LEVEL, "level3d.bxon") == level);
        let draft = std::fs::read_to_string(mine.0.join("editor_projects/b002_101a.json")).unwrap();
        assert!(draft.contains("0xA70") && draft.contains("12.5"), "the Level Editor opens it with the new value: {draft}");
        let lines = mine.in_mod(BANK, "npc_ie.bxon");
        let has = |t: &str| lines.windows(t.len() * 2).any(|w| w == t.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>());
        assert!(has("My line") && !has("Their line"));
        assert!(mine.0.join(&done.backup).join("romfs/syscmn.pack").is_file());
    }
}

#[test]
fn a_mod_from_an_edit_package() {
    another_mod_is_added("package");
}

#[test]
fn a_mod_from_a_mod_folder() {
    another_mod_is_added("folder");
}

#[test]
fn a_mod_from_a_console_folder() {
    another_mod_is_added("luma");
}

/// The draft of a level or of the monster groups does not bring an undone edit back.
#[test]
fn drafts_follow_the_mod() {
    let Some(p) = Project::new("drafts") else { return };
    let mut level = p.game(LEVEL, "level3d.bxon");
    let old = f32::from_le_bytes(level[0xA70..0xA74].try_into().unwrap());
    level[0xA70..0xA74].copy_from_slice(&12.5f32.to_le_bytes());
    level[0xA74..0xA78].copy_from_slice(&13.5f32.to_le_bytes());
    p.stage(LEVEL, "level3d.bxon", &level);
    let draft = p.0.join("editor_projects/b002_101a.json");
    std::fs::create_dir_all(draft.parent().unwrap()).unwrap();
    std::fs::write(&draft, r#"{"format": "DQXI_LEVEL_EDIT", "map": "b002_101a", "edits": [{"offset": "0xA70", "value": 12.5}, {"offset": "0xA74", "value": 13.5}], "lights": [1]}"#).unwrap();
    p.set("gamecmn/encount_table.json", 5, "weight_1", 9);
    p.set("gamecmn/encount_table.json", 6, "weight_1", 9);
    let table = p.game("gamecmn.pack", "encount_table.bxon");
    let (_, size, at, _) = dqxi_formats::table_extend::geometry(&table).unwrap();
    let id = |r: usize| u32::from_le_bytes(table[at + r * size + 0x5C..at + r * size + 0x60].try_into().unwrap()).to_string();
    let groups = p.0.join("editor_projects/encounter_tables.json");
    std::fs::write(&groups, format!(r#"{{"rows": {{"{}": {{}}, "{}": {{}}}}}}"#, id(5), id(6))).unwrap();
    edits::refresh(&p.0).unwrap();

    let find = |part: &str| edits::list(&p.0).unwrap().into_iter().find(|l| l.record.part.as_deref() == Some(part)).unwrap().record;
    let rec = find("level3d.bxon");
    let edit = rec.edits.iter().find(|e| e.at.as_deref() == Some("0xA70")).unwrap_or_else(|| panic!("{rec:?}"));
    edits::revert(&p.0, &rec, Some(edit)).unwrap();
    assert_eq!(p.in_mod(LEVEL, "level3d.bxon")[0xA70..0xA74], old.to_le_bytes());
    let now = std::fs::read_to_string(&draft).unwrap();
    assert!(!now.contains("0xA70") && now.contains("0xA74") && now.contains("lights"), "{now}");

    let rec = find("encount_table.bxon");
    let edit = rec.edits.iter().find(|e| e.row == Some(5)).unwrap();
    edits::revert(&p.0, &rec, Some(edit)).unwrap();
    let now = std::fs::read_to_string(&groups).unwrap();
    assert!(!now.contains(&id(5)) && now.contains(&id(6)), "{now}");

    // the whole level: its draft goes too, and is kept in the backup
    let done = edits::revert(&p.0, &find("level3d.bxon"), None).unwrap();
    assert!(!draft.exists() && p.0.join(&done.backup).join("editor_projects/b002_101a.json").is_file());
    assert!(!p.0.join("mod/romfs").join(LEVEL).exists());
}

/// Changed values in many tables are listed one by one, and give the same table again.
#[test]
fn many_tables_are_listed_by_value() {
    let Some(p) = Project::new("many") else { return };
    let (mut tables, mut listed) = (0, 0);
    for pack in ["syscmn.pack", "gamecmn.pack"] {
        let raw = std::fs::read(p.0.join("game_data/romfs").join(pack)).unwrap();
        let game = Pack::parse(&raw).unwrap();
        let mut datas = game.datas();
        for (e, d) in game.entries.iter().zip(&mut datas).filter(|(e, _)| e.name.ends_with(".bxon")).step_by(5) {
            let Ok((count, size, root, _)) = dqxi_formats::table_extend::geometry(d) else { continue };
            let ptrs = dqxi_formats::table_extend::pointer_fields(d).unwrap();
            let Some(off) = (0..size).rev().find(|o| !ptrs.contains(&(o & !3))) else { continue };
            for r in std::collections::BTreeSet::from([0, count - 1]) {
                d[root + r * size + off] ^= 0x11;
            }
            tables += 1;
            assert!(!e.name.is_empty());
        }
        std::fs::create_dir_all(p.0.join("mod/romfs")).unwrap();
        // unpacked, which the pack says in its first bytes
        let mut plain = game.relayout(&datas);
        plain[..4].copy_from_slice(b"PACK");
        std::fs::write(p.0.join("mod/romfs").join(pack), plain).unwrap();
    }
    edits::refresh(&p.0).unwrap();
    for l in edits::list(&p.0).unwrap() {
        assert!(l.stored.is_none() && l.record.part.is_some(), "{}", l.record.path());
        listed += usize::from(l.record.edits.iter().all(|e| e.row.is_some()));
    }
    println!("{listed} of {tables} tables by value");
    assert!(tables > 10 && listed * 10 >= tables * 9, "{listed} of {tables}");
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        if e.path().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

#[test]
fn a_bad_archive_is_refused() {
    let Some(p) = Project::new("bad") else { return };
    let entries = [("../../evil.txt", &b"x"[..]), ("mod.json", b"{}")];
    let zip = p.0.join("bad.zip");
    std::fs::write(&zip, edits::write_zip(&entries.map(|(n, d)| (n.to_string(), d.to_vec()))).unwrap()).unwrap();
    assert!(edits::plan(&p.0, &zip).is_err());
    let good = std::fs::read(&zip).unwrap();
    for cut in (0..good.len()).step_by(3) {
        std::fs::write(&zip, &good[..cut]).unwrap();
        assert!(edits::plan(&p.0, &zip).is_err());
    }
}

/// A mod made for the Japanese game goes into a project with a translation: its changes come over, the translation stays.
#[test]
fn a_mod_for_the_original_goes_into_a_translation() {
    let Some(p) = Project::new("versions") else { return };
    let real_versions = real().join("versions");
    let read = |v: &str| -> Option<serde_json::Value> { serde_json::from_slice(&std::fs::read(real_versions.join(v).join("version.json")).ok()?).ok() };
    let Some(original) = read("original") else { return };
    let digest = |m: &serde_json::Value, f: &str| m["files"][format!("game_data/romfs/{f}")].as_str().map(str::to_string);
    let blob = |d: &str| std::fs::read(real_versions.join("_store").join(&d[..2]).join(d)).unwrap();
    let Some(active) = std::fs::read_dir(&real_versions).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).find(|v| v != "original" && read(v).is_some()) else { return };
    let translated = read(&active).unwrap();
    let names = ["syscmn.pack", BANK];
    let mut manifests = [serde_json::json!({"files": {}}), serde_json::json!({"files": {}})];
    let mut japanese = Vec::new();
    for f in names {
        let (Some(o), Some(t)) = (digest(&original, f), digest(&translated, f)) else { return };
        for (m, d) in manifests.iter_mut().zip([&o, &t]) {
            m["files"][format!("game_data/romfs/{f}")] = d.as_str().into();
            let to = p.0.join("versions/_store").join(&d[..2]);
            std::fs::create_dir_all(&to).unwrap();
            std::fs::write(to.join(d), blob(d)).unwrap();
        }
        std::fs::write(p.0.join("game_data/romfs").join(f), blob(&t)).unwrap();
        japanese.push(blob(&o));
    }
    for (v, m) in ["original", active.as_str()].iter().zip(&manifests) {
        std::fs::create_dir_all(p.0.join("versions").join(v)).unwrap();
        std::fs::write(p.0.join("versions").join(v).join("version.json"), m.to_string()).unwrap();
    }
    std::fs::write(p.0.join("versions/active.json"), serde_json::json!({"active": active}).to_string()).unwrap();

    // their mod: whole packs of the Japanese game with a price and a line changed
    let theirs = p.0.join("theirs/romfs");
    let mut table = dqxi_formats::table::Table::new(&Schemas::load(&p.0).unwrap(), "syscmn/item.json", member_of(&japanese[0], "item.bxon")).unwrap();
    let price = table.field("buy_price").unwrap().clone();
    table.write(3, &price, &dqxi_formats::table::Val::Int(4321)).unwrap();
    let bank = member_of(&japanese[1], "npc_ie.bxon");
    let (c, mut model) = (0..200).find_map(|c| text::dump_char(&bank, c).ok().filter(|m| !m.get("talks").unwrap().as_list().unwrap().is_empty()).map(|m| (c, m))).unwrap();
    assert!(set_first(&mut model, "A new line"));
    let bank = text::rebuild_char(&bank, c, &model).unwrap();
    for (f, (raw, (member, data))) in names.iter().zip(japanese.iter().zip([("item.bxon", &table.raw), ("npc_ie.bxon", &bank)])) {
        let to = theirs.join(f);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, dqxi_formats::pack::rebuild(raw, member, data).unwrap()).unwrap();
    }
    let plan = edits::plan(&p.0, &p.0.join("theirs")).unwrap();
    assert_eq!(plan.made_for, "original");
    assert!(plan.problems.is_empty() && plan.conflicts.is_empty(), "{plan:?}");
    assert_eq!(plan.added, 2, "only what the mod changed, not the language");
    edits::install(&p.0, &plan).unwrap();
    assert_eq!(p.value("syscmn/item.json", 3, "buy_price"), 4321);
    // all other bytes of the table are the translation's
    let (was, now) = (p.game("syscmn.pack", "item.bxon"), p.in_mod("syscmn.pack", "item.bxon"));
    assert!(was.len() == now.len() && was.iter().zip(&now).filter(|(a, b)| a != b).count() <= 4);
    let line = |d: &[u8], c: usize| dqxi_formats::json::dumps_compact(&text::dump_char(d, c).unwrap(), false);
    let (was, now) = (p.game(BANK, "npc_ie.bxon"), p.in_mod(BANK, "npc_ie.bxon"));
    assert!(line(&now, c).contains("A new line") && line(&now, c) != line(&was, c));
    let others = (0..200).filter(|i| *i != c && text::dump_char(&was, *i).is_ok());
    assert!(others.clone().count() > 5 && others.clone().all(|i| line(&was, i) == line(&now, i)));
}

/// New texts at the end of a table are only known as bytes in the edit files. The change list still names rows and values,
/// and takes one row back without touching the other.
#[test]
fn changed_rows_are_read_as_values() {
    use dqxi_formats::change_rows;
    let Some(p) = Project::new("rows") else { return };
    let schemas = Schemas::load(&p.0).unwrap();
    let table = |d: Vec<u8>| dqxi_formats::table::Table::new(&schemas, "syscmn/item.json", d).unwrap();
    let game = table(p.game("syscmn.pack", "item.bxon"));
    let name = |t: &dqxi_formats::table::Table, r: usize| t.value(r, "name").unwrap().text();
    let mut d = game.raw.clone();
    for (row, text) in [(3, "First new name"), (5, "Second new name")] {
        d.extend(b"&&&&");
        let end = d.len();
        d.extend(text.encode_utf16().flat_map(u16::to_le_bytes).chain([0, 0]));
        while d.len() % 4 != 0 {
            d.push(b'@');
        }
        d.extend(b"&&&&");
        let at = game.rows[row] + game.field("name").unwrap().offset;
        d[at..at + 4].copy_from_slice(&((end - at) as u32).to_le_bytes());
    }
    p.stage("syscmn.pack", "item.bxon", &d);
    p.set("syscmn/item.json", 3, "buy_price", 77);
    edits::refresh(&p.0).unwrap();
    let list = edits::list(&p.0).unwrap();
    let rows = change_rows::changed(&p.0, &schemas, &list[0]).unwrap();
    assert_eq!(rows.iter().map(|r| (r.row, r.values.len(), r.unknown, r.shared)).collect::<Vec<_>>(), [(3, 2, 0, false), (5, 1, 0, false)], "{rows:?}");
    let of = |f: &str| rows[0].values.iter().find(|v| v.field == f).unwrap();
    assert_eq!((of("name").was.clone(), of("name").now.as_deref()), (Some(name(&game, 3)), Some("First new name")));
    assert_eq!(of("buy_price").now.as_deref(), Some("77"));
    assert_eq!(change_rows::names(&p.0, &schemas).items[5], "Second new name");

    let r = &list[0].record;
    let what: Vec<_> = rows[0].edits.iter().map(|i| (r.clone(), Some(r.edits[*i].clone()))).collect();
    edits::revert_all(&p.0, &what).unwrap();
    let now = table(p.in_mod("syscmn.pack", "item.bxon"));
    assert_eq!((name(&now, 3), name(&now, 5)), (name(&game, 3), "Second new name".to_string()));
    assert_eq!(now.value(3, "buy_price").unwrap(), game.value(3, "buy_price").unwrap());
}
