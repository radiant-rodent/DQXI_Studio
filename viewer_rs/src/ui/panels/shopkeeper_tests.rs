//! Own shopkeepers and own shop lines, without a window.

use super::mod_save_tests::{Run, copy};
use super::*;
use crate::ui::panels::{shopkeeper, talk_edit};
use dqxi_formats::pack::Pack;
use dqxi_formats::shop_talk;
use std::time::{Duration, Instant};

/// Heliodor's item shop: the shopkeeper is character 78 of area 21 and opens shop 2.
const LEVEL: &str = "b002_116a";
const KEEPER: i64 = 78;
const AREA: i32 = 21;
/// Gallopolis's weapon shop
const WEAPONS: usize = 3;

fn project(name: &str) -> Option<Run> {
    let r = Run::new(&format!("keeper_{name}"))?;
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
    let mut files: Vec<String> = [
        "game_data/romfs/fieldcmn.pack",
        "game_data/packs/fieldcmn/shop.bxon",
        "game_data/romfs/ui/common_3d.pack",
        "game_data/romfs/ui/common_2d.pack",
        "game_data/romfs/param/region/r021.pack",
        "game_data/packs/param/region/r021/npc_ie.bxon",
        "game_data/packs/param/region/r021/_pack.json",
        "original/exefs/code.decompressed.bin",
        "original/exheader.bin",
    ]
    .map(String::from)
    .into();
    files.extend([format!("game_data/romfs/level3d/{LEVEL}.pack"), format!("game_data/packs/level3d/{LEVEL}/level3d.bxon"), format!("game_assets/maps/{LEVEL}/scene.json")]);
    files.extend((1..=25).map(|n| format!("game_data/packs/param/region/r{n:03}/npc_list.bxon")));
    files.extend(["npc_usage", "level_labels", "area_names", "entity_models", "npc_talks"].map(|f| format!("game_assets/maps/{f}.json")));
    files.retain(|f| real.join(f).is_file());
    copy(&r.root(), &files)?;
    Some(r)
}

fn own_lists(r: &mut Run) {
    load_entities(&r.root());
    load_labels(&r.root());
}

fn member(r: &Run, pack: &str, name: &str) -> Vec<u8> {
    let p = Pack::parse(&std::fs::read(r.root().join("mod/romfs").join(pack)).unwrap()).unwrap();
    p.data(p.entries.iter().find(|e| e.name == name).unwrap()).to_vec()
}

fn row(table: &[u8], n: usize, size: usize) -> Vec<u8> {
    let start = 0x24 + u32::from_le_bytes(table[0x24..0x28].try_into().unwrap()) as usize;
    table[start + n * size..start + (n + 1) * size].to_vec()
}

fn people(r: &Run) -> Vec<i64> {
    r.app.panels.editor.scene.as_ref().unwrap().objects.iter().filter_map(person).collect()
}

fn make(r: &mut Run, id: i64, wish: impl FnOnce(&mut shopkeeper::Wish)) {
    let at = r.app.panels.editor.scene.as_ref().unwrap().objects.iter().position(|o| person(o) == Some(id));
    r.app.panels.editor.selected_object = at;
    r.app.ask_shopkeeper(AREA, id);
    wish(r.app.shopkeeper_dialog().unwrap().0);
    r.app.start_shopkeeper();
    let until = Instant::now() + Duration::from_secs(30);
    while r.app.making_shopkeeper() {
        assert!(Instant::now() < until, "it hangs");
        std::thread::sleep(Duration::from_millis(10));
        r.frame(vec![]);
    }
    let error = r.app.shopkeeper_dialog().map(|d| d.1.to_string());
    assert_eq!(error, None);
}

#[test]
fn a_character_gets_a_shop_of_its_own() {
    let Some(mut r) = project("own") else { return };
    own_lists(&mut r);
    r.open(LEVEL);
    let before = people(&r);
    assert_eq!(before.iter().filter(|p| **p == KEEPER).count(), 2, "two moments of the story");
    make(&mut r, KEEPER, |w| *w = shopkeeper::Wish { shop: WEAPONS, own: true, line: "Look at this!".into() });

    let own = shopkeeper::read(&r.root()).pop().unwrap();
    let shop = own.shop.unwrap();
    assert!(own.id != KEEPER && !before.contains(&own.id) && own.like == KEEPER && own.views == [true, false]);
    let now = people(&r);
    assert_eq!(now.iter().filter(|p| **p == own.id).count(), 2);
    assert!(!now.contains(&KEEPER));

    // the same look, a shop, and nothing else of the character
    let list = member(&r, "param/region/r021.pack", "npc_list.bxon");
    let (new, old) = (row(&list, own.id as usize, 26), row(&list, KEEPER as usize, 26));
    assert_eq!((new[1] as usize, old[1]), (shop, 2));
    assert_eq!(new[10..], old[10..]);
    assert!(new[2..10].iter().all(|b| *b == 0xFF));
    // the goods of the weapon shop, and that one as it was
    let shops = member(&r, "fieldcmn.pack", "shop.bxon");
    let (mine, theirs) = (row(&shops, shop, 52), row(&shops, WEAPONS, 52));
    assert_eq!((&mine[..50], &mine[50..]), (&theirs[..50], &[0xFF, 0xFF][..]));
    // its talk
    let talk: serde_json::Value = serde_json::to_value(dqxi_formats::text::dump_char(&member(&r, "param/region/r021.pack", "npc_ie.bxon"), own.id as usize).unwrap()).unwrap();
    let lines = &talk["talks"][0]["variants"][0]["lines"];
    assert_eq!((lines[0]["text"].as_str(), lines[0]["kind"].as_u64(), lines[1]["b8"].as_u64(), lines.as_array().unwrap().len()), (Some("*: Look at this!"), Some(1), Some(7), 2));
    assert!(talk_edit::saved_models(&r.app, AREA).contains_key(&own.id.to_string()));
    // the Shops page knows it
    let dirs = r.app.dirs.clone();
    r.app.panels.shops.ensure_loaded(&dirs);
    assert_eq!(r.app.panels.shops.opened_by(AREA, own.id as usize).map(|o| o.0), Some(shop));

    // undo gives the old character back, and a second try uses the same places again
    r.app.section = crate::app::Section::Editor;
    r.key(egui::Key::Z, false);
    assert_eq!(people(&r), before);
    make(&mut r, KEEPER, |w| w.shop = 2);
    let again = shopkeeper::read(&r.root());
    assert_eq!((again.len(), again[0].id, again[0].shop), (1, own.id, Some(shop)));
    // another shop for the same one: that very shop, and its own one is free again
    make(&mut r, own.id, |w| *w = shopkeeper::Wish { shop: WEAPONS, own: false, line: String::new() });
    let last = shopkeeper::read(&r.root()).pop().unwrap();
    assert_eq!((last.id, last.like, last.from, last.shop), (own.id, KEEPER, KEEPER, None));
    assert_eq!(row(&member(&r, "param/region/r021.pack", "npc_list.bxon"), own.id as usize, 26)[1] as usize, WEAPONS);
    assert!(row(&member(&r, "fieldcmn.pack", "shop.bxon"), shop, 52)[2..50].iter().all(|b| *b == 0xFF));
    // Ctrl+S puts it into the level
    r.key(egui::Key::S, false);
    r.settle();
    let level = member(&r, &format!("level3d/{LEVEL}.pack"), "level3d.bxon");
    let s = super::save_tests::scene(&r.root(), LEVEL);
    let ids: Vec<u16> = s.objects.iter().filter(|o| person(o) == Some(KEEPER)).map(|o| {
        let at = usize::from_str_radix(o.props.iter().find(|p| p.name == "entity id").unwrap().offset.trim_start_matches("0x"), 16).unwrap();
        u16::from_le_bytes([level[at], level[at + 1]])
    }).collect();
    assert_eq!(ids, [own.id as u16; 2]);
    // My changes: the character goes only after the level
    dqxi_formats::edits::refresh(&r.root()).unwrap();
    let cards = crate::ui::change_words::cards(&r.root(), &dqxi_formats::edits::list(&r.root()).unwrap());
    let who = cards.iter().find(|c| c.name.starts_with(&format!("Person {} in ", own.id))).unwrap_or_else(|| panic!("{:?}", cards.iter().map(|c| &c.name).collect::<Vec<_>>()));
    assert!(who.stuck.is_some_and(|s| s.contains("undo the level first")), "{:?}", who.stuck);
}

#[test]
fn own_lines_are_written_for_one_shop() {
    let Some(mut r) = project("lines") else { return };
    r.app.section = crate::app::Section::Shops;
    r.page = Some(crate::ui::panels::shops::show);
    r.frame(vec![]);
    let s = &mut r.app.panels.shops;
    assert_eq!(s.lines.game.len(), 7);
    let old = s.style(2);
    let others = s.shops_with_style(old);
    let style = s.lines.add("Heliodor", old).unwrap();
    s.set_talk(2, style as u8);
    s.lines.set_line(style, 2, "*: Buy, buy, buy!", None);
    assert_eq!((style, s.shops_with_style(old), s.shops_with_style(style)), (7, others - 1, 1));
    r.frame(vec![]);
    // back and forth
    for _ in 0..3 {
        r.key(egui::Key::Z, false);
    }
    assert!(!r.app.panels.shops.has_unsaved() && r.app.panels.shops.style(2) == old);
    for _ in 0..3 {
        r.key(egui::Key::Y, false);
    }
    assert_eq!((r.app.panels.shops.style(2), r.app.panels.shops.lines.lines(7).unwrap()[2].as_str()), (7, "*: Buy, buy, buy!"));

    // a word the game cannot fill in is told, not saved
    r.app.panels.shops.lines.set_line(7, 1, "*: Bye, {NAME}!", None);
    r.key(egui::Key::S, false);
    r.settle();
    assert!(r.app.panels.shops.has_unsaved() && r.app.panels.shops.save_error().is_some_and(|e| e.contains("{NAME}")));
    r.app.panels.shops.lines.set_line(7, 1, "*: Bye!", None);

    // the recovery file has them
    let kept = r.app.panels.shops.rescue();
    let mut other = ShopLinesCheck::load(&r.root());
    other.put_back(kept.iter().find(|t| t.rel == "shop_talk.json").unwrap()).unwrap();
    assert_eq!(other.sets, r.app.panels.shops.lines.sets);

    r.key(egui::Key::S, false);
    r.settle();
    assert!(!r.app.panels.shops.has_unsaved(), "{:?}", r.app.panels.shops.save_error());
    for flat in [false, true] {
        let sets = shop_talk::sets(&shop_talk::bank(&r.root(), flat).unwrap());
        assert_eq!((sets.len(), sets[0].name.as_str(), sets[0].lines[2].as_str(), sets[0].lines[1].as_str()), (1, "Heliodor", "*: Buy, buy, buy!", "*: Bye!"));
    }
    assert_eq!(row(&member(&r, "fieldcmn.pack", "shop.bxon"), 2, 52)[1], 7);
    assert!(r.root().join("mod/code/code.bin").is_file());

    // gone again: the program is the game's own
    let s = &mut r.app.panels.shops;
    s.set_talk(2, old as u8);
    s.lines.delete(7);
    r.key(egui::Key::S, false);
    r.settle();
    assert!(!r.app.panels.shops.has_unsaved(), "{:?}", r.app.panels.shops.save_error());
    assert!(!r.root().join("mod/code/code.bin").is_file());
}

type ShopLinesCheck = crate::ui::panels::shop_lines::ShopLines;

#[test]
fn a_level_only_the_editor_knows_does_not_stay_on_reading() {
    let Some(mut r) = Run::new("unread") else { return };
    r.open(super::save_tests::A);
    let p = &mut r.app.panels.editor;
    assert_eq!(level_card::unread(p, super::save_tests::A), ("Reading\u{2026}", true));
    p.level_events.for_level = super::save_tests::A.into();
    assert_eq!(level_card::unread(p, super::save_tests::A), ("Could not be read", false));
    p.not_in_game.insert(super::save_tests::A.into());
    assert_eq!(level_card::unread(p, super::save_tests::A), ("Not in the game", false));
}
