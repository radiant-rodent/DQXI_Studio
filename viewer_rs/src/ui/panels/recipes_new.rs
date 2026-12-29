//! "+ New Recipe" and "+ New Book": what is made from what, and where the player learns it, before anything is added.

use super::*;
use crate::ui::widgets;
use crate::ui::window::AppWindow;

const NO_ITEM: u16 = 0xFFFF;
/// The game's own recipes have one to five.
const MOST: usize = 5;

pub(super) struct NewRecipe {
    pub item: u16,
    pub ingredients: Vec<(u16, u16)>,
    pub difficulty: u8,
    pub book: Option<usize>,
}

impl Default for NewRecipe {
    fn default() -> Self {
        Self { item: NO_ITEM, ingredients: vec![(NO_ITEM, 1)], difficulty: 1, book: None }
    }
}

pub(super) struct NewBook {
    pub item: u16,
}

impl Default for NewBook {
    fn default() -> Self {
        Self { item: NO_ITEM }
    }
}

impl RecipesPanel {
    pub(super) fn create_recipe(&mut self, n: &NewRecipe, made: [u16; 4]) {
        let id = self.recipes.len();
        self.recipes.push(RecipeRow {
            outputs: made.map(|i| (i, 2)),
            bars: vec![
                ForgeBar { slot: 0, max_val: 44, sweet_min: 20, sweet_max: 36 },
                ForgeBar { slot: 2, max_val: 46, sweet_min: 22, sweet_max: 38 },
                ForgeBar { slot: 4, max_val: 44, sweet_min: 20, sweet_max: 36 },
            ],
            ingredients: n.ingredients.iter().copied().filter(|i| i.0 != NO_ITEM).collect(),
            difficulty: n.difficulty,
            pattern: 0,
            special_flag: 255,
            rework_pearls: 2,
            sort_order: self.recipes.iter().map(|r| r.sort_order).max().unwrap_or(2200) + 1,
        });
        if let Some(book) = n.book.and_then(|b| self.books.get_mut(b)) {
            book.recipes.push(id as u16);
        }
        self.selected_recipe = id;
        self.recipe_filter = RecipeFilter::All;
        self.recipe_search.clear();
        self.status = format!("Added the recipe for {}. Save to put it into the mod.", self.item_name(n.item));
        self.status_bad = false;
    }

    pub(super) fn create_book(&mut self, item: u16) {
        self.selected_book = self.books.len();
        self.books.push(RecipeBookRow { book_item_id: item, recipes: Vec::new() });
        self.book_search.clear();
        self.status = format!("Added {}. Now add its recipes, then save.", self.item_name(item));
        self.status_bad = false;
    }

    pub(crate) fn shot_new(&mut self, book: bool) {
        self.tab = if book { SubTab::Books } else { SubTab::Recipes };
        if book {
            self.new_book = Some(NewBook::default());
        } else {
            self.new_recipe = Some(NewRecipe::default());
        }
    }
}

pub(super) fn recipe_window(p: &mut RecipesPanel, ctx: &egui::Context, root: &Path) {
    let Some(mut n) = p.new_recipe.take() else { return };
    let (mut open, mut create, mut cancel, mut show) = (true, false, false, None);
    AppWindow::modal("recipes_new", "Create new recipe").width(560.0).show(ctx, &mut open, |ui| {
        ui.label(theme::dim_label("Item to make"));
        ui.add_space(3.0);
        if let Some(id) = loot_ui::pick_item_button(ui, root, "new_recipe_item", n.item, "All") {
            n.item = id;
        }
        if let Some((i, r)) = p.recipes.iter().enumerate().find(|(_, r)| n.item != NO_ITEM && r.outputs[0].0 == n.item) {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let what = if r.is_craftable() { "There is a recipe for this item already." } else { "There is a recipe for this item already, but only for reworking it." };
                ui.label(egui::RichText::new(what).color(theme::WARN).size(12.0));
                if widgets::btn_small(ui, "Show it").on_hover_text("Closes this window and opens that recipe").clicked() {
                    show = Some(i);
                }
            });
        }
        ui.add_space(12.0);
        ui.label(theme::dim_label("Ingredients"));
        ui.add_space(3.0);
        let mut gone = None;
        let several = n.ingredients.len() > 1;
        for (i, (item, count)) in n.ingredients.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(count).range(1..=99).suffix("\u{d7}")).on_hover_text("How many are needed");
                let w = ui.available_width() - if several { 84.0 } else { 0.0 };
                ui.allocate_ui_with_layout(egui::vec2(w, 44.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    if let Some(id) = loot_ui::pick_item_button(ui, root, &format!("new_recipe_from_{i}"), *item, "Materials") {
                        *item = id;
                    }
                });
                if several && widgets::btn_danger_small(ui, "Remove").clicked() {
                    gone = Some(i);
                }
            });
            ui.add_space(3.0);
        }
        if let Some(i) = gone {
            n.ingredients.remove(i);
        }
        if n.ingredients.len() < MOST && widgets::btn_small(ui, "+ Add ingredient").clicked() {
            n.ingredients.push((NO_ITEM, 1));
        }
        ui.add_space(12.0);
        egui::Grid::new("new_recipe_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label(theme::dim_label("Difficulty")).on_hover_text("1 is the easiest to forge, 10 the hardest");
            ui.add(egui::Slider::new(&mut n.difficulty, 1..=10));
            ui.end_row();
            ui.label(theme::dim_label("Learned from")).on_hover_text("The recipe book that teaches it");
            let name = |b: Option<usize>| b.and_then(|b| p.books.get(b)).map_or("No book yet".to_string(), |b| p.item_name(b.book_item_id));
            egui::ComboBox::from_id_salt("new_recipe_book").selected_text(name(n.book)).width(280.0).height(320.0).show_ui(ui, |ui| {
                for b in std::iter::once(None).chain((0..p.books.len()).map(Some)) {
                    ui.selectable_value(&mut n.book, b, name(b));
                }
            });
            ui.end_row();
        });
        if n.book.is_none() {
            ui.label(theme::faint_label("The player learns recipes from recipe books. You can put it into one later as well."));
        }
        ui.add_space(12.0);
        let missing = if n.item == NO_ITEM {
            Some("Choose the item to make first")
        } else if n.ingredients.iter().all(|i| i.0 == NO_ITEM) {
            Some("Choose at least one ingredient first")
        } else {
            None
        };
        widgets::button_row(ui, |ui| {
            let r = ui.add_enabled(missing.is_none(), theme::filled_button("Create recipe", theme::ACCENT));
            create = r.on_disabled_hover_text(missing.unwrap_or_default()).clicked();
            cancel = widgets::btn(ui, "Cancel").clicked();
            if let Some(m) = missing {
                ui.label(theme::faint_label(m));
            }
        });
    });
    if create {
        p.create_recipe(&n, loot_ui::with_upgrades(root, n.item));
    } else if let Some(i) = show {
        p.selected_recipe = i;
        p.recipe_filter = RecipeFilter::All;
        p.recipe_search.clear();
    } else if open && !cancel {
        p.new_recipe = Some(n);
    }
}

pub(super) fn book_window(p: &mut RecipesPanel, ctx: &egui::Context, root: &Path) {
    let Some(mut n) = p.new_book.take() else { return };
    let (mut open, mut create, mut cancel) = (true, false, false);
    AppWindow::modal("recipes_new_book", "Create new recipe book").width(500.0).show(ctx, &mut open, |ui| {
        ui.label(theme::dim_label("Item that is the book"));
        ui.add_space(3.0);
        if let Some(id) = loot_ui::pick_item_button(ui, root, "new_book_item", n.item, "Recipes") {
            n.item = id;
        }
        ui.add_space(4.0);
        ui.label(theme::faint_label("The player learns the recipes on getting this item. You add the recipes on the next page."));
        let taken = p.books.iter().any(|b| b.book_item_id == n.item);
        if taken {
            ui.label(egui::RichText::new("This item is a recipe book already. Choose another one.").color(theme::WARN).size(12.0));
        }
        ui.add_space(12.0);
        widgets::button_row(ui, |ui| {
            create = ui.add_enabled(n.item != NO_ITEM && !taken, theme::filled_button("Create book", theme::ACCENT)).on_disabled_hover_text("Choose an item that is no recipe book yet").clicked();
            cancel = widgets::btn(ui, "Cancel").clicked();
        });
    });
    if create {
        p.create_book(n.item);
    } else if open && !cancel {
        p.new_book = Some(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_recipe_is_what_was_chosen() {
        let mut p = RecipesPanel::default();
        p.books = vec![RecipeBookRow { book_item_id: 9, recipes: vec![] }];
        p.create_recipe(&NewRecipe { item: 100, ingredients: vec![(50, 2), (NO_ITEM, 1), (51, 1)], difficulty: 4, book: Some(0) }, [100, 101, 102, 103]);
        p.create_recipe(&NewRecipe { item: 200, ingredients: vec![(50, 1)], difficulty: 1, book: None }, [200; 4]);
        assert_eq!(p.recipes[1].outputs, [(200, 2); 4]);
        let r = &p.recipes[0];
        assert_eq!(r.outputs, [(100, 2), (101, 2), (102, 2), (103, 2)]);
        assert_eq!((r.ingredients.clone(), r.difficulty), (vec![(50, 2), (51, 1)], 4));
        assert_eq!(p.books[0].recipes, [0]);
        assert_eq!((p.recipes.len(), p.selected_recipe), (2, 1));
        p.create_book(12);
        assert_eq!((p.books[1].book_item_id, p.books[1].recipes.len(), p.selected_book), (12, 0, 1));
    }
}
