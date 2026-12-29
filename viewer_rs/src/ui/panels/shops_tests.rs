//! The Shops page: reading, editing, undo, saving and recovery, without a window.

use super::mod_save_tests::{Run, copy};
use super::*;
use crate::app::Section;
use crate::data::tables::{TableDoc, Value as Cell};
use crate::ui::panels::shops::{Act, EMPTY, SLOTS, ShopsPanel};
use egui::Key;

const SHOP: &str = "fieldcmn/shop.json";
const ITEM: &str = "syscmn/item.json";
/// The weapon shop of Gallopolis: another stock from act 2 on (row 56) and in act 3 (row 113).
const GALLOPOLIS: usize = 3;
/// The general store of Cobblestone has no act 2 stock of its own.
const COBBLESTONE: usize = 9;

fn project(name: &str) -> Option<Run> {
    let mut r = Run::new(&format!("shops_{name}"))?;
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
    let mut files: Vec<String> = ["game_data/romfs/fieldcmn.pack", "game_data/packs/fieldcmn/shop.bxon"].map(String::from).into();
    for region in 1..=25 {
        files.push(format!("game_data/packs/param/region/r{region:03}/npc_list.bxon"));
    }
    for f in ["npc_usage", "level_labels", "area_names"] {
        files.push(format!("game_assets/maps/{f}.json"));
    }
    files.push("game_assets/tables/packs/ui/common_3d/shop_msg.json".into());
    files.retain(|f| real.join(f).is_file());
    copy(&r.root(), &files)?;
    r.app.section = Section::Shops;
    r.page = Some(crate::ui::panels::shops::show);
    // place names are kept once per process, and tests running beside this one have projects without them
    for _ in 0..50 {
        crate::data::reload_cell::reset_all();
        r.app.panels.shops.reset();
        r.frame(vec![]);
        let all = r.app.panels.shops.entries();
        if ["Heliodor", "Gallopolis", "Lonalulu", "Angri-La", "Nautica"].iter().all(|p| all.iter().any(|e| e.place == *p)) {
            break;
        }
    }
    Some(r)
}

fn shops(r: &mut Run) -> &mut ShopsPanel {
    &mut r.app.panels.shops
}

/// The shop table inside the mod's pack.
fn row_in_mod(r: &Run, row: usize) -> Vec<u8> {
    let raw = std::fs::read(r.root().join("mod/romfs/fieldcmn.pack")).unwrap();
    let pack = dqxi_formats::pack::Pack::parse(&raw).unwrap();
    let t = pack.data(pack.entries.iter().find(|e| e.name == "shop.bxon").unwrap());
    t[44 + row * 52..44 + (row + 1) * 52].to_vec()
}

fn items(row: &[u8]) -> Vec<u16> {
    row[2..50].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).filter(|i| *i != EMPTY).collect()
}

#[test]
fn the_shop_table_has_the_right_columns() {
    let Some(r) = Run::new("shops_schema") else { return };
    copy(&r.root(), &["game_data/packs/fieldcmn/shop.bxon".into()]).unwrap();
    let d = TableDoc::open(&r.app.dirs, SHOP).unwrap();
    let int = |row: usize, name: &str| match d.value(row, d.field(name).unwrap_or_else(|| panic!("no column {name}"))) {
        Cell::Int(v) => v,
        _ => panic!("{name}"),
    };
    // Heliodor's item shop sells Medicinal herb (0), Antidotal herb and Chimaera wing
    assert_eq!((int(2, "kind"), int(2, "talk_style"), int(2, "item_01"), int(2, "item_04")), (0, 0, 0, i64::from(EMPTY)));
    assert_eq!((int(3, "act_2_shop"), int(3, "act_3_shop")), (56, 113));
    assert!(d.field("item_24").is_some() && d.field("item_25").is_none());
}

#[test]
fn shops_have_places_and_acts() {
    let Some(mut r) = project("places") else { return };
    let s = shops(&mut r);
    let all = s.entries();
    let of = |row: usize| all.iter().find(|e| e.row == row).unwrap_or_else(|| panic!("shop {row} is not listed"));
    assert_eq!((of(0).place.as_str(), of(0).kind), ("Heliodor", 1));
    assert_eq!((of(GALLOPOLIS).place.as_str(), of(GALLOPOLIS).kind), ("Gallopolis", 1));
    assert_eq!((of(26).place.as_str(), of(36).place.as_str()), ("Lonalulu", "Angri-La"));
    assert!(of(GALLOPOLIS).keepers.iter().any(|k| k.levels.iter().any(|l| l.starts_with("b005_111"))));
    assert!(!all.iter().any(|e| e.row == 56 || e.row == 113), "a later stock is part of its shop, not a shop of its own");
    assert!(all.iter().filter(|e| !e.keepers.is_empty()).count() > 50);
    assert_eq!(s.row_in(GALLOPOLIS, Act::One), GALLOPOLIS);
    assert_eq!((s.row_in(GALLOPOLIS, Act::Two), s.row_in(GALLOPOLIS, Act::Three)), (56, 113));
    assert_eq!((s.row_in(COBBLESTONE, Act::Two), s.row_in(COBBLESTONE, Act::Three)), (COBBLESTONE, 119));
    // the unused row 30 names Nautica's weapon shop as its later stock, which the game never follows
    assert_eq!((of(82).place.as_str(), of(82).goods), ("Nautica", 5));
    assert!(!all.iter().any(|e| e.row == 30));
    // the way there from a character and from an item
    assert_eq!(s.opened_by(1, 28).map(|o| (o.0, o.1)), Some((COBBLESTONE, Act::One)));
    assert_eq!(s.opened_by(1, 188).map(|o| (o.0, o.1)), Some((120, Act::One)));
    assert_eq!(s.opened_by(1, 0), None);
    assert!(s.sold_in(0).iter().any(|e| e.row == 2) && s.sold_in(0).iter().all(|e| !e.place.is_empty()));
    let only_later = *s.stock(56).iter().find(|i| !s.stock(GALLOPOLIS).contains(i)).unwrap();
    s.open_selling(GALLOPOLIS, only_later);
    r.frame(vec![]);
}

#[test]
fn goods_are_added_moved_and_removed() {
    let Some(mut r) = project("goods") else { return };
    let start = shops(&mut r).stock(2);
    assert_eq!(start.len(), 3);
    shops(&mut r).add(&[2], 150);
    assert_eq!(shops(&mut r).stock(2), [&start[..], &[150]].concat());
    shops(&mut r).add(&[2], 150);
    assert_eq!(shops(&mut r).stock(2).len(), 4, "an item is only listed once");
    shops(&mut r).move_item(2, 3, 0);
    assert_eq!(shops(&mut r).stock(2)[0], 150);
    shops(&mut r).replace(2, 0, 151);
    assert_eq!(shops(&mut r).stock(2)[0], 151);
    shops(&mut r).remove(&[2], 151);
    assert_eq!(shops(&mut r).stock(2), start);
    // the free places stay at the end and marked empty
    let raw = shops(&mut r).shop.as_ref().unwrap().row_bytes(2).unwrap().to_vec();
    assert!(raw[8..50].iter().all(|b| *b == 0xFF));
    // the last of the 24 places
    for i in 0..40 {
        shops(&mut r).add(&[2], 200 + i);
    }
    assert_eq!(shops(&mut r).stock(2).len(), SLOTS);
    assert_eq!(shops(&mut r).shop.as_ref().unwrap().row_bytes(2).unwrap()[50..], raw[50..], "the links to other acts are no goods");
    // several acts at once is one step
    let before = [2, 56, 113].map(|row| shops(&mut r).stock(row));
    r.frame(vec![]);
    shops(&mut r).add(&[56, 113], 0);
    assert!(shops(&mut r).stock(56).contains(&0) && shops(&mut r).stock(113).contains(&0));
    r.key(Key::Z, false);
    assert_eq!([2, 56, 113].map(|row| shops(&mut r).stock(row)), before);
}

#[test]
fn a_shop_gets_and_loses_its_own_stock() {
    let Some(mut r) = project("acts") else { return };
    let first = shops(&mut r).stock(COBBLESTONE);
    let listed = shops(&mut r).entries().iter().filter(|e| !e.keepers.is_empty()).count();
    let row = shops(&mut r).own_stock(COBBLESTONE, Act::Two).expect("there are free rows");
    assert_ne!(row, COBBLESTONE);
    assert_eq!(shops(&mut r).row_in(COBBLESTONE, Act::Two), row);
    assert_eq!(shops(&mut r).stock(row), first, "it starts with the same goods");
    assert!(!shops(&mut r).entries().iter().any(|e| e.row == row));
    let head = |r: &mut Run, row: usize| shops(r).shop.as_ref().unwrap().row_bytes(row).unwrap()[..2].to_vec();
    assert_eq!(head(&mut r, row), head(&mut r, COBBLESTONE), "same kind and shopkeeper");
    assert_eq!(shops(&mut r).row_in(COBBLESTONE, Act::Three), 119);
    let links = shops(&mut r).shop.as_ref().unwrap().row_bytes(row).unwrap()[50..].to_vec();
    assert_eq!(links, [0xFF, 0xFF], "nothing is left of what the free row was meant for");
    assert_eq!(shops(&mut r).entries().iter().filter(|e| !e.keepers.is_empty()).count(), listed, "no other shop goes missing");
    // two shops never share a free row
    let other = shops(&mut r).own_stock(1, Act::Two).unwrap();
    assert_ne!(other, row);
    // back to one stock, and the original one is found again
    shops(&mut r).same_stock(COBBLESTONE, Act::Two);
    assert_eq!(shops(&mut r).row_in(COBBLESTONE, Act::Two), COBBLESTONE);
    assert!(shops(&mut r).stock(row).is_empty(), "the row is free again");
    shops(&mut r).same_stock(GALLOPOLIS, Act::Three);
    assert_eq!(shops(&mut r).row_in(GALLOPOLIS, Act::Three), 56, "act 3 goes on with the stock of act 2");
    assert_eq!(shops(&mut r).own_stock(GALLOPOLIS, Act::Three), Some(113));
    // all of it can be undone
    while r.app.can_undo_active() {
        r.key(Key::Z, false);
    }
    assert!(!shops(&mut r).has_unsaved());
}

#[test]
fn prices_and_stock_undo_in_order() {
    let Some(mut r) = project("undo") else { return };
    assert_eq!((r.app.can_undo_active(), r.app.can_redo_active()), (false, false));
    let (buy, sell) = shops(&mut r).price(0);
    assert_eq!(sell, buy / 2);
    shops(&mut r).set_price(0, 500, None);
    assert_eq!(shops(&mut r).price(0), (500, 250), "the sell price stays half of it");
    r.frame(vec![]);
    let start = shops(&mut r).stock(2);
    shops(&mut r).add(&[2], 150);
    r.frame(vec![]);
    // dragging a price is one step
    for v in 501..520 {
        shops(&mut r).set_price(0, v, Some(egui::Id::unique("price")));
    }
    r.frame(vec![]);
    r.key(Key::Z, false);
    assert_eq!((shops(&mut r).price(0).0, shops(&mut r).stock(2).len()), (500, 4));
    r.key(Key::Z, false);
    assert_eq!((shops(&mut r).price(0).0, shops(&mut r).stock(2)), (500, start.clone()));
    r.key(Key::Z, false);
    assert_eq!(shops(&mut r).price(0), (buy, sell));
    assert!(!shops(&mut r).has_unsaved());
    for _ in 0..3 {
        r.key(Key::Y, false);
    }
    assert_eq!((shops(&mut r).price(0).0, shops(&mut r).stock(2).len()), (519, 4));
    assert!(!r.app.can_redo_active());
}

#[test]
fn ctrl_s_writes_shops_and_prices_to_the_mod() {
    let Some(mut r) = project("save") else { return };
    shops(&mut r).add(&[2], 150);
    shops(&mut r).set_price(150, 1234, None);
    shops(&mut r).set_kind(2, 3);
    r.frame(vec![]);
    assert_eq!(r.app.unsaved().len(), 1, "{:?}", r.app.unsaved());
    r.key(Key::S, false);
    r.settle();
    assert_eq!(r.app.unsaved(), Vec::<String>::new());
    assert_eq!(r.app.save_errors(), Vec::<String>::new());
    let row = row_in_mod(&r, 2);
    assert_eq!((row[0], items(&row).last().copied()), (3, Some(150)));
    assert_eq!(row_in_mod(&r, GALLOPOLIS), shops(&mut r).shop.as_ref().unwrap().row_bytes(GALLOPOLIS).unwrap(), "other shops are as they were");
    // a price saved on another page shows up here, and edits made here stay undoable after a save
    assert!(r.app.can_undo_active());
    let mut other = TableDoc::open(&r.app.dirs, ITEM).unwrap();
    let f = other.field("buy_price").unwrap().clone();
    assert!(matches!(other.value(150, &f), Cell::Int(1234)));
    other.set(151, &f, &Cell::Int(77)).unwrap();
    let save = other.save();
    save.write_copy(&r.root()).unwrap();
    save.run(&r.root()).unwrap();
    r.frame(vec![]);
    assert_eq!((shops(&mut r).price(151).0, shops(&mut r).price(150).0), (77, 1234));
    // original goods, from the game and not from the mod
    shops(&mut r).original(2);
    assert_eq!(shops(&mut r).stock(2).len(), 3);
}

#[test]
fn the_items_page_shows_the_price_set_in_a_shop() {
    let Some(mut r) = project("items") else { return };
    let dirs = r.app.dirs.clone();
    r.app.panels.items.doc = TableDoc::open(&dirs, ITEM);
    shops(&mut r).set_price(150, 1234, None);
    r.key(Key::S, false);
    r.settle();
    let d = r.app.panels.items.doc.as_ref().unwrap();
    assert!(matches!(d.value(150, d.field("buy_price").unwrap()), Cell::Int(1234)));
}

#[test]
fn save_all_and_recovery_know_the_shops() {
    let Some(mut r) = project("recovery") else { return };
    shops(&mut r).add(&[2], 150);
    shops(&mut r).set_price(150, 1234, None);
    r.autosave();
    r.crash();
    assert!(r.app.recovery.asking());
    r.restore();
    assert_eq!((shops(&mut r).stock(2).last().copied(), shops(&mut r).price(150).0), (Some(150), 1234));
    assert_eq!(r.app.unsaved().len(), 1);
    r.app.section = Section::Overview;
    r.app.save_all();
    r.settle();
    assert_eq!(items(&row_in_mod(&r, 2)).last(), Some(&150));
    assert_eq!(r.app.unsaved(), Vec::<String>::new());
}

/// Every shop, act and filter once.
#[test]
fn every_shop_can_be_shown() {
    let Some(mut r) = project("all") else { return };
    let rows: Vec<usize> = shops(&mut r).entries().iter().map(|e| e.row).collect();
    for row in rows {
        for act in [Act::One, Act::Two, Act::Three] {
            shops(&mut r).open(row, act);
            r.frame(vec![]);
        }
    }
    assert!(!shops(&mut r).has_unsaved(), "looking changes nothing");
}
