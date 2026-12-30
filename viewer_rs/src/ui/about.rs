//! Help menu windows: "Search for updates" and "About and credits".

use dqxi_formats::paths::Shown;
use eframe::egui;

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::widgets;
use crate::ui::window::AppWindow;
use crate::{updates, workspace};

pub fn show(app: &mut ViewerApp, ctx: &egui::Context) {
    updates_window(app, ctx);
    if !app.updates.open {
        patch_window(app, ctx);
        report_window(app, ctx);
    }
    about_window(app, ctx);
}

fn updates_window(app: &mut ViewerApp, ctx: &egui::Context) {
    if !app.updates.open {
        return;
    }
    let unsaved = app.unsaved().len();
    let patches: Vec<_> = app.versions.list.iter().filter(|v| v.installed && v.online).cloned().collect();
    let mut patch = None;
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
                        // behind the line: how to download it, which the app does itself
                        notes(ui, c.notes.split("\n---").next().unwrap_or_default());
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
                if widgets::btn(ui, "Changelog on GitHub").on_hover_text("What changed in every version, in your browser").clicked() {
                    widgets::open_in_browser(&updates::changelog_url());
                }
            });
        }
        if !patches.is_empty() && new.is_none() {
            ui.add_space(8.0);
            ui.separator();
            for v in &patches {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&v.label).color(theme::TEXT));
                    match v.newer.as_ref().filter(|t| !t.is_empty()) {
                        Some(t) => {
                            if widgets::btn(ui, &format!("Update to {t}\u{2026}")).clicked() {
                                patch = Some(v.name.clone());
                            }
                        }
                        None if u.looking() => _ = ui.label(theme::dim_label("Looking for updates\u{2026}")),
                        None => _ = ui.label(theme::dim_label(format!("{} is the newest version", v.have))),
                    }
                });
            }
        }
        ui.add_space(8.0);
        ui.separator();
        let mut changed = ui.checkbox(&mut u.settings.auto, "Look for updates when DQXI Studio starts").changed();
        changed |= ui.checkbox(&mut u.settings.prereleases, "Also offer prereleases (newest features, may be unstable)").changed();
        if changed {
            u.save();
        }
    });
    if later || !open || patch.is_some() {
        app.updates.dismiss();
    }
    if patch.is_some() {
        app.updates.patch = patch;
    }
    if restart && let Err(e) = app.updates.install().and_then(|()| super::choose_folder::restart(ctx)) {
        app.status = format!("update failed: {e}");
    }
}

/// "World Tree Translation v1.2 is available": what is new, and the update with one click.
fn patch_window(app: &mut ViewerApp, ctx: &egui::Context) {
    let Some(v) = app.updates.patch.as_ref().and_then(|n| app.versions.list.iter().find(|v| &v.name == n)).cloned() else { return };
    let Some(tag) = v.newer.clone().filter(|t| !t.is_empty()) else {
        app.updates.patch = None;
        return;
    };
    let known = dqxi_formats::online::known(&app.dirs.root, &v.name).unwrap_or_default();
    let unsaved = app.unsaved().len();
    let (mut open, mut later, mut go) = (true, false, false);
    AppWindow::modal("patch_update", "A new translation version is available").width(560.0).show(ctx, &mut open, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("{} {tag}", v.label)).color(theme::TEXT).size(15.0).strong());
            if let Some(kind) = dqxi_formats::game_version::made_by(&v.name) {
                ui.label(egui::RichText::new(kind).size(11.0).color(if v.name == dqxi_formats::wtt::NAME { theme::OK } else { theme::ACCENT }));
            }
        });
        if !v.have.is_empty() {
            ui.label(theme::dim_label(format!("You have {}.", v.have)));
        }
        ui.add_space(8.0);
        egui::Frame::new().fill(theme::BG_INPUT).corner_radius(4.0).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("patch_notes").max_height(280.0).auto_shrink([false, true]).show(ui, |ui| {
                for r in known.since(&v.have) {
                    notes(ui, &r.notes);
                    ui.add_space(8.0);
                }
            });
        });
        ui.add_space(8.0);
        ui.label(theme::dim_label(
            "Your edits are carried over. If you and the new version changed the same text or value, yours stays and you get a list. \
             The files from before are kept.",
        ));
        if unsaved > 0 {
            ui.label(egui::RichText::new(format!("Save or close {unsaved} unsaved document(s) first.")).color(theme::WARN));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            go = ui.add_enabled(unsaved == 0 && !app.version_job.running(), theme::filled_button("Update now", theme::ACCENT)).on_hover_text("Takes a few minutes").clicked();
            later = widgets::btn(ui, "Later").on_hover_text("Not shown again for this version. The game menu keeps the update").clicked();
            if ui.link("Release page").on_hover_text(&known.release.page).clicked() {
                widgets::open_in_browser(&known.release.page);
            }
        });
    });
    if go {
        app.updates.patch = None;
        app.import_version(&v.name, None);
    } else if later || !open {
        app.updates.dismiss_patch(&v.name, &tag);
    }
}

/// After a patch update: where the user and the new patch changed the same thing, and files changed by hand.
fn report_window(app: &mut ViewerApp, ctx: &egui::Context) {
    if app.version_job.running() || app.version_progress.is_some() {
        return;
    }
    let Some(v) = app.patch_report.as_ref().and_then(|n| app.versions.list.iter().find(|v| &v.name == n)).cloned() else { return };
    let Some(r) = v.report else { return };
    let root = app.dirs.root.clone();
    let (mut open, mut done) = (true, false);
    AppWindow::modal("patch_report", "Your edits after the update").width(620.0).show(ctx, &mut open, |ui| {
        ui.label(egui::RichText::new(format!("{} {}", v.label, r.to)).color(theme::TEXT).size(15.0).strong());
        let text = |ui: &mut egui::Ui, s: String, c| _ = ui.add(egui::Label::new(egui::RichText::new(s).color(c)).wrap());
        egui::ScrollArea::vertical().id_salt("patch_report").max_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
            if !r.kept.is_empty() {
                ui.add_space(6.0);
                text(ui, "You and the new version both changed these. Yours was kept:".into(), theme::TEXT_DIM);
                for c in &r.kept {
                    ui.add_space(6.0);
                    egui::Frame::new().fill(theme::BG_INPUT).corner_radius(4.0).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if c.what.is_empty() {
                            text(ui, format!("Yours: {}", c.yours), theme::TEXT);
                            text(ui, format!("New version: {}", c.theirs), theme::TEXT_DIM);
                        } else {
                            text(ui, sentence(&c.what), theme::TEXT);
                        }
                        ui.label(theme::faint_label(&c.file));
                    });
                }
            }
            if !r.changed_by_hand.is_empty() {
                ui.add_space(10.0);
                text(
                    ui,
                    format!("{} game file(s) were changed outside the editor. The update replaced them, your copies were kept:", r.changed_by_hand.len()),
                    theme::TEXT_DIM,
                );
                for f in r.changed_by_hand.iter().take(200) {
                    ui.label(theme::faint_label(f));
                }
            }
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            done = ui.add(theme::filled_button("OK", theme::ACCENT)).clicked();
            for (dir, label) in [(&r.backup, "Open the files from before"), (&r.aside, "Open the files changed by hand")] {
                if !dir.is_empty() && widgets::btn(ui, label).clicked() {
                    widgets::open_folder(&root.join(dir));
                }
            }
        });
    });
    if done || !open {
        app.patch_report = None;
    }
}

fn sentence(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Release notes: headings, lists and plain text; links and emphasis marks are dropped.
fn notes(ui: &mut egui::Ui, text: &str) {
    // pictures are only on the release page
    for line in text.lines().filter(|l| !l.trim_start().starts_with("![")) {
        let line = plain(line);
        let t = line.trim();
        if t.is_empty() || t.chars().all(|c| c == '-') {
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
        ui.label(theme::faint_label(format!("Project folder: {}", app.dirs.root.shown())));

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
        link(ui, "Ghidra's decompiler (turns the game's code into C)", "https://github.com/NationalSecurityAgency/ghidra");
        ui.collapsing("Licence of the decompiler", |ui| {
            ui.label(theme::faint_label("The decompiler core of Ghidra 12.2 is used unchanged under the Apache License 2.0. It contains zlib 1.3.1 by Jean-loup Gailly and Mark Adler."));
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| ui.label(theme::mono(concat!(include_str!("../../crates/dqxi_decomp/ghidra/NOTICE"), "\n\n", include_str!("../../crates/dqxi_decomp/ghidra/LICENSE"))).size(10.0)));
        });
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
