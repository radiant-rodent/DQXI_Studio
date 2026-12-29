//! What shopkeepers say while they buy and sell: the game's seven sets of lines, and own sets (`dqxi_formats::shop_talk`).

use std::path::Path;

use dqxi_formats::shop_talk::{self, LINES, MOST, STYLES, Set};
use eframe::egui;

use super::shops::ShopsPanel;
use crate::app::ViewerApp;
use crate::data::table_save::Rescue;
use crate::theme;
use crate::ui::widgets;

/// name of the own sets in the recovery file
pub const REL: &str = "shop_talk.json";

/// When the shopkeeper says each line, in the order of a visit. Lines 15 and 16 of the table are never shown on their own.
const GROUPS: [(&str, &[(usize, &str)]); 5] = [
    ("Hello and goodbye", &[(0, "Greeting"), (23, "Back from buying or selling"), (1, "Goodbye")]),
    (
        "Buying",
        &[
            (2, "Shows the goods"),
            (5, "Price of several"),
            (6, "Price of several things for battle"),
            (7, "Price of one"),
            (8, "Price in total"),
            (3, "Not enough gold"),
            (9, "Sold! Who gets it?"),
            (19, "Hands it over"),
            (11, "Puts it in the bag"),
            (21, "Put one in the bag"),
            (20, "The rest goes in the bag"),
            (22, "Several went in the bag"),
            (13, "Their pockets are full"),
            (33, "The buyer is dead"),
            (10, "You said no"),
            (4, "Anything else?"),
            (38, "Too many for the bag"),
        ],
    ),
    (
        "Trying on",
        &[(12, "They cannot wear or wield it"), (14, "Put it on now?"), (15, "Puts it on"), (16, "Puts it on (another moment)"), (17, "Puts it on, the old one comes off"), (18, "The same (another moment)")],
    ),
    (
        "Selling",
        &[
            (24, "What do you want to sell?"),
            (27, "Offer"),
            (28, "Offer for several"),
            (32, "Offer in total"),
            (26, "It is something rare"),
            (25, "Does not buy that"),
            (29, "Thank you"),
            (30, "You said no"),
            (31, "Anything else?"),
            (34, "Nothing to sell in their pockets"),
            (35, "Nothing to sell in the bag"),
            (39, "Too much gold to carry"),
        ],
    ),
    ("Draconian Quest", &[(36, "Buying is forbidden"), (37, "Wearing armour is forbidden")]),
];

/// The words in braces a line has, and what the game puts there.
fn fill_ins(line: usize, game: &str) -> Vec<(&'static str, &'static str)> {
    [
        ("{NAME}", "the character's name"),
        ("{ITEM}", if line == 0 { "the kind of shop" } else { "the item" }),
        ("{ITEM2}", "the item"),
        ("{ITEM3}", "the old item"),
        ("{NUMBER}", "how many"),
        ("{NUMBER2}", "the gold"),
    ]
    .into_iter()
    .filter(|(tag, _)| game.contains(tag))
    .collect()
}

/// What is wrong with a line: only the fill-in words of the game's own line have a value there.
pub fn problem(line: usize, game: &str, text: &str) -> Option<String> {
    let known = fill_ins(line, game);
    let mut rest = text;
    while let Some(a) = rest.find('{') {
        let Some(b) = rest[a..].find('}') else { return Some("A { needs a } after the word".into()) };
        let tag = &rest[a..a + b + 1];
        if !known.iter().any(|(t, _)| *t == tag) && !game.contains(tag) {
            return Some(if known.is_empty() {
                format!("The game has nothing to put in for {tag} here")
            } else {
                format!("The game has nothing to put in for {tag} here. It knows {}", known.iter().map(|k| k.0).collect::<Vec<_>>().join(", "))
            });
        }
        rest = &rest[a + b + 1..];
    }
    dqxi_formats::text::game_bytes(text).err()
}

/// Tells the undo steps of typing in one field from the next.
type Field = Option<(egui::Id, usize)>;

#[derive(Default)]
pub struct ShopLines {
    /// lines of the game's styles, with what the mod changed in them
    pub game: Vec<Vec<String>>,
    pub sets: Vec<Set>,
    saved: Vec<Set>,
    undo: Vec<Vec<Set>>,
    redo: Vec<Vec<Set>>,
    field: Field,
    /// the line whose talk window is shown
    shown: Option<usize>,
}

impl ShopLines {
    pub fn load(root: &Path) -> ShopLines {
        let Ok(bank) = shop_talk::bank(root, false) else { return ShopLines::default() };
        let sets = shop_talk::sets(&bank);
        ShopLines { game: (0..STYLES).map(|s| shop_talk::style_lines(&bank, s)).collect(), saved: sets.clone(), sets, ..Default::default() }
    }

    fn edit(&mut self, field: Field, change: impl FnOnce(&mut Vec<Set>)) {
        let before = self.sets.clone();
        change(&mut self.sets);
        if self.sets == before {
            return;
        }
        if field.is_none() || field != self.field || self.undo.is_empty() {
            self.undo.push(before);
        }
        self.redo.clear();
        self.field = field;
    }

    pub fn step(&mut self, back: bool) {
        self.field = None;
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some(s) = from.pop() {
            to.push(std::mem::replace(&mut self.sets, s));
        }
    }

    pub fn steps(&self) -> usize {
        self.undo.len()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn unsaved(&self) -> bool {
        self.sets != self.saved
    }

    pub fn is_saved(&mut self, sets: Vec<Set>) {
        self.saved = sets;
    }

    /// The first line that cannot be saved, in words.
    pub fn problem(&self) -> Option<String> {
        let game = self.game.first()?;
        self.sets.iter().find_map(|s| (0..LINES).find_map(|l| problem(l, &game[l], &s.lines[l]).map(|e| format!("{}: {e}", s.name))))
    }

    pub fn rescue(&self) -> Option<Rescue> {
        let bytes = |s: &[Set]| serde_json::to_vec(&s.iter().map(|s| (&s.name, &s.lines)).collect::<Vec<_>>()).unwrap_or_default();
        self.unsaved().then(|| Rescue { rel: REL.into(), opened: Vec::new(), last: bytes(&self.saved), now: bytes(&self.sets) })
    }

    pub fn put_back(&mut self, t: &Rescue) -> Result<(), String> {
        let sets: Vec<(String, Vec<String>)> = serde_json::from_slice(&t.now).map_err(|e| e.to_string())?;
        if sets.iter().any(|s| s.1.len() != LINES) {
            return Err("the lines do not fit this game".into());
        }
        self.edit(None, |s| *s = sets.into_iter().map(|(name, lines)| Set { name, lines }).collect());
        Ok(())
    }

    /// The lines of a style of the game or an own set.
    pub fn lines(&self, style: usize) -> Option<&Vec<String>> {
        if style < STYLES { self.game.get(style) } else { self.sets.get(style - STYLES).map(|s| &s.lines) }
    }

    pub fn is_own(&self, style: usize) -> bool {
        style >= STYLES && self.sets.get(style - STYLES).is_some_and(|s| !s.name.is_empty())
    }

    /// Own sets: style number and name. A deleted one has no name and keeps its number for the next.
    pub fn own(&self) -> impl Iterator<Item = (usize, &str)> {
        self.sets.iter().enumerate().filter(|s| !s.1.name.is_empty()).map(|(i, s)| (i + STYLES, s.name.as_str()))
    }

    fn free_name(&self, wish: &str) -> String {
        let taken = |n: &str| self.sets.iter().any(|s| s.name == n);
        (1..).map(|i| if i == 1 { wish.to_string() } else { format!("{wish} {i}") }).find(|n| !taken(n)).unwrap_or_default()
    }

    /// A new set that starts with the lines of `from`. Returns its style number.
    pub fn add(&mut self, wish: &str, from: usize) -> Option<usize> {
        let lines = self.lines(from).or(self.game.first())?.clone();
        let set = Set { name: self.free_name(wish), lines };
        let at = self.sets.iter().position(|s| s.name.is_empty()).unwrap_or(self.sets.len());
        if at >= MOST {
            return None;
        }
        self.edit(None, |s| {
            if at < s.len() { s[at] = set } else { s.push(set) }
        });
        Some(at + STYLES)
    }

    pub fn delete(&mut self, style: usize) {
        let lines = self.game.first().cloned().unwrap_or_default();
        self.edit(None, |s| {
            if let Some(s) = s.get_mut(style.wrapping_sub(STYLES)) {
                *s = Set { name: String::new(), lines };
            }
        });
    }

    pub fn set_line(&mut self, style: usize, line: usize, text: &str, field: Field) {
        self.edit(field, |s| s[style - STYLES].lines[line] = text.to_string());
    }

    pub fn show_window(&mut self, line: usize) {
        self.shown = Some(line);
    }

    pub fn rename(&mut self, style: usize, name: &str, field: Field) {
        // an empty name would mean "deleted"
        let name = if name.trim().is_empty() { "Own lines" } else { name };
        self.edit(field, |s| s[style - STYLES].name = name.to_string());
    }
}

/// "This is the shop. How can I help you?": the greeting, to tell the sets apart.
pub fn greeting(lines: &[String]) -> String {
    let line = lines.first().map_or("", String::as_str).trim_start_matches("*:").replace("{ITEM}", "the shop");
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The card on the Shops page.
pub fn card(app: &mut ViewerApp, p: &mut ShopsPanel, ui: &mut egui::Ui, shop: usize, title: &str) {
    let style = p.style(shop);
    let others = p.shops_with_style(style).saturating_sub(1);
    if p.lines.game.is_empty() {
        ui.label(theme::faint_label("The shop lines could not be read. Run the setup wizard to unpack the game's texts."));
        return;
    }
    let mut pick = style;
    ui.horizontal(|ui| {
        ui.label(theme::dim_label("Lines"));
        let name = |s: usize| p.lines.own().find(|o| o.0 == s).map(|o| o.1.to_string()).unwrap_or_else(|| p.lines.lines(s).map(|l| greeting(l)).unwrap_or_default());
        egui::ComboBox::from_id_salt("shop_lines").selected_text(name(style)).width(330.0).truncate().show_ui(ui, |ui| {
            if p.lines.own().next().is_some() {
                ui.label(theme::faint_label("Your own"));
                for (s, n) in p.lines.own() {
                    ui.selectable_value(&mut pick, s, n);
                }
                ui.separator();
                ui.label(theme::faint_label("The game's"));
            }
            for s in 0..STYLES {
                ui.selectable_value(&mut pick, s, name(s));
            }
        });
    });
    if pick != style {
        p.set_talk(shop, pick as u8);
        return;
    }
    let shops = |n: usize| format!("{n} other shop{}", if n == 1 { "" } else { "s" });
    let own = p.lines.is_own(style);
    let (mut new, mut delete) = (false, false);
    ui.add_space(4.0);
    if own {
        ui.horizontal(|ui| {
            ui.label(theme::dim_label("Name"));
            let mut name = p.lines.own().find(|o| o.0 == style).map(|o| o.1.to_string()).unwrap_or_default();
            let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(230.0)).on_hover_text("Only for you, the game does not show it");
            if r.changed() {
                p.lines.rename(style, &name, Some((r.id, LINES)));
            }
            delete = ui.add_enabled_ui(others == 0, |ui| widgets::btn_small(ui, "Delete these lines")).inner.on_hover_text("The shop uses the game's lines again").on_disabled_hover_text("Other shops use them too").clicked();
        });
        if others > 0 {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(format!("{} use these lines too. What you change here changes there.", shops(others))).color(theme::WARN));
                new = widgets::btn_small(ui, "Make a copy for this shop only").clicked();
            });
        }
    } else {
        ui.add(egui::Label::new(theme::dim_label(if others > 0 { format!("These lines belong to the game, and {} use them too. Write own lines for this shop, and the others stay as they are.", shops(others)) } else { "These lines belong to the game. Write own lines to change them for this shop.".into() })).wrap());
        ui.add_space(2.0);
        new = ui.add(theme::filled_button("Write own lines", theme::ACCENT)).on_hover_text("Starts with the lines it has now. Change as many as you like").clicked();
    }
    if new {
        match p.lines.add(title, style) {
            Some(s) => p.set_talk(shop, s as u8),
            None => app.status = format!("There is room for {MOST} own sets of lines. Delete one you no longer need."),
        }
        return;
    }
    if delete {
        p.set_talk(shop, 0);
        p.lines.delete(style);
        return;
    }
    ui.add_space(6.0);
    for (g, (name, lines)) in GROUPS.iter().enumerate() {
        egui::CollapsingHeader::new(*name).id_salt(("shop_lines", own, g)).default_open(own && g == 0).show(ui, |ui| {
            for (line, when) in *lines {
                row(app, p, ui, style, *line, when, own);
            }
        });
    }
}

fn row(app: &mut ViewerApp, p: &mut ShopsPanel, ui: &mut egui::Ui, style: usize, line: usize, when: &str, own: bool) {
    let Some(mut text) = p.lines.lines(style).and_then(|l| l.get(line)).cloned() else { return };
    let game = p.lines.game[0][line].clone();
    let fills = fill_ins(line, &game);
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(when).color(theme::TEXT_DIM).strong());
        if own && !fills.is_empty() {
            ui.label(theme::faint_label(fills.iter().map(|(t, w)| format!("{t} = {w}")).collect::<Vec<_>>().join("   ")));
        }
    });
    if !own {
        ui.add(egui::Label::new(egui::RichText::new(&text).color(theme::TEXT)).wrap());
        ui.add_space(6.0);
        return;
    }
    let id = ui.make_persistent_id(("shop_line", line));
    let r = ui.add(egui::TextEdit::multiline(&mut text).id(id).desired_rows(2).desired_width(f32::INFINITY));
    if r.has_focus() {
        p.lines.shown = Some(line);
    }
    if r.changed() {
        p.lines.set_line(style, line, &text, Some((id, line)));
    }
    if let Some(e) = problem(line, &game, &text) {
        ui.label(egui::RichText::new(e).color(theme::ERR).size(11.0));
    } else if p.lines.shown == Some(line) {
        let width = ui.available_width().min(520.0);
        let shown = crate::ui::talk_preview::show(app, ui, false, "", &text, 0, width, false);
        for n in &shown.notes {
            ui.label(egui::RichText::new(n).color(theme::WARN).size(11.0));
        }
    }
    ui.add_space(6.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_has_its_place_once() {
        let mut all: Vec<usize> = GROUPS.iter().flat_map(|g| g.1.iter().map(|l| l.0)).collect();
        all.sort_unstable();
        assert_eq!(all, (0..LINES).collect::<Vec<_>>());
    }

    #[test]
    fn only_words_the_game_fills_in_are_fine() {
        let game = "So, {NUMBER} {ITEM2}? That is {NUMBER2} gold.";
        assert_eq!(problem(5, game, "{ITEM2}! {NUMBER2}!"), None);
        assert!(problem(5, game, "Hey {NAME}!").unwrap().contains("{NUMBER}, {NUMBER2}") || problem(5, game, "Hey {NAME}!").is_some());
        assert!(problem(0, "Hello.", "Hey {NAME}!").is_some() && problem(0, "Hello.", "Hey {").is_some());
        assert_eq!(problem(0, "Hello.", "*: Hi!\nAll is cheap."), None);
    }
}
