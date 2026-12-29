//! Dedicated Crafting Recipes & Recipe Books Editor backed by
//! `gamecmn/recipe.bxon` (`SmithRecipeParam`) and `gamecmn/recipebook.bxon` (`RecipeBookParam`).
//!
//! Supports editing existing recipes & recipe books, adding brand-new recipes
//! and recipe books, configuring outputs (+0..+3), ingredients, forging bars,
//! and assigning recipes to books.

#[path = "recipes_new.rs"]
mod new;

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::Receiver;

use eframe::egui;

use crate::data::table_save::{merge_rows, newer, Rescue, TableSave};
use crate::app::ViewerApp;
use crate::ui::history::History;
use crate::data::tables::TableDoc;
use crate::theme;
use crate::ui::panels::{asset_chrome, loot_ui};

const LIST_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("recipes_sidebar", "Fun-Size Forge", crate::ui::icons::Icon::Tree);
const BOOKS_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("books_sidebar", "Recipe Books", crate::ui::icons::Icon::Tree);

const RECIPE_REL: &str = "gamecmn/recipe.json";
const RECIPEBOOK_REL: &str = "gamecmn/recipebook.json";

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubTab {
    Recipes,
    Books,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecipeFilter {
    All,
    Craftable,
    ReworkOnly,
    InBook,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct ForgeBar {
    slot: u8,
    max_val: u16,
    sweet_min: u16,
    sweet_max: u16,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct RecipeRow {
    outputs: [(u16, u16); 4], // (item_id, forge_flag) for +0, +1, +2, +3
    bars: Vec<ForgeBar>,
    pub(super) ingredients: Vec<(u16, u16)>, // (item_id, quantity)
    pub(super) difficulty: u8,
    pattern: u8,
    special_flag: u8,
    pub(super) rework_pearls: u16,
    pub(super) sort_order: u16,
}

impl RecipeRow {
    fn is_craftable(&self) -> bool {
        self.outputs[0].1 != 0
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct RecipeBookRow {
    pub(super) book_item_id: u16,
    recipes: Vec<u16>,
}

/// The first row of `new` that differs from `old`.
fn first_change<T: PartialEq>(old: &[T], new: &[T]) -> Option<usize> {
    let at = old.iter().zip(new).position(|(a, b)| a != b).or_else(|| (old.len() != new.len()).then(|| old.len().min(new.len())))?;
    Some(at.min(new.len().saturating_sub(1)))
}

/// What the page changed of a recipe, the rest as the mod has it.
fn merge_recipe(base: &RecipeRow, mine: &RecipeRow, cur: &RecipeRow) -> RecipeRow {
    RecipeRow {
        outputs: std::array::from_fn(|k| newer(&base.outputs[k], &mine.outputs[k], &cur.outputs[k])),
        bars: newer(&base.bars, &mine.bars, &cur.bars),
        ingredients: newer(&base.ingredients, &mine.ingredients, &cur.ingredients),
        difficulty: newer(&base.difficulty, &mine.difficulty, &cur.difficulty),
        pattern: newer(&base.pattern, &mine.pattern, &cur.pattern),
        special_flag: newer(&base.special_flag, &mine.special_flag, &cur.special_flag),
        rework_pearls: newer(&base.rework_pearls, &mine.rework_pearls, &cur.rework_pearls),
        sort_order: newer(&base.sort_order, &mine.sort_order, &cur.sort_order),
    }
}

fn merge_book(base: &RecipeBookRow, mine: &RecipeBookRow, cur: &RecipeBookRow) -> RecipeBookRow {
    RecipeBookRow { book_item_id: newer(&base.book_item_id, &mine.book_item_id, &cur.book_item_id), recipes: newer(&base.recipes, &mine.recipes, &cur.recipes) }
}

fn parse_recipes(bytes: &[u8]) -> Option<([u8; 0x2C], Vec<RecipeRow>)> {
    if bytes.len() < 0x2C || &bytes[..4] != b"BXON" {
        return None;
    }
    let mut header = [0u8; 0x2C];
    header.copy_from_slice(&bytes[..0x2C]);
    let cnt = u32::from_le_bytes(bytes[0x20..0x24].try_into().ok()?) as usize;
    let rel = u32::from_le_bytes(bytes[0x24..0x28].try_into().ok()?) as usize;
    let start = 0x24usize.checked_add(rel)?;
    if start + cnt * 40 > bytes.len() {
        return None;
    }
    let mut rows = Vec::with_capacity(cnt);
    for r in 0..cnt {
        let off = start + r * 40;
        let mut outputs = [(0u16, 0u16); 4];
        for k in 0..4 {
            let iid = u16::from_le_bytes(bytes[off + k * 4..off + k * 4 + 2].try_into().ok()?);
            let flg = u16::from_le_bytes(bytes[off + k * 4 + 2..off + k * 4 + 4].try_into().ok()?);
            outputs[k] = (iid, flg);
        }
        let c1 = u32::from_le_bytes(bytes[off + 0x10..off + 0x14].try_into().ok()?) as usize;
        let p1 = u32::from_le_bytes(bytes[off + 0x14..off + 0x18].try_into().ok()?) as usize;
        let c2 = u32::from_le_bytes(bytes[off + 0x18..off + 0x1C].try_into().ok()?) as usize;
        let p2 = u32::from_le_bytes(bytes[off + 0x1C..off + 0x20].try_into().ok()?) as usize;

        let mut bars = Vec::with_capacity(c1.min(16));
        if c1 > 0 && p1 > 0 {
            let base = (off + 0x14).saturating_add(p1);
            for i in 0..c1.min(16) {
                let bo = base + i * 8;
                if bo + 8 > bytes.len() {
                    break;
                }
                bars.push(ForgeBar {
                    slot: bytes[bo],
                    max_val: u16::from_le_bytes([bytes[bo + 2], bytes[bo + 3]]),
                    sweet_min: u16::from_le_bytes([bytes[bo + 4], bytes[bo + 5]]),
                    sweet_max: u16::from_le_bytes([bytes[bo + 6], bytes[bo + 7]]),
                });
            }
        }

        let mut ingredients = Vec::with_capacity(c2.min(16));
        if c2 > 0 && p2 > 0 {
            let base = (off + 0x1C).saturating_add(p2);
            for i in 0..c2.min(16) {
                let io = base + i * 4;
                if io + 4 > bytes.len() {
                    break;
                }
                let iid = u16::from_le_bytes([bytes[io], bytes[io + 1]]);
                let qty = u16::from_le_bytes([bytes[io + 2], bytes[io + 3]]);
                ingredients.push((iid, qty));
            }
        }

        let difficulty = bytes[off + 0x20];
        let pattern = bytes[off + 0x21];
        let special_flag = bytes[off + 0x22];
        let rework_pearls = u16::from_le_bytes([bytes[off + 0x24], bytes[off + 0x25]]);
        let sort_order = u16::from_le_bytes([bytes[off + 0x26], bytes[off + 0x27]]);

        rows.push(RecipeRow {
            outputs,
            bars,
            ingredients,
            difficulty,
            pattern,
            special_flag,
            rework_pearls,
            sort_order,
        });
    }
    Some((header, rows))
}

fn serialize_recipes(header: &[u8; 0x2C], rows: &[RecipeRow]) -> Vec<u8> {
    let cnt = rows.len();
    let table_start = 0x2Cusize;
    let table_bytes = cnt * 40;
    let mut out = Vec::with_capacity(table_start + table_bytes + cnt * 48);
    out.extend_from_slice(header);
    out[0x20..0x24].copy_from_slice(&(cnt as u32).to_le_bytes());
    out[0x24..0x28].copy_from_slice(&8u32.to_le_bytes());
    out[0x28..0x2C].copy_from_slice(b"&&&&");
    out.resize(table_start + table_bytes, 0);

    for (r, row) in rows.iter().enumerate() {
        let off = table_start + r * 40;
        for k in 0..4 {
            out[off + k * 4..off + k * 4 + 2].copy_from_slice(&row.outputs[k].0.to_le_bytes());
            out[off + k * 4 + 2..off + k * 4 + 4].copy_from_slice(&row.outputs[k].1.to_le_bytes());
        }
        // Bars array
        let bar_cnt = row.bars.len() as u32;
        out[off + 0x10..off + 0x14].copy_from_slice(&bar_cnt.to_le_bytes());
        if !row.bars.is_empty() {
            while out.len() % 4 != 0 {
                out.push(b'@');
            }
            out.extend_from_slice(b"&&&&");
            let target = out.len();
            let rel = (target - (off + 0x14)) as u32;
            out[off + 0x14..off + 0x18].copy_from_slice(&rel.to_le_bytes());
            for bar in &row.bars {
                out.push(bar.slot);
                out.push(b'@');
                out.extend_from_slice(&bar.max_val.to_le_bytes());
                out.extend_from_slice(&bar.sweet_min.to_le_bytes());
                out.extend_from_slice(&bar.sweet_max.to_le_bytes());
            }
        }
        // Ingredients array
        let ing_cnt = row.ingredients.len() as u32;
        out[off + 0x18..off + 0x1C].copy_from_slice(&ing_cnt.to_le_bytes());
        if !row.ingredients.is_empty() {
            while out.len() % 4 != 0 {
                out.push(b'@');
            }
            out.extend_from_slice(b"&&&&");
            let target = out.len();
            let rel = (target - (off + 0x1C)) as u32;
            out[off + 0x1C..off + 0x20].copy_from_slice(&rel.to_le_bytes());
            for &(iid, qty) in &row.ingredients {
                out.extend_from_slice(&iid.to_le_bytes());
                out.extend_from_slice(&qty.to_le_bytes());
            }
        }
        out[off + 0x20] = row.difficulty;
        out[off + 0x21] = row.pattern;
        out[off + 0x22] = row.special_flag;
        out[off + 0x23] = b'@';
        out[off + 0x24..off + 0x26].copy_from_slice(&row.rework_pearls.to_le_bytes());
        out[off + 0x26..off + 0x28].copy_from_slice(&row.sort_order.to_le_bytes());
    }
    out
}

fn parse_books(bytes: &[u8]) -> Option<([u8; 0x2C], Vec<RecipeBookRow>)> {
    if bytes.len() < 0x2C || &bytes[..4] != b"BXON" {
        return None;
    }
    let mut header = [0u8; 0x2C];
    header.copy_from_slice(&bytes[..0x2C]);
    let cnt = u32::from_le_bytes(bytes[0x20..0x24].try_into().ok()?) as usize;
    let rel = u32::from_le_bytes(bytes[0x24..0x28].try_into().ok()?) as usize;
    let start = 0x24usize.checked_add(rel)?;
    if start + cnt * 12 > bytes.len() {
        return None;
    }
    let mut rows = Vec::with_capacity(cnt);
    for r in 0..cnt {
        let off = start + r * 12;
        let c = u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?) as usize;
        let p = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().ok()?) as usize;
        let book_item_id = u16::from_le_bytes([bytes[off + 8], bytes[off + 9]]);
        let mut recipes = Vec::with_capacity(c.min(64));
        if c > 0 && p > 0 {
            let base = (off + 4).saturating_add(p);
            for i in 0..c.min(64) {
                let ro = base + i * 2;
                if ro + 2 > bytes.len() {
                    break;
                }
                recipes.push(u16::from_le_bytes([bytes[ro], bytes[ro + 1]]));
            }
        }
        rows.push(RecipeBookRow { book_item_id, recipes });
    }
    Some((header, rows))
}

fn serialize_books(header: &[u8; 0x2C], rows: &[RecipeBookRow]) -> Vec<u8> {
    let cnt = rows.len();
    let table_start = 0x2Cusize;
    let table_bytes = cnt * 12;
    let mut out = Vec::with_capacity(table_start + table_bytes + cnt * 16);
    out.extend_from_slice(header);
    out[0x20..0x24].copy_from_slice(&(cnt as u32).to_le_bytes());
    out[0x24..0x28].copy_from_slice(&8u32.to_le_bytes());
    out[0x28..0x2C].copy_from_slice(b"&&&&");
    out.resize(table_start + table_bytes, 0);

    for (r, row) in rows.iter().enumerate() {
        let off = table_start + r * 12;
        let c = row.recipes.len() as u32;
        out[off..off + 4].copy_from_slice(&c.to_le_bytes());
        if !row.recipes.is_empty() {
            while out.len() % 4 != 0 {
                out.push(b'@');
            }
            out.extend_from_slice(b"&&&&");
            let target = out.len();
            let rel = (target - (off + 4)) as u32;
            out[off + 4..off + 8].copy_from_slice(&rel.to_le_bytes());
            for &rid in &row.recipes {
                out.extend_from_slice(&rid.to_le_bytes());
            }
            while out.len() % 4 != 0 {
                out.push(b'@');
            }
        }
        out[off + 8..off + 10].copy_from_slice(&row.book_item_id.to_le_bytes());
        out[off + 10] = b'@';
        out[off + 11] = b'@';
    }
    out
}

struct AnvilShape {
    id: u8,
    name: &'static str,
    slots: &'static [u8],
}

const ANVIL_SHAPES: &[AnvilShape] = &[
    AnvilShape { id: 0,  name: "Sword",             slots: &[0, 2, 4] },
    AnvilShape { id: 1,  name: "Rapier",            slots: &[0, 2, 4] },
    AnvilShape { id: 2,  name: "Heavy Staff",       slots: &[0, 2, 4] },
    AnvilShape { id: 3,  name: "Gloves",            slots: &[0, 2, 4] },
    AnvilShape { id: 6,  name: "Dagger / Knife",    slots: &[0, 2] },
    AnvilShape { id: 7,  name: "Wand",              slots: &[0, 2] },
    AnvilShape { id: 8,  name: "Bracer",            slots: &[0, 2] },
    AnvilShape { id: 9,  name: "Spear / Lance",     slots: &[0, 2, 4, 6] },
    AnvilShape { id: 24, name: "Glasses",           slots: &[0, 1] },
    AnvilShape { id: 25, name: "Earrings",          slots: &[0, 1] },
    AnvilShape { id: 26, name: "Ring",              slots: &[0, 1] },
    AnvilShape { id: 11, name: "Claws",             slots: &[0, 1, 2, 3] },
    AnvilShape { id: 12, name: "Light Shield",      slots: &[0, 1, 2, 3] },
    AnvilShape { id: 13, name: "Clothes / Tunic",   slots: &[0, 1, 2, 3] },
    AnvilShape { id: 14, name: "Helmet",            slots: &[0, 1, 2, 3] },
    AnvilShape { id: 15, name: "Hat / Bandana",     slots: &[0, 1, 2, 3] },
    AnvilShape { id: 17, name: "Accessory (2\u{d7}2)", slots: &[0, 1, 2, 3] },
    AnvilShape { id: 27, name: "Boots / Sandals",   slots: &[1, 3, 4, 5] },
    AnvilShape { id: 20, name: "Boomerang",         slots: &[0, 1, 3, 4, 5] },
    AnvilShape { id: 29, name: "Necklace / Rosary", slots: &[0, 1, 2, 3, 5] },
    AnvilShape { id: 10, name: "Axe",               slots: &[0, 1, 2, 3, 4, 6] },
    AnvilShape { id: 21, name: "Greatshield",       slots: &[0, 1, 2, 3, 4, 5] },
    AnvilShape { id: 23, name: "Heavy Armour",      slots: &[0, 1, 2, 3, 4, 5] },
    AnvilShape { id: 19, name: "Whip",              slots: &[0, 1, 2, 3, 4, 5, 6] },
    AnvilShape { id: 4,  name: "Greatsword",        slots: &[0, 1, 2, 3, 4, 5, 6, 7] },
    AnvilShape { id: 5,  name: "Robe / Surplice",   slots: &[0, 1, 2, 3, 4, 5, 6, 7] },
];

fn pattern_name(pat: u8) -> &'static str {
    ANVIL_SHAPES
        .iter()
        .find(|s| s.id == pat)
        .map(|s| s.name)
        .unwrap_or("Custom shape")
}

/// Paints a compact 2x4 mini-grid silhouette of an anvil shape's active slots.
fn paint_mini_shape(ui: &mut egui::Ui, slots: &[u8], active_col: egui::Color32) {
    let cell = 9.0;
    let gap = 2.0;
    let w = 2.0 * cell + gap;
    let h = 4.0 * cell + 3.0 * gap;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
    let p = ui.painter();
    for r in 0..4usize {
        for c in 0..2usize {
            let slot = (r * 2 + c) as u8;
            let x = rect.min.x + c as f32 * (cell + gap);
            let y = rect.min.y + r as f32 * (cell + gap);
            let cr = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(cell, cell));
            if slots.contains(&slot) {
                p.rect_filled(cr, 1.5, active_col);
            } else {
                p.rect_filled(cr, 1.5, theme::BG_INPUT);
                p.rect_stroke(cr, 1.5, egui::Stroke::new(0.6, theme::BORDER), egui::StrokeKind::Inside);
            }
        }
    }
}

fn sync_bars_to_shape(bars: &mut Vec<ForgeBar>, target_slots: &[u8]) {
    let template = bars.first().cloned().unwrap_or(ForgeBar {
        slot: 0,
        max_val: 44,
        sweet_min: 20,
        sweet_max: 36,
    });
    let old: HashMap<u8, ForgeBar> = bars.drain(..).map(|b| (b.slot, b)).collect();
    for &s in target_slots {
        if let Some(existing) = old.get(&s) {
            bars.push(existing.clone());
        } else {
            bars.push(ForgeBar {
                slot: s,
                max_val: template.max_val,
                sweet_min: template.sweet_min,
                sweet_max: template.sweet_max,
            });
        }
    }
}

fn paint_forge_grid(ui: &mut egui::Ui, bars: &[ForgeBar]) {
    // Fun-Size Forge uses a 2-column x 4-row grid (slots 0..7: left col = 0,2,4,6; right col = 1,3,5,7)
    let cell_w = 136.0;
    let cell_h = 34.0;
    let gap = 6.0;
    let max_slot = bars.iter().map(|b| b.slot).max().unwrap_or(0);
    let rows_used = ((max_slot / 2) + 1).clamp(1, 4) as usize;
    let cols_used: usize = if bars.iter().any(|b| b.slot % 2 == 1) { 2 } else { 1 };
    let total_w = cols_used as f32 * cell_w + (cols_used.saturating_sub(1)) as f32 * gap;
    let total_h = rows_used as f32 * cell_h + (rows_used.saturating_sub(1)) as f32 * gap;

    let (outer, _) = ui.allocate_exact_size(egui::vec2(total_w, total_h), egui::Sense::hover());
    let painter = ui.painter();

    for r in 0..rows_used {
        for c in 0..cols_used {
            let slot = (r * 2 + c) as u8;
            let x0 = outer.min.x + c as f32 * (cell_w + gap);
            let y0 = outer.min.y + r as f32 * (cell_h + gap);
            let rect = egui::Rect::from_min_size(egui::pos2(x0, y0), egui::vec2(cell_w, cell_h));
            if let Some(bar) = bars.iter().find(|b| b.slot == slot) {
                painter.rect_filled(rect, 4.0, theme::BG_RAISED);
                painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);

                // Slot + range text on top
                painter.text(
                    egui::pos2(rect.min.x + 6.0, rect.min.y + 4.0),
                    egui::Align2::LEFT_TOP,
                    format!("Slot {slot}"),
                    egui::FontId::proportional(10.0),
                    theme::TEXT_DIM,
                );
                painter.text(
                    egui::pos2(rect.max.x - 6.0, rect.min.y + 4.0),
                    egui::Align2::RIGHT_TOP,
                    format!("{}\u{2013}{} / {}", bar.sweet_min, bar.sweet_max, bar.max_val),
                    egui::FontId::monospace(9.5),
                    theme::OK,
                );

                // Bar track + green sweet spot
                let track = egui::Rect::from_min_max(
                    egui::pos2(rect.min.x + 6.0, rect.max.y - 12.0),
                    egui::pos2(rect.max.x - 6.0, rect.max.y - 5.0),
                );
                painter.rect_filled(track, 2.0, theme::BG_INPUT);
                let denom = bar.max_val.max(1) as f32;
                let s0 = (bar.sweet_min as f32 / denom).clamp(0.0, 1.0);
                let s1 = (bar.sweet_max as f32 / denom).clamp(s0, 1.0);
                let sweet = egui::Rect::from_min_max(
                    egui::pos2(track.min.x + track.width() * s0, track.min.y),
                    egui::pos2(track.min.x + track.width() * s1, track.max.y),
                );
                painter.rect_filled(sweet, 2.0, theme::OK);
                painter.rect_stroke(track, 2.0, egui::Stroke::new(0.8, theme::BORDER), egui::StrokeKind::Inside);
            } else {
                painter.rect_filled(rect, 4.0, theme::BG.gamma_multiply(0.5));
                painter.rect_stroke(rect, 4.0, egui::Stroke::new(0.8, theme::BORDER.gamma_multiply(0.45)), egui::StrokeKind::Inside);
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("Slot {slot} (empty)"),
                    egui::FontId::proportional(9.5),
                    theme::TEXT_FAINT,
                );
            }
        }
    }
}

fn pill(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(color).size(10.5).strong());
        });
}

fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    crate::ui::widgets::form_card(ui, title, body);
}

fn filter_chip(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    let fill = if selected { theme::ACCENT.gamma_multiply(0.20) } else { theme::BG_RAISED };
    let stroke = egui::Stroke::new(1.0, if selected { theme::ACCENT } else { theme::BORDER });
    let text_col = if selected { theme::ACCENT } else { theme::TEXT_DIM };
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(11.0).color(text_col))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(12.0),
    )
    .clicked()
}

fn clean_single_line(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn difficulty_color(d: u8) -> egui::Color32 {
    if d <= 3 {
        theme::OK
    } else if d <= 7 {
        theme::ACCENT
    } else {
        theme::ERR
    }
}

pub struct RecipesPanel {
    history: History<(Vec<RecipeRow>, Vec<RecipeBookRow>)>,
    tab: SubTab,
    loaded: bool,
    recipe_header: [u8; 0x2C],
    pub(super) recipes: Vec<RecipeRow>,
    orig_recipes: Vec<RecipeRow>,
    book_header: [u8; 0x2C],
    pub(super) books: Vec<RecipeBookRow>,
    orig_books: Vec<RecipeBookRow>,

    // Item name lookups (single-line cleaned)
    item_map: HashMap<u16, String>,

    // Recipes sub-tab state
    selected_recipe: usize,
    recipe_search: String,
    recipe_filter: RecipeFilter,
    add_book_idx: usize,
    shape_picker_open: bool,
    /// the windows of "+ New Recipe" and "+ New Book"
    new_recipe: Option<new::NewRecipe>,
    new_book: Option<new::NewBook>,

    // Books sub-tab state
    selected_book: usize,
    book_search: String,
    add_recipe_modal_open: bool,
    add_recipe_filter: String,

    // Save state
    save_job: Option<Receiver<Result<String, String>>>,
    /// recipes and books as the running save writes them
    sent: Option<(Vec<RecipeRow>, Vec<RecipeBookRow>)>,
    status: String,
    status_bad: bool,
}

impl Default for RecipesPanel {
    fn default() -> Self {
        Self {
            history: History::default(),
            tab: SubTab::Recipes,
            loaded: false,
            recipe_header: [0u8; 0x2C],
            recipes: Vec::new(),
            orig_recipes: Vec::new(),
            book_header: [0u8; 0x2C],
            books: Vec::new(),
            orig_books: Vec::new(),
            item_map: HashMap::new(),
            selected_recipe: 0,
            recipe_search: String::new(),
            recipe_filter: RecipeFilter::All,
            add_book_idx: 0,
            shape_picker_open: false,
            new_recipe: None,
            new_book: None,
            selected_book: 0,
            book_search: String::new(),
            add_recipe_modal_open: false,
            add_recipe_filter: String::new(),
            save_job: None,
            sent: None,
            status: String::new(),
            status_bad: false,
        }
    }
}

impl RecipesPanel {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn has_unsaved(&self) -> bool {
        self.recipes != self.orig_recipes || self.books != self.orig_books
    }

    pub(crate) fn rescue(&self) -> Vec<Rescue> {
        let mut out = Vec::new();
        if self.recipes != self.orig_recipes {
            let last = serialize_recipes(&self.recipe_header, &self.orig_recipes);
            out.push(Rescue { rel: RECIPE_REL.into(), opened: last.clone(), last, now: serialize_recipes(&self.recipe_header, &self.recipes) });
        }
        if self.books != self.orig_books {
            let last = serialize_books(&self.book_header, &self.orig_books);
            out.push(Rescue { rel: RECIPEBOOK_REL.into(), opened: last.clone(), last, now: serialize_books(&self.book_header, &self.books) });
        }
        out
    }

    pub(crate) fn put_back(&mut self, dirs: &crate::utils::Dirs, t: &Rescue) -> Result<(), String> {
        self.ensure_loaded(dirs);
        let bad = || String::from("the recipes cannot be read");
        // the page finds the edit by comparing with this
        self.history.note(|_| true, || (self.recipes.clone(), self.books.clone()), None, 0);
        if t.rel == RECIPE_REL {
            let (last, now) = (parse_recipes(&t.last).ok_or_else(bad)?.1, parse_recipes(&t.now).ok_or_else(bad)?.1);
            self.recipes = merge_rows(&last, &now, &self.recipes, merge_recipe);
        } else {
            let (last, now) = (parse_books(&t.last).ok_or_else(bad)?.1, parse_books(&t.now).ok_or_else(bad)?.1);
            self.books = merge_rows(&last, &now, &self.books, merge_book);
        }
        Ok(())
    }

    pub fn modified_count(&self) -> usize {
        let r_diff = self
            .recipes
            .iter()
            .enumerate()
            .filter(|(i, r)| self.orig_recipes.get(*i) != Some(*r))
            .count()
            + self.orig_recipes.len().saturating_sub(self.recipes.len());
        let b_diff = self
            .books
            .iter()
            .enumerate()
            .filter(|(i, b)| self.orig_books.get(*i) != Some(*b))
            .count()
            + self.orig_books.len().saturating_sub(self.books.len());
        r_diff + b_diff
    }

    fn load_bxon(root: &Path, name: &str) -> Option<Vec<u8>> {
        let edit = root.join("build/table_edits/gamecmn").join(name);
        if edit.is_file()
            && let Ok(b) = std::fs::read(&edit) {
                return Some(b);
            }
        let base = root.join("game_data/packs/gamecmn").join(name);
        std::fs::read(&base).ok()
    }

    pub(super) fn ensure_loaded(&mut self, dirs: &crate::utils::Dirs) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        if let Some(bytes) = Self::load_bxon(&dirs.root, "recipe.bxon")
            && let Some((hdr, rows)) = parse_recipes(&bytes) {
                self.recipe_header = hdr;
                self.orig_recipes = rows.clone();
                self.recipes = rows;
            }
        if let Some(bytes) = Self::load_bxon(&dirs.root, "recipebook.bxon")
            && let Some((hdr, rows)) = parse_books(&bytes) {
                self.book_header = hdr;
                self.orig_books = rows.clone();
                self.books = rows;
            }
        // Load item names from syscmn/item.json (cleaned to single line)
        if let Some(item_doc) = TableDoc::open(dirs, "syscmn/item.json")
            && let Some(nf) = item_doc.field("name").cloned() {
                let mut map = HashMap::with_capacity(item_doc.row_count());
                for r in 0..item_doc.row_count() {
                    let name = clean_single_line(&item_doc.text_value(r, &nf));
                    if !name.is_empty() {
                        map.insert(r as u16, name);
                    }
                }
                self.item_map = map;
            }
    }

    fn item_name(&self, id: u16) -> String {
        self.item_map
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("Item #{id}"))
    }

    fn books_for_recipe(&self, recipe_id: usize) -> Vec<usize> {
        let rid = recipe_id as u16;
        self.books
            .iter()
            .enumerate()
            .filter(|(_, b)| b.recipes.contains(&rid))
            .map(|(i, _)| i)
            .collect()
    }

    /// Looks for an edit since the last call.
    fn note(&mut self, control: Option<egui::Id>) {
        let Self { history, recipes, books, .. } = self;
        history.note(|(r, b)| r == recipes && b == books, || (recipes.clone(), books.clone()), control, 0);
    }

    pub fn can_undo(&self) -> bool {
        self.history.undo_at().is_some()
    }

    pub fn can_redo(&self) -> bool {
        self.history.redo_at().is_some()
    }

    /// Takes back the last edit (`back`) or makes it again, and selects what it changed.
    pub fn step(&mut self, back: bool) {
        self.note(None);
        let Some((recipes, books)) = self.history.step(back) else { return };
        if let Some(i) = first_change(&self.recipes, &recipes) {
            self.selected_recipe = i;
        }
        if let Some(i) = first_change(&self.books, &books) {
            self.selected_book = i;
        }
        (self.recipes, self.books) = (recipes, books);
        self.status.clear();
    }

    pub(super) fn start_save(&mut self, root: &Path) {
        let mut to_save: Vec<TableSave> = Vec::new();
        if self.recipes != self.orig_recipes {
            let bytes = serialize_recipes(&self.recipe_header, &self.recipes);
            let (base, mine, own) = (self.orig_recipes.clone(), self.recipes.clone(), bytes.clone());
            to_save.push(TableSave::with(RECIPE_REL, bytes, move |cur| {
                Ok(match cur.and_then(parse_recipes) {
                    Some((header, there)) => serialize_recipes(&header, &merge_rows(&base, &mine, &there, merge_recipe)),
                    None => own,
                })
            }));
        }
        if self.books != self.orig_books {
            let bytes = serialize_books(&self.book_header, &self.books);
            let (base, mine, own) = (self.orig_books.clone(), self.books.clone(), bytes.clone());
            to_save.push(TableSave::with(RECIPEBOOK_REL, bytes, move |cur| {
                Ok(match cur.and_then(parse_books) {
                    Some((header, there)) => serialize_books(&header, &merge_rows(&base, &mine, &there, merge_book)),
                    None => own,
                })
            }));
        }
        if to_save.is_empty() {
            return;
        }
        for save in &to_save {
            if let Err(e) = save.write_copy(root) {
                self.status = e;
                self.status_bad = true;
                return;
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.save_job = Some(rx);
        self.sent = Some((self.recipes.clone(), self.books.clone()));
        self.status = "Saving to the mod\u{2026}".into();
        self.status_bad = false;
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            for save in to_save {
                let rel = save.rel.clone();
                if let Err(e) = save.run(&root) {
                    let _ = tx.send(Err(format!("Saving did not work ({rel}): {e}")));
                    return;
                }
            }
            let _ = tx.send(Ok("Saved to the mod".into()));
        });
    }

    /// Why the last save did not work.
    pub fn save_error(&self) -> Option<&str> {
        self.status_bad.then_some(self.status.as_str())
    }

    pub fn saving(&self) -> bool {
        self.save_job.is_some()
    }

    pub(crate) fn poll_save(&mut self) {
        if let Some(res) = crate::ui::quit::finished(&mut self.save_job) {
                match res {
                    Ok(msg) => {
                        // what was sent, not what was changed while it was being saved
                        if let Some(sent) = self.sent.take() {
                            (self.orig_recipes, self.orig_books) = sent;
                        }
                        self.status = msg;
                        self.status_bad = false;
                    }
                    Err(err) => {
                        self.status = err;
                        self.status_bad = true;
                    }
                }
            }
    }
}

pub fn save_active(app: &mut ViewerApp) {
    if app.panels.recipes.save_job.is_none() && app.panels.recipes.has_unsaved() {
        let root = app.dirs.root.clone();
        app.panels.recipes.start_save(&root);
    }
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let dirs = app.dirs.clone();
    app.panels.recipes.ensure_loaded(&dirs);
    app.panels.recipes.poll_save();
    if app.panels.recipes.save_job.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    }

    // Top bar: sub-tabs + Save / Revert
    egui::Panel::top("recipes_topbar")
        .frame(egui::Frame::new().fill(theme::BG_RAISED).inner_margin(egui::Margin::symmetric(12, 7)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let r_lbl = format!("Recipes ({})", app.panels.recipes.recipes.len());
                let b_lbl = format!("Recipe Books ({})", app.panels.recipes.books.len());
                if filter_chip(ui, app.panels.recipes.tab == SubTab::Recipes, &r_lbl) {
                    app.panels.recipes.tab = SubTab::Recipes;
                }
                if filter_chip(ui, app.panels.recipes.tab == SubTab::Books, &b_lbl) {
                    app.panels.recipes.tab = SubTab::Books;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let busy = app.panels.recipes.save_job.is_some();
                    let mods = app.panels.recipes.modified_count();
                    if ui
                        .add_enabled(!busy && mods > 0, theme::save_button(mods, busy))
                        .on_hover_text("Pack recipe.bxon & recipebook.bxon into mod/romfs/gamecmn.pack (Ctrl+S)")
                        .clicked()
                    {
                        let root = app.dirs.root.clone();
                        app.panels.recipes.start_save(&root);
                    }
                    if mods > 0 && crate::ui::widgets::btn_danger(ui, "Revert").clicked() {
                        app.panels.recipes.recipes = app.panels.recipes.orig_recipes.clone();
                        app.panels.recipes.books = app.panels.recipes.orig_books.clone();
                        app.panels.recipes.status = "Reverted unsaved crafting changes.".into();
                        app.panels.recipes.status_bad = false;
                    }
                });
            });
            if !app.panels.recipes.status.is_empty() {
                ui.add_space(3.0);
                let col = if app.panels.recipes.status_bad { theme::ERR } else { theme::OK };
                ui.label(egui::RichText::new(&app.panels.recipes.status).color(col).size(11.5));
            }
        });

    if app.panels.recipes.recipes.is_empty() && app.panels.recipes.books.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Could not load game_data/packs/gamecmn/recipe.bxon or recipebook.bxon."));
        });
        return;
    }

    match app.panels.recipes.tab {
        SubTab::Recipes => show_recipes_tab(app, ui),
        SubTab::Books => show_books_tab(app, ui),
    }
    let root = app.dirs.root.clone();
    new::recipe_window(&mut app.panels.recipes, ui.ctx(), &root);
    new::book_window(&mut app.panels.recipes, ui.ctx(), &root);
    app.panels.recipes.note(crate::ui::history::control(ui.ctx()));
}

fn show_recipes_tab(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let root = app.dirs.root.clone();
    let p = &mut app.panels.recipes;
    if p.selected_recipe >= p.recipes.len() && !p.recipes.is_empty() {
        p.selected_recipe = 0;
    }

    // Precompute which recipes are in at least one book
    let mut in_book: HashMap<u16, usize> = HashMap::new();
    for b in &p.books {
        for &rid in &b.recipes {
            *in_book.entry(rid).or_insert(0) += 1;
        }
    }

    // Left sidebar
    let panel = egui::Panel::left("recipes_sidebar")
        .resizable(true)
        .default_size(300.0)
        .size_range(230.0..=440.0);
    LIST_DOCK.show(ui, panel, |ui| {
            LIST_DOCK.header(ui, |ui| {
                if ui
                    .add(theme::new_button("Recipe"))
                    .on_hover_text("Choose what is made from what, and which book teaches it")
                    .clicked()
                {
                    p.new_recipe = Some(new::NewRecipe::default());
                }
            });
            ui.add_space(6.0);
            asset_chrome::search_bar(ui, &mut p.recipe_search, "Filter by item or ingredient\u{2026}");
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for (f, lbl) in [
                    (RecipeFilter::All, "All"),
                    (RecipeFilter::Craftable, "Craftable"),
                    (RecipeFilter::ReworkOnly, "Rework"),
                    (RecipeFilter::InBook, "In Book"),
                ] {
                    if filter_chip(ui, p.recipe_filter == f, lbl) {
                        p.recipe_filter = f;
                    }
                }
            });
            ui.add_space(4.0);
            ui.separator();

            let q = p.recipe_search.trim().to_lowercase();
            let mut filtered: Vec<usize> = Vec::new();
            for (idx, r) in p.recipes.iter().enumerate() {
                match p.recipe_filter {
                    RecipeFilter::All => {}
                    RecipeFilter::Craftable if !r.is_craftable() => continue,
                    RecipeFilter::ReworkOnly if r.is_craftable() => continue,
                    RecipeFilter::InBook if !in_book.contains_key(&(idx as u16)) => continue,
                    _ => {}
                }
                if !q.is_empty() {
                    let out_name = p.item_name(r.outputs[0].0).to_lowercase();
                    let ing_hit = r.ingredients.iter().any(|(iid, _)| p.item_name(*iid).to_lowercase().contains(&q));
                    if !out_name.contains(&q) && !ing_hit && !idx.to_string().contains(&q) {
                        continue;
                    }
                }
                filtered.push(idx);
            }
            ui.label(theme::faint_label(format!("{} of {} recipes", filtered.len(), p.recipes.len())));
            ui.add_space(2.0);

            egui::ScrollArea::vertical()
                .id_salt("recipes_list_scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for idx in filtered {
                        let r = &p.recipes[idx];
                        let sel = p.selected_recipe == idx;
                        let dirty = p.orig_recipes.get(idx) != Some(r);
                        let name = p.item_name(r.outputs[0].0);
                        let craftable = r.is_craftable();
                        let ing_n = r.ingredients.len();
                        let diff = r.difficulty;

                        let fill = if sel { theme::BG_SELECT } else { theme::BG_PANEL };
                        let stroke = if sel {
                            egui::Stroke::new(1.5, theme::ACCENT)
                        } else if dirty {
                            egui::Stroke::new(1.0, theme::ACCENT_DIM)
                        } else {
                            egui::Stroke::new(1.0, theme::BORDER)
                        };
                        let resp = egui::Frame::new()
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    loot_ui::paint_item_icon(ui, &root, r.outputs[0].0, 28.0);
                                    ui.add_space(4.0);
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.horizontal(|ui| {
                                            ui.add(egui::Label::new(egui::RichText::new(&name).strong().size(12.5).color(theme::TEXT)).truncate());
                                            if dirty {
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    ui.label(egui::RichText::new("\u{25cf}").color(theme::ACCENT).size(10.0));
                                                });
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            pill(
                                                ui,
                                                if craftable { "Craftable" } else { "Rework" },
                                                if craftable { theme::OK } else { theme::TEXT_DIM },
                                            );
                                            ui.label(theme::faint_label(format!("Difficulty {diff} \u{b7} {ing_n} ingredient{}", if ing_n == 1 { "" } else { "s" })));
                                        });
                                    });
                                });
                            })
                            .response
                            .interact(egui::Sense::click());
                        if resp.on_hover_text(format!("Recipe {idx} in the game's list")).clicked() {
                            p.selected_recipe = idx;
                        }
                    }
                });
        });

    // Main detail editor
    egui::CentralPanel::default().show(ui, |ui| {
        let Some(cur) = p.recipes.get(p.selected_recipe).cloned() else {
            ui.centered_and_justified(|ui| {
                crate::ui::widgets::empty_state(ui, crate::ui::icons::Icon::Add, "No recipe selected", "Pick a recipe on the left, or click + New Recipe to make one.");
            });
            return;
        };
        let row = p.selected_recipe;
        let out_name = p.item_name(cur.outputs[0].0);
        let books_with = p.books_for_recipe(row);

        // Hero header
        egui::Frame::new()
            .fill(theme::BG_RAISED)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    loot_ui::paint_item_icon(ui, &root, cur.outputs[0].0, 38.0);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(&out_name).strong().size(18.0).color(theme::TEXT));
                            ui.add_space(6.0);
                            pill(
                                ui,
                                if cur.is_craftable() { "Craftable" } else { "Rework-Only" },
                                if cur.is_craftable() { theme::OK } else { theme::TEXT_DIM },
                            );
                            pill(ui, &format!("Difficulty {}/10", cur.difficulty), difficulty_color(cur.difficulty));
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(theme::dim_label("Unlocked by:"));
                            if books_with.is_empty() {
                                ui.label(theme::faint_label("No recipe book yet (attach below or in Recipe Books tab)"));
                            } else {
                                for bi in &books_with {
                                    let bname = p.item_name(p.books[*bi].book_item_id);
                                    if ui
                                        .add(
                                            egui::Button::new(egui::RichText::new(format!("Book: {bname}")).size(11.5).color(theme::INFO))
                                                .fill(theme::INFO.gamma_multiply(0.14))
                                                .stroke(egui::Stroke::new(1.0, theme::INFO.gamma_multiply(0.4)))
                                                .corner_radius(10.0),
                                        )
                                        .on_hover_text("Jump to this Recipe Book")
                                        .clicked()
                                    {
                                        p.selected_book = *bi;
                                        p.tab = SubTab::Books;
                                    }
                                }
                            }
                        });
                    });
                });
            });

        ui.add_space(10.0);

        let mut edited = cur.clone();
        let mut changed = false;

        egui::ScrollArea::vertical()
            .id_salt("recipe_detail_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(1560.0));
                // Wide windows: what is crafted from what (left) beside the forging minigame (right)
                let mut cols = crate::ui::widgets::FormColumns::new(ui, 1180.0, 880.0);

                // 1. Crafted Output (categorized Item Picker Modal + collapsible +1/+2/+3 overrides)
                card(cols.next_left(), "Crafted Output", |ui| {
                    let main_salt = format!("rec_out_main_{row}");
                    if let Some(new_id) = loot_ui::pick_item_button(ui, &root, &main_salt, edited.outputs[0].0, "All") {
                        for (out, id) in edited.outputs.iter_mut().zip(loot_ui::with_upgrades(&root, new_id)) {
                            out.0 = id;
                        }
                        changed = true;
                    }
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        let mut craftable = edited.is_craftable();
                        if ui
                            .checkbox(&mut craftable, "Forgeable from materials")
                            .on_hover_text(
                                "Checked: can be crafted from materials (via a Recipe Book) and reworked.\nUnchecked: Rework-only \u{2014} cannot be crafted from materials; only upgraded to +1/+2/+3 with Perfectionist's Pearls.",
                            )
                            .changed()
                        {
                            let new_flg = if craftable { 2 } else { 0 };
                            for k in 0..4 {
                                edited.outputs[k].1 = new_flg;
                            }
                            changed = true;
                        }
                        if edited.is_craftable() {
                            ui.add_space(12.0);
                            ui.label(theme::dim_label("First-Craft Bonus Pearls:"))
                                .on_hover_text("Perfectionist's Pearls awarded when forging this item (2 = early game, 14\u{2013}15 = endgame)");
                            let mut bonus = edited.outputs[0].1 as i32;
                            if ui.add(egui::DragValue::new(&mut bonus).range(1..=99)).changed() {
                                for k in 0..4 {
                                    edited.outputs[k].1 = bonus as u16;
                                }
                                changed = true;
                            }
                        } else {
                            ui.label(theme::faint_label("(Rework-only: cannot be crafted from materials)"));
                        }
                    });
                    ui.add_space(4.0);
                    egui::CollapsingHeader::new(
                        egui::RichText::new("Advanced: Override +1 / +2 / +3 item IDs")
                            .size(11.5)
                            .color(theme::TEXT_DIM),
                    )
                    .id_salt(("rec_out_adv", row))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label(theme::faint_label(
                            "In DQXI, +1/+2/+3 variants are automatically base+1, base+2, base+3 for almost all items. Only change these if your custom item uses non-consecutive IDs.",
                        ));
                        ui.add_space(4.0);
                        let labels = ["Base (+0)", "Quality +1", "Quality +2", "Perfection +3"];
                        for k in 0..4 {
                            ui.label(theme::dim_label(labels[k]));
                            let salt = format!("rec_out_adv_{row}_{k}");
                            if let Some(nid) = loot_ui::pick_item_button(ui, &root, &salt, edited.outputs[k].0, "All") {
                                edited.outputs[k].0 = nid;
                                changed = true;
                            }
                            ui.add_space(4.0);
                        }
                    });
                });

                // 2. Ingredients (categorized Item Picker Modal + icons + qty)
                card(cols.next_left(), "Ingredients", |ui| {
                    let mut remove_i: Option<usize> = None;
                    for (i, (iid, qty)) in edited.ingredients.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            pill(ui, &format!("#{}", i + 1), theme::INFO);
                            ui.label(theme::dim_label("Qty:"));
                            let mut q = *qty as i32;
                            if ui.add(egui::DragValue::new(&mut q).range(1..=99)).changed() {
                                *qty = q as u16;
                                changed = true;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if crate::ui::widgets::btn_danger_small(ui, "Remove").clicked() {
                                    remove_i = Some(i);
                                }
                            });
                        });
                        ui.add_space(2.0);
                        let salt = format!("rec_ing_{row}_{i}");
                        if let Some(nid) = loot_ui::pick_item_button(ui, &root, &salt, *iid, "Materials") {
                            *iid = nid;
                            changed = true;
                        }
                        ui.add_space(6.0);
                    }
                    if let Some(ri) = remove_i {
                        edited.ingredients.remove(ri);
                        changed = true;
                    }
                    if edited.ingredients.len() < 6
                        && ui.add(egui::Button::new("+ Add Ingredient")).clicked() {
                            edited.ingredients.push((50, 1));
                            changed = true;
                        }
                });

                // 3. Forging Minigame & Visual 2x4 Anvil Preview
                card(cols.next_right(), "Forging Minigame", |ui| {
                    // Interactive 1..10 Difficulty selector bar
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::dim_label("Difficulty:"))
                            .on_hover_text("Controls forge temperature & focus difficulty (1 = easiest, 10 = endgame)");
                        ui.spacing_mut().item_spacing.x = 3.0;
                        for lvl in 1u8..=10u8 {
                            let active = edited.difficulty == lvl;
                            let col = difficulty_color(lvl);
                            let fill = if active { col.gamma_multiply(0.28) } else { theme::BG_RAISED };
                            let stroke = egui::Stroke::new(if active { 1.5 } else { 1.0 }, if active { col } else { theme::BORDER });
                            let tcol = if active { col } else { theme::TEXT_DIM };
                            if ui
                                .add(
                                    egui::Button::new(egui::RichText::new(format!("{lvl}")).size(11.5).strong().color(tcol))
                                        .fill(fill)
                                        .stroke(stroke)
                                        .corner_radius(6.0)
                                        .min_size(egui::vec2(26.0, 22.0)),
                                )
                                .clicked()
                            {
                                edited.difficulty = lvl;
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(3.0);
                    ui.label(theme::faint_label(
                        "Controls starting forge temperature (stronger swings), recommended Hero level/focus, Forging EXP, and menu star rating (1\u{2013}3 early \u{b7} 4\u{2013}7 mid \u{b7} 8\u{2013}10 endgame).",
                    ));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::dim_label("Rework Cost (Pearls):"))
                            .on_hover_text("Number of Perfectionist's Pearls required to rework this item");
                        let mut pearls = edited.rework_pearls as i32;
                        if ui.add(egui::DragValue::new(&mut pearls).range(0..=99)).changed() {
                            edited.rework_pearls = pearls as u16;
                            changed = true;
                        }
                        ui.add_space(14.0);
                        ui.label(theme::dim_label("Anvil Shape:"))
                            .on_hover_text("3D anvil silhouette & 2\u{d7}4 grid layout shown in the Fun-Size Forge");
                        pill(ui, &format!("{} (#{})", pattern_name(edited.pattern), edited.pattern), theme::INFO);
                        if crate::ui::widgets::btn(ui, "Choose Shape\u{2026}")
                            .on_hover_text("Open visual Anvil Shape picker with 2\u{d7}4 grid previews")
                            .clicked()
                        {
                            p.shape_picker_open = true;
                        }
                    });

                    ui.add_space(8.0);
                    paint_forge_grid(ui, &edited.bars);
                    ui.add_space(4.0);
                    ui.label(theme::faint_label(
                        "2\u{d7}4 Fun-Size Forge grid: green band = target sweet spot (Min\u{2013}Max) for +3 quality; right edge = Max limit before over-hammering.",
                    ));

                    ui.add_space(6.0);
                    egui::CollapsingHeader::new(
                        egui::RichText::new(format!("Advanced: Edit Forge Bars ({}), Anvil Shape & Menu Order", edited.bars.len()))
                            .size(11.5)
                            .color(theme::TEXT_DIM),
                    )
                    .id_salt(("rec_forge_adv", row))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(theme::dim_label("Anvil Shape ID:"))
                                .on_hover_text("Visual anvil template (0=Sword, 4=Greatsword, 6=Dagger, 9=Spear, 12=Shield, 14=Helmet)");
                            let mut pat = edited.pattern as i32;
                            if ui.add(egui::DragValue::new(&mut pat).range(0..=255)).changed() {
                                edited.pattern = pat as u8;
                                changed = true;
                            }
                            ui.add_space(12.0);
                            ui.label(theme::dim_label("Forge Menu Order:"))
                                .on_hover_text("Controls where this recipe appears when sorting inside the in-game Fun-Size Forge list");
                            let mut so = edited.sort_order as i32;
                            if ui.add(egui::DragValue::new(&mut so).range(0..=65535)).changed() {
                                edited.sort_order = so as u16;
                                changed = true;
                            }
                        });
                        ui.add_space(6.0);
                        let mut remove_b: Option<usize> = None;
                        let can_remove_bar = edited.bars.len() > 1;
                        for (bi, bar) in edited.bars.iter_mut().enumerate() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(theme::faint_label(format!("Bar {}", bi + 1)));
                                ui.label(theme::dim_label("Grid Slot (0\u{2013}7):"))
                                    .on_hover_text("Position on the 2\u{d7}4 anvil grid (left col: 0,2,4,6; right col: 1,3,5,7)");
                                let mut sl = bar.slot as i32;
                                if ui.add(egui::DragValue::new(&mut sl).range(0..=7)).changed() {
                                    bar.slot = sl as u8;
                                    changed = true;
                                }
                                ui.label(theme::dim_label("Max Length:"))
                                    .on_hover_text("Total bar capacity; hammering past this overflows the bar");
                                let mut mx = bar.max_val as i32;
                                if ui.add(egui::DragValue::new(&mut mx).range(10..=999)).changed() {
                                    bar.max_val = mx as u16;
                                    changed = true;
                                }
                                ui.label(theme::dim_label("Green Zone:"))
                                    .on_hover_text("Target range (Min\u{2013}Max) to hit for +3 Perfection");
                                let mut mn = bar.sweet_min as i32;
                                let mut sx = bar.sweet_max as i32;
                                if ui.add(egui::DragValue::new(&mut mn).range(0..=999)).changed() {
                                    bar.sweet_min = mn as u16;
                                    changed = true;
                                }
                                ui.label("\u{2013}");
                                if ui.add(egui::DragValue::new(&mut sx).range(0..=999)).changed() {
                                    bar.sweet_max = sx as u16;
                                    changed = true;
                                }
                                if can_remove_bar && crate::ui::widgets::btn_danger_small(ui, "Remove").clicked() {
                                    remove_b = Some(bi);
                                }
                            });
                        }
                        if let Some(rb) = remove_b {
                            edited.bars.remove(rb);
                            changed = true;
                        }
                        if edited.bars.len() < 8 {
                            ui.add_space(4.0);
                            if crate::ui::widgets::btn_small(ui, "+ Add Forge Bar").clicked() {
                                let next_slot = edited.bars.last().map(|b| b.slot.saturating_add(1).min(7)).unwrap_or(0);
                                edited.bars.push(ForgeBar {
                                    slot: next_slot,
                                    max_val: 44,
                                    sweet_min: 20,
                                    sweet_max: 36,
                                });
                                changed = true;
                            }
                        }
                    });
                });

                // 4. Quick-attach to a Recipe Book
                card(cols.next_left(), "Attach to a Recipe Book", |ui| {
                    if !p.books.is_empty() {
                        p.add_book_idx = p.add_book_idx.min(p.books.len() - 1);
                        let cur_bname = p.item_name(p.books[p.add_book_idx].book_item_id);
                        ui.horizontal_wrapped(|ui| {
                            egui::ComboBox::from_id_salt("rec_attach_book")
                                .selected_text(cur_bname)
                                .width(280.0)
                                .show_ui(ui, |ui| {
                                    for (bi, b) in p.books.iter().enumerate() {
                                        let lbl = p.item_name(b.book_item_id);
                                        ui.selectable_value(&mut p.add_book_idx, bi, lbl);
                                    }
                                });
                            let already = p.books[p.add_book_idx].recipes.contains(&(row as u16));
                            if ui
                                .add_enabled(!already, egui::Button::new("Add to Book"))
                                .clicked()
                            {
                                p.books[p.add_book_idx].recipes.push(row as u16);
                                p.status = format!(
                                    "Added the recipe to {}. Save to put it into the mod.",
                                    p.item_name(p.books[p.add_book_idx].book_item_id)
                                );
                                p.status_bad = false;
                            }
                            if already {
                                ui.label(theme::faint_label("(already in this book)"));
                            }
                        });
                    }
                });
                cols.finish(ui);
                ui.add_space(12.0);
            });

        // Visual Anvil Shape Selector modal
        if p.shape_picker_open {
            let mut open = true;
            let mut picked_shape: Option<&'static AnvilShape> = None;
            crate::ui::window::AppWindow::modal("recipes_anvil_shape", "Choose anvil shape")
                .size(680.0, 520.0)
                .fixed_height(520.0)
                .dismiss_outside(true)
                .show(ui.ctx(), &mut open, |ui| {
                    ui.label(theme::faint_label(
                        "Pick the 3D anvil shape & 2\u{d7}4 Fun-Size Forge grid layout. Selecting a shape automatically updates the recipe's active bar slots to match.",
                    ));
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .id_salt("anvil_shape_picker_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let cols = 3usize;
                            for chunk in ANVIL_SHAPES.chunks(cols) {
                                ui.columns(cols, |col_uis| {
                                    for (ci, shape) in chunk.iter().enumerate() {
                                        let ui = &mut col_uis[ci];
                                        let active = edited.pattern == shape.id;
                                        let fill = if active { theme::BG_SELECT } else { theme::BG_PANEL };
                                        let stroke = egui::Stroke::new(
                                            if active { 1.5 } else { 1.0 },
                                            if active { theme::ACCENT } else { theme::BORDER },
                                        );
                                        let resp = egui::Frame::new()
                                            .fill(fill)
                                            .stroke(stroke)
                                            .corner_radius(6.0)
                                            .inner_margin(egui::Margin::symmetric(8, 7))
                                            .show(ui, |ui| {
                                                ui.set_min_width(ui.available_width());
                                                ui.horizontal(|ui| {
                                                    paint_mini_shape(
                                                        ui,
                                                        shape.slots,
                                                        if active { theme::ACCENT } else { theme::INFO },
                                                    );
                                                    ui.add_space(6.0);
                                                    ui.vertical(|ui| {
                                                        ui.label(
                                                            egui::RichText::new(shape.name)
                                                                .strong()
                                                                .size(12.5)
                                                                .color(if active { theme::ACCENT } else { theme::TEXT }),
                                                        );
                                                        ui.label(theme::faint_label(format!(
                                                            "{} bar{} \u{b7} #{}",
                                                            shape.slots.len(),
                                                            if shape.slots.len() == 1 { "" } else { "s" },
                                                            shape.id
                                                        )));
                                                    });
                                                });
                                            })
                                            .response
                                            .interact(egui::Sense::click());
                                        if resp.clicked() {
                                            picked_shape = Some(shape);
                                        }
                                    }
                                });
                                ui.add_space(6.0);
                            }
                        });
                });
            if !open {
                p.shape_picker_open = false;
            }
            if let Some(shape) = picked_shape {
                edited.pattern = shape.id;
                sync_bars_to_shape(&mut edited.bars, shape.slots);
                changed = true;
                p.shape_picker_open = false;
            }
        }

        if changed {
            p.recipes[row] = edited;
        }
    });
}

fn show_books_tab(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let root = app.dirs.root.clone();
    let p = &mut app.panels.recipes;
    if p.selected_book >= p.books.len() && !p.books.is_empty() {
        p.selected_book = 0;
    }

    // Left sidebar: Recipe Books list
    let panel = egui::Panel::left("books_sidebar")
        .resizable(true)
        .default_size(300.0)
        .size_range(230.0..=440.0);
    BOOKS_DOCK.show(ui, panel, |ui| {
            BOOKS_DOCK.header(ui, |ui| {
                if ui
                    .add(theme::new_button("Book"))
                    .on_hover_text("Make another item a recipe book")
                    .clicked()
                {
                    p.new_book = Some(new::NewBook::default());
                }
            });
            ui.add_space(6.0);
            asset_chrome::search_bar(ui, &mut p.book_search, "Filter books or recipes\u{2026}");
            ui.add_space(4.0);
            ui.separator();

            let q = p.book_search.trim().to_lowercase();
            let mut filtered: Vec<usize> = Vec::new();
            for (bi, b) in p.books.iter().enumerate() {
                if !q.is_empty() {
                    let bname = p.item_name(b.book_item_id).to_lowercase();
                    let rec_hit = b.recipes.iter().any(|&rid| {
                        p.recipes
                            .get(rid as usize)
                            .is_some_and(|r| p.item_name(r.outputs[0].0).to_lowercase().contains(&q))
                    });
                    if !bname.contains(&q) && !rec_hit && !bi.to_string().contains(&q) {
                        continue;
                    }
                }
                filtered.push(bi);
            }
            ui.label(theme::faint_label(format!("{} of {} recipe books", filtered.len(), p.books.len())));
            ui.add_space(2.0);

            egui::ScrollArea::vertical()
                .id_salt("books_list_scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for bi in filtered {
                        let b = &p.books[bi];
                        let sel = p.selected_book == bi;
                        let dirty = p.orig_books.get(bi) != Some(b);
                        let bname = p.item_name(b.book_item_id);
                        let count = b.recipes.len();

                        let fill = if sel { theme::BG_SELECT } else { theme::BG_PANEL };
                        let stroke = if sel {
                            egui::Stroke::new(1.5, theme::ACCENT)
                        } else if dirty {
                            egui::Stroke::new(1.0, theme::ACCENT_DIM)
                        } else {
                            egui::Stroke::new(1.0, theme::BORDER)
                        };
                        let resp = egui::Frame::new()
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    loot_ui::paint_item_icon(ui, &root, b.book_item_id, 28.0);
                                    ui.add_space(4.0);
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.horizontal(|ui| {
                                            ui.add(egui::Label::new(egui::RichText::new(&bname).strong().size(12.5).color(theme::TEXT)).truncate());
                                            if dirty {
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    ui.label(egui::RichText::new("\u{25cf}").color(theme::ACCENT).size(10.0));
                                                });
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            pill(ui, &format!("{count} recipe{}", if count == 1 { "" } else { "s" }), theme::INFO);
                                        });
                                    });
                                });
                            })
                            .response
                            .interact(egui::Sense::click());
                        if resp.on_hover_text(format!("Book {bi} in the game's list")).clicked() {
                            p.selected_book = bi;
                        }
                    }
                });
        });

    // Main book detail editor
    egui::CentralPanel::default().show(ui, |ui| {
        let Some(cur) = p.books.get(p.selected_book).cloned() else {
            ui.centered_and_justified(|ui| {
                crate::ui::widgets::empty_state(ui, crate::ui::icons::Icon::Add, "No recipe book selected", "Pick a recipe book on the left, or click + New Book to make one.");
            });
            return;
        };
        let bi = p.selected_book;
        let bname = p.item_name(cur.book_item_id);

        // Hero header
        egui::Frame::new()
            .fill(theme::BG_RAISED)
            .stroke(egui::Stroke::new(1.0, theme::INFO.gamma_multiply(0.45)))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    loot_ui::paint_item_icon(ui, &root, cur.book_item_id, 38.0);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(&bname).strong().size(18.0).color(theme::TEXT));
                            ui.add_space(6.0);
                            pill(ui, &format!("{} recipe{}", cur.recipes.len(), if cur.recipes.len() == 1 { "" } else { "s" }), theme::OK);
                        });
                    });
                });
            });

        ui.add_space(10.0);

        let mut edited = cur.clone();
        let mut changed = false;
        let mut jump_recipe: Option<usize> = None;

        egui::ScrollArea::vertical()
            .id_salt("book_detail_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(880.0);

                // 1. Linked Item (categorized Item Picker Modal defaulting to Recipes)
                card(ui, "Book Item", |ui| {
                    let salt = format!("book_item_pick_{bi}");
                    if let Some(nid) = loot_ui::pick_item_button(ui, &root, &salt, edited.book_item_id, "Recipes") {
                        edited.book_item_id = nid;
                        changed = true;
                    }
                    ui.add_space(4.0);
                    ui.label(theme::faint_label("Pick the Recipe Book item from the item catalog (vanilla books are #2585\u{2013}#2689)."));
                });

                ui.add_space(10.0);

                // 2. Contained Recipes
                card(ui, &format!("Unlocked Recipes ({})", edited.recipes.len()), |ui| {
                    if edited.recipes.is_empty() {
                        ui.label(theme::faint_label("No recipes in this book yet \u{2014} click + Add Recipe below."));
                    } else {
                        let mut remove_pos: Option<usize> = None;
                        for (pos, &rid) in edited.recipes.iter().enumerate() {
                            let (out_item, rname, diff, ings_str) = if let Some(r) = p.recipes.get(rid as usize) {
                                let nm = p.item_name(r.outputs[0].0);
                                let ings = r
                                    .ingredients
                                    .iter()
                                    .map(|(iid, q)| format!("{q}\u{d7} {}", p.item_name(*iid)))
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                (r.outputs[0].0, nm, r.difficulty, ings)
                            } else {
                                (0xFFFF, format!("Recipe #{rid}"), 1, String::new())
                            };
                            egui::Frame::new()
                                .fill(theme::BG_RAISED)
                                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                .corner_radius(5.0)
                                .inner_margin(egui::Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        loot_ui::paint_item_icon(ui, &root, out_item, 28.0);
                                        ui.add_space(6.0);
                                        ui.vertical(|ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(egui::RichText::new(&rname).strong().size(12.5).color(theme::TEXT));
                                                pill(ui, &format!("Diff {diff}"), difficulty_color(diff));
                                            });
                                            if !ings_str.is_empty() {
                                                ui.label(theme::faint_label(ings_str));
                                            }
                                        });
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if crate::ui::widgets::btn_danger_small(ui, "Remove").clicked() {
                                                remove_pos = Some(pos);
                                            }
                                            if crate::ui::widgets::btn_small(ui, "Edit Recipe \u{2192}").clicked() {
                                                jump_recipe = Some(rid as usize);
                                            }
                                        });
                                    });
                                });
                            ui.add_space(4.0);
                        }
                        if let Some(rp) = remove_pos {
                            edited.recipes.remove(rp);
                            changed = true;
                        }
                    }

                    ui.add_space(8.0);
                    if ui
                        .add(egui::Button::new("+ Add Recipe\u{2026}"))
                        .on_hover_text("Browse all recipes with item icons and add to this book")
                        .clicked()
                    {
                        p.add_recipe_modal_open = true;
                    }
                });
                ui.add_space(12.0);
            });

        // Visual "Add Recipe to Book" modal
        if p.add_recipe_modal_open {
            let mut open = true;
            let mut to_add: Option<u16> = None;
            crate::ui::window::AppWindow::modal("recipes_add_recipe", "Add recipe")
                .subtitle(format!("to {bname}"))
                .size(660.0, 520.0)
                .fixed_height(520.0)
                .dismiss_outside(true)
                .show(ui.ctx(), &mut open, |ui| {
                    asset_chrome::search_bar(ui, &mut p.add_recipe_filter, "Search by item name, ingredient, or recipe #\u{2026}");
                    ui.add_space(6.0);
                    let fq = p.add_recipe_filter.trim().to_lowercase();
                    let matches: Vec<usize> = p
                        .recipes
                        .iter()
                        .enumerate()
                        .filter(|(idx, r)| {
                            if fq.is_empty() {
                                return true;
                            }
                            let nm = p.item_name(r.outputs[0].0).to_lowercase();
                            let ing = r.ingredients.iter().any(|(iid, _)| p.item_name(*iid).to_lowercase().contains(&fq));
                            nm.contains(&fq) || ing || idx.to_string().contains(&fq)
                        })
                        .map(|(i, _)| i)
                        .collect();
                    let cap = 120usize;
                    ui.label(theme::faint_label(if matches.len() > cap {
                        format!("Showing first {cap} of {} recipes \u{2014} type to filter.", matches.len())
                    } else {
                        format!("{} matching recipe(s)", matches.len())
                    }));
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("add_rec_modal_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            for idx in matches.into_iter().take(cap) {
                                let r = &p.recipes[idx];
                                let nm = p.item_name(r.outputs[0].0);
                                let already = edited.recipes.contains(&(idx as u16));
                                let ings = r
                                    .ingredients
                                    .iter()
                                    .map(|(iid, q)| format!("{q}\u{d7} {}", p.item_name(*iid)))
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                egui::Frame::new()
                                    .fill(theme::BG_PANEL)
                                    .stroke(egui::Stroke::new(1.0, if already { theme::OK.gamma_multiply(0.5) } else { theme::BORDER }))
                                    .corner_radius(5.0)
                                    .inner_margin(egui::Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            loot_ui::paint_item_icon(ui, &root, r.outputs[0].0, 28.0);
                                            ui.add_space(6.0);
                                            ui.vertical(|ui| {
                                                ui.horizontal(|ui| {
                                                            ui.label(egui::RichText::new(&nm).strong().size(12.5).color(theme::TEXT));
                                                    pill(ui, &format!("Diff {}", r.difficulty), difficulty_color(r.difficulty));
                                                });
                                                if !ings.is_empty() {
                                                    ui.label(theme::faint_label(ings));
                                                }
                                            });
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                if already {
                                                    pill(ui, "In Book", theme::OK);
                                                } else if ui.add(egui::Button::new("Add")).clicked() {
                                                    to_add = Some(idx as u16);
                                                }
                                            });
                                        });
                                    });
                            }
                        });
                });
            if !open {
                p.add_recipe_modal_open = false;
            }
            if let Some(rid) = to_add {
                edited.recipes.push(rid);
                changed = true;
            }
        }

        if changed {
            p.books[bi] = edited;
        }
        if let Some(rid) = jump_recipe {
            p.selected_recipe = rid;
            p.tab = SubTab::Recipes;
        }
    });
}
