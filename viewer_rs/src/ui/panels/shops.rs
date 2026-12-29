//! Shops: what each shop sells in each act (`fieldcmn/shop`), and the prices (`syscmn/item`).
//!
//! A shop row (52 bytes): kind, talk style, 24 goods (u16, 65535 = free), then the rows that take over from act 2 and
//! from act 3 on (255 = none). Who opens which row: byte 1 of a character's row in `param/region/rNNN/npc_list`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::SystemTime;

use eframe::egui;

use super::shop_lines::{self, ShopLines};
use super::{asset_chrome, level_kind, loot_ui};
use crate::app::{Section, ViewerApp};
use crate::data::table_save::{Rescue, TableSave};
use crate::data::tables::TableDoc;
use crate::theme;
use crate::ui::dock::Dock;
use crate::ui::history::{self, Order};
use crate::ui::icons::{Icon, small_icon_button};
use crate::ui::widgets::{self, FormColumns};
use crate::utils::Dirs;

const LIST_DOCK: Dock = Dock::left("shops_sidebar", "Shops", Icon::Tree);
const SHOP_REL: &str = "fieldcmn/shop.json";
const ITEM_REL: &str = "syscmn/item.json";

pub const EMPTY: u16 = 0xFFFF;
pub const SLOTS: usize = 24;
const GOODS: usize = 2;
const LINKS: usize = 50;
const ROW: usize = 52;
const NONE: u8 = 0xFF;

const KINDS: [&str; 6] = ["Item shop", "Weapon shop", "Armour shop", "General store", "Travelling merchant", "Ore shop"];

fn kind_name(kind: u8) -> String {
    KINDS.get(kind as usize).map_or_else(|| format!("Kind {kind}"), |n| n.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    One,
    Two,
    Three,
}

const ACTS: [(Act, &str); 3] = [(Act::One, "Act 1"), (Act::Two, "Act 2"), (Act::Three, "Act 3")];

/// A character who opens a shop: number of the region (r001 = 1), row in its character list, levels it stands in.
#[derive(Clone)]
pub struct Keeper {
    region: i32,
    id: usize,
    pub levels: Vec<String>,
    /// readable name of the first of them: "Heliodor \u{b7} Interior 16"
    name: String,
}

/// One shop of the list: the row it starts with and what the list shows of it.
pub struct Entry {
    pub row: usize,
    pub kind: u8,
    /// town or area, empty when nobody opens the shop
    pub place: String,
    /// "Interior 11", to tell two shops of a town apart
    pub room: String,
    pub keepers: Vec<Keeper>,
    pub goods: usize,
    pub changed: bool,
}

impl Entry {
    pub fn title(&self) -> String {
        let kind = kind_name(self.kind);
        if self.place.is_empty() { format!("{kind} ({})", if self.keepers.is_empty() { "not used" } else { "own character" }) } else { format!("{} \u{b7} {kind}", self.place) }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Table {
    Lines,
    Shop,
    Item,
}

type Stamp = Option<(PathBuf, SystemTime)>;

/// Which file a table comes from, to notice when another page saved it.
fn stamp(root: &Path, rel: &str) -> Stamp {
    let path = crate::data::new_ids::table_path(root, rel);
    let time = std::fs::metadata(&path).ok()?.modified().ok()?;
    Some((path, time))
}

#[derive(Default)]
pub struct ShopsPanel {
    pub(super) shop: Option<TableDoc>,
    item: Option<TableDoc>,
    loaded: bool,
    stamps: [Stamp; 2],
    order: Order<Table>,
    /// the price field in use and its item: one undo step
    price_control: Option<(egui::Id, u16)>,
    /// the game's own shop and item tables, for "original"
    retail_shop: Vec<u8>,
    retail_item: Vec<u8>,
    /// shop row -> who opens it
    keepers: BTreeMap<usize, Vec<Keeper>>,
    /// shops made for own shopkeepers
    own_rows: HashSet<usize>,
    /// what the shopkeepers say
    pub(super) lines: ShopLines,
    /// the own lines the running save writes
    saves_lines: Option<Vec<dqxi_formats::shop_talk::Set>>,

    selected: usize,
    act: usize,
    scroll_to: bool,
    search: String,
    kind: Option<u8>,
    show_unused: bool,
    changed_only: bool,
    all_acts: bool,

    save_job: Option<Receiver<Result<String, String>>>,
    /// the running save writes the item table too
    saves_items: bool,
    root: PathBuf,
    status: String,
    status_bad: bool,
}

/// The shops in reading order, and one change of a row: (row, first byte, new bytes).
type Change = (usize, usize, Vec<u8>);

fn goods_of(row: &[u8]) -> Vec<u16> {
    row[GOODS..LINKS].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).filter(|i| *i != EMPTY).collect()
}

fn goods_bytes(goods: &[u16]) -> Vec<u8> {
    let free = std::iter::repeat(&EMPTY);
    goods.iter().chain(free).take(SLOTS).flat_map(|i| i.to_le_bytes()).collect()
}

/// The rows of a table file as the game has it.
fn retail_row(table: &[u8], row: usize, size: usize) -> Option<&[u8]> {
    let word = |at: usize| Some(u32::from_le_bytes(table.get(at..at + 4)?.try_into().ok()?) as usize);
    if row >= word(0x20)? {
        return None;
    }
    let start = 0x24 + word(0x24)? + row * size;
    table.get(start..start + size)
}

impl ShopsPanel {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn ensure_loaded(&mut self, dirs: &Dirs) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        self.root = dirs.root.clone();
        super::editor::load_labels(&dirs.root);
        self.open_tables(dirs);
        let retail = |rel: &str| std::fs::read(dirs.root.join("game_data/packs").join(rel).with_extension("bxon")).unwrap_or_default();
        self.retail_shop = retail(SHOP_REL);
        self.retail_item = retail(ITEM_REL);
        self.keepers = keepers(dirs);
        self.own_rows = super::shopkeeper::read(&dirs.root).iter().filter_map(|o| o.shop).collect();
        self.lines = ShopLines::load(&dirs.root);
        // unless a link from another page asked for one
        if !self.scroll_to && let Some(first) = self.entries().first() {
            self.selected = first.row;
        }
    }

    /// How every shop of a project is called, by its row.
    pub fn titles(root: &Path) -> BTreeMap<usize, String> {
        let mut p = ShopsPanel::default();
        p.ensure_loaded(&Dirs::at(root.to_path_buf()));
        let mut out = BTreeMap::new();
        for e in p.entries().iter().filter(|e| !e.place.is_empty()) {
            let own = if p.own_rows.contains(&e.row) { " (your own shop)" } else { "" };
            for (n, act) in [Act::One, Act::Two, Act::Three].into_iter().enumerate() {
                let later = if p.row_in(e.row, act) == e.row { String::new() } else { format!(" from act {}", n + 1) };
                out.entry(p.row_in(e.row, act)).or_insert_with(|| format!("{}{later}{own}", e.title()));
            }
        }
        out
    }

    fn open_tables(&mut self, dirs: &Dirs) {
        self.stamps = [SHOP_REL, ITEM_REL].map(|rel| stamp(&dirs.root, rel));
        // shops are written byte by byte below, so the rows must have the known size
        self.shop = TableDoc::open(dirs, SHOP_REL).filter(|d| d.row_size == ROW);
        self.item = TableDoc::open(dirs, ITEM_REL);
    }

    /// Another page (Items, Tables) saved one of the tables: show what the mod has now.
    fn reread(&mut self, dirs: &Dirs) {
        if self.save_job.is_none() && !self.has_unsaved() && self.stamps != [SHOP_REL, ITEM_REL].map(|rel| stamp(&dirs.root, rel)) {
            self.open_tables(dirs);
        }
    }

    // ------------------------------------------------------------------------------------- reading

    fn bytes(&self, row: usize) -> &[u8] {
        self.shop.as_ref().and_then(|d| d.row_bytes(row)).unwrap_or(&[0xFF; ROW])
    }

    fn rows(&self) -> usize {
        self.shop.as_ref().map_or(0, |d| d.row_count())
    }

    pub fn stock(&self, row: usize) -> Vec<u16> {
        goods_of(self.bytes(row))
    }

    /// The row a shop uses in an act.
    pub fn row_in(&self, shop: usize, act: Act) -> usize {
        if !self.keepers.contains_key(&shop) {
            return shop;
        }
        let b = self.bytes(shop);
        let link = |i: usize| Some(b[i]).filter(|r| *r != NONE).map(usize::from);
        match act {
            Act::One => None,
            Act::Two => link(LINKS),
            Act::Three => link(LINKS + 1).or(link(LINKS)),
        }
        .unwrap_or(shop)
    }

    fn acts(&self, shop: usize) -> [usize; 3] {
        ACTS.map(|(a, _)| self.row_in(shop, a))
    }

    /// Rows that belong to a shop as its later stock. Links of rows nobody opens lead nowhere: the game follows only
    /// those of the row a character names.
    fn later_rows(&self) -> HashSet<usize> {
        self.keepers.keys().filter(|r| **r < self.rows()).flat_map(|r| self.bytes(*r)[LINKS..].to_vec()).filter(|r| *r != NONE).map(usize::from).collect()
    }

    fn is_changed(&self, row: usize) -> bool {
        retail_row(&self.retail_shop, row, ROW).is_some_and(|r| r != self.bytes(row))
    }

    pub fn entries(&self) -> Vec<Entry> {
        let later = self.later_rows();
        let mut out: Vec<Entry> = (0..self.rows())
            .filter(|r| !later.contains(r))
            .filter_map(|row| {
                let acts = self.acts(row);
                let mut rows = acts.to_vec();
                rows.dedup();
                let keepers: Vec<Keeper> = rows.iter().filter_map(|r| self.keepers.get(r)).flatten().cloned().collect();
                let goods = self.stock(row).len();
                if keepers.is_empty() && goods == 0 {
                    return None;
                }
                let name = keepers.iter().map(|k| k.name.as_str()).find(|n| !n.is_empty()).unwrap_or_default();
                let (place, room) = name.split_once(" \u{b7} ").unwrap_or((name, ""));
                let own = if self.own_rows.contains(&row) { if room.is_empty() { "your own shop" } else { " \u{b7} your own shop" } } else { "" };
                let (place, room) = (place.to_string(), format!("{room}{own}"));
                Some(Entry {
                    row,
                    kind: self.bytes(row)[0],
                    place,
                    room,
                    keepers,
                    goods,
                    changed: rows.iter().any(|r| self.is_changed(*r)),
                })
            })
            .collect();
        out.sort_by(|a, b| (a.place.is_empty(), &a.place, a.kind, a.row).cmp(&(b.place.is_empty(), &b.place, b.kind, b.row)));
        out
    }

    /// The shops that sell an item in some act.
    pub fn sold_in(&self, item: u16) -> Vec<Entry> {
        self.entries().into_iter().filter(|e| !e.place.is_empty() && self.acts(e.row).iter().any(|r| self.stock(*r).contains(&item))).collect()
    }

    /// The shop a character opens: its row, the act the character is there for, and its name.
    pub fn opened_by(&self, region: i32, id: usize) -> Option<(usize, Act, String)> {
        let row = *self.keepers.iter().find(|(_, k)| k.iter().any(|k| (k.region, k.id) == (region, id)))?.0;
        let shop = self.entries().into_iter().find(|e| self.acts(e.row).contains(&row))?;
        let act = ACTS[self.acts(shop.row).iter().position(|r| *r == row)?].0;
        Some((shop.row, act, shop.title()))
    }

    pub(super) fn item_name(&self, item: u16) -> String {
        let name = self.item.as_ref().filter(|d| (item as usize) < d.row_count()).and_then(|d| d.field("name").map(|f| d.text_value(item as usize, f)));
        name.map(|n| n.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Item {item}"))
    }

    /// Where buy and sell price are in an item row.
    fn price_at(&self) -> Option<usize> {
        let d = self.item.as_ref()?;
        let at = d.field("buy_price")?.offset;
        (d.field("sell_price")?.offset == at + 4).then_some(at)
    }

    /// (buy, sell)
    pub fn price(&self, item: u16) -> (u32, u32) {
        let read = || prices(self.item.as_ref()?.row_bytes(item as usize)?, self.price_at()?);
        read().unwrap_or_default()
    }

    fn original_price(&self, item: u16) -> Option<(u32, u32)> {
        prices(retail_row(&self.retail_item, item as usize, self.item.as_ref()?.row_size)?, self.price_at()?)
    }

    // ------------------------------------------------------------------------------------- editing

    /// Several rows as one undo step.
    fn write(&mut self, changes: &[Change]) {
        let Some(d) = self.shop.as_mut() else { return };
        let at: Vec<(usize, &Vec<u8>)> = changes.iter().filter_map(|(row, off, b)| Some((d.row_start(*row)? + off, b))).collect();
        let (Some(from), Some(to)) = (at.iter().map(|c| c.0).min(), at.iter().map(|c| c.0 + c.1.len()).max()) else { return };
        let mut new = d.bytes[from..to].to_vec();
        for (pos, b) in at {
            new[pos - from..pos - from + b.len()].copy_from_slice(b);
        }
        d.write_raw(from, &new, Vec::new());
    }

    fn set_goods(&mut self, rows: Vec<(usize, Vec<u16>)>) {
        let changes: Vec<Change> = rows.into_iter().map(|(row, goods)| (row, GOODS, goods_bytes(&goods))).collect();
        self.write(&changes);
    }

    fn change_goods(&mut self, rows: &[usize], change: impl Fn(&mut Vec<u16>)) {
        let new = rows.iter().map(|row| {
            let mut goods = self.stock(*row);
            change(&mut goods);
            (*row, goods)
        });
        let new = new.collect();
        self.set_goods(new);
    }

    /// Puts an item at the end of these stocks, where it is missing and there is room.
    pub fn add(&mut self, rows: &[usize], item: u16) {
        self.change_goods(rows, |g| {
            if !g.contains(&item) && g.len() < SLOTS {
                g.push(item);
            }
        });
    }

    pub fn remove(&mut self, rows: &[usize], item: u16) {
        self.change_goods(rows, |g| g.retain(|i| *i != item));
    }

    pub fn move_item(&mut self, row: usize, from: usize, to: usize) {
        self.change_goods(&[row], |g| {
            if from < g.len() && to < g.len() {
                let item = g.remove(from);
                g.insert(to, item);
            }
        });
    }

    pub fn replace(&mut self, row: usize, at: usize, item: u16) {
        self.change_goods(&[row], |g| {
            if at < g.len() && !g.contains(&item) {
                g[at] = item;
            }
        });
    }

    /// Kind and talk style belong to the shop, so every act gets them.
    pub fn set_kind(&mut self, shop: usize, kind: u8) {
        self.write(&self.acts(shop).map(|row| (row, 0, vec![kind])));
    }

    pub(super) fn style(&self, shop: usize) -> usize {
        self.bytes(shop)[1] as usize
    }

    /// How many shops with a shopkeeper use a set of lines.
    pub(super) fn shops_with_style(&self, style: usize) -> usize {
        let later = self.later_rows();
        self.keepers.keys().filter(|r| !later.contains(r) && self.style(**r) == style).count()
    }

    pub(super) fn set_talk(&mut self, shop: usize, style: u8) {
        self.write(&self.acts(shop).map(|row| (row, 1, vec![style])));
    }

    /// The goods the game has in this row.
    pub fn original(&mut self, row: usize) {
        if let Some(r) = retail_row(&self.retail_shop, row, ROW) {
            let goods = r[GOODS..LINKS].to_vec();
            self.write(&[(row, GOODS, goods)]);
        }
    }

    fn retail_link(&self, shop: usize, link: usize) -> Option<usize> {
        retail_row(&self.retail_shop, shop, ROW).map(|r| r[link]).filter(|r| *r != NONE).map(usize::from)
    }

    /// Gives a shop its own goods from this act on, starting with those it has now. `None`: no free row is left.
    pub fn own_stock(&mut self, shop: usize, act: Act) -> Option<usize> {
        let link = match act {
            Act::One => return Some(shop),
            Act::Two => LINKS,
            Act::Three => LINKS + 1,
        };
        let now = self.bytes(shop)[link];
        if now != NONE {
            return Some(now as usize);
        }
        let used = self.later_rows();
        if let Some(row) = self.retail_link(shop, link).filter(|r| !used.contains(r)) {
            self.write(&[(shop, link, vec![row as u8])]);
            return Some(row);
        }
        let row = self.free_rows(&used).next()?;
        let from = self.bytes(self.row_in(shop, act)).to_vec();
        self.write(&[(shop, link, vec![row as u8]), (row, 0, [&from[..LINKS], &[NONE; 2]].concat())]);
        Some(row)
    }

    /// Goods, kind and lines of a shop for `row`, or for a free one. `None`: no free row is left.
    pub(super) fn give_stock(&mut self, from: usize, row: Option<usize>) -> Option<usize> {
        let row = row.or_else(|| self.free_rows(&self.later_rows()).next())?;
        let from = self.bytes(from).to_vec();
        self.write(&[(row, 0, [&from[..LINKS], &[NONE; 2]].concat())]);
        Some(row)
    }

    /// Frees a row for another shop.
    pub(super) fn empty(&mut self, row: usize) {
        self.write(&[(row, GOODS, goods_bytes(&[]))]);
    }

    /// Rows nobody opens and nothing leads to, now and in the original game.
    fn free_rows(&self, used: &HashSet<usize>) -> impl Iterator<Item = usize> {
        let taken: HashSet<usize> = (0..self.rows()).flat_map(|r| [self.retail_link(r, LINKS), self.retail_link(r, LINKS + 1)]).flatten().collect();
        (0..self.rows().min(NONE as usize)).filter(move |r| !used.contains(r) && !taken.contains(r) && !self.keepers.contains_key(r) && self.stock(*r).is_empty())
    }

    /// The shop goes on with the goods of the act before.
    pub fn same_stock(&mut self, shop: usize, act: Act) {
        let link = match act {
            Act::One => return,
            Act::Two => LINKS,
            Act::Three => LINKS + 1,
        };
        let row = self.bytes(shop)[link];
        if row == NONE {
            return;
        }
        let mut changes = vec![(shop, link, vec![NONE])];
        if self.retail_link(shop, link) != Some(row as usize) {
            changes.push((row as usize, GOODS, goods_bytes(&[])));
        }
        self.write(&changes);
    }

    /// The price in every shop. The sell price stays half of it, where it was.
    pub fn set_price(&mut self, item: u16, buy: u32, control: Option<egui::Id>) {
        let (old, sell) = self.price(item);
        let sell = if sell == old / 2 { buy / 2 } else { sell };
        let (Some(at), Some(d)) = (self.price_at(), self.item.as_mut()) else { return };
        let Some(pos) = d.row_start(item as usize) else { return };
        if old == buy {
            return;
        }
        d.write_raw(pos + at, &[buy.to_le_bytes(), sell.to_le_bytes()].concat(), Vec::new());
        let group = control.map(|c| (c, item));
        if group.is_some() && group == self.price_control {
            d.join_last();
        }
        self.price_control = group;
    }

    pub fn open(&mut self, shop: usize, act: Act) {
        self.selected = shop;
        self.act = ACTS.iter().position(|a| a.0 == act).unwrap_or(0);
        self.scroll_to = true;
    }

    /// Opens a shop in the first act that sells this item.
    pub fn open_selling(&mut self, shop: usize, item: u16) {
        let act = ACTS.iter().find(|a| self.stock(self.row_in(shop, a.0)).contains(&item)).map_or(Act::One, |a| a.0);
        self.open(shop, act);
    }

    // ------------------------------------------------------------------------------------- undo and saving

    fn docs(&self) -> impl Iterator<Item = &TableDoc> {
        self.shop.iter().chain(&self.item)
    }

    pub fn has_unsaved(&self) -> bool {
        self.lines.unsaved() || self.docs().any(|d| d.unsaved())
    }

    pub fn can_undo(&self) -> bool {
        self.lines.steps() > 0 || self.docs().any(|d| d.can_undo())
    }

    pub fn can_redo(&self) -> bool {
        self.lines.can_redo() || self.docs().any(|d| d.can_redo())
    }

    fn sync_order(&mut self) {
        let steps = |t: Table, d: &Option<TableDoc>| d.as_ref().map(|d| (t, d.edit_count(), d.can_redo()));
        let lines = Some((Table::Lines, self.lines.steps(), self.lines.can_redo()));
        let now: Vec<_> = [lines, steps(Table::Shop, &self.shop), steps(Table::Item, &self.item)].into_iter().flatten().collect();
        self.order.sync(&now);
    }

    pub fn step(&mut self, back: bool) {
        self.sync_order();
        self.price_control = None;
        let doc = match self.order.step(back) {
            Some(Table::Lines) => {
                self.lines.step(back);
                None
            }
            Some(Table::Shop) => self.shop.as_mut(),
            Some(Table::Item) => self.item.as_mut(),
            None => None,
        };
        if let Some(d) = doc {
            if back { d.undo() } else { d.redo() };
        }
    }

    pub(crate) fn rescue(&self) -> Vec<Rescue> {
        self.docs().filter_map(|d| d.rescue()).chain(self.lines.rescue()).collect()
    }

    pub(crate) fn put_back(&mut self, dirs: &Dirs, t: &Rescue) -> Result<(), String> {
        self.ensure_loaded(dirs);
        if t.rel == shop_lines::REL {
            return self.lines.put_back(t);
        }
        self.shop.iter_mut().chain(&mut self.item).find(|d| d.rel == t.rel).ok_or("the table does not open")?.put_back(t)
    }

    pub(super) fn start_save(&mut self, root: &Path) {
        let saves: Vec<TableSave> = self.docs().filter(|d| d.unsaved()).map(|d| d.save()).collect();
        let lines = self.lines.unsaved().then(|| self.lines.sets.clone());
        if saves.is_empty() && lines.is_none() || self.save_job.is_some() {
            return;
        }
        if let Some(e) = lines.as_ref().and_then(|_| self.lines.problem()) {
            (self.status, self.status_bad) = (format!("Not saved. {e}"), true);
            return;
        }
        if let Some(e) = saves.iter().find_map(|s| s.write_copy(root).err()) {
            (self.status, self.status_bad) = (e, true);
            return;
        }
        self.price_control = None;
        self.saves_lines = lines.clone();
        self.saves_items = saves.iter().any(|s| s.rel == ITEM_REL);
        let (tx, rx) = std::sync::mpsc::channel();
        self.save_job = Some(rx);
        (self.status, self.status_bad) = ("Saving the shops\u{2026}".into(), false);
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            // the lines first: a shop must not name a set that is not there
            let written = lines.map_or(Ok(()), |l| dqxi_formats::shop_talk::save(&root, &l));
            let run = written.and_then(|()| saves.into_iter().try_for_each(|s| {
                let rel = s.rel.clone();
                s.run(&root).map(|_| ()).map_err(|e| format!("{rel}: {e}"))
            }));
            let _ = tx.send(run.map(|()| "Saved to the mod".into()));
        });
    }

    pub fn save_error(&self) -> Option<&str> {
        self.status_bad.then_some(self.status.as_str())
    }

    pub fn saving(&self) -> bool {
        self.save_job.is_some()
    }

    /// True when new prices reached the mod.
    pub(crate) fn poll_save(&mut self) -> bool {
        let Some(done) = crate::ui::quit::finished(&mut self.save_job) else { return false };
        self.status_bad = done.is_err();
        self.status = done.unwrap_or_else(|e| e);
        if let Some(l) = self.saves_lines.take().filter(|_| !self.status_bad) {
            self.lines.is_saved(l);
        }
        if !self.status_bad {
            self.stamps = [SHOP_REL, ITEM_REL].map(|rel| stamp(&self.root, rel));
        }
        std::mem::take(&mut self.saves_items) && !self.status_bad
    }
}

fn prices(row: &[u8], at: usize) -> Option<(u32, u32)> {
    let v = |i: usize| Some(u32::from_le_bytes(row.get(i..i + 4)?.try_into().ok()?));
    Some((v(at)?, v(at + 4)?))
}

/// Shop row -> the characters who open it.
fn keepers(dirs: &Dirs) -> BTreeMap<usize, Vec<Keeper>> {
    let mut out: BTreeMap<usize, Vec<Keeper>> = BTreeMap::new();
    let dir = dirs.root.join("game_data/packs/param/region");
    let mut regions: Vec<i32> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|d| d.file_name().to_str()?.strip_prefix('r')?.parse().ok()).collect();
    regions.sort_unstable();
    for region in regions {
        let Some(list) = TableDoc::open(dirs, &format!("param/region/r{region:03}/npc_list.json")) else { continue };
        let mut levels = super::editor::level_tools::npc_usage(&dirs.root, region - 1);
        for (id, level) in super::shopkeeper::places(&dirs.root, region) {
            levels.insert(id, vec![level]);
        }
        for id in 0..list.row_count() {
            if let Some(shop) = list.row_bytes(id).and_then(|b| b.get(1)).filter(|s| **s != NONE) {
                let levels = levels.remove(&id).unwrap_or_default();
                let name = levels.first().map(|l| level_kind::readable_level(l, false)).unwrap_or_default();
                out.entry(*shop as usize).or_default().push(Keeper { region, id, levels, name });
            }
        }
    }
    out
}

pub fn save_active(app: &mut ViewerApp) {
    let root = app.dirs.root.clone();
    app.panels.shops.start_save(&root);
}

// ----------------------------------------------------------------------------------------- the page

/// What a click on the page leads to, once the page is drawn.
#[derive(Default)]
struct Wish {
    level: Option<String>,
    item: Option<u16>,
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    // out of the app while it is drawn: the talk window needs both
    let mut p = std::mem::take(&mut app.panels.shops);
    let wish = page(app, &mut p, ui);
    app.panels.shops = p;
    if let Some(level) = wish.level {
        app.panels.editor.request(&app.dirs.root, &level);
        app.go(Section::Editor);
    }
    if let Some(item) = wish.item {
        app.panels.items.request(&item.to_string());
        app.go(Section::Items);
    }
}

fn page(app: &mut ViewerApp, p: &mut ShopsPanel, ui: &mut egui::Ui) -> Wish {
    let dirs = app.dirs.clone();
    p.ensure_loaded(&dirs);
    p.reread(&dirs);
    p.sync_order();
    let control = history::control(ui.ctx());
    if p.price_control.is_some_and(|c| Some(c.0) != control) {
        p.price_control = None;
    }
    if p.saving() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    }
    if p.shop.is_none() || p.item.is_none() {
        widgets::empty_state(ui, Icon::Grid, "No shops", "fieldcmn/shop could not be read. Run the setup wizard to unpack the game's tables.");
        return Wish::default();
    }
    let entries = p.entries();
    top_bar(p, ui, &dirs.root);
    list(p, ui, &entries);
    let mut wish = Wish::default();
    egui::CentralPanel::default().show(ui, |ui| match entries.iter().find(|e| e.row == p.selected) {
        Some(e) => detail(app, p, ui, &dirs.root, e, &mut wish),
        None => widgets::empty_state(ui, Icon::Grid, "No shop selected", "Pick a shop on the left to see what it sells."),
    });
    wish
}

fn top_bar(p: &mut ShopsPanel, ui: &mut egui::Ui, root: &Path) {
    egui::Panel::top("shops_bar").frame(egui::Frame::new().fill(theme::BG_RAISED).inner_margin(egui::Margin::symmetric(12, 7))).show(ui, |ui| {
        ui.horizontal(|ui| {
            if p.status.is_empty() {
                ui.label(theme::dim_label("What every shop sells, act by act, and what it costs"));
            } else {
                ui.label(egui::RichText::new(&p.status).color(if p.status_bad { theme::ERR } else { theme::OK }).size(11.5));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (busy, unsaved) = (p.saving(), p.has_unsaved());
                let n = (p.docs().map(|d| d.edit_count()).sum::<usize>() + p.lines.steps()).max(1);
                let save = ui.add_enabled(unsaved && !busy, theme::save_button(if unsaved { n } else { 0 }, busy));
                if save.on_hover_text("Write the shops and prices into the mod (Ctrl+S)").clicked() {
                    p.start_save(root);
                }
            });
        });
    });
}

fn list(p: &mut ShopsPanel, ui: &mut egui::Ui, entries: &[Entry]) {
    let panel = egui::Panel::left("shops_sidebar").resizable(true).default_size(300.0).size_range(230.0..=440.0);
    LIST_DOCK.show(ui, panel, |ui| {
        LIST_DOCK.header(ui, |_| {});
        ui.add_space(6.0);
        asset_chrome::search_bar(ui, &mut p.search, "Search a place, shop or item\u{2026}");
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            let all = p.kind.is_none() && !p.show_unused && !p.changed_only;
            let mut pick = |p: &mut ShopsPanel, on: bool, label: &str, kind, unused, changed| {
                if ui.selectable_label(on, label).clicked() {
                    (p.kind, p.show_unused, p.changed_only) = if on { (None, false, false) } else { (kind, unused, changed) };
                }
            };
            pick(p, all, "All", None, false, false);
            for (k, name) in KINDS.iter().enumerate() {
                let k = Some(k as u8);
                pick(p, p.kind == k, name, k, false, false);
            }
            pick(p, p.changed_only, "Changed", None, false, true);
            pick(p, p.show_unused, "Not used", None, true, false);
        });
        ui.add_space(4.0);
        ui.separator();

        let words = p.search.trim().to_lowercase();
        let mut names: HashMap<u16, bool> = HashMap::new();
        let shown: Vec<&Entry> = entries
            .iter()
            .filter(|e| if p.show_unused { e.place.is_empty() } else { !e.place.is_empty() })
            .filter(|e| p.kind.is_none_or(|k| e.kind == k) && (!p.changed_only || e.changed))
            .filter(|e| {
                words.is_empty()
                    || e.title().to_lowercase().contains(&words)
                    || p.acts(e.row).iter().flat_map(|r| p.stock(*r)).any(|i| *names.entry(i).or_insert_with(|| p.item_name(i).to_lowercase().contains(&words)))
            })
            .collect();
        ui.label(theme::faint_label(format!("{} shop{}", shown.len(), if shown.len() == 1 { "" } else { "s" })));
        ui.add_space(2.0);
        egui::ScrollArea::vertical().id_salt("shops_list").auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for e in shown {
                let on = p.selected == e.row;
                let edge = if on { egui::Stroke::new(1.5, theme::ACCENT) } else { egui::Stroke::new(1.0, theme::BORDER) };
                let card = egui::Frame::new().fill(if on { theme::BG_SELECT } else { theme::BG_PANEL }).stroke(edge).corner_radius(5.0).inner_margin(egui::Margin::symmetric(8, 6));
                let resp = card.show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.horizontal(|ui| {
                        if e.changed {
                            ui.label(egui::RichText::new("\u{25cf}").color(theme::ACCENT).size(10.0));
                        }
                        ui.add(egui::Label::new(egui::RichText::new(e.title()).strong().size(12.5).color(theme::TEXT)).truncate().selectable(false));
                    });
                    let sells = if e.goods == 0 { "nothing for sale at first".into() } else { format!("{} items", e.goods) };
                    let line = if e.room.is_empty() { sells } else { format!("{} \u{b7} {sells}", e.room) };
                    ui.add(egui::Label::new(theme::faint_label(line)).truncate().selectable(false));
                });
                let resp = resp.response.interact(egui::Sense::click());
                if on && std::mem::take(&mut p.scroll_to) {
                    resp.scroll_to_me(Some(egui::Align::Center));
                }
                if resp.on_hover_text(format!("Shop {} of the game's list{}", e.row, if e.changed { ", changed by your mod" } else { "" })).clicked() {
                    p.selected = e.row;
                }
            }
        });
    });
}

fn detail(app: &mut ViewerApp, p: &mut ShopsPanel, ui: &mut egui::Ui, root: &Path, e: &Entry, wish: &mut Wish) {
    let acts = p.acts(e.row);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(e.title()).strong().size(18.0).color(theme::TEXT));
        if !e.room.is_empty() {
            ui.label(theme::dim_label(&e.room));
        }
    });
    ui.add_space(6.0);
    if e.keepers.is_empty() {
        p.act = 0;
        ui.label(theme::dim_label("No character opens this shop, so it never shows up in the game."));
    }
    ui.horizontal(|ui| {
        for (i, (_, name)) in ACTS.iter().enumerate().take(if e.keepers.is_empty() { 0 } else { 3 }) {
            let same = i > 0 && acts[i] == acts[i - 1];
            let n = p.stock(acts[i]).len();
            let label = if same { format!("{name} (same)") } else { format!("{name} \u{b7} {n} item{}", if n == 1 { "" } else { "s" }) };
            let tip = if same { format!("Sells the same as in {}", ACTS[i - 1].1) } else { format!("Its own goods in {name}") };
            if ui.selectable_label(p.act == i, egui::RichText::new(label).size(13.0)).on_hover_text(tip).clicked() {
                p.act = i;
            }
        }
    });
    ui.add_space(8.0);
    egui::ScrollArea::vertical().id_salt("shop_detail").auto_shrink([false, false]).show(ui, |ui| {
        ui.set_max_width(ui.available_width().min(1400.0));
        let mut cols = FormColumns::new(ui, 900.0, 760.0);
        widgets::form_card(cols.next_left(), "For sale", |ui| goods(p, ui, root, e.row, acts, wish));
        widgets::form_card(cols.next_right(), "This shop", |ui| about(p, ui, e.row));
        widgets::form_card(cols.next_left(), "What the shopkeeper says", |ui| shop_lines::card(app, p, ui, e.row, &e.title()));
        widgets::form_card(cols.next_right(), "Where it is", |ui| places(ui, e, wish));
        cols.finish(ui);
    });
}

fn goods(p: &mut ShopsPanel, ui: &mut egui::Ui, root: &Path, shop: usize, acts: [usize; 3], wish: &mut Wish) {
    let (act, name) = ACTS[p.act];
    let row = acts[p.act];
    if p.act > 0 {
        let before = ACTS[p.act - 1].1;
        ui.horizontal_wrapped(|ui| {
            if row == acts[p.act - 1] {
                ui.label(theme::dim_label(format!("Same goods as in {before}. A change here counts for both.")));
                let free = p.own_stock_possible(shop, act);
                let own = ui.add_enabled_ui(free, |ui| widgets::btn_small(ui, &format!("Own goods for {name}"))).inner;
                if own.on_hover_text("Starts with the same goods; from then on both can be changed on their own").on_disabled_hover_text("The game has no free shop entry left").clicked() {
                    p.own_stock(shop, act);
                }
            } else {
                ui.label(theme::dim_label(format!("Own goods for {name}.")));
                if widgets::btn_small(ui, &format!("Same as {before}")).on_hover_text(format!("Go on with the goods of {before}. Undo brings these back.")).clicked() {
                    p.same_stock(shop, act);
                }
            }
        });
        ui.add_space(6.0);
    }
    let row = p.row_in(shop, act);
    let stock = p.stock(row);
    if stock.is_empty() {
        ui.label(theme::faint_label("Nothing for sale. Add an item below."));
    }
    let mut own_rows = acts.to_vec();
    own_rows.sort_unstable();
    own_rows.dedup();
    let rows = if p.all_acts { own_rows.clone() } else { vec![row] };
    for (i, item) in stock.iter().copied().enumerate() {
        ui.horizontal(|ui| {
            loot_ui::paint_item_icon(ui, root, item, 26.0);
            let label = egui::Label::new(egui::RichText::new(p.item_name(item)).color(theme::TEXT).strong()).truncate().sense(egui::Sense::click());
            let width = (ui.available_width() - 290.0).max(90.0);
            let name = ui.allocate_ui_with_layout(egui::vec2(width, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(label)).inner;
            if name.on_hover_text("Open on the Items page").clicked() {
                wish.item = Some(item);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if small_icon_button(ui, Icon::Delete, true, "Take it out of the shop").clicked() {
                    p.remove(&rows, item);
                }
                if small_icon_button(ui, Icon::ArrowDown, i + 1 < stock.len(), "Move down").clicked() {
                    p.move_item(row, i, i + 1);
                }
                if small_icon_button(ui, Icon::ArrowUp, i > 0, "Move up").clicked() {
                    p.move_item(row, i, i - 1);
                }
                let swap = widgets::btn_small(ui, "Swap").on_hover_text("Sell another item in its place").clicked();
                if let Some(new) = loot_ui::pick_item(ui, root, &format!("shop_{row}_{i}"), swap, item) {
                    p.replace(row, i, new);
                }
                price(p, ui, item);
            });
        });
    }
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        let room = rows.iter().any(|r| p.stock(*r).len() < SLOTS);
        let add = widgets::btn_secondary(ui, "Add item", Some(Icon::Plus), room).on_disabled_hover_text("A shop has room for 24 items").clicked();
        if let Some(new) = loot_ui::pick_item(ui, root, &format!("shop_{row}_new"), add, EMPTY) {
            p.add(&rows, new);
        }
        ui.label(theme::faint_label(format!("{} of {SLOTS}", stock.len())));
        if own_rows.len() > 1 {
            ui.checkbox(&mut p.all_acts, "Add and remove in all acts").on_hover_text("Items you add or take out here change in every act of this shop");
        }
        let original = retail_row(&p.retail_shop, row, ROW).map(goods_of).filter(|g| *g != stock);
        if original.is_some_and(|g| !g.is_empty()) && widgets::btn_small(ui, "Original goods").on_hover_text("What the unchanged game sells here. Prices stay as they are.").clicked() {
            p.original(row);
        }
    });
}

fn price(p: &mut ShopsPanel, ui: &mut egui::Ui, item: u16) {
    let (mut buy, sell) = p.price(item);
    let original = p.original_price(item).filter(|o| o.0 != buy);
    if let Some((was, _)) = original
        && small_icon_button(ui, Icon::Undo, true, &format!("Back to the original price: {was} G")).clicked() {
            p.set_price(item, was, None);
            return;
        }
    let shops = p.sold_in_count(item);
    let resp = ui.add_sized([92.0, 22.0], egui::DragValue::new(&mut buy).range(0..=2_000_000).speed(5).suffix(" G"));
    let resp = resp.on_hover_text(format!("The price in every shop ({shops} sell{} it). Sells back for {sell} G.", if shops == 1 { "s" } else { "" }));
    if resp.changed() {
        p.set_price(item, buy, Some(resp.id));
    }
    if sell > buy {
        ui.label(egui::RichText::new("!").strong().color(theme::WARN)).on_hover_text(format!("Sells back for {sell} G, more than it costs: endless gold. The Items page changes the sell price."));
    }
}

fn about(p: &mut ShopsPanel, ui: &mut egui::Ui, shop: usize) {
    let mut kind = p.bytes(shop)[0];
    egui::Grid::new("shop_about").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
        ui.label(theme::dim_label("Kind")).on_hover_text("What the shopkeeper calls the shop");
        egui::ComboBox::from_id_salt("shop_kind").selected_text(kind_name(kind)).width(230.0).show_ui(ui, |ui| {
            for (i, name) in KINDS.iter().enumerate() {
                if ui.selectable_value(&mut kind, i as u8, *name).changed() {
                    p.set_kind(shop, kind);
                }
            }
        });
        ui.end_row();
    });
    ui.add_space(4.0);
    ui.label(theme::faint_label("It counts for every act of this shop."));
}

fn places(ui: &mut egui::Ui, e: &Entry, wish: &mut Wish) {
    let mut levels: Vec<&String> = e.keepers.iter().flat_map(|k| &k.levels).collect();
    levels.sort();
    levels.dedup();
    if levels.is_empty() {
        ui.label(theme::faint_label("No character of the game opens this shop."));
        return;
    }
    ui.label(theme::dim_label("A shopkeeper stands in:"));
    ui.add_space(4.0);
    for level in levels {
        ui.horizontal(|ui| {
            if widgets::btn_small(ui, "Open level").on_hover_text(level).clicked() {
                wish.level = Some(level.clone());
            }
            ui.add(egui::Label::new(egui::RichText::new(level_kind::readable_level(level, false)).color(theme::TEXT)).truncate());
        });
    }
}

impl ShopsPanel {
    fn own_stock_possible(&self, shop: usize, act: Act) -> bool {
        let link = if act == Act::Two { LINKS } else { LINKS + 1 };
        let used = self.later_rows();
        self.retail_link(shop, link).is_some_and(|r| !used.contains(&r)) || self.free_rows(&used).next().is_some()
    }

    pub(crate) fn shot_sell(&mut self, item: u16) {
        self.add(&[self.row_in(self.selected, ACTS[self.act].0)], item);
        self.set_price(item, 1, None);
    }

    pub(crate) fn shot_lines(&mut self) {
        let (shop, from) = (self.selected, self.style(self.selected));
        if let Some(s) = self.lines.add("My first shop", from) {
            self.set_talk(shop, s as u8);
            self.lines.set_line(s, 0, "*: Hello! {ITEM}, made\nin Studio!", None);
            self.lines.set_line(s, 2, "*: Everything must go!", None);
            self.lines.set_line(s, 1, "*: See you soon!", None);
            self.lines.show_window(0);
        }
    }

    pub(crate) fn shot_own(&mut self) {
        self.own_stock(self.selected, ACTS[self.act].0);
    }

    fn sold_in_count(&self, item: u16) -> usize {
        let later = self.later_rows();
        (0..self.rows()).filter(|r| !later.contains(r) && self.acts(*r).iter().any(|r| self.stock(*r).contains(&item))).count()
    }
}
