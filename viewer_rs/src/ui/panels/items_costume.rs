//! The "Costume" card of the Items editor: what a party member looks like while wearing an outfit
//! (`dqxi_formats::costume`). The "New look with ..." lines among the special effects are only text.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use dqxi_formats::costume::{Costumes, Look, Piece, ACCESSORY, BODY, HEAD, LOOKS, NONE};
use eframe::egui;

use super::items::{clip_text, field_by, int_val};
use super::items_hero::{HeroPreview, Mount, Stance};
use super::items_look::LookPreview;
use super::items_outfit::{small, Done, Outfits, Wish};
use super::items_pick::{Picker, Tile, Window};
use crate::data::table_save::{merge_rows, newer, Rescue, TableSave};
use crate::app::ViewerApp;
use crate::data::tables::TableDoc;
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::ui::widgets;

pub const REL: &str = "gamecmn/player_visual_param.json";

/// Special effects that only describe a costume ("New look with bunny ears.").
pub const HINTS: std::ops::RangeInclusive<i64> = 127..=194;
/// "Changes appearance when equipped." / "Changes look when set is worn"
const HINT_ALONE: i64 = 127;
const HINT_SET: i64 = 194;

struct Wearer {
    /// row of the look table
    row: usize,
    name: &'static str,
    /// `equip_mask` bit
    bit: i64,
    motions: &'static str,
}

const WEARERS: [Wearer; 9] = [
    Wearer { row: 0, name: "Hero", bit: 0x001, motions: "pc001_001" },
    Wearer { row: 1, name: "Erik", bit: 0x002, motions: "pc001_002" },
    Wearer { row: 2, name: "Veronica", bit: 0x004, motions: "pc003_001" },
    Wearer { row: 3, name: "Serena", bit: 0x008, motions: "pc002_001" },
    Wearer { row: 27, name: "Serena (short hair)", bit: 0x100, motions: "pc002_001" },
    Wearer { row: 4, name: "Sylvando", bit: 0x010, motions: "pc001_004" },
    Wearer { row: 5, name: "Rab", bit: 0x020, motions: "pc006_001" },
    Wearer { row: 6, name: "Jade", bit: 0x040, motions: "pc002_002" },
    Wearer { row: 7, name: "Hendrik", bit: 0x080, motions: "pc001_003" },
];

fn wearer(row: usize) -> Option<&'static Wearer> {
    WEARERS.iter().find(|w| w.row == row)
}

/// The slot number the look table uses for an item, None when the item is no headgear, clothing or accessory.
pub fn slot_of(doc: &TableDoc, row: usize) -> Option<u8> {
    match int_val(doc, row, &field_by(doc, "equip_slot")?) {
        12 => Some(HEAD),
        13 => Some(BODY),
        14 => Some(ACCESSORY),
        _ => None,
    }
}

fn slot_name(slot: u8) -> &'static str {
    match slot {
        HEAD => "Head",
        BODY => "Body",
        _ => "Accessory",
    }
}

fn name_of(doc: &TableDoc, row: usize) -> String {
    field_by(doc, "name").filter(|_| row < doc.row_count()).map(|f| doc.text_value(row, &f).split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

/// The item with its forged tiers +1 to +3.
fn tiers(doc: &TableDoc, row: usize) -> Vec<u16> {
    let Some(up) = field_by(doc, "upgrade_level") else { return vec![row as u16] };
    let base = row.saturating_sub(int_val(doc, row, &up).clamp(0, 3) as usize);
    let name = name_of(doc, row);
    let all: Vec<u16> = (0..4).filter(|k| base + k < doc.row_count() && int_val(doc, base + k, &up) == *k as i64 && name_of(doc, base + k) == name).map(|k| (base + k) as u16).collect();
    if all.contains(&(row as u16)) { all } else { vec![row as u16] }
}

/// Puts an item into an outfit. Two items for the head or the body cannot be worn at once: either will do.
fn add_piece(outfit: &mut Vec<Piece>, slot: u8, items: Vec<u16>) {
    let same = outfit.iter().filter(|p| slot_name(p.slot) == slot_name(slot)).count();
    let full = same >= if slot == ACCESSORY { 2 } else { 1 };
    if full && let Some(p) = outfit.iter_mut().rev().find(|p| slot_name(p.slot) == slot_name(slot)) {
        p.items.extend(items.into_iter().filter(|i| !p.items.contains(i)).collect::<Vec<_>>());
    } else {
        outfit.push(Piece { slot, items });
    }
}

/// An outfit without pieces would always be worn, a piece without items never.
fn tidy(look: &mut Look) {
    for o in &mut look.outfits {
        o.retain(|p| !p.items.is_empty());
    }
    look.outfits.retain(|o| !o.is_empty());
}

fn letter(n: u8) -> char {
    (b'a' + n.min(25)) as char
}

/// "cha05001i" -> 8
fn letter_of(file: &str) -> u8 {
    file.bytes().last().filter(u8::is_ascii_lowercase).map_or(0, |b| b - b'a')
}

fn file_of(names: &[String], id: u16, l: u8) -> Option<String> {
    let code = names.get(id as usize).filter(|c| !c.is_empty())?;
    Some(if code.ends_with(|c: char| c.is_ascii_alphabetic()) { code.clone() } else { format!("{code}{}", letter(l)) })
}

/// What the page changed of a look, the rest as the mod has it.
fn merge_look(base: &Look, mine: &Look, cur: &Look) -> Look {
    Look {
        outfits: newer(&base.outfits, &mine.outfits, &cur.outfits),
        model: newer(&base.model, &mine.model, &cur.model),
        letter: newer(&base.letter, &mine.letter, &cur.letter),
        sprite: newer(&base.sprite, &mine.sprite, &cur.sprite),
        sprite_letter: newer(&base.sprite_letter, &mine.sprite_letter, &cur.sprite_letter),
        hide_weapon: newer(&base.hide_weapon, &mine.hide_weapon, &cur.hide_weapon),
    }
}

/// The look table with undo.
struct Doc {
    bytes: Vec<u8>,
    now: Costumes,
    saved: Costumes,
    /// the game's own looks
    original: Costumes,
    undo: Vec<Costumes>,
    redo: Vec<Costumes>,
}

#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Model,
    Sprite,
}

#[derive(Default)]
pub struct CostumePanel {
    tried: bool,
    doc: Option<Doc>,
    saving: Option<(Vec<u8>, Costumes)>,
    /// the look being shown: (row of the look table, look)
    sel: Option<(usize, usize)>,
    show_normal: bool,
    pub scroll_to: bool,
    hero: HeroPreview,
    /// which motions the game gives each model
    families: Option<HashMap<String, (String, u8)>>,
    view: LookPreview,
    pick: Option<Pick>,
    picker: Picker,
    piece_search: String,
    /// items that can be part of an outfit: (row, slot, name), for this many item edits
    wearable: (Option<usize>, Vec<(usize, u8, String)>),
    /// 2D sprite names by row of res_model2d, and the first frame of each sheet
    sprite_names: Vec<String>,
    frames: HashMap<String, [f32; 4]>,
    sprites: HashMap<String, Option<Sheet>>,
    pub own: Outfits,
}

/// A 2D character: the sheet, its front and back, and the width of a frame divided by its height.
type Sheet = (egui::TextureHandle, Vec<egui::Rect>, f32);

impl CostumePanel {
    pub fn ensure(&mut self, root: &Path) {
        if std::mem::replace(&mut self.tried, true) {
            return;
        }
        let read = |p: &Path| std::fs::read(p).ok().and_then(|b| Costumes::parse(&b).ok().map(|t| (b, t)));
        let Some((bytes, now)) = read(&crate::data::new_ids::table_path(root, REL)) else { return };
        let original = read(&root.join("game_data/packs").join(REL).with_extension("bxon")).map_or_else(|| now.clone(), |x| x.1);
        self.doc = Some(Doc { bytes, saved: now.clone(), now, original, undo: Vec::new(), redo: Vec::new() });
        let sheets = std::fs::read(root.join("game_assets/maps/sprites2d.json")).ok().and_then(|t| serde_json::from_slice::<serde_json::Value>(&t).ok()).unwrap_or_default();
        self.sprite_names = sheets["names"].as_array().into_iter().flatten().map(|n| n.as_str().unwrap_or("").to_string()).collect();
        self.frames = super::editor2d::load_sprite_frames(root);
        self.own.ensure(root);
    }

    /// Takes over what the outfit jobs finished.
    fn poll_own(&mut self, root: &Path) {
        match self.own.poll(root) {
            None => return,
            Some(Done::Made { sel, files }) => {
                if let Some(d) = &self.doc {
                    let mut look = d.now.0[sel.0][sel.1].clone();
                    for (from, to) in files {
                        if from.starts_with("cha") {
                            look.letter = letter_of(&to);
                        } else {
                            look.sprite_letter = letter_of(&to);
                        }
                    }
                    self.set_look(sel, look);
                    self.show_normal = false;
                }
            }
            Some(_) => {}
        }
        // names and pictures of the choosers may have changed
        self.sprites.clear();
        self.picker.open();
    }

    /// Outfits of the user's own that no look uses, not even one that undo could bring back.
    fn unused(&self, names: [&[String]; 2]) -> Vec<String> {
        let Some(d) = &self.doc else { return Vec::new() };
        let mut used = std::collections::HashSet::new();
        for l in [&d.now, &d.saved].into_iter().chain(&d.undo).chain(&d.redo).flat_map(|t| t.0.iter().flatten()) {
            used.extend(file_of(names[0], l.model, l.letter));
            used.extend(file_of(names[1], l.sprite, l.sprite_letter));
        }
        self.own.list.iter().filter(|(c, o)| **c != o.base && !used.contains(*c)).map(|(c, _)| c.clone()).collect()
    }

    pub fn changed(&self) -> usize {
        let Some(d) = &self.doc else { return 0 };
        d.now.0.iter().flatten().zip(d.saved.0.iter().flatten()).filter(|(a, b)| a != b).count()
    }

    pub(super) fn rescue(&self) -> Option<Rescue> {
        let d = self.doc.as_ref().filter(|d| d.now != d.saved)?;
        let (last, now) = (d.saved.write(&d.bytes).ok()?, d.now.write(&d.bytes).ok()?);
        Some(Rescue { rel: REL.into(), opened: d.bytes.clone(), last, now })
    }

    pub(super) fn put_back(&mut self, t: &Rescue) -> Result<(), String> {
        let d = self.doc.as_ref().filter(|_| t.rel == REL).ok_or("the table does not open")?;
        let (last, now) = (Costumes::parse(&t.last)?, Costumes::parse(&t.now)?);
        let looks = |b: &Vec<Look>, m: &Vec<Look>, c: &Vec<Look>| merge_rows(b, m, c, merge_look);
        self.set(Costumes(merge_rows(&last.0, &now.0, &d.now.0, looks)));
        Ok(())
    }

    pub fn edit_count(&self) -> usize {
        self.doc.as_ref().map_or(0, |d| d.undo.len())
    }

    pub fn can_redo(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| !d.redo.is_empty())
    }

    pub fn undo(&mut self) -> bool {
        self.step(true)
    }

    pub fn redo(&mut self) -> bool {
        self.step(false)
    }

    fn step(&mut self, back: bool) -> bool {
        let Some(d) = &mut self.doc else { return false };
        let (from, to) = if back { (&mut d.undo, &mut d.redo) } else { (&mut d.redo, &mut d.undo) };
        let Some(t) = from.pop() else { return false };
        to.push(std::mem::replace(&mut d.now, t));
        true
    }

    fn set(&mut self, t: Costumes) {
        if let Some(d) = &mut self.doc
            && d.now != t
        {
            d.undo.push(std::mem::replace(&mut d.now, t));
            d.redo.clear();
        }
    }

    pub(super) fn set_look(&mut self, (c, k): (usize, usize), look: Look) {
        if let Some(d) = &self.doc {
            let mut t = d.now.clone();
            t.0[c][k] = look;
            self.set(t);
        }
    }

    pub fn revert(&mut self) {
        if let Some(d) = &self.doc {
            self.set(d.saved.clone());
        }
    }

    /// The table to save, None when nothing changed.
    #[cfg(test)]
    pub(super) fn look(&self, (c, k): (usize, usize)) -> Look {
        self.doc.as_ref().expect("look table").now.0[c][k].clone()
    }

    pub fn start_save(&mut self) -> Result<Option<TableSave>, String> {
        self.saving = None;
        let Some(d) = self.doc.as_ref().filter(|d| d.now != d.saved) else { return Ok(None) };
        let bytes = d.now.write(&d.bytes)?;
        self.saving = Some((bytes.clone(), d.now.clone()));
        let (saved, now, own) = (d.saved.clone(), d.now.clone(), bytes.clone());
        Ok(Some(TableSave::with(REL, bytes, move |cur| {
            let Some(cur) = cur else { return Ok(own) };
            let there = Costumes::parse(cur)?;
            let looks = |b: &Vec<Look>, m: &Vec<Look>, c: &Vec<Look>| merge_rows(b, m, c, merge_look);
            Costumes(merge_rows(&saved.0, &now.0, &there.0, looks)).write(cur)
        })))
    }

    pub fn saved(&mut self, ok: bool) {
        if let Some((bytes, t)) = self.saving.take().filter(|_| ok)
            && let Some(d) = &mut self.doc
        {
            (d.bytes, d.saved) = (bytes, t);
        }
    }

    /// Every look an item is part of.
    fn looks_with(&self, item: usize) -> Vec<(usize, usize)> {
        let Some(d) = &self.doc else { return Vec::new() };
        WEARERS.iter().flat_map(|w| (1..LOOKS).map(move |k| (w.row, k))).filter(|&(c, k)| d.now.0.get(c).is_some_and(|l| l[k].uses(item as u16))).collect()
    }

    fn sprite(&mut self, ctx: &egui::Context, root: &Path, name: &str) -> Option<Sheet> {
        if let Some(hit) = self.sprites.get(name) {
            return hit.clone();
        }
        let dir = root.join("game_assets/textures/2d_sprites");
        let own = self.own.list.contains_key(name).then(|| dqxi_formats::outfit::preview_dir(root).join(format!("{name}.png")));
        let pic = [own.unwrap_or_default(), dir.join(format!("{name}.png")), dir.join(name).join(format!("{name}.png"))].iter().find_map(|p| crate::utils::decode_image(p, None).ok()).map(|img| {
            let (w, h) = (img.size[0] as f32, img.size[1] as f32);
            let (views, size) = match super::editor2d::front_and_back(&img, self.frames.get(name)) {
                Some((views, size)) => (views.to_vec(), size),
                None => {
                    let [x, y, fw, fh] = self.frames.get(name).copied().unwrap_or([0.0, 0.0, w.min(16.0), h.min(32.0)]);
                    (vec![egui::Rect::from_min_size(egui::pos2(x / w, y / h), egui::vec2(fw / w, fh / h))], egui::vec2(fw, fh))
                }
            };
            (ctx.load_texture(format!("costume/{name}"), img, egui::TextureOptions::NEAREST), views, size.x / size.y.max(1.0))
        });
        self.sprites.insert(name.to_string(), pic.clone());
        pic
    }
}

fn draw_sheet(ui: &egui::Ui, area: egui::Rect, sheet: Option<&Sheet>) {
    let Some((tex, views, aspect)) = sheet else { return super::items_pick::draw(ui, area, None) };
    let w = area.width() / views.len() as f32;
    for (i, uv) in views.iter().enumerate() {
        let part = egui::Rect::from_min_size(area.min + egui::vec2(w * i as f32, 0.0), egui::vec2(w, area.height()));
        super::items_pick::draw(ui, part.shrink2(egui::vec2(2.0, 0.0)), Some(&(tex.clone(), *uv, *aspect)));
    }
}

/// "Bunny suit + Bunny ears + Fishnet stockings"
fn outfit_name(items: &TableDoc, outfit: &[Piece]) -> String {
    outfit.iter().filter_map(|p| p.items.first()).map(|&i| name_of(items, i as usize)).collect::<Vec<_>>().join(" + ")
}

fn look_name(items: &TableDoc, k: usize, look: &Look) -> String {
    match look.outfits.first() {
        _ if k == 0 => "Normal look".into(),
        Some(o) => outfit_name(items, o),
        None => "Story look".into(),
    }
}

/// File -> "Bunny suit + ..." for the models or sprites of all looks, with the name of whoever it belongs to
/// when that is not `me`. The first look using a file names it.
fn names_of_files(t: &Costumes, items: &TableDoc, names: &[String], what: Pick, me: &Wearer) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for w in &WEARERS {
        for (k, l) in t.0.get(w.row).into_iter().flatten().enumerate() {
            let (id, le) = if what == Pick::Model { (l.model, l.letter) } else { (l.sprite, l.sprite_letter) };
            // looks without a model of their own only change the 2D sprite
            if let Some(f) = file_of(names, id, le).filter(|_| l.model != NONE) {
                // the hero's 13th look is the fish he turns into for the underwater part of the story
                let name = if (w.row, k) == (0, 12) { "Fish (underwater)".into() } else { look_name(items, k, l) };
                out.entry(f).or_insert_with(|| if w.row == me.row { name } else { format!("{}: {name}", w.name) });
            }
        }
    }
    out
}

pub struct Env<'a> {
    pub items: &'a TableDoc,
    pub row: usize,
    /// res_model3d names by row
    pub models: &'a [String],
    pub data: Option<&'a crate::app::Data>,
    pub renderer: Arc<Mutex<crate::render::gpu::GlRenderer>>,
    pub root: &'a Path,
    pub stacked: bool,
}

/// The card. Returns the special effect to add when the user wants the line of text players read.
pub fn card(ui: &mut egui::Ui, c: &mut CostumePanel, env: Env) -> Option<i64> {
    if std::mem::take(&mut c.scroll_to) {
        ui.scroll_to_cursor(Some(egui::Align::Center));
    }
    let Some(slot) = slot_of(env.items, env.row) else { return None };
    if c.doc.is_none() {
        ui.label(theme::faint_label("The table of party member looks could not be read."));
        return None;
    }
    c.poll_own(env.root);
    let looks = c.looks_with(env.row);
    if looks.is_empty() {
        ui.label(theme::faint_label("Wearing this does not change how anyone looks."));
        ui.add_space(4.0);
        add_menu(ui, c, &env, slot, &looks);
        return None;
    }
    let sel = c.sel.filter(|s| looks.contains(s)).unwrap_or(looks[0]);
    c.sel = Some(sel);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        for &(row, k) in &looks {
            let Some(w) = wearer(row) else { continue };
            let look = &c.doc.as_ref().expect("checked above").now.0[row][k];
            let full = look_name(env.items, k, look);
            let alone = looks.iter().filter(|l| l.0 == row).count() == 1;
            let label = if alone { w.name.to_string() } else { format!("{}: {}", w.name, clip_text(&full, 34)) };
            if ui.add(egui::Button::selectable((row, k) == sel, label)).on_hover_text(format!("{} wearing {full}", w.name)).clicked() {
                c.sel = Some((row, k));
            }
        }
        add_menu(ui, c, &env, slot, &looks);
    });
    let sel = c.sel.unwrap_or(sel);
    ui.add_space(8.0);
    let layout = if env.stacked { egui::Layout::top_down(egui::Align::Min) } else { egui::Layout::left_to_right(egui::Align::Min) };
    let mut hint = None;
    ui.with_layout(layout, |ui| {
        ui.vertical(|ui| preview(ui, c, &env, sel));
        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            hint = edit(ui, c, &env, sel);
        });
    });
    hint
}

/// "+ Add a costume": for everyone who can wear the item and does not change with it yet.
fn add_menu(ui: &mut egui::Ui, c: &mut CostumePanel, env: &Env, slot: u8, looks: &[(usize, usize)]) {
    let Some(d) = &c.doc else { return };
    let mask = field_by(env.items, "equip_mask").map_or(0, |f| int_val(env.items, env.row, &f));
    let who: Vec<&Wearer> = WEARERS.iter().filter(|w| mask & w.bit != 0 && !looks.iter().any(|l| l.0 == w.row) && d.now.0.len() > w.row).collect();
    if who.is_empty() {
        if looks.is_empty() {
            ui.label(theme::faint_label("Nobody can equip this item, so it cannot have a costume."));
        }
        return;
    }
    let mut picked = None;
    let label = if looks.is_empty() { "+ Add a costume" } else { "+ For someone else" };
    ui.menu_button(label, |ui| {
        ui.set_min_width(180.0);
        ui.label(theme::faint_label("Whose look should this change?"));
        for w in who {
            let free = (1..LOOKS).find(|&k| d.now.0[w.row][k].is_free());
            let name = if free.is_some() { w.name.to_string() } else { format!("{} (no room left)", w.name) };
            if widgets::menu_row(ui, &name, "", None, false, free.is_some()) {
                picked = free.map(|k| (w.row, k));
                ui.close();
            }
        }
    })
    .response
    .on_hover_text("Wearing this item changes how a character looks");
    if let Some((row, k)) = picked {
        let look = Look { outfits: vec![vec![Piece { slot, items: tiers(env.items, env.row) }]], ..d.now.0[row][0].clone() };
        c.set_look((row, k), look);
        c.sel = Some((row, k));
        c.show_normal = false;
    }
}

/// The field motions the game plays on a model that is not a party member's own, like the fish.
fn field_motions(root: &Path, families: &HashMap<String, (String, u8)>, model: &str) -> Option<String> {
    let dir = root.join("game_data/packs/3d/motion");
    super::model_anim::game_motion_packs(families, model).into_iter().find(|p| p.ends_with("_fld") && dir.join(p).is_dir())
}

fn preview(ui: &mut egui::Ui, c: &mut CostumePanel, env: &Env, (row, k): (usize, usize)) {
    let (Some(w), Some(d)) = (wearer(row), &c.doc) else { return };
    let look = &d.now.0[row][if c.show_normal { 0 } else { k }];
    let file = file_of(env.models, look.model, look.letter);
    let model = file.as_ref().and_then(|f| env.data.and_then(|d| d.models.get(&format!("{f}_h")).or_else(|| d.models.get(f))));
    let families = c.families.get_or_insert_with(|| super::model_anim::load_game_motion_families(env.root));
    let motions = |f: &str| field_motions(env.root, families, f).unwrap_or_else(|| format!("{}_fld", w.motions));
    let mut frame = None;
    let mut message = "Loading\u{2026}".to_string();
    if !env.data.is_some_and(|d| d.models.ready) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    } else if let Some((f, v)) = file.as_ref().and_then(|f| Some((f, *c.own.versions.get(f)?))) {
        let bch = dqxi_formats::outfit::preview_bch(env.root, f).unwrap_or_default();
        let stance = Stance { model: format!("own_{f}"), who: w.name, pack: motions(f), item_pack: None, clip: "cblm_idle0", mount: Mount::Nothing, note: String::new(), bch: Some((bch, v)) };
        c.hero.request(env.root, Some(dqxi_formats::outfit::preview_model(env.root, f)), &stance, None);
        frame = c.hero.frame(ui.input(|i| i.time));
        if let Some(e) = &c.hero.error {
            message = format!("Could not show this model: {e}");
        } else if frame.is_none() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
        }
    } else if let Some(m) = model {
        let stance = Stance { model: m.name.clone(), who: w.name, pack: motions(&m.name), item_pack: None, clip: "cblm_idle0", mount: Mount::Nothing, note: String::new(), bch: None };
        c.hero.request(env.root, Some(m.obj.clone()), &stance, None);
        frame = c.hero.frame(ui.input(|i| i.time));
        if let Some(e) = &c.hero.error {
            message = format!("Could not show this model: {e}");
        } else if frame.is_none() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
        }
    } else {
        message = "This model has no 3D files".into();
    }
    c.view.request(&message, None, None, &message);
    let width = if env.stacked { ui.available_width() } else { 300.0 };
    ui.set_width(width);
    c.view.show(ui, env.renderer.clone(), egui::vec2(width, if env.stacked { width * 0.8 } else { 300.0 }), frame);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (label, normal) in [("In this costume", false), ("Normal look", true)] {
            let tip = if normal { "What they look like without it" } else { "Parts of the story force a look of their own, whatever is worn (the hood in Heliodor)" };
            if ui.add(egui::Button::selectable(c.show_normal == normal, label)).on_hover_text(tip).clicked() {
                c.show_normal = normal;
            }
        }
    });
}

fn edit(ui: &mut egui::Ui, c: &mut CostumePanel, env: &Env, sel: (usize, usize)) -> Option<i64> {
    let (row, k) = sel;
    let w = wearer(row)?;
    let d = c.doc.as_ref()?;
    let look = d.now.0[row][k].clone();
    let original = d.original.0.get(row).map(|l| l[k].clone()).unwrap_or_default();
    let beaten = d.now.hidden_by(row, k).map(|e| look_name(env.items, e, &d.now.0[row][e]));
    let title = |names: &[String], id: u16, l: u8, what: Pick| {
        let f = file_of(names, id, l)?;
        let own = c.own.list.get(&f).filter(|o| o.base != f).map(|o| o.name.clone());
        Some((own.unwrap_or_else(|| names_of_files(&d.original, env.items, names, what, w).remove(&f).unwrap_or_else(|| format!("Unused look {f}"))), f))
    };
    let model = title(env.models, look.model, look.letter, Pick::Model);
    let sprite = title(&c.sprite_names, look.sprite, look.sprite_letter, Pick::Sprite);
    let normal = &d.now.0[row][0];
    let same = (look.model, look.letter, look.sprite, look.sprite_letter) == (normal.model, normal.letter, normal.sprite, normal.sprite_letter);
    let mut new = look.clone();

    // ---- what it looks like
    if same {
        ui.label(egui::RichText::new("This is still the normal look. Choose another one, or make your own.").color(theme::WARN));
        ui.add_space(4.0);
    }
    for (label, what, now, tip) in [("In 3D", Pick::Model, &model, "The 3D model of the character"), ("In 2D", Pick::Sprite, &sprite, "The character in 2D mode, front and back")] {
        let height = if what == Pick::Sprite { 56.0 } else { 26.0 };
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            // a row of this height, so everything is centred on the picture
            ui.allocate_space(egui::vec2(0.0, height));
            ui.label(theme::dim_label(label)).on_hover_text(tip);
            ui.add_space(2.0);
            let text = now.as_ref().map_or("none", |n| n.0.as_str());
            let tip = now.as_ref().map_or("Click to choose".into(), |n| format!("{}\nFile {}. Click to choose another.", n.0, n.1));
            if ui.add(egui::Button::new(clip_text(text, 34)).min_size(egui::vec2(180.0, 0.0))).on_hover_text(tip).clicked() {
                c.pick = Some(what);
                c.picker.open();
            }
            if let (Pick::Sprite, Some((_, f))) = (what, now) {
                let sheet = c.sprite(ui.ctx(), env.root, f);
                let (rect, r) = ui.allocate_exact_size(egui::vec2(64.0, 56.0), egui::Sense::hover());
                draw_sheet(ui, rect, sheet.as_ref());
                r.on_hover_text("Front and back");
            }
        });
    }
    ui.add_space(4.0);
    own_look(ui, c, env, sel, [model.map(|m| m.1), sprite.map(|s| s.1)], &mut new);
    ui.add_space(4.0);
    ui.checkbox(&mut new.hide_weapon, "Hide the weapon and shield on the back")
        .on_hover_text("The game does this for looks with a cape or a wide coat");

    // ---- what has to be worn
    ui.add_space(8.0);
    ui.label(theme::dim_label(format!("{} has to wear", w.name)));
    let mask = field_by(env.items, "equip_mask");
    for (o, outfit) in look.outfits.iter().enumerate() {
        if o > 0 {
            ui.label(theme::faint_label("or"));
        }
        egui::Frame::new().fill(theme::BG_PANEL).stroke(egui::Stroke::new(1.0, theme::BORDER)).corner_radius(6.0).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            for (p, piece) in outfit.iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(theme::faint_label(slot_name(piece.slot)));
                    // the forged tiers of an item are one entry
                    let mut names: Vec<(String, Vec<u16>)> = Vec::new();
                    for &i in &piece.items {
                        let n = name_of(env.items, i as usize);
                        match names.iter_mut().find(|x| x.0 == n) {
                            Some(x) => x.1.push(i),
                            None => names.push((n, vec![i])),
                        }
                    }
                    for (n, (name, ids)) in names.iter().enumerate() {
                        if n > 0 {
                            ui.label(theme::faint_label("or"));
                        }
                        ui.label(egui::RichText::new(name).color(if ids.contains(&(env.row as u16)) { theme::TEXT } else { theme::TEXT_DIM }));
                        if icons::small_icon_button(ui, Icon::Close, true, &format!("{} does not need {name}", w.name)).clicked() {
                            new.outfits[o][p].items.retain(|i| !ids.contains(i));
                        }
                    }
                });
                let can = mask.as_ref().is_none_or(|f| piece.items.iter().any(|&i| (i as usize) < env.items.row_count() && int_val(env.items, i as usize, f) & w.bit != 0));
                if !can {
                    ui.label(egui::RichText::new(format!("{} cannot equip this", w.name)).size(11.0).color(theme::WARN));
                }
            }
            if let Some((item, slot)) = piece_combo(ui, c, env, ("costume_piece", row, k, o)) {
                add_piece(&mut new.outfits[o], slot, tiers(env.items, item));
            }
        });
    }
    ui.add_space(4.0);
    if let Some(b) = beaten {
        ui.label(egui::RichText::new(format!("Never seen in the game: the look for {b} needs less and comes first.")).size(11.0).color(theme::WARN));
    }

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if widgets::btn_danger_small(ui, "Remove costume").on_hover_text(format!("{} keeps the normal look in these clothes", w.name)).clicked() {
            new = if original.is_free() { Look::default() } else { Look { outfits: Vec::new(), ..new.clone() } };
        }
        if look != original && !original.is_free() && widgets::btn_small(ui, "Back to original").on_hover_text("Undo every change to this costume").clicked() {
            new = original.clone();
        }
    });
    tidy(&mut new);
    if new != look {
        c.set_look(sel, new);
    }

    // ---- the line of text players read
    let effect = |n: usize| field_by(env.items, &format!("effect_{n}_id")).map(|f| int_val(env.items, env.row, &f));
    let effects: Vec<i64> = (1..=4).filter_map(effect).collect();
    if effects.iter().any(|e| HINTS.contains(e)) || !effects.contains(&255) {
        return None;
    }
    ui.add_space(6.0);
    ui.label(theme::faint_label("Players cannot see that this item changes a look."));
    let single = look.outfits.iter().any(|o| o.len() == 1);
    widgets::btn_small(ui, "Mention it in the special effects").clicked().then_some(if single { HINT_ALONE } else { HINT_SET })
}

/// Making and changing looks of the user's own. `files`: the 3D and the 2D file this look uses.
fn own_look(ui: &mut egui::Ui, c: &mut CostumePanel, env: &Env, sel: (usize, usize), files: [Option<String>; 2], new: &mut Look) {
    let mine = |f: &Option<String>| f.clone().filter(|f| c.own.list.contains_key(f));
    let [model, sprite] = [mine(&files[0]), mine(&files[1])];
    let rest: Vec<String> = files.iter().flatten().filter(|f| !c.own.list.contains_key(*f)).cloned().collect();
    if !rest.is_empty() {
        let part = match (&model, &sprite) {
            (None, None) => "",
            (Some(_), _) => " 2D",
            _ => " 3D",
        };
        let name = format!("My {}", name_of(env.items, env.row));
        let idle = c.own.busy().is_none();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            let make = small(ui, &format!("Make my own{part} version"), idle).on_hover_text("A copy that only this costume uses. Paint it or change its shape in Blender.");
            let edit = small(ui, &format!("Edit this{part} look"), idle).on_hover_text("Changes the look itself, everywhere it is used");
            if make.clicked() || edit.clicked() {
                c.own.make(env.root, sel, rest, name, make.clicked());
            }
        });
    }
    if let Some(Wish::Leave) = c.own.section(ui, env.root, model.as_ref(), sprite.as_ref()) {
        let base = |f: &Option<String>| f.as_ref().and_then(|f| c.own.list.get(f)).map(|o| letter_of(&o.base));
        new.letter = base(&model).unwrap_or(new.letter);
        new.sprite_letter = base(&sprite).unwrap_or(new.sprite_letter);
    }
    c.own.status(ui);
    let unused = c.unused([env.models, &c.sprite_names]);
    if !unused.is_empty() && c.own.busy().is_none() {
        ui.menu_button("Unused outfits", |ui| {
            ui.set_min_width(220.0);
            ui.label(theme::faint_label("Click one to delete it. Its pictures move to editor_projects/archive."));
            for code in unused {
                let o = &c.own.list[&code];
                let name = format!("Delete {} ({})", o.name, if code.starts_with("cha") { "3D" } else { "2D" });
                if widgets::menu_row(ui, &name, "", None, true, true) {
                    c.own.remove(env.root, &code);
                    ui.close();
                    break;
                }
            }
        })
        .response
        .on_hover_text("Outfits you made that no costume uses");
    }
}

/// "Add a piece": every headgear, clothing and accessory, with a search box.
fn piece_combo(ui: &mut egui::Ui, c: &mut CostumePanel, env: &Env, salt: (&str, usize, usize, usize)) -> Option<(usize, u8)> {
    let mut picked = None;
    egui::ComboBox::from_id_salt(salt).selected_text("Add a piece\u{2026}").width(230.0).height(360.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
        let edits = env.items.edit_count();
        if c.wearable.0 != Some(edits) {
            let up = field_by(env.items, "upgrade_level");
            let base = |r: &usize| up.as_ref().is_none_or(|f| int_val(env.items, *r, f) == 0);
            let all = (0..env.items.row_count()).filter(base).filter_map(|r| Some((r, slot_of(env.items, r)?, name_of(env.items, r)))).filter(|x| !x.2.is_empty()).collect();
            c.wearable = (Some(edits), all);
        }
        ui.add(egui::TextEdit::singleline(&mut c.piece_search).hint_text("Search\u{2026}"));
        let q = c.piece_search.trim().to_lowercase();
        for (r, slot, name) in c.wearable.1.iter().filter(|x| q.is_empty() || x.2.to_lowercase().contains(&q)).take(200) {
            if ui.selectable_label(false, name).on_hover_text(slot_name(*slot)).clicked() {
                picked = Some((*r, *slot));
                ui.close();
            }
        }
    });
    picked
}

/// The window to choose a model or a 2D sprite, while it is open.
pub fn picker(app: &mut ViewerApp, ctx: &egui::Context) {
    let mut c = std::mem::take(&mut app.panels.items.costume);
    if let (Some(what), Some(sel)) = (c.pick, c.sel) {
        pick(app, ctx, &mut c, what, sel);
    }
    app.panels.items.costume = c;
}

fn pick(app: &mut ViewerApp, ctx: &egui::Context, c: &mut CostumePanel, what: Pick, sel: (usize, usize)) {
    let (Some(w), Some(d), Some(items)) = (wearer(sel.0), &c.doc, app.panels.items.items_doc()) else { return };
    let names = if what == Pick::Model { app.panels.items.model_names() } else { &c.sprite_names };
    let id = |l: &Look| if what == Pick::Model { (l.model, l.letter) } else { (l.sprite, l.sprite_letter) };
    let look = d.now.0[sel.0][sel.1].clone();
    let root = app.dirs.root.clone();
    let all = c.picker.all;
    let own = &c.own.list;
    c.picker.fill(format!("{}|{all}|{}", w.row, what as u8), || {
        let known = names_of_files(&d.original, items, names, what, w);
        let mut ids: Vec<u16> = Vec::new();
        // the character first, then the others
        for x in std::iter::once(w).chain(WEARERS.iter().filter(|_| all)) {
            for l in d.original.0.get(x.row).into_iter().flatten().filter(|l| l.model != NONE) {
                if id(l).0 != NONE && !ids.contains(&id(l).0) {
                    ids.push(id(l).0);
                }
            }
        }
        let has = |f: &str| match what {
            Pick::Model => ["_h", ""].iter().any(|s| root.join("game_data/romfs/3d/model").join(format!("{f}{s}.pack")).is_file()),
            Pick::Sprite => root.join("game_assets/textures/2d_sprites").join(format!("{f}.png")).is_file(),
        };
        let (mut tiles, mut mine) = (Vec::new(), 0);
        for id in ids {
            let mut seen = None;
            for l in 0..26 {
                let Some(file) = file_of(names, id, l).filter(|f| seen.as_ref() != Some(f)) else { break };
                if let Some(o) = own.get(&file).filter(|o| o.base != file) {
                    // the user's own come first
                    tiles.insert(mine, Tile { value: (id, l), name: o.name.clone(), file: file.clone() });
                    mine += 1;
                } else if has(&file) {
                    tiles.push(Tile { value: (id, l), name: known.get(&file).cloned().unwrap_or_else(|| format!("Unused look {file}")), file: file.clone() });
                }
                seen = Some(file);
            }
        }
        tiles
    });
    let window = Window {
        title: if what == Pick::Model { "Choose the 3D look" } else { "Choose the 2D look" },
        subtitle: w.name,
        current: Some(id(&look)),
        more: Some(("Looks of the others too", "The character keeps their own movements, so a body of another size can look bent. Check the preview.")),
    };
    let mut open = true;
    let mut picker = std::mem::take(&mut c.picker);
    let picked = picker.show(app, ctx, &window, &mut open, &mut |app, ui, file| match what {
        Pick::Model => {
            let thumb = match c.own.versions.get(file) {
                Some(v) => super::editor::get_file_thumb(app, ui, &format!("own_{file}_{v}"), Some(dqxi_formats::outfit::preview_model(&root, file))),
                None => super::editor::get_model_thumb(app, ui, file),
            };
            thumb.map(|t| vec![(t, super::items_pick::FULL, 1.0)])
        }
        Pick::Sprite => c.sprite(ui.ctx(), &root, file).map(|(t, views, aspect)| views.into_iter().map(|uv| (t.clone(), uv, aspect)).collect()),
    });
    c.picker = picker;
    if let Some((id, l)) = picked {
        let mut new = look;
        if what == Pick::Sprite {
            (new.sprite, new.sprite_letter) = (id, l);
        } else {
            (new.model, new.letter) = (id, l);
            // the game's own look with this model knows the matching 2D sprite
            let file = file_of(app.panels.items.model_names(), id, l).unwrap_or_default();
            let own = c.own.list.get(&file).filter(|o| o.base != file).and_then(|m| c.own.list.iter().find(|(f, o)| !f.starts_with("cha") && *f != &o.base && o.name == m.name));
            // an own outfit goes with the 2D sheet of the same name
            if let Some((f, _)) = own
                && let Some(s) = c.sprite_names.iter().position(|n| !n.is_empty() && f[..f.len() - 1] == **n)
            {
                (new.sprite, new.sprite_letter) = (s as u16, letter_of(f));
            }
            let twin = c.doc.iter().flat_map(|d| d.original.0.iter().flatten()).find(|x| (x.model, x.letter) == (id, l));
            if let Some(x) = twin {
                (new.sprite, new.sprite_letter, new.hide_weapon) = (x.sprite, x.sprite_letter, x.hide_weapon);
            }
        }
        c.set_look(sel, new);
        c.show_normal = false;
    }
    if !open {
        c.pick = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel() -> Option<(CostumePanel, TableDoc)> {
        let dirs = crate::utils::Dirs::detect();
        let mut c = CostumePanel::default();
        c.ensure(&dirs.root);
        c.doc.as_ref()?;
        Some((c, TableDoc::open(&dirs, "syscmn/item.json")?))
    }

    #[test]
    fn the_bunny_suit_belongs_to_jade() {
        let Some((c, items)) = panel() else { return };
        let d = c.doc.as_ref().unwrap();
        let bunny = d.original.0[6][9].clone();
        assert_eq!(tiers(&items, 1486), vec![1485, 1486, 1487, 1488]);
        assert_eq!(bunny.outfits[0][0].items, tiers(&items, 1485));
        for piece in &bunny.outfits[0] {
            assert_eq!(slot_of(&items, piece.items[0] as usize), Some(piece.slot));
        }
        assert_eq!(slot_of(&items, 0), None);
        // every piece of every costume is one the editor could have made
        for look in WEARERS.iter().flat_map(|w| &d.original.0[w.row]) {
            for p in look.outfits.iter().flatten() {
                assert!(p.items.iter().all(|&i| slot_of(&items, i as usize) == Some(p.slot)), "{p:?}");
            }
        }
    }

    #[test]
    fn edits_undo_and_save() {
        let Some((mut c, _)) = panel() else { return };
        let was = c.doc.as_ref().unwrap().now.clone();
        let mut look = was.0[6][9].clone();
        look.outfits[0].truncate(1);
        c.set_look((6, 9), look.clone());
        assert_eq!((c.changed(), c.edit_count()), (1, 1));
        assert!(c.undo() && c.changed() == 0 && c.redo() && c.changed() == 1);
        let bytes = c.start_save().unwrap().unwrap();
        c.saved(false);
        assert_eq!(c.changed(), 1, "a failed save keeps the change");
        c.start_save().unwrap();
        c.saved(true);
        assert_eq!(c.changed(), 0);
        assert_eq!(Costumes::parse(&bytes.bytes).unwrap().0[6][9], look);
        assert!(c.undo() && c.changed() == 1);
    }

    #[test]
    fn a_character_is_shown_from_both_sides() {
        let Some((mut c, _)) = panel() else { return };
        let root = crate::utils::Dirs::detect().root;
        // Erik's sheet names a side view as its first frame, Veronica's names none
        for name in ["p0001a", "p0101a", "p0201a", "p0201j"] {
            let Some((_, views, aspect)) = c.sprite(&egui::Context::default(), &root, name) else { continue };
            assert_eq!((views.len(), aspect), (2, 0.5), "{name}");
            assert!((views[0].min.x - 0.5).abs() < 1e-4 && views[1].min.x == 0.0, "{name}: front first, then back");
        }
        assert_eq!((letter_of("cha05001i"), letter_of("p0501")), (8, 0));
    }

    #[test]
    fn outfits_stay_wearable() {
        let mut look = Look { outfits: vec![vec![]], ..Default::default() };
        let o = &mut look.outfits[0];
        add_piece(o, HEAD, vec![1]);
        add_piece(o, HEAD, vec![2, 1]);
        for i in 3..6 {
            add_piece(o, ACCESSORY, vec![i]);
        }
        assert_eq!(o.iter().map(|p| p.items.clone()).collect::<Vec<_>>(), vec![vec![1, 2], vec![3], vec![4, 5]]);
        look.outfits.push(vec![Piece { slot: BODY, items: vec![] }]);
        tidy(&mut look);
        assert_eq!(look.outfits.len(), 1);
    }
}
