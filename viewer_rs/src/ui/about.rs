//! Help menu windows: "Search for updates" and "About and credits".

use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::widgets;
use crate::ui::window::AppWindow;
use crate::{updates, workspace};

pub fn show(app: &mut ViewerApp, ctx: &egui::Context) {
    updates_window(app, ctx);
    about_window(app, ctx);
}

fn updates_window(app: &mut ViewerApp, ctx: &egui::Context) {
    if !app.updates.open {
        return;
    }
    let unsaved = app.unsaved().len();
    let u = &mut app.updates;
    let new = u.offered().cloned();
    let title = if new.is_some() { "A new version is available" } else { "Updates" };
    let (mut open, mut later, mut restart) = (true, false, false);
    AppWindow::modal("updates", title).width(560.0).show(ctx, &mut open, |ui| {
        if let Some(m) = u.message() {
            ui.label(egui::RichText::new(m).color(theme::TEXT));
            ui.label(theme::dim_label(format!("DQXI Studio {}", updates::VERSION)));
        }
        if let Some(r) = &new {
            let kind = if r.prerelease { "  (prerelease: may be unstable)" } else { "" };
            ui.label(egui::RichText::new(format!("DQXI Studio {}{kind}", r.tag.trim_start_matches('v'))).color(theme::TEXT).size(15.0).strong());
            ui.label(theme::dim_label(format!("You have {}. Your projects and edits stay as they are.", updates::VERSION)));
            ui.add_space(8.0);
            egui::Frame::new().fill(theme::BG_INPUT).corner_radius(4.0).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().id_salt("changelog").max_height(280.0).auto_shrink([false, true]).show(ui, |ui| {
                    let list = u.changes();
                    for c in &list {
                        if list.len() > 1 {
                            ui.label(egui::RichText::new(&c.name).color(theme::ACCENT).strong());
                        }
                        notes(ui, &c.notes);
                        ui.add_space(8.0);
                    }
                });
            });
            ui.add_space(10.0);
            if let Some(e) = u.failed() {
                ui.label(egui::RichText::new(format!("The update did not work: {e}")).color(theme::ERR));
            }
            if let Some((n, total)) = u.progress() {
                let f = n as f32 / total.max(1) as f32;
                ui.add(egui::ProgressBar::new(f).text(format!("{} / {} MB", n >> 20, total >> 20)));
            }
            if u.ready() && unsaved > 0 {
                ui.label(theme::dim_label(format!("Save or close {unsaved} unsaved document(s) first.")));
            }
            ui.horizontal(|ui| {
                let own = workspace::STANDALONE && r.asset(".exe").is_some();
                if u.ready() {
                    restart = ui.add_enabled(unsaved == 0, theme::filled_button("Restart with the new version", theme::ACCENT)).clicked();
                } else if own {
                    if ui.add_enabled(u.progress().is_none(), theme::filled_button("Update now", theme::ACCENT)).clicked() {
                        u.start_download();
                    }
                } else {
                    if ui.add(theme::filled_button("Open the download page", theme::ACCENT)).clicked() {
                        widgets::open_in_browser(&r.page);
                    }
                    ui.label(theme::dim_label("or update your clone with git pull"));
                }
                later = widgets::btn(ui, "Later").on_hover_text("Not shown again for this version. Help \u{2192} Search for updates brings it back").clicked();
            });
        }
        ui.add_space(8.0);
        ui.separator();
        let mut changed = ui.checkbox(&mut u.settings.auto, "Look for updates when DQXI Studio starts").changed();
        changed |= ui.checkbox(&mut u.settings.prereleases, "Also offer prereleases (newest features, may be unstable)").changed();
        if changed {
            u.save();
        }
    });
    if later || !open {
        app.updates.dismiss();
    }
    if restart && let Err(e) = app.updates.install().and_then(|()| super::choose_folder::restart(ctx)) {
        app.status = format!("update failed: {e}");
    }
}

/// Release notes: headings, lists and plain text; links and emphasis marks are dropped.
fn notes(ui: &mut egui::Ui, text: &str) {
    for line in text.lines() {
        let line = plain(line);
        let t = line.trim();
        if t.is_empty() {
            ui.add_space(4.0);
        } else if t.starts_with('#') {
            ui.label(egui::RichText::new(t.trim_start_matches('#').trim()).color(theme::TEXT).strong());
        } else if let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            ui.horizontal_top(|ui| {
                ui.add_space(8.0 + (line.len() - line.trim_start().len()) as f32 * 4.0);
                ui.label(egui::RichText::new("\u{2022}").color(theme::ACCENT));
                ui.add(egui::Label::new(egui::RichText::new(item).color(theme::TEXT_DIM)).wrap());
            });
        } else {
            ui.label(egui::RichText::new(t).color(theme::TEXT_DIM));
        }
    }
}

/// `**bold**`, `` `code` `` and `[text](url)` as plain text.
fn plain(line: &str) -> String {
    let mut s = line.replace("**", "").replace('`', "");
    while let Some(m) = s.find("](") {
        let (Some(a), Some(b)) = (s[..m].rfind('['), s[m..].find(')')) else { break };
        s = format!("{}{}{}", &s[..a], &s[a + 1..m], &s[m + b + 1..]);
    }
    s
}

fn about_window(app: &mut ViewerApp, ctx: &egui::Context) {
    if !app.about_open {
        return;
    }
    let mut open = true;
    let link = |ui: &mut egui::Ui, text: &str, url: &str| {
        if ui.link(text).on_hover_text(url).clicked() {
            widgets::open_in_browser(url);
        }
    };
    let head = |ui: &mut egui::Ui, text: &str| {
        ui.add_space(12.0);
        ui.label(egui::RichText::new(text).color(theme::TEXT).size(14.0).strong());
    };
    AppWindow::modal("about", "About DQXI Studio").width(560.0).dismiss_outside(true).show(ctx, &mut open, |ui| {
        ui.label(egui::RichText::new(format!("DQXI Studio {}", updates::VERSION)).color(theme::TEXT).size(18.0).strong());
        ui.label(theme::dim_label("By radiant-rodent. A fan project, not affiliated with Square Enix or Nintendo. No game data is included."));
        link(ui, "Project page and guides", updates::PAGE);
        ui.label(theme::faint_label(format!("Project folder: {}", app.dirs.root.display())));

        head(ui, "World Tree Translation  \u{00B7}  human-made English translation");
        ui.label(theme::dim_label(format!(
            "Translated by people, without AI, by the World Tree Translation team: {}. DQXI Studio is not affiliated with them. \
             Their patch is downloaded from their own page and stays their work: credit them when you share a mod built on it, \
             and report translation mistakes to them.",
            dqxi_formats::wtt::TEAM
        )));
        link(ui, "World Tree Translation on GitHub", dqxi_formats::wtt::PAGE);

        head(ui, "AI-assisted English  \u{00B7}  mostly AI-assisted English translation");
        ui.label(theme::dim_label("By radiant-rodent, mostly translated with AI help. A separate project from World Tree Translation."));
        link(ui, "DQ XI 3DS translation tool on GitHub", "https://github.com/radiant-rodent/dq-xi-3ds-translation-tool");

        head(ui, "Built with");
        link(ui, "SPICA by gdkchan (3DS model formats; ported to Rust here)", "https://github.com/gdkchan/SPICA");
        link(ui, "LayerPatches (the World Tree patch format)", "https://github.com/World-Tree-Translation/LayerPatches");
        link(ui, "Azahar (the emulator used for playtests)", "https://github.com/azahar-emu/azahar");
        link(ui, "egui (the user interface)", "https://github.com/emilk/egui");
    });
    app.about_open = open;
}

#[cfg(test)]
mod tests {
    #[test]
    fn notes_lose_their_markup() {
        assert_eq!(super::plain("- **New** `x` see [the guide](https://a/b) and [c](d)"), "- New x see the guide and c");
    }
}
