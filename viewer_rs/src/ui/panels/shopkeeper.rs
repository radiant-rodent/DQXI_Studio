//! Own shopkeepers: gives a character of the level a shop.
//!
//! Who opens a shop is written on the character's row of its area (`param/region/rNNN/npc_list`, byte 1), and every place
//! the character stands shares that row. So the character gets a free row of its own with the same look, a talk of its own
//! that ends in the shop step, and a shop: one of the game's, or a free row of `fieldcmn/shop`. Rows nobody uses are not
//! seen in the game, so the change shows once the level, which names the new row, is saved (Ctrl+S).

use std::path::Path;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::shops::{Act, ShopsPanel};
use super::{editor, talk_edit};
use crate::app::{Section, ViewerApp};
use crate::data::table_save::TableSave;
use crate::data::tables::TableDoc;
use crate::theme;
use crate::ui::widgets;
use crate::ui::window::AppWindow;

const FILE: &str = "editor_projects/shopkeepers.json";
const SHOP_STEP: u64 = 7;
/// npc_list row: byte 1 = shop, from byte 10 on how the character looks
const LOOK: usize = 10;

/// A character made here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Own {
    /// number of the area (r001 = 1) and row in its list
    pub region: i32,
    pub id: i64,
    /// the character of the game it looks like
    pub like: i64,
    /// the character it was made from in the level
    pub from: i64,
    pub level: String,
    /// its own shop, if it has one
    pub shop: Option<usize>,
    /// put into the 3D / the 2D version of the level
    pub views: [bool; 2],
}

pub fn read(root: &Path) -> Vec<Own> {
    std::fs::read(root.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write(root: &Path, list: &[Own]) -> Result<(), String> {
    let file = root.join(FILE);
    let run = || -> std::io::Result<()> {
        std::fs::create_dir_all(file.parent().unwrap_or(root))?;
        std::fs::write(&file, serde_json::to_vec_pretty(list)?)
    };
    run().map_err(|e| format!("{FILE}: {e}"))
}

/// What the window asks.
#[derive(Clone, Debug, PartialEq)]
pub struct Wish {
    /// the shop whose goods it gets
    pub shop: usize,
    /// goods of its own, not that very shop
    pub own: bool,
    /// said before the shop opens
    pub line: String,
}

pub struct Dialog {
    region: i32,
    id: i64,
    wish: Wish,
    search: String,
    error: String,
    job: Option<Receiver<Result<Own, String>>>,
}

pub fn talk(line: &str) -> Value {
    let mut lines = Vec::new();
    if !line.trim().is_empty() {
        let line = line.trim();
        let text = if line.starts_with('*') { line.to_string() } else { format!("*: {line}") };
        let mut l = talk_edit::new_line(&text);
        l["kind"] = json!(1);
        lines.push(l);
    }
    let mut step = talk_edit::new_line("");
    step["b8"] = json!(SHOP_STEP);
    lines.push(step);
    let mut t = talk_edit::new_talk();
    t["variants"] = json!([{"label": null, "lines": lines}]);
    json!({"talks": [t]})
}

/// The first line of a talk made here.
fn said(model: &Value) -> Option<String> {
    let t = model["talks"][0]["variants"][0]["lines"][0]["text"].as_str()?;
    Some(t.trim_start_matches("*: ").to_string())
}

fn npc_list(region: i32) -> String {
    format!("param/region/r{region:03}/npc_list.json")
}

/// A row without a look and without talk that nothing uses.
fn free_row(doc: &TableDoc, region: i32, taken: impl Fn(i64) -> bool) -> Option<i64> {
    (0..doc.row_count()).find(|r| doc.row_bytes(*r).is_some_and(|b| b.get(14..16) == Some(&[0xFF, 0xFF])) && !taken(*r as i64) && !editor::has_talk(region, *r as i64)).map(|r| r as i64)
}

impl ViewerApp {
    /// Is the character used in the open level (3D or 2D)? `None` when that version is not open.
    fn in_view(&self, id: i64, flat: bool) -> Option<bool> {
        let p = &self.panels.editor;
        if flat { p.view2d.has_person(id) } else { p.scene.as_ref().map(|s| s.objects.iter().any(|o| !o.deleted && editor::person(o) == Some(id))) }
    }

    /// Makes the picked character of the open level a shopkeeper. The files are written beside; `poll_shopkeeper` ends it.
    pub fn make_shopkeeper(&mut self, region: i32, id: i64, wish: &Wish) -> Result<Receiver<Result<Own, String>>, String> {
        let dirs = self.dirs.clone();
        let root = dirs.root.clone();
        let level = self.panels.editor.scene.as_ref().map(|s| s.id.clone()).ok_or("No level is open")?;
        let flat = self.panels.editor.view2d.on;
        self.panels.shops.ensure_loaded(&dirs);
        if self.panels.shops.has_unsaved() || self.panels.shops.saving() {
            return Err("The Shops page has changes that are not saved. Save it first, then come back.".into());
        }
        let line = talk(&wish.line);
        crate::data::dialogues::pieces(&wish.line)?;

        let list = read(&root);
        let gone = |o: &Own| o.level == level && (0..2).all(|v| !o.views[v] || self.in_view(o.id, v == 1) == Some(false));
        // the same one again, or one whose character was removed again
        let old = list.iter().find(|o| (o.region, o.id) == (region, id)).or_else(|| list.iter().find(|o| o.region == region && gone(o))).cloned();
        let mut doc = TableDoc::open(&dirs, &npc_list(region)).ok_or("The list of characters could not be read")?;
        let from = list.iter().find(|o| (o.region, o.id) == (region, id)).cloned();
        let like = from.as_ref().map_or(id, |o| o.like);
        let look = usize::try_from(like).ok().and_then(|r| doc.row_bytes(r)).map(<[u8]>::to_vec).ok_or("This character is not in the area's list")?;
        let new = match &old {
            Some(o) => o.id,
            None => free_row(&doc, region, |r| list.iter().any(|o| (o.region, o.id) == (region, r))).ok_or("The game has no room for another own character in this area. Pick one that already has a shop, or take the shop from another of your shopkeepers.")?,
        };

        let mut row = vec![0xFF; look.len()];
        row[LOOK..].copy_from_slice(&look[LOOK..]);
        let had = old.as_ref().and_then(|o| o.shop);
        let mut shop = wish.shop;
        if wish.own {
            shop = self.panels.shops.give_stock(wish.shop, had).ok_or("The game's list has no free shop left. Choose \u{201c}Always the same goods\u{201d}, or take an own shop from a shopkeeper you no longer need.")?;
        } else if let Some(h) = had {
            self.panels.shops.empty(h);
        }
        row[1] = u8::try_from(shop).map_err(|_| "This shop cannot be used")?;
        let at = doc.row_start(new as usize).ok_or("The character's place in the list is missing")?;
        doc.write_raw(at, &row, Vec::new());
        let shops = self.panels.shops.shop.as_ref().filter(|d| d.unsaved()).map(|d| d.save());
        let mut views = old.as_ref().filter(|o| o.id == id).map_or([false; 2], |o| o.views);
        views[usize::from(flat)] = true;
        let own = Own { region, id: new, like, from: from.map_or(id, |o| o.from), level, shop: wish.own.then_some(shop), views };

        talk_edit::ensure_loaded(self, region);
        let mut talks = talk_edit::saved_models(self, region);
        talks.insert(new.to_string(), line);
        let save = doc.save();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(store(&root, own, talks, shops, save));
        });
        Ok(rx)
    }

    /// The files are written: the character of the level becomes the new one.
    pub fn made_shopkeeper(&mut self, was: i64, own: &Own) {
        let root = self.dirs.root.clone();
        self.panels.shops.reset();
        if let Some(s) = own.shop {
            self.panels.shops.open(s, Act::One);
        }
        talk_edit::forget(self, own.region);
        editor::own_looks(&root);
        self.panels.editor.view2d.forget_sprites();
        self.put_in_level(was, own);
    }

    fn put_in_level(&mut self, was: i64, own: &Own) {
        let p = &mut self.panels.editor;
        if p.scene.as_ref().is_none_or(|s| s.id != own.level) {
            self.status = "The shop is made, but its level is no longer open. Open it, select the character and do it again.".into();
            return;
        }
        if was != own.id {
            if p.view2d.on { p.view2d.swap_person(was, own.id) } else { p.swap_person(was, own.id) }
        }
        self.status = "The character opens a shop now. Save the level with Ctrl+S to put it in the game.".into();
    }

    /// Uses a shopkeeper made in the other version (3D / 2D) of the level here too.
    fn use_shopkeeper(&mut self, was: i64, own: &Own) {
        let root = self.dirs.root.clone();
        let mut list = read(&root);
        for o in list.iter_mut().filter(|o| (o.region, o.id) == (own.region, own.id)) {
            o.views[usize::from(self.panels.editor.view2d.on)] = true;
        }
        if let Err(e) = write(&root, &list) {
            self.status = e;
            return;
        }
        self.put_in_level(was, own);
    }
}

fn store(root: &Path, own: Own, talks: serde_json::Map<String, Value>, shops: Option<TableSave>, list: TableSave) -> Result<Own, String> {
    // what nobody uses yet comes first, so a failure on the way changes nothing in the game
    talk_edit::write_models(root, own.region, talks)?;
    for save in shops.into_iter().chain([list]) {
        save.write_copy(root)?;
        save.run(root)?;
    }
    let mut all = read(root);
    all.retain(|o| (o.region, o.id) != (own.region, own.id));
    all.push(own.clone());
    write(root, &all)?;
    Ok(own)
}

/// The Shop card of a selected character. `region`: number of the area, r001 = 1.
pub fn section(app: &mut ViewerApp, ui: &mut egui::Ui, region: i32, id: i64, level: &str) {
    if !editor::has_look(region, id) {
        return;
    }
    let dirs = app.dirs.clone();
    app.panels.shops.ensure_loaded(&dirs);
    let opens = usize::try_from(id).ok().and_then(|id| app.panels.shops.opened_by(region, id));
    let list = read(&dirs.root);
    let own = list.iter().any(|o| (o.region, o.id) == (region, id));
    let flat = app.panels.editor.view2d.on;
    let twin = list.iter().find(|o| o.region == region && o.level == level && o.from == id && !own && o.views[usize::from(!flat)]).cloned();
    let (mut ask, mut take) = (false, false);
    widgets::section_card(ui, "shopkeeper_group", "Shop", true, |ui| {
        match &opens {
            Some((shop, act, name)) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::dim_label("Opens"));
                    if widgets::btn_small(ui, name).on_hover_text("Show its goods, prices and what the shopkeeper says on the Shops page").clicked() {
                        app.panels.shops.open(*shop, *act);
                        app.go(Section::Shops);
                    }
                });
            }
            None => {
                ui.label(theme::faint_label("This character has no shop."));
            }
        }
        if let Some(t) = &twin {
            let other = if flat { "3D" } else { "2D" };
            ui.label(theme::dim_label(format!("In the {other} version of this level you made this character a shopkeeper.")));
            take = widgets::btn(ui, "Same shop here").on_hover_text(format!("Character {} of this area", t.id)).clicked();
        }
        let label = if opens.is_some() { "Give it another shop\u{2026}" } else { "Let it open a shop\u{2026}" };
        ask = widgets::btn(ui, label).clicked();
    });
    if take && let Some(t) = twin {
        app.use_shopkeeper(id, &t);
    }
    if ask {
        app.ask_shopkeeper(region, id);
    }
}

impl ViewerApp {
    pub fn ask_shopkeeper(&mut self, region: i32, id: i64) {
        let dirs = self.dirs.clone();
        self.panels.shops.ensure_loaded(&dirs);
        talk_edit::ensure_loaded(self, region);
        let shop = usize::try_from(id).ok().and_then(|id| self.panels.shops.opened_by(region, id)).map(|s| s.0);
        let shop = shop.or_else(|| self.panels.shops.entries().iter().find(|e| !e.place.is_empty() && e.goods > 0).map(|e| e.row)).unwrap_or(0);
        let own = read(&dirs.root).iter().any(|o| (o.region, o.id) == (region, id));
        let line = own.then(|| talk_edit::saved_models(self, region).get(&id.to_string()).and_then(said)).flatten().unwrap_or_else(|| "Welcome to my shop!".into());
        self.shopkeeper = Some(Dialog { region, id, wish: Wish { shop, own: true, line }, search: String::new(), error: String::new(), job: None });
    }

    /// Starts what the window says; `show` ends it.
    pub fn start_shopkeeper(&mut self) {
        let Some((region, id, wish)) = self.shopkeeper.as_ref().filter(|d| d.job.is_none()).map(|d| (d.region, d.id, d.wish.clone())) else { return };
        let job = self.make_shopkeeper(region, id, &wish);
        if job.is_err() {
            self.panels.shops.reset();
        }
        if let Some(d) = &mut self.shopkeeper {
            d.error.clear();
            match job {
                Ok(rx) => d.job = Some(rx),
                Err(e) => d.error = e,
            }
        }
    }

    /// Asks for the selected character.
    pub fn shot_keeper(&mut self) {
        let p = &self.panels.editor;
        let id = p.scene.as_ref().and_then(|s| s.objects.get(p.selected_object?)).and_then(editor::person);
        if let (Some(id), Some(region)) = (id, editor::open_region()) {
            self.ask_shopkeeper(region, id);
        }
    }

    /// The button for the other version of the level.
    pub fn shot_twin(&mut self) {
        let level = self.panels.editor.scene.as_ref().map(|s| s.id.clone()).unwrap_or_default();
        if let Some(o) = read(&self.dirs.root).into_iter().find(|o| o.level == level) {
            self.panels.editor.view2d.select_person(o.from);
            self.use_shopkeeper(o.from, &o);
        }
    }

    pub fn making_shopkeeper(&self) -> bool {
        self.shopkeeper.as_ref().is_some_and(|d| d.job.is_some())
    }

    #[cfg(test)]
    pub fn shopkeeper_dialog(&mut self) -> Option<(&mut Wish, &str)> {
        self.shopkeeper.as_mut().map(|d| (&mut d.wish, d.error.as_str()))
    }
}

pub fn show(app: &mut ViewerApp, ctx: &egui::Context) {
    let Some(mut d) = app.shopkeeper.take() else { return };
    if let Some(done) = crate::ui::quit::finished(&mut d.job) {
        match done {
            Ok(own) => {
                app.made_shopkeeper(d.id, &own);
                return;
            }
            Err(e) => {
                app.panels.shops.reset();
                d.error = e;
            }
        }
    }
    let busy = d.job.is_some();
    if busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
    }
    let dirs = app.dirs.clone();
    app.panels.shops.ensure_loaded(&dirs);
    let (mut open, mut go) = (true, false);
    AppWindow::modal("shopkeeper", "Let this character open a shop").width(560.0).closable(!busy).close_on_esc(!busy).show(ctx, &mut open, |ui| {
        ui.add_enabled_ui(!busy, |ui| body(app, ui, &mut d));
        ui.add_space(8.0);
        if !d.error.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(&d.error).color(theme::ERR)).wrap());
        }
        ui.horizontal(|ui| {
            if busy {
                ui.spinner();
                ui.label(theme::dim_label("Making the shop\u{2026}"));
            } else {
                go = ui.add(theme::filled_button("Open the shop", theme::ACCENT)).clicked();
            }
        });
    });
    if open || busy {
        app.shopkeeper = Some(d);
    }
    if go {
        app.start_shopkeeper();
    }
}

fn body(app: &mut ViewerApp, ui: &mut egui::Ui, d: &mut Dialog) {
    let p: &ShopsPanel = &app.panels.shops;
    let entries: Vec<_> = p.entries().into_iter().filter(|e| !e.place.is_empty() && e.goods > 0).collect();
    let name = |row: usize| entries.iter().find(|e| e.row == row).map_or_else(|| "Pick a shop".into(), |e| if e.room.is_empty() { e.title() } else { format!("{} \u{b7} {}", e.title(), e.room) });
    ui.label(egui::RichText::new("Which goods?").strong());
    egui::ComboBox::from_id_salt("keeper_shop").selected_text(name(d.wish.shop)).width(420.0).height(320.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
        ui.add(egui::TextEdit::singleline(&mut d.search).hint_text("Search a place or a kind of shop\u{2026}").desired_width(f32::INFINITY));
        let words = d.search.trim().to_lowercase();
        for e in &entries {
            let n = name(e.row);
            if (words.is_empty() || n.to_lowercase().contains(&words)) && ui.selectable_label(d.wish.shop == e.row, n).clicked() {
                d.wish.shop = e.row;
                ui.close();
            }
        }
    });
    let goods: Vec<String> = p.stock(p.row_in(d.wish.shop, Act::One)).iter().take(5).map(|i| p.item_name(*i)).collect();
    if !goods.is_empty() {
        ui.add(egui::Label::new(theme::faint_label(format!("Sells {}\u{2026}", goods.join(", ")))).wrap());
    }
    ui.add_space(4.0);
    ui.radio_value(&mut d.wish.own, true, "Start with these goods and change them later").on_hover_text("A shop of its own. The Shops page changes its goods, and no other shop changes with it");
    ui.radio_value(&mut d.wish.own, false, "Always the same goods as that shop").on_hover_text("Both open the same shop: a change shows in both");
    ui.add_space(10.0);
    ui.label(egui::RichText::new("What does it say before the shop opens?").strong());
    ui.add(egui::TextEdit::multiline(&mut d.wish.line).desired_rows(2).desired_width(f32::INFINITY).hint_text("Nothing: the shop opens at once"));
    ui.label(theme::faint_label("What it says while it buys and sells is on the Shops page."));
    ui.add_space(10.0);
    ui.add(egui::Label::new(theme::dim_label("From now on this is a character of its own that looks the same. What it said before, and scenes of the story it started, are gone here. The same character in other places stays as it is.")).wrap());
}

/// Own shopkeepers of an area, by character: the levels they were made for.
pub fn places(root: &Path, region: i32) -> Vec<(usize, String)> {
    read(root).into_iter().filter(|o| o.region == region).filter_map(|o| Some((usize::try_from(o.id).ok()?, o.level))).collect()
}

/// Objects standing at the spot of the picked one are the same person at other moments of the story.
pub fn same_spot(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.3)
}

pub(super) fn swap_in_scene(scene: &mut Arc<editor::Scene>, picked: usize, was: i64, new: i64) {
    let objects = &mut Arc::make_mut(scene).objects;
    let Some(at) = objects.get(picked).map(|o| o.position) else { return };
    for o in objects.iter_mut().filter(|o| editor::person(o) == Some(was) && same_spot(o.position, at)) {
        for p in o.props.iter_mut().filter(|p| p.name == "entity id") {
            p.value = new;
        }
    }
}
