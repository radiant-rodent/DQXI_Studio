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
        assert_eq!((plan.clashes(), plan.open()), (2, 2), "{from:?}: {:?}", plan.hunks);
        assert!(edits::install(&mine.0, &plan).is_err(), "not before all is decided");
        assert!(plan.problems.is_empty(), "{:?}", plan.problems);
        assert_ne!(mine.value("syscmn/item.json", 7, "buy_price"), 99, "nothing is written before the user agrees");
        plan.take_all(Side::Mine);
        let price = plan.hunks.iter_mut().filter(|h| h.file.contains("syscmn")).flat_map(|h| &mut h.lines).find(|l| l.clash).unwrap();
        assert!(price.mine.as_ref().unwrap().contains("77") && price.theirs.as_ref().unwrap().contains("78"), "{price:?}");
        price.keep = Some(Side::Theirs);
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
    assert!(plan.problems.is_empty() && plan.clashes() == 0, "{plan:?}");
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

/// A game of four functions with 8 instructions each, and two mods that change its code.
struct CodeMods(Project, Vec<u8>);

impl CodeMods {
    const BASE: u32 = 0x100000;

    fn new(name: &str, mine: &[(usize, u32)]) -> CodeMods {
        let p = Project(std::env::temp_dir().join(format!("dqxi_edits_{name}_{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&p.0);
        let write = |rel: &str, d: &[u8]| {
            std::fs::create_dir_all(p.0.join(rel).parent().unwrap()).unwrap();
            std::fs::write(p.0.join(rel), d).unwrap();
        };
        let funcs: String = ["One", "Two", "Three", "Four"].iter().enumerate().map(|(i, n)| format!("{{\"address\": \"0x{:08X}\", \"size\": 32, \"name\": \"{n}\", \"mode\": \"arm\"}}\n", Self::BASE + 32 * i as u32)).collect();
        write("decomp/ghidra/functions_merged.jsonl", funcs.as_bytes());
        let game = 0xE1A00000u32.to_le_bytes().repeat(32);
        write("original/exefs/code.decompressed.bin", &game);
        write("mod/code/code.bin", &Self::with(&game, mine));
        CodeMods(p, game)
    }

    fn with(game: &[u8], changes: &[(usize, u32)]) -> Vec<u8> {
        let mut c = game.to_vec();
        for (word, v) in changes {
            c[word * 4..word * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        c
    }

    fn ips(&self, changes: &[(usize, u32)]) -> Vec<u8> {
        let mut out = b"PATCH".to_vec();
        for (word, v) in changes {
            out.extend(&(*word as u32 * 4).to_be_bytes()[1..]);
            out.extend([0, 4]);
            out.extend(v.to_le_bytes());
        }
        out.extend(b"EOF");
        out
    }

    fn plan(&self, rel: &str, d: &[u8]) -> Result<edits::Plan, String> {
        let dir = self.0.0.join("theirs");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
        std::fs::write(dir.join(rel), d).unwrap();
        edits::plan(&self.0.0, &dir)
    }

    fn now(&self) -> Vec<u8> {
        std::fs::read(self.0.0.join("mod/code/code.bin")).unwrap()
    }
}

const RETURN: u32 = 0xE12FFF1E;
const ONE: u32 = 0xE3A00001;
const TWO: u32 = 0xE3A00002;

#[test]
fn a_code_ips_is_found_in_every_mod_folder() {
    let m = CodeMods::new("ips_folders", &[(0, ONE)]);
    let theirs = [(9, RETURN)];
    let ips = m.ips(&theirs);
    let id = "0004000000199200";
    for rel in ["exefs/code.ips".to_string(), format!("luma/titles/{id}/code.ips"), format!("titles/{id}/code.ips"), format!("{id}/code.ips"), format!("load/mods/{id}/exefs/code.ips"), "Some mod 1.0/exefs/code.ips".into(), "code.ips".into()] {
        let plan = m.plan(&rel, &ips).unwrap_or_else(|e| panic!("{rel}: {e}"));
        assert_eq!((plan.added, plan.clashes(), plan.notes.len()), (1, 0, 0), "{rel}: {plan:?}");
        let zip = m.0.0.join("mod.zip");
        std::fs::write(&zip, edits::write_zip(&[(rel.clone(), ips.clone()), ("README.txt".into(), b"x".to_vec())]).unwrap()).unwrap();
        assert_eq!(edits::plan(&m.0.0, &zip).unwrap().added, 1, "{rel} in a zip");
    }
    // the file by itself
    for (at, name) in [("Fast mode/code.ips", "Fast mode"), ("Downloads/code.ips", "code.ips"), ("Downloads/Faster.ips", "Faster"), ("Old one/exefs/code.ips", "Old one")] {
        let at = m.0.0.join("single").join(at);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(&at, &ips).unwrap();
        let plan = edits::plan(&m.0.0, &at).unwrap();
        assert_eq!((plan.added, plan.name.as_str(), plan.notes.len()), (1, name, 0));
    }
    let at = m.0.0.join("single/Fast mode");
    std::fs::create_dir_all(at.join("romfs")).unwrap();
    assert_eq!(edits::plan(&m.0.0, &at.join("code.ips")).unwrap().notes.len(), 1);
    std::fs::write(at.join("notes.txt"), "PAT").unwrap();
    assert!(edits::plan(&m.0.0, &at.join("notes.txt")).unwrap_err().contains("code.ips"));
    // a card with the mods of several games: only the one for this game counts
    m.plan(&format!("luma/titles/{id}/code.ips"), &ips).unwrap();
    let other = m.0.0.join("theirs/luma/titles/0004000000030800/code.ips");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::write(other, m.ips(&[(20, TWO)])).unwrap();
    let plan = edits::plan(&m.0.0, &m.0.0.join("theirs")).unwrap();
    assert_eq!(plan.hunks.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), ["Two"]);
    edits::install(&m.0.0, &plan).unwrap();
    assert!(m.now() == CodeMods::with(&m.1, &[(0, ONE), (9, RETURN)]));
    assert!(edits::refresh(&m.0.0).unwrap().outside.is_empty());
}

#[test]
fn code_is_merged_line_by_line() {
    // "One": the same line; "Two": the same function, other lines; "Three": only theirs, two lines that touch
    let (mine, theirs) = ([(0, ONE), (1, ONE), (2, ONE), (8, ONE)], [(1, TWO), (2, ONE), (3, TWO), (12, TWO), (16, TWO), (17, TWO)]);
    let m = CodeMods::new("lines", &mine);
    let ips = m.ips(&theirs);
    let plan = m.plan("exefs/code.ips", &ips).unwrap();
    let seen: Vec<_> = plan.hunks.iter().map(|h| (h.name.as_str(), h.lines.len(), h.clashes(), h.open(), h.taken())).collect();
    assert_eq!(seen, [("One", 3, 1, 1, (2, 1)), ("Two", 2, 0, 0, (1, 1)), ("Three", 2, 0, 0, (2, 2))]);
    assert_eq!(plan.same, 1);
    let l = &plan.hunks[0].lines[1];
    assert_eq!((l.what.as_str(), l.game.as_str(), l.mine.as_deref(), l.theirs.as_deref()), ("00100004", "mov r0, r0", Some("mov r0, #1"), Some("mov r0, #2")));
    assert!(edits::install(&m.0.0, &plan).is_err() && m.now() == CodeMods::with(&m.1, &mine));

    // chosen together: the changed lines of "One" touch; what only one mod has in "Two" stays apart
    assert_eq!(plan.hunks.iter().map(|h| h.blocks()).collect::<Vec<_>>(), [vec![0..3], vec![0..1, 1..2], vec![0..2]]);
    assert_eq!(plan.conflicts(), (1, 1));

    // all of their function "One" is exactly theirs, without the line only this mod has
    let mut all = plan.clone();
    all.take_all(Side::Theirs);
    assert!(all.merged_code(&m.0.0).unwrap() == CodeMods::with(&m.1, &[(1, TWO), (2, ONE), (3, TWO), (8, ONE), (12, TWO), (16, TWO), (17, TWO)]));
    assert!(all.their_code(&m.0.0).unwrap() == CodeMods::with(&m.1, &theirs));

    // the code as a whole: nothing is left of the other one
    for (side, want) in [(Side::Mine, &mine[..]), (Side::Theirs, &theirs[..])] {
        let mut whole = plan.clone();
        whole.take_code(side);
        assert_eq!((whole.open(), whole.whose_code()), (0, Some(side)));
        assert!(whole.merged_code(&m.0.0).unwrap() == CodeMods::with(&m.1, want));
    }
    assert_eq!((plan.whose_code(), plan.name.as_str()), (None, "theirs"));

    // one line of each
    let mut some = plan.clone();
    some.take_all(Side::Mine);
    some.line("0010000C").unwrap().keep = Some(Side::Theirs);
    some.line("00100044").unwrap().keep = Some(Side::Mine);
    assert!(some.hunks[0].mixed());
    let want = CodeMods::with(&m.1, &[(0, ONE), (1, ONE), (2, ONE), (3, TWO), (8, ONE), (12, TWO), (16, TWO)]);
    assert!(some.merged_code(&m.0.0).unwrap() == want);
    edits::install(&m.0.0, &some).unwrap();
    assert!(m.now() == want);
}

/// The edit file of the code lists runs of instructions; adding a mod without code leaves it alone.
#[test]
fn code_is_left_alone_by_a_mod_without_code() {
    let Some(mine) = Project::new("code_alone") else { return };
    let Some(theirs) = Project::new("code_alone_theirs") else { return };
    let m = CodeMods::new("code_alone_code", &[(1, ONE), (2, TWO)]);
    for rel in ["decomp/ghidra/functions_merged.jsonl", "original/exefs/code.decompressed.bin", "mod/code/code.bin"] {
        std::fs::create_dir_all(mine.0.join(rel).parent().unwrap()).unwrap();
        std::fs::copy(m.0.0.join(rel), mine.0.join(rel)).unwrap();
    }
    edits::refresh(&mine.0).unwrap();
    let before = file(&mine, "code.bin.json");
    theirs.set("syscmn/item.json", 7, "buy_price", 99);
    let plan = edits::plan(&mine.0, &theirs.0.join("mod")).unwrap();
    edits::install(&mine.0, &plan).unwrap();
    assert_eq!(file(&mine, "code.bin.json"), before);
    assert!(edits::refresh(&mine.0).unwrap().outside.is_empty());
}

#[test]
fn new_entries_are_taken_together() {
    let (Some(mine), Some(theirs)) = (Project::new("rows_mine"), Project::new("rows_theirs")) else { return };
    let (pack, member) = modfs::pack_of("syscmn/item.json");
    let raw = theirs.game(&pack, &member);
    let n = dqxi_formats::table_extend::geometry(&raw).unwrap().0;
    theirs.stage(&pack, &member, &dqxi_formats::table_extend::append_rows(&raw, 3, 2).unwrap());
    theirs.set("syscmn/item.json", n, "buy_price", 5);
    theirs.set("syscmn/item.json", 7, "buy_price", 99);
    edits::refresh(&theirs.0).unwrap();
    let mut plan = edits::plan(&mine.0, &theirs.0.join("mod")).unwrap();
    assert_eq!(plan.taken(), (2, 2), "{:?}", plan.hunks);
    plan.line("new entries").unwrap().keep = Some(Side::Mine);
    edits::install(&mine.0, &plan).unwrap();
    assert_eq!(dqxi_formats::table_extend::geometry(&mine.in_mod(&pack, &member)).unwrap().0, n);
    assert_eq!(mine.value("syscmn/item.json", 7, "buy_price"), 99);
}

const ITEMS: &str = "syscmn/item.json";
const BATTLE: &str = "battlecmn/battle_item.json";

/// A project with everything that new items need.
fn with_items(name: &str) -> Option<Project> {
    let p = Project::new(name)?;
    for rel in ["game_data/romfs/battlecmn.pack", "game_data/romfs/fieldcmn.pack", "original/exefs/code.decompressed.bin", "original/exheader.bin", "decomp/ghidra/functions_merged.jsonl"] {
        copy(&p.0, rel)?;
    }
    Some(p)
}

fn text_of(p: &Project, table: &str, row: usize, field: &str) -> String {
    let (pack, member) = modfs::pack_of(table);
    dqxi_formats::table::Table::new(&Schemas::load(&p.0).unwrap(), table, p.in_mod(&pack, &member)).unwrap().value(row, field).unwrap().text()
}

fn rows_of(p: &Project, table: &str) -> usize {
    let (pack, member) = modfs::pack_of(table);
    dqxi_formats::table_extend::geometry(&p.in_mod(&pack, &member)).unwrap().0
}

/// The number of items that the code expects, where the item table is loaded.
fn count_in_code(p: &Project) -> u32 {
    let code = std::fs::read(p.0.join("mod/code/code.bin")).unwrap();
    u32::from_le_bytes(code[0x120778 - 0x100000..][..4].try_into().unwrap())
}

/// Both mods made new items, which have the same numbers in their own mods, and sell them. The number is the first one.
fn new_items(name: &str) -> Option<(Project, Project, usize)> {
    use dqxi_formats::table_extend::{editor_add_item, editor_add_monster};
    let (mine, theirs) = (with_items(&format!("{name}_mine"))?, with_items(&format!("{name}_theirs"))?);
    editor_add_item(&mine.0, 3, "My herb").unwrap();
    for (from, name) in [(5, "Their herb"), (300, "Their sword")] {
        editor_add_item(&theirs.0, from, name).unwrap();
    }
    editor_add_monster(&theirs.0, 10, "Their slime").unwrap();
    let n = rows_of(&mine, ITEMS) - 1;
    mine.set("fieldcmn/shop.json", 0, "item_01", n as i64);
    Some((mine, theirs, n))
}

fn code(p: &Project) -> Vec<u8> {
    std::fs::read(p.0.join("mod/code/code.bin")).unwrap()
}

#[test]
fn new_items_of_both_mods_are_kept() {
    let Some((mine, theirs, n)) = new_items("both") else { return };
    theirs.set("fieldcmn/shop.json", 1, "item_01", n as i64);
    theirs.set("gamecmn/enemy_battle.json", 10, "drop_rare", n as i64 + 1);
    theirs.set("gamecmn/quest_param.json", 4, "reward_item", 7);
    theirs.set(ITEMS, 7, "buy_price", 99);
    let plan = edits::plan(&mine.0, &theirs.0.join("mod")).unwrap();
    // how many items there are is no question, and neither are the new items
    assert_eq!(plan.open(), 0, "{:?}", plan.hunks);
    assert!(plan.hunks.iter().all(|h| !h.code), "{:?}", plan.hunks);
    assert_eq!(plan.hunks.iter().filter(|h| h.new && h.both).count(), 2);

    edits::install(&mine.0, &plan).unwrap();
    assert_eq!((rows_of(&mine, ITEMS), rows_of(&mine, BATTLE), count_in_code(&mine)), (n + 3, n + 3, n as u32 + 3));
    assert_eq!([0, 1, 2].map(|k| text_of(&mine, ITEMS, n + k, "name")), ["My herb", "Their herb", "Their sword"]);
    let ids: std::collections::BTreeSet<i64> = (n - 1..n + 3).map(|r| mine.value(ITEMS, r, "id")).collect();
    assert_eq!(ids.len(), 4);
    assert_eq!((mine.value("fieldcmn/shop.json", 0, "item_01"), mine.value("fieldcmn/shop.json", 1, "item_01")), (n as i64, n as i64 + 1));
    assert_eq!((mine.value("gamecmn/enemy_battle.json", 10, "drop_rare"), mine.value("gamecmn/quest_param.json", 4, "reward_item")), (n as i64 + 2, 7));
    assert_eq!(mine.value(ITEMS, 7, "buy_price"), 99);
    // the order of the bag has every item once
    let order = mine.in_mod("syscmn.pack", "item_kana_order.bxon");
    let mut order: Vec<u16> = order[44..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    order.sort();
    assert!(order == (0..n as u16 + 3).collect::<Vec<_>>());
    let list = std::fs::read_to_string(mine.0.join("editor_projects/new_ids.json")).unwrap();
    assert!(["My herb", "Their herb", "Their sword", "Their slime"].iter().all(|t| list.contains(t)), "{list}");
    assert!(edits::refresh(&mine.0).unwrap().outside.is_empty());
    // the code is what the editor writes for that many items
    dqxi_formats::table_extend::editor_add_item(&theirs.0, 3, "One more").unwrap();
    assert!(code(&mine) == code(&theirs));
}

/// Only the other mod's new items: what used the item of this mod gets the game's value again.
#[test]
fn new_items_of_one_mod_replace_the_others() {
    let Some((other, theirs, n)) = new_items("only") else { return };
    theirs.set("fieldcmn/shop.json", 1, "item_01", n as i64);
    let mut only = edits::plan(&other.0, &theirs.0.join("mod")).unwrap();
    let at = only.hunks.iter().position(|h| h.new && h.space == Some("item")).unwrap();
    only.choose(at, Side::Theirs);
    edits::install(&other.0, &only).unwrap();
    assert_eq!((rows_of(&other, ITEMS), rows_of(&other, BATTLE), count_in_code(&other)), (n + 2, n + 2, n as u32 + 2));
    assert_eq!(text_of(&other, ITEMS, n, "name"), "Their herb");
    assert!(code(&other) == code(&theirs));
    let was = other.game("fieldcmn.pack", "shop.bxon");
    let was = dqxi_formats::table::Table::new(&Schemas::load(&other.0).unwrap(), "fieldcmn/shop.json", was).unwrap().value(0, "item_01").unwrap().as_i64();
    assert_eq!((other.value("fieldcmn/shop.json", 0, "item_01"), other.value("fieldcmn/shop.json", 1, "item_01")), (was, n as i64));
}

/// The second table of the new items is the same in both mods, so there is no line about it.
#[test]
fn new_items_from_the_same_original_are_left_out_everywhere() {
    for side in [Side::Mine, Side::Theirs, Side::Both] {
        let (Some(mine), Some(theirs)) = (with_items("orig_mine"), with_items("orig_theirs")) else { return };
        dqxi_formats::table_extend::editor_add_item(&mine.0, 3, "My herb").unwrap();
        dqxi_formats::table_extend::editor_add_item(&theirs.0, 3, "Their herb").unwrap();
        let mut plan = edits::plan(&mine.0, &theirs.0.join("mod")).unwrap();
        let at = plan.hunks.iter().position(|h| h.new && h.space == Some("item")).unwrap();
        plan.choose(at, side);
        edits::install(&mine.0, &plan).unwrap();
        let n = 2875 + if side == Side::Both { 2 } else { 1 };
        assert_eq!((rows_of(&mine, ITEMS), rows_of(&mine, BATTLE), count_in_code(&mine)), (n, n, n as u32), "{side:?}");
        assert_eq!(text_of(&mine, ITEMS, 2875, "name"), if side == Side::Theirs { "Their herb" } else { "My herb" });
    }
}

/// A forged weapon is the one some rows behind its plain item, and has its name.
#[test]
fn a_forged_weapon_does_not_become_that_of_another_item() {
    // Hell sabre: 297 to 300. The first one of `rows` is the first of the copies
    for (rows, levels) in [(vec![300], vec![0]), (vec![297, 298], vec![0, 1]), (vec![297, 299], vec![0, 0])] {
        let (Some(mine), Some(theirs)) = (with_items("forged_mine"), with_items("forged_theirs")) else { return };
        for row in &rows {
            mine.set(ITEMS, *row, "buy_price", 11);
            theirs.set(ITEMS, *row, "buy_price", 22);
        }
        dqxi_formats::table_extend::editor_add_item(&theirs.0, 300, "Their sword").unwrap();
        assert_eq!(theirs.value(ITEMS, 2875, "upgrade_level"), 0);
        edits::refresh(&mine.0).unwrap();
        edits::refresh(&theirs.0).unwrap();
        let mut plan = edits::plan(&mine.0, &theirs.0.join("mod")).unwrap();
        for i in 0..plan.hunks.len() {
            plan.choose(i, if plan.hunks[i].both { Side::Both } else { Side::Theirs });
        }
        edits::install(&mine.0, &plan).unwrap();
        let of = |k: usize| (mine.value(ITEMS, 2876 + k, "upgrade_level"), mine.value(ITEMS, 2876 + k, "buy_price"));
        assert_eq!((0..rows.len()).map(of).collect::<Vec<_>>(), levels.iter().map(|l| (*l, 22)).collect::<Vec<_>>(), "{rows:?}");
        assert_eq!(mine.value(ITEMS, 300, "upgrade_level"), 3);
        assert!(dqxi_formats::repair::forged_items(&mine.0).unwrap().is_empty(), "{rows:?}");
    }
}

/// Both mods changed the same item: the game gets both.
#[test]
fn a_changed_item_can_be_kept_twice() {
    let (Some(mine), Some(theirs)) = (with_items("twice_mine"), with_items("twice_theirs")) else { return };
    mine.set(ITEMS, 5, "buy_price", 10);
    theirs.set(ITEMS, 5, "buy_price", 20);
    theirs.set(ITEMS, 5, "sell_price", 21);
    theirs.set(BATTLE, 5, "power", 222);
    theirs.set("fieldcmn/shop.json", 1, "item_01", 5);
    let mut plan = edits::plan(&mine.0, &theirs.0.join("mod")).unwrap();
    let at = plan.hunks.iter().position(|h| h.clashes() > 0).unwrap();
    assert!(plan.hunks[at].both && plan.open() == 1);
    let battle = plan.hunks.iter().find(|h| h.path.contains("battle_item")).unwrap();
    assert!(!battle.name.starts_with("Entry"), "{}", battle.name);
    let (n, power, sells) = (dqxi_formats::table_extend::geometry(&mine.game("syscmn.pack", "item.bxon")).unwrap().0, plan.hunks.len(), plan.taken().0);
    assert!(power > 2 && sells > 2);

    // taken back, everything of it is as if it was never chosen
    plan.choose(at, Side::Both);
    plan.choose(at, Side::Theirs);
    assert!(plan.hunks.iter().flat_map(|h| &h.lines).all(|l| l.keep == Some(Side::Theirs)));
    plan.choose(at, Side::Both);
    plan.take_all(Side::Theirs);
    assert!(plan.hunks.iter().flat_map(|h| &h.lines).all(|l| l.keep == Some(Side::Theirs)));
    plan.choose(at, Side::Both);
    edits::install(&mine.0, &plan).unwrap();
    assert_eq!((rows_of(&mine, ITEMS), rows_of(&mine, BATTLE), count_in_code(&mine)), (n + 1, n + 1, n as u32 + 1));
    assert_eq!((mine.value(ITEMS, 5, "buy_price"), mine.value(ITEMS, n, "buy_price"), mine.value(ITEMS, n, "sell_price")), (10, 20, 21));
    assert_eq!(mine.value(BATTLE, n, "power"), 222);
    assert_ne!(mine.value(BATTLE, 5, "power"), 222);
    assert_eq!(text_of(&mine, ITEMS, n, "name"), format!("{} 2", text_of(&mine, ITEMS, 5, "name")));
    assert_ne!(mine.value(ITEMS, n, "id"), mine.value(ITEMS, 5, "id"));
    let list = std::fs::read_to_string(mine.0.join("editor_projects/new_ids.json")).unwrap();
    assert!(list.contains(" 2\""), "{list}");
    // their shop sells theirs
    assert_eq!(mine.value("fieldcmn/shop.json", 1, "item_01"), n as i64);
}

// ------------------------------------------------------------------------------------------ new chests and levels

const HOUSE: &str = "b002_105a";
const CHESTS: (&str, &str) = ("fieldcmn.pack", "fixed_drop_param.bxon");

fn copy_all(root: &Path, rel: &str) -> Option<()> {
    for f in std::fs::read_dir(real().join(rel)).ok()?.flatten().filter(|f| f.path().is_file()) {
        copy(root, &format!("{rel}/{}", f.file_name().to_string_lossy()))?;
    }
    Some(())
}

/// Two levels, and everything that new ones are made from.
fn with_levels(name: &str) -> Option<Project> {
    let p = with_items(name)?;
    for rel in ["game_data/romfs/ui/common_2d.pack", "game_data/romfs/ui/common_2way.pack", "game_data/romfs/ui/common_3d.pack", "game_data/romfs/script/b002.pack", "game_assets/maps/drop_row_users.json"] {
        copy(&p.0, rel)?;
    }
    for dir in ["syscmn", "gamecmn", "fieldcmn", "script/b002"] {
        copy_all(&p.0, &format!("game_data/packs/{dir}"))?;
    }
    for level in ["b002_101a", HOUSE] {
        for dir in ["level3d", "level2d", "3d/bg", "2d/bg"] {
            copy(&p.0, &format!("game_data/romfs/{dir}/{level}.pack"));
            copy_all(&p.0, &format!("game_data/packs/{dir}/{level}"));
        }
        copy_all(&p.0, &format!("game_assets/maps/{level}"))?;
    }
    std::fs::create_dir_all(p.0.join("game_data/packs/2d/model")).ok()?;
    Some(p)
}

/// Positions of what an object of a level says: (name, position).
fn says(p: &Project, level: &[u8], what: &str) -> Vec<usize> {
    let structure = dqxi_formats::bxon::StructDecoder::new(level).unwrap().decode().unwrap();
    let all = dqxi_formats::maps::candidates(&p.0, &structure, level).unwrap();
    let props = all.iter().flat_map(|o| o.get("props").and_then(|p| p.as_list()).unwrap_or(&[]));
    props.filter(|x| x.get("name").and_then(|n| n.as_str()) == Some(what)).map(|x| usize::from_str_radix(&x.get("offset").unwrap().as_str().unwrap()[2..], 16).unwrap()).collect()
}

impl Project {
    fn level(&self, level: &str) -> Vec<u8> {
        let (own, game) = (self.0.join("mod/romfs/level3d"), self.0.join("game_data/romfs/level3d"));
        let file = [own, game].map(|d| d.join(format!("{level}.pack"))).into_iter().find(|f| f.is_file()).unwrap();
        member_of(&std::fs::read(file).unwrap(), "level3d.bxon")
    }

    /// The `i`-th number of this kind in the level.
    fn says(&self, level: &str, what: &str, i: usize) -> usize {
        let d = self.level(level);
        let at = says(self, &d, what)[i];
        u16::from_le_bytes([d[at], d[at + 1]]) as usize
    }

    fn say(&self, level: &str, what: &str, i: usize, now: usize) {
        let mut d = self.level(level);
        let at = says(self, &d, what)[i];
        d[at..at + 2].copy_from_slice(&(now as u16).to_le_bytes());
        self.stage(&format!("level3d/{level}.pack"), "level3d.bxon", &d);
    }

    fn chest(&self, row: usize) -> [u16; 4] {
        let d = self.in_mod(CHESTS.0, CHESTS.1);
        let (_, size, at, _) = dqxi_formats::table_extend::geometry(&d).unwrap();
        [0, 1, 2, 3].map(|i| u16::from_le_bytes([d[at + row * size + 2 * i], d[at + row * size + 2 * i + 1]]))
    }

    fn level_names(&self) -> Vec<String> {
        let list: serde_json::Value = serde_json::from_slice(&std::fs::read(self.0.join("editor_projects/new_ids.json")).unwrap()).unwrap();
        list["maps"].as_array().unwrap().iter().map(|m| format!("{} {} {}", m["id"], m["name"].as_str().unwrap(), m["title"].as_str().unwrap())).collect()
    }
}

/// Both mods made a new chest; theirs is in another house.
fn new_chests(name: &str) -> Option<(Project, Project, usize)> {
    use dqxi_formats::table_extend::editor_add_chest;
    let (mine, theirs) = (with_levels(&format!("{name}_mine"))?, with_levels(&format!("{name}_theirs"))?);
    editor_add_chest(&mine.0, 5, 1, 0, 0).unwrap();
    editor_add_chest(&theirs.0, 65535, 0, 500, 0).unwrap();
    editor_add_chest(&theirs.0, 7, 3, 0, 0).unwrap();
    let n = dqxi_formats::table_extend::geometry(&mine.game(CHESTS.0, CHESTS.1)).unwrap().0;
    mine.say(HOUSE, "drop row", 0, n);
    Some((mine, theirs, n))
}

#[test]
fn new_chests_of_both_mods_are_kept() {
    let Some((mine, theirs, n)) = new_chests("chests") else { return };
    theirs.say("b002_101a", "destination map", 0, 5);
    theirs.say(HOUSE, "drop row", 1, n + 1);
    let plan = edits::plan(&mine.0, &theirs.0.join("mod")).unwrap();
    assert_eq!(plan.open(), 0, "{:?}", plan.hunks);
    assert!(plan.notes.iter().all(|n| !n.contains("new numbers")), "{:?}", plan.notes);
    let told = &plan.hunks.iter().find(|h| h.new && h.space == Some("chest")).unwrap().lines[0];
    assert!(told.theirs.as_ref().unwrap().starts_with("500 gold, 3 "), "{told:?}");
    edits::install(&mine.0, &plan).unwrap();
    assert_eq!([0, 1, 2].map(|k| mine.chest(n + k)), [[5, 1, 0, 0], [65535, 0, 500, 0], [7, 3, 0, 0]]);
    assert_eq!((mine.says(HOUSE, "drop row", 0), mine.says(HOUSE, "drop row", 1), mine.says("b002_101a", "destination map", 0)), (n, n + 2, 5));
    // the same code as if all three were made here
    let all = with_levels("chests_all").unwrap();
    for _ in 0..3 {
        dqxi_formats::table_extend::editor_add_chest(&all.0, 1, 1, 0, 0).unwrap();
    }
    assert!(code(&mine) == code(&all));
    let list: serde_json::Value = serde_json::from_slice(&std::fs::read(mine.0.join("editor_projects/new_ids.json")).unwrap()).unwrap();
    assert_eq!(list["chests"].as_array().unwrap().iter().map(|c| c["row"].as_u64().unwrap() as usize).collect::<Vec<_>>(), [n, n + 1, n + 2]);
    assert!(edits::refresh(&mine.0).unwrap().outside.is_empty());
}

#[test]
fn chests_that_are_left_out_are_empty() {
    for side in [Side::Mine, Side::Theirs] {
        let Some((mine, theirs, n)) = new_chests(if side == Side::Mine { "chests_a" } else { "chests_b" }) else { return };
        theirs.say(HOUSE, "drop row", 1, n + 1);
        let game = mine.game(&format!("level3d/{HOUSE}.pack"), "level3d.bxon");
        let was = says(&mine, &game, "drop row").into_iter().map(|at| u16::from_le_bytes([game[at], game[at + 1]]) as usize).collect::<Vec<_>>();
        let mut plan = edits::plan(&mine.0, &theirs.0.join("mod")).unwrap();
        let at = plan.hunks.iter().position(|h| h.new && h.space == Some("chest")).unwrap();
        plan.choose(at, side);
        edits::install(&mine.0, &plan).unwrap();
        let now = [0, 1].map(|i| mine.says(HOUSE, "drop row", i));
        assert_eq!(now, if side == Side::Mine { [n, was[1]] } else { [was[0], n + 1] }, "{side:?}");
        assert_eq!(mine.chest(n), if side == Side::Mine { [5, 1, 0, 0] } else { [65535, 0, 500, 0] });
    }
}

/// The editor uses up rows that the game has but no level uses. Two mods then use the same ones for other chests.
#[test]
fn chests_in_the_same_unused_row_stay_apart() {
    let (Some(mine), Some(theirs)) = (with_levels("free_mine"), with_levels("free_theirs")) else { return };
    let used = std::fs::read_to_string(mine.0.join("game_assets/maps/drop_row_users.json")).unwrap();
    let used: serde_json::Value = serde_json::from_str(&used).unwrap();
    let free = (0..774).find(|r| used["rows"].get(r.to_string()).is_none()).unwrap();
    // a fresh setup does not have it
    std::fs::remove_file(mine.0.join("game_assets/maps/drop_row_users.json")).unwrap();
    let n = dqxi_formats::table_extend::geometry(&mine.game(CHESTS.0, CHESTS.1)).unwrap().0;
    for (p, item, level, i) in [(&mine, 5, HOUSE, 0), (&theirs, 7, HOUSE, 1)] {
        let mut d = p.game(CHESTS.0, CHESTS.1);
        let (_, size, at, _) = dqxi_formats::table_extend::geometry(&d).unwrap();
        d[at + free * size..][..8].copy_from_slice(&[item, 0, 1, 0, 0, 0, 0, 0]);
        p.stage(CHESTS.0, CHESTS.1, &d);
        p.say(level, "drop row", i, free);
    }
    // the same level: this is one mod and its newer version, or a real conflict
    assert!(edits::plan(&mine.0, &theirs.0.join("mod")).unwrap().open() > 0);
    theirs.say(HOUSE, "drop row", 1, 0xFFFF);
    // another level
    let level = theirs.game(LEVEL, "level3d.bxon");
    if says(&theirs, &level, "drop row").is_empty() {
        let mut d = level;
        let exit = says(&theirs, &d, "destination map")[0];
        d[exit..exit + 2].copy_from_slice(&5u16.to_le_bytes());
        theirs.stage(LEVEL, "level3d.bxon", &d);
    }
    let plan = edits::plan(&mine.0, &theirs.0.join("mod")).unwrap();
    edits::install(&mine.0, &plan).unwrap();
    assert_eq!((mine.chest(free), mine.chest(n)), ([5, 1, 0, 0], [7, 1, 0, 0]));
    assert_eq!(mine.says(HOUSE, "drop row", 0), free);
}

/// Both mods made a level from the same house, so both have the same name and number.
fn new_levels(name: &str) -> Option<(Project, Project, usize)> {
    use dqxi_formats::table_extend::{editor_add_chest, editor_add_map};
    let (mine, theirs) = (with_levels(&format!("{name}_mine"))?, with_levels(&format!("{name}_theirs"))?);
    editor_add_map(&mine.0, HOUSE, "My house").unwrap();
    editor_add_map(&theirs.0, HOUSE, "Their house").unwrap();
    editor_add_chest(&mine.0, 5, 1, 0, 0).unwrap();
    editor_add_chest(&theirs.0, 7, 1, 0, 0).unwrap();
    Some((mine, theirs, 1454))
}

const NEW: &str = "b002_900a";

#[test]
fn new_levels_of_both_mods_are_kept() {
    let Some((mine, theirs, n)) = new_levels("levels") else { return };
    mine.say(LEVEL.trim_start_matches("level3d/").trim_end_matches(".pack"), "destination map", 0, n);
    // their church leads into their house, which has their chest and an exit into itself
    theirs.say(HOUSE, "destination map", 0, n);
    theirs.say(NEW, "destination map", 0, n);
    theirs.say(NEW, "drop row", 0, 774);
    // the door of the church in 2D
    let church = std::fs::read(theirs.0.join("game_data/romfs/level2d/b002_101a.pack")).unwrap();
    let mut church = member_of(&church, "level2d.bxon");
    church[0x9D8..0x9DA].copy_from_slice(&(n as u16).to_le_bytes());
    theirs.stage("level2d/b002_101a.pack", "level2d.bxon", &church);
    let source = "function A() { local map_id = GetLevelMapID(); if (map_id == 1454) { StartEvent(1454); } LoadField(1454, 3, 255); }";
    let cnut = dqxi_formats::script_build::build_text(source, None, "source", false).unwrap().0;
    theirs.stage("script/b002.pack", "script.cnut", &cnut);

    let zip = mine.0.join("their mod.zip");
    edits::refresh(&theirs.0).unwrap();
    edits::share(&theirs.0, &zip).unwrap();
    for from in [zip, theirs.0.join("mod")] {
        let plan = edits::plan(&mine.0, &from).unwrap();
        assert_eq!((plan.open(), plan.problems.len()), (0, 0), "{:?}", plan.hunks);
        assert!(plan.hunks.iter().any(|h| h.new && h.both && h.space == Some("map")), "{:?}", plan.hunks);
        let exit = plan.hunks.iter().find(|h| h.path.starts_with("level2d/b002_101a")).unwrap();
        assert!(exit.lines.iter().all(|l| !l.what.contains("function")), "{exit:?}");
        // the number of the event is the same, and is not one of a level
        assert!(plan.notes.iter().any(|n| n.contains("script/b002")), "{:?}", plan.notes);
        if from.is_dir() {
            edits::install(&mine.0, &plan).unwrap();
        }
    }
    assert_eq!(mine.level_names(), ["1454 b002_900a My house", "1455 b002_901a b002_901a"]);
    let lm = mine.in_mod("syscmn.pack", "level_map.bxon");
    let name = |row: usize| {
        let at = 0x2C + row * 28;
        let to = at + u32::from_le_bytes(lm[at..at + 4].try_into().unwrap()) as usize;
        String::from_utf8_lossy(&lm[to..to + 9]).into_owned()
    };
    assert_eq!([name(n), name(n + 1)], ["b002_900a", "b002_901a"]);
    assert_eq!(mine.in_mod("level2d/b002_101a.pack", "level2d.bxon")[0x9D8..0x9DA], (n as u16 + 1).to_le_bytes());
    // both show the 2D map of the house they were made from
    let house = (0..n).find(|r| name(*r) == HOUSE).unwrap() as u16;
    let map2d = |row: usize| u16::from_le_bytes([lm[0x2C + row * 28 + 0x0E], lm[0x2C + row * 28 + 0x0F]]);
    assert_eq!([map2d(house as usize), map2d(n), map2d(n + 1)], [0xFFFF, house, house]);
    assert_eq!(mine.says("b002_101a", "destination map", 0), n);
    assert_eq!([mine.says(HOUSE, "destination map", 0), mine.says("b002_901a", "destination map", 0), mine.says("b002_901a", "drop row", 0)], [n + 1, n + 1, 775]);
    let now = member_of(&std::fs::read(mine.0.join("mod/romfs/script/b002.pack")).unwrap(), "script.cnut");
    let text = dqxi_formats::cnut::disasm(&dqxi_formats::cnut::parse(&now).unwrap(), "").unwrap();
    assert_eq!((text.matches(" 1455 ").count(), text.matches(" 1454 ").count()), (2, 1), "{text}");

    // the files have the new name, and the editor lists what is in the level
    let bg = std::fs::read(mine.0.join("mod/romfs/3d/bg/b002_901a.pack")).unwrap();
    assert!(Pack::parse(&bg).unwrap().entries.iter().all(|e| e.name.contains("b002_901a")));
    let scene = std::fs::read_to_string(mine.0.join("game_assets/maps/b002_901a/scene.json")).unwrap();
    assert!(scene.contains("\"value\": 775") && scene.contains("b002_901a") && !scene.contains("b002_900a"));
    assert!(mine.0.join("game_data/romfs/level3d/b002_901a.pack").is_file());
    let all = with_levels("levels_all").unwrap();
    for i in 0..2 {
        dqxi_formats::table_extend::editor_add_map(&all.0, HOUSE, &i.to_string()).unwrap();
        dqxi_formats::table_extend::editor_add_chest(&all.0, 1, 1, 0, 0).unwrap();
    }
    assert!(code(&mine) == code(&all));
    for (pack, member) in dqxi_formats::table_extend::MAP_TABLES {
        assert_eq!(dqxi_formats::table_extend::geometry(&mine.in_mod(pack, member)).unwrap().0, n + 2, "{member}");
    }
    // a second look finds nothing that was changed outside, and the level can be shared on
    assert!(edits::refresh(&mine.0).unwrap().outside.is_empty());
    let on = with_levels("levels_on").unwrap();
    edits::share(&mine.0, &on.0.join("both.zip")).unwrap();
    edits::install(&on.0, &edits::plan(&on.0, &on.0.join("both.zip")).unwrap()).unwrap();
    assert_eq!(on.level_names(), ["1454 b002_900a My house", "1455 b002_901a b002_901a"]);
    assert!(on.level("b002_901a") == mine.level("b002_901a") && code(&on) == code(&mine));
}

#[test]
fn new_levels_of_one_mod_replace_the_others() {
    for side in [Side::Mine, Side::Theirs] {
        let Some((mine, theirs, n)) = new_levels(if side == Side::Mine { "levels_a" } else { "levels_b" }) else { return };
        mine.say("b002_101a", "destination map", 0, n);
        theirs.say(HOUSE, "destination map", 0, n);
        // my level came from another mod before: its first version has my new chest already
        mine.say(NEW, "drop row", 0, 774);
        std::fs::copy(mine.0.join("mod/romfs/level3d/b002_900a.pack"), mine.0.join("game_data/romfs/level3d/b002_900a.pack")).unwrap();
        theirs.say(NEW, "drop row", 0, 774);
        theirs.say(NEW, "destination map", 0, n);
        let game = mine.game(LEVEL, "level3d.bxon");
        let at = says(&mine, &game, "destination map")[0];
        let was = u16::from_le_bytes([game[at], game[at + 1]]) as usize;
        let mut plan = edits::plan(&mine.0, &theirs.0.join("mod")).unwrap();
        let at = plan.hunks.iter().position(|h| h.new && h.space == Some("map")).unwrap();
        plan.choose(at, side);
        let at = plan.hunks.iter().position(|h| h.new && h.space == Some("chest")).unwrap();
        plan.choose(at, side);
        edits::install(&mine.0, &plan).unwrap();
        assert_eq!(mine.level_names().len(), 1);
        assert_eq!(mine.0.join("mod/romfs/level3d/b002_900a.pack").is_file(), side == Side::Mine);
        assert_eq!(mine.0.join("mod/romfs/level3d/b002_901a.pack").is_file(), side == Side::Theirs);
        assert_eq!(mine.0.join("game_assets/maps/b002_900a").is_dir(), side == Side::Mine);
        if side == Side::Theirs {
            assert_eq!((mine.says("b002_101a", "destination map", 0), mine.says(HOUSE, "destination map", 0)), (was, n));
        } else {
            assert_eq!(mine.says("b002_101a", "destination map", 0), n);
            assert!(mine.says(HOUSE, "destination map", 0) < n);
        }
        assert!(edits::refresh(&mine.0).unwrap().outside.is_empty());
    }
}

/// A mod with a new level, added to a mod without one.
#[test]
fn a_new_level_comes_with_all_its_files() {
    let (Some(mine), Some(theirs)) = (with_levels("one_mine"), with_levels("one_theirs")) else { return };
    dqxi_formats::table_extend::editor_add_map(&theirs.0, HOUSE, "Their house").unwrap();
    edits::refresh(&theirs.0).unwrap();
    // an older DQXI Studio left the files out
    let old = mine.0.join("old/edits");
    std::fs::create_dir_all(&old).unwrap();
    let mut files = Vec::new();
    for l in edits::list(&theirs.0).unwrap() {
        files.push((format!("edits/{}", l.record.path()), l.record.text().into_bytes()));
    }
    std::fs::write(mine.0.join("old.zip"), edits::write_zip(&files).unwrap()).unwrap();
    assert!(edits::plan(&mine.0, &mine.0.join("old.zip")).unwrap_err().contains("share the mod again"));

    edits::share(&theirs.0, &mine.0.join("new.zip")).unwrap();
    let plan = edits::plan(&mine.0, &mine.0.join("new.zip")).unwrap();
    assert_eq!(plan.open(), 0);
    edits::install(&mine.0, &plan).unwrap();
    assert_eq!(mine.level_names(), ["1454 b002_900a Their house"]);
    for dir in ["level3d", "level2d", "3d/bg"] {
        let f = format!("mod/romfs/{dir}/{NEW}.pack");
        assert_eq!(std::fs::read(mine.0.join(&f)).ok(), std::fs::read(theirs.0.join(&f)).ok(), "{f}");
    }
    assert!(code(&mine) == code(&theirs));
    // the same mod once more adds nothing
    let again = edits::plan(&mine.0, &mine.0.join("new.zip")).unwrap();
    assert!(again.hunks.is_empty(), "{:?}", again.hunks);
}

/// Levels made by an older version were black in 2D; one of these is a copy of the other.
#[test]
fn new_levels_without_a_2d_map_get_that_of_their_original() {
    use dqxi_formats::{repair, table_extend};
    let Some(p) = with_levels("repair_2d") else { return };
    assert!(repair::levels_2d(&p.0).unwrap().is_empty() && !p.0.join("mod/romfs/syscmn.pack").exists());
    table_extend::editor_add_map(&p.0, HOUSE, "One").unwrap();
    table_extend::editor_add_map(&p.0, "b002_900a", "Two").unwrap();
    let n = table_extend::geometry(&p.game("syscmn.pack", "level_map.bxon")).unwrap().0;
    let right = p.in_mod("syscmn.pack", "level_map.bxon");
    let mut old = right.clone();
    for row in [n, n + 1] {
        old[0x2C + row * 28 + 0x0E..][..2].copy_from_slice(&[0xFF, 0xFF]);
    }
    assert!(old != right);
    p.stage("syscmn.pack", "level_map.bxon", &old);
    edits::refresh(&p.0).unwrap();

    assert_eq!(repair::levels_2d(&p.0).unwrap(), ["b002_900a", "b002_901a"]);
    assert!(p.in_mod("syscmn.pack", "level_map.bxon") == right, "only the 2D maps change");
    assert!(edits::refresh(&p.0).unwrap().outside.is_empty(), "it is a change of the editor itself");
    let kept = std::fs::read_dir(p.0.join("build/mod_backup")).unwrap().flatten().next().unwrap().path().join("mod/romfs/syscmn.pack");
    assert!(member_of(&std::fs::read(kept).unwrap(), "level_map.bxon") == old);
    assert!(repair::levels_2d(&p.0).unwrap().is_empty(), "the second start has nothing to do");
    assert_eq!(std::fs::read_dir(p.0.join("build/mod_backup")).unwrap().count(), 1);
}

#[test]
fn leftover_forge_levels_are_found_and_answered_once() {
    use dqxi_formats::{repair, table_extend};
    let Some(p) = with_items("repair_forged") else { return };
    assert!(repair::forged_items(&p.0).unwrap().is_empty());
    for name in ["Herb", "Blade", "Plain", "Plain", "Axe"] {
        table_extend::editor_add_item(&p.0, 300, name).unwrap();
    }
    p.set(ITEMS, 2876, "upgrade_level", 3);
    p.set(ITEMS, 2878, "upgrade_level", 1); // "Plain+1" on purpose
    p.set(ITEMS, 2879, "upgrade_level", 2); // behind a real "+1", but another item
    p.set(ITEMS, 10, "upgrade_level", 1); // an item of the game
    edits::refresh(&p.0).unwrap();
    let found = repair::forged_items(&p.0).unwrap();
    assert_eq!(found.iter().map(|f| (f.row, f.name.as_str(), f.level, f.shown_as)).collect::<Vec<_>>(), [(2876, "Blade", 3, 2873), (2879, "Axe", 2, 2877)]);

    repair::answer_forged(&p.0, &found[..1], &found[1..]).unwrap();
    assert_eq!([2876, 2878, 2879, 10].map(|r| p.value(ITEMS, r, "upgrade_level")), [0, 1, 2, 1]);
    assert!(repair::forged_items(&p.0).unwrap().is_empty() && edits::refresh(&p.0).unwrap().outside.is_empty());
    table_extend::editor_add_item(&p.0, 300, "Later").unwrap();
    assert!(repair::forged_items(&p.0).unwrap().is_empty(), "the answer stays");
    p.set(ITEMS, 2879, "upgrade_level", 3);
    assert_eq!(repair::forged_items(&p.0).unwrap().len(), 1, "another level is a new question");
}

/// A line of code that was written by hand counts instead of both mods, and every choice can be taken back.
#[test]
fn code_lines_are_edited_and_undone() {
    let mine = [(1, ONE), (8, ONE)];
    let m = CodeMods::new("edited", &mine);
    let mut plan = m.plan("exefs/code.ips", &m.ips(&[(1, TWO), (12, TWO)])).unwrap();
    let start = plan.choices();
    assert!(plan.write_line(0, 0, "no such thing").is_err() && plan.choices() == start);
    assert!(plan.write_line(0, 0, "nop\nnop").is_err());
    plan.write_line(0, 0, "mov r0, #7  ; a note").unwrap();
    assert_eq!((plan.open(), plan.edited(), plan.hunks[0].lines[0].result()), (0, 1, Some("mov r0, #7")));
    // a line that only they change, too
    plan.write_line(1, 1, "mov r0, #8").unwrap();
    let want = CodeMods::with(&m.1, &[(1, 0xE3A00007), (8, ONE), (12, 0xE3A00008)]);
    assert!(plan.merged_code(&m.0.0).unwrap() == want);
    let edited = plan.choices();
    plan.restore(&start);
    assert_eq!((plan.open(), plan.edited()), (1, 0));
    plan.restore(&edited);
    edits::install(&m.0.0, &plan).unwrap();
    assert!(m.now() == want);
    assert!(edits::refresh(&m.0.0).unwrap().outside.is_empty());
    // empty: back to what was chosen
    plan.write_line(0, 0, "").unwrap();
    assert_eq!((plan.edited(), plan.hunks[0].edited(), plan.hunks[0].lines[0].result()), (1, 0, Some("mov r0, #1")));
}

/// Code that a mod puts where the game had a function is called after what uses it, not after that function.
#[test]
fn replaced_functions_lose_the_name_of_the_game() {
    let m = CodeMods::new("own_code", &[(30, ONE)]);
    // "One" calls the new code in "Three", and that calls more of it at its end
    let mut theirs: Vec<(usize, u32)> = (16..24).map(|i| (i, TWO)).collect();
    theirs.extend([(3, 0xEB00000B), (17, 0xEB000002), (4, 0xEB000002)]);
    theirs.sort();
    let plan = m.plan("exefs/code.ips", &m.ips(&theirs)).unwrap();
    let of = |n: &str| plan.hunks.iter().find(|h| h.name == n).unwrap();
    let (one, three) = (of("One"), of("Three"));
    assert_eq!((three.own, one.own, one.jumps), ([false, true], [false, false], [false, true]));
    assert_eq!(three.used_by[1], ["One"]);
    assert_eq!(one.lines[0].theirs.as_deref(), Some("bl #0x100040  ; theirCode_One"));
    // a function that is still the game's keeps its name
    assert_eq!(one.lines[1].theirs.as_deref(), Some("bl #0x100020  ; Two"));
    assert_eq!(three.lines[1].theirs.as_deref(), Some("bl #0x100054  ; theirCode_One_2"));
    // without that code, whatever still jumps there would crash
    let mut left_out = plan.clone();
    assert!(left_out.broken_jumps().is_empty());
    let i = plan.hunks.iter().position(|h| h.name == "Three").unwrap();
    left_out.choose(i, Side::Mine);
    assert_eq!(left_out.broken_jumps(), ["One"]);
    left_out.line("0010000C").unwrap().choose(Side::Mine);
    assert!(left_out.broken_jumps().is_empty());
    assert_eq!(plan.own_code[1].in_text("Three(a); Two(b); func_00100054(Threes);"), "theirCode_One(a); Two(b); theirCode_One_2(Threes);");
}

/// Three copies of one function, a function that both mods lead away from, and one that is alone.
fn twins(name: &str, mine: &[(usize, u32)]) -> CodeMods {
    let mut m = CodeMods::new(name, &[]);
    let names = ["Hook", "Twin", "TwinB", "TwinC", "Alone"];
    let funcs: String = names.iter().enumerate().map(|(i, n)| format!("{{\"address\": \"0x{:08X}\", \"size\": 64, \"name\": \"{n}\", \"mode\": \"arm\"}}\n", CodeMods::BASE + 64 * i as u32)).collect();
    std::fs::write(m.0.0.join("decomp/ghidra/functions_merged.jsonl"), funcs).unwrap();
    let nop = |k: u32| 0xE2800000 | k;
    let mut w: Vec<u32> = (0..16).map(nop).collect();
    (0..3).for_each(|_| w.extend((0..15).map(|i| nop(100 + i)).chain([RETURN])));
    w.extend((0..16).map(|i| nop(200 + i)));
    m.1 = w.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::write(m.0.0.join("original/exefs/code.decompressed.bin"), &m.1).unwrap();
    std::fs::write(m.0.0.join("mod/code/code.bin"), CodeMods::with(&m.1, mine)).unwrap();
    m
}

fn words(c: &[u8]) -> Vec<u32> {
    c.chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect()
}

/// Both mods give up "TwinC" for code of their own: the other mod's moves into a copy that nobody needs.
#[test]
fn code_of_both_mods_in_one_place_is_kept() {
    // word 48 is the start of TwinC, 16 of Twin, 32 of TwinB
    let b = |from: i32, to: i32| 0xEA000000 | ((to - from - 2) as u32 & 0xFFFFFF);
    let bl = |from: i32, to: i32| b(from, to) | 1 << 24;
    let mine = [(1, bl(1, 49)), (48, b(48, 16)), (49, ONE), (50, ONE), (51, ONE), (52, RETURN)];
    let m = twins("move", &mine);
    // push {lr}; ldr r0, [pc, #12]; cmp r0, #2; bleq 55; pop {pc}; -; value; mov r0, #2; bx lr
    let theirs = [(5, bl(5, 49)), (48, b(48, 32)), (49, 0xE52DE004), (50, 0xE59F000C), (51, 0xE3500002), (52, bl(52, 56) & 0x0FFFFFFF), (53, 0xE49DF004), (55, 0x12345678), (56, TWO), (57, RETURN)];
    let ips = m.ips(&theirs);
    let plan = m.plan("exefs/code.ips", &ips).unwrap();
    // it is chosen already, and nothing is asked
    assert_eq!((plan.open(), plan.can_move(), plan.whose_code()), (0, true, Some(Side::Both)), "{:?}", plan.hunks);
    assert!(plan.broken_jumps().is_empty());
    let c = words(&plan.merged_code(&m.0.0).unwrap());
    let game = words(&CodeMods::with(&m.1, &mine));
    // mine is as it was
    assert_eq!((c[1], &c[48..64]), (bl(1, 49), &game[48..64]));
    // TwinB only leads to Twin now, and theirs is behind that
    assert_eq!((c[32], c[5]), (b(32, 16), bl(5, 33)));
    assert_eq!(c[33..41], [0xE52DE004, 0xE59F0010, 0xE3500002, bl(36, 38) & 0x0FFFFFFF, 0xE49DF004, TWO, RETURN, 0x12345678]);
    assert_eq!((&c[16..32], &c[41..48], &c[64..]), (&game[16..32], &game[41..48], &game[64..]));
    let root = m.0.0.clone();
    edits::install(&root, &plan).unwrap();
    assert_eq!(words(&m.now()), c);
    // once more: it is all there. A third mod finds no copy to put its code in
    let again = m.plan("exefs/code.ips", &m.ips(&[(5, bl(5, 33))])).unwrap();
    assert_eq!((again.same, again.hunks.len()), (1, 0));
    let more = m.plan("exefs/code.ips", &ips).unwrap();
    assert!(!more.can_move() && more.open() > 0);
    assert!(more.hunks.iter().any(|h| h.stuck.as_deref().is_some_and(|s| s.contains("free space"))), "{:?}", more.hunks);
}

/// The other choices still give what they say, and a place that is left out does not lead to the moved code.
#[test]
fn moving_is_only_one_of_the_choices() {
    let b = |from: i32, to: i32| 0xEA000000 | ((to - from - 2) as u32 & 0xFFFFFF);
    let mine = [(1, b(1, 49) | 1 << 24), (48, b(48, 16)), (49, ONE), (50, ONE), (51, ONE), (52, RETURN)];
    let m = twins("move_choices", &mine);
    let theirs = [(5, b(5, 49)), (6, TWO), (48, b(48, 16)), (49, TWO), (50, TWO), (51, TWO), (52, RETURN)];
    let mut plan = m.plan("exefs/code.ips", &m.ips(&theirs)).unwrap();
    assert!(plan.can_move());
    let code = |p: &edits::Plan| p.merged_code(&m.0.0).unwrap();
    plan.take_code(Side::Mine);
    assert_eq!(code(&plan), m.now());
    plan.take_code(Side::Theirs);
    assert_eq!(code(&plan), CodeMods::with(&m.1, &theirs));
    plan.take_code(Side::Both);
    plan.line("00100014").unwrap().choose(Side::Mine);
    let c = words(&code(&plan));
    assert_eq!((c[5], c[6], c[33]), (0xE2800005, TWO, TWO));
}

/// Code that cannot be followed for certain stays, and the reason is given.
#[test]
fn code_that_depends_on_its_place_does_not_move() {
    let b = |from: i32, to: i32| 0xEA000000 | ((to - from - 2) as u32 & 0xFFFFFF);
    let mine = [(1, b(1, 49)), (48, b(48, 16)), (49, ONE), (50, ONE), (51, ONE), (52, RETURN)];
    let m = twins("move_not", &mine);
    let stuck = |changes: &[(usize, u32)]| {
        let p = m.plan("exefs/code.ips", &m.ips(changes)).unwrap();
        assert!(!p.can_move() && p.open() > 0 && p.hunks.iter().all(|h| !h.both));
        p.hunks.iter().find_map(|h| h.stuck.clone()).unwrap_or_default()
    };
    let own = |w: u32| [(5, b(5, 49)), (48, b(48, 16)), (49, w), (50, TWO), (51, TWO), (52, RETURN)];
    // add r0, pc, #4 and add pc, pc, r0
    assert!(stuck(&own(0xE28F0004)).contains("depends on where it stands"));
    assert!(stuck(&own(0xE08FF000)).contains("depends on where it stands"));
    // the function becomes another one, and "Alone" of the game still calls it
    let mut code = m.1.clone();
    code[70 * 4..71 * 4].copy_from_slice(&(b(70, 48) | 1 << 24).to_le_bytes());
    std::fs::write(m.0.0.join("original/exefs/code.decompressed.bin"), &code).unwrap();
    std::fs::write(m.0.0.join("mod/code/code.bin"), CodeMods::with(&code, &mine)).unwrap();
    let mut other = own(TWO);
    other[1].1 = TWO;
    assert!(stuck(&other).contains("the game still uses this function"));
    // both lead there with the same instruction
    let mut same = own(TWO);
    same[0] = (1, b(1, 49));
    assert!(stuck(&same).contains("from the same place"));
}
