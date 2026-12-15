//! Playtest panel extras (docs/agents/EDITOR_GAPS_PLAN.md 6.1 and 6.3): install the mod into the user's own Azahar / Citra
//! (`tools/azahar_install.py`) and test builds with shortcuts (`tools/playtest_build.py`): start next to the object
//! selected in the Level editor, only the selected monster or one skill, the selected weapon on every weapon of its kind.
//! Test builds go to `build/test_mod`, never into `mod/`.

use crate::app::ViewerApp;
use eframe::egui;
use crate::theme;
use crate::ui::tool_job::ToolJob;

#[derive(Default)]
pub struct PlaytestTools {
    job: ToolJob,
    job_kind: String,
    msg: String,
    status: Option<serde_json::Value>,
    profile: String,
    use_arrive: bool,
    use_monster: bool,
    use_skill: bool,
    skill: i64,
    use_weapon: bool,
    /// the last test build was made; "Install test build" uses it
    test_built: bool,
}

fn poll(t: &mut PlaytestTools, ctx: &egui::Context) {
    if t.job.running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    let Some(res) = t.job.poll() else { return };
    let kind = std::mem::take(&mut t.job_kind);
    let last = res.stdout.lines().rev().find(|l| l.trim_start().starts_with('[')).unwrap_or("").to_string();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&last) {
        t.status = Some(v);
    }
    if !res.ok {
        t.msg = format!("Failed: {}", res.summary());
        return;
    }
    t.msg = match kind.as_str() {
        "status" => String::new(),
        "test" => {
            t.test_built = true;
            let lines: Vec<&str> = res.stdout.lines().filter(|l| !l.trim().is_empty()).collect();
            format!("Test build ready: {}", lines.join(" \u{b7} "))
        }
        _ => res.stdout.lines().find(|l| l.starts_with("installed") || l.contains("removed")).unwrap_or("Done").to_string(),
    };
}

fn start(t: &mut PlaytestTools, root: &std::path::Path, kind: &str, label: &str, module: &str, args: Vec<String>) {
    if t.job.running() {
        return;
    }
    t.job_kind = kind.into();
    if kind != "status" {
        t.msg = format!("{label}\u{2026}");
    }
    t.job.start(root, label, module, args, None);
}

pub fn section(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let root = app.dirs.root.clone();
    // what the other panels have selected
    let target = app.panels.editor.test_target();
    let monster = app.panels.monsters.selected_row();
    let first_skill = app.panels.monsters.first_pool_skill(monster);
    let weapon = app.panels.items.selected_weapon();
    let skill_name = app.panels.monsters.skill_label(app.panels.playtest.tools.skill as u16);
    let t = &mut app.panels.playtest.tools;
    poll(t, ui.ctx());
    if t.status.is_none() && !t.job.running() && t.job_kind.is_empty() {
        start(t, &root, "status", "Looking for Azahar", "tools.azahar_install", vec!["status".into()]);
    }
    let busy = t.job.running();

    let card = || {
        egui::Frame::new()
            .fill(theme::BG_PANEL)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(14))
    };

    ui.add_space(8.0);
    card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(egui::RichText::new("Your Own Emulator").size(13.5).strong().color(theme::TEXT));
        ui.label(theme::faint_label("Install your mod into an emulator you already use so you can play with your own saves."));
        ui.add_space(6.0);
        let profiles: Vec<serde_json::Value> = t.status.as_ref().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        if profiles.is_empty() {
            ui.label(theme::faint_label(if busy {
                "Looking for Azahar / AzaharPlus / Citra\u{2026}"
            } else {
                "No Azahar, AzaharPlus or Citra profile found in %APPDATA% (start the emulator once)."
            }));
        } else {
            if t.profile.is_empty() {
                t.profile = profiles[0]["profile"].as_str().unwrap_or("").to_string();
            }
            egui::Grid::new("own_emu_grid").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
                for p in &profiles {
                    let name = p["profile"].as_str().unwrap_or("");
                    ui.radio_value(&mut t.profile, name.to_string(), name)
                        .on_hover_text(p["path"].as_str().unwrap_or(""));
                    let is_ours = p["ours"].as_bool() == Some(true);
                    let state = if is_ours {
                        format!("Installed ({})", p["when"].as_str().unwrap_or(""))
                    } else if p["installed"].as_bool() == Some(true) {
                        "Other mod installed (backed up on install)".to_string()
                    } else {
                        "No mod installed".to_string()
                    };
                    let n = p["backups"].as_array().map(|a| a.len()).unwrap_or(0);
                    let col = if is_ours { theme::OK } else { theme::TEXT_FAINT };
                    ui.label(egui::RichText::new(state).size(11.5).color(col))
                        .on_hover_text(if n > 0 {
                            format!("{n} earlier install(s) kept as backups")
                        } else {
                            "No backups".to_string()
                        });
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let prof = t.profile.clone();
                if crate::ui::widgets::btn_secondary(ui, &format!("Install into {prof}"), None, !busy)
                    .on_hover_text("Export mod/ and copy into load/mods/0004000000199200. Existing mods are backed up first.")
                    .clicked()
                {
                    start(t, &root, "install", "Exporting and installing", "tools.azahar_install", vec!["install".into(), "--profile".into(), prof.clone()]);
                }
                if crate::ui::widgets::btn_secondary(ui, "Install test build", None, !busy && t.test_built)
                    .on_hover_text("Install build/test_mod instead of mod/.")
                    .clicked()
                {
                    let m = root.join("build").join("test_mod").to_string_lossy().into_owned();
                    start(t, &root, "install", "Exporting and installing the test build", "tools.azahar_install", vec!["install".into(), "--profile".into(), prof.clone(), "--mod".into(), m]);
                }
                let ours = profiles.iter().any(|p| p["profile"].as_str() == Some(prof.as_str()) && p["ours"].as_bool() == Some(true));
                if crate::ui::widgets::btn_destructive(ui, "Remove", None, !busy && ours)
                    .on_hover_text("Delete the editor's install and restore the newest backup")
                    .clicked()
                {
                    start(t, &root, "remove", "Removing", "tools.azahar_install", vec!["remove".into(), "--profile".into(), prof.clone()]);
                }
            });
        }
    });

    ui.add_space(8.0);
    let mut play_test_now = false;
    card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(egui::RichText::new("Test Shortcuts").size(13.5).strong().color(theme::TEXT));
        ui.label(theme::faint_label(
            "Built into a separate test copy (build/test_mod), never modifying your mod/. Test save starts in Heliodor church.",
        ));
        ui.add_space(6.0);
        let arrive_txt = match &target {
            Some((map, _pos, label)) => format!("Start next to {label} in {}", super::level_kind::readable_level(map, false)),
            None => "Start next to selected object (select one in Level Editor)".to_string(),
        };
        ui.add_enabled(target.is_some(), egui::Checkbox::new(&mut t.use_arrive, arrive_txt))
            .on_hover_text("Moves the level's arrival points in front of the object and points the church exits at the level");

        let mob = crate::ui::panels::editor::monster_name(monster as u32);
        ui.add_enabled(target.is_some(), egui::Checkbox::new(&mut t.use_monster, format!("Only {mob} in this level")))
            .on_hover_text("Every encounter group in this level spawns only the monster selected in the Monsters panel");

        if t.skill == 0 {
            t.skill = first_skill as i64;
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut t.use_skill, format!("{mob} only uses {skill_name}"));
            ui.add_space(4.0);
            ui.label(theme::faint_label("Skill ID"));
            ui.add(egui::DragValue::new(&mut t.skill).range(0..=65534))
                .on_hover_text("Skill table row ID; starts at the monster's first pool entry");
        });

        let wtxt = match &weapon {
            Some((_, name)) => format!("Equip look: every weapon of this kind shows {name}"),
            None => "Equip look (select a weapon in the Items panel)".to_string(),
        };
        ui.add_enabled(weapon.is_some(), egui::Checkbox::new(&mut t.use_weapon, wtxt))
            .on_hover_text("Applies this weapon's field & battle model to all weapons of its kind");

        let any = (t.use_arrive && target.is_some()) || (t.use_monster && target.is_some()) || t.use_skill || (t.use_weapon && weapon.is_some());
        let has_test_mod = t.test_built || root.join("build").join("test_mod").join("romfs").is_dir();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if crate::ui::widgets::btn_secondary(ui, "Build test", None, !busy && any)
                .on_hover_text("Copies mod/ into build/test_mod and applies the selected shortcuts")
                .clicked()
            {
                let mut args: Vec<String> = Vec::new();
                if let Some((map, pos, _)) = &target {
                    if t.use_arrive || t.use_monster {
                        args.extend(["--level".into(), map.clone()]);
                    }
                    if t.use_arrive {
                        args.extend(["--at".into(), format!("{},{},{}", pos[0], pos[1], pos[2] + 1.0)]);
                    }
                    if t.use_monster {
                        args.extend(["--only-monster".into(), monster.to_string()]);
                    }
                }
                if t.use_skill {
                    args.extend(["--only-skill".into(), format!("{monster}:{}", t.skill)]);
                }
                if let (true, Some((row, _))) = (t.use_weapon, &weapon) {
                    args.extend(["--weapon".into(), row.to_string()]);
                }
                t.test_built = false;
                start(t, &root, "test", "Building the test", "tools.playtest_build", args);
            }
            if crate::ui::widgets::btn_primary(ui, "Play test build", Some(crate::ui::icons::Icon::Play), None, !busy && has_test_mod)
                .on_hover_text("Export build/test_mod and boot it directly in Azahar (never touches mod/)")
                .clicked()
            {
                play_test_now = true;
            }
            if busy {
                ui.spinner();
            }
        });
        if !t.msg.is_empty() {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(&t.msg).small().color(if t.msg.starts_with("Failed") { theme::ERR } else { theme::TEXT_DIM }));
        }
    });
    if play_test_now {
        app.panels.playtest.start_play_test_build(&root);
    }
}
