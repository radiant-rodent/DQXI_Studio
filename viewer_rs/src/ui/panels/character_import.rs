//! Character (NPC) model importer modal (`tools/character_import.py`, B2).
//!
//! Skins a rigged `.glb`/`.gltf` onto an unused retail character variant (e.g.
//! `cha04401c`) keeping the donor's skeleton so retail NPC idle/talk/walk
//! animations play automatically, and optionally updates a region's `npc_list`.

use std::collections::BTreeMap;
use std::path::Path;

use eframe::egui;
use serde::Deserialize;

use crate::theme;
use crate::ui::panels::monster_import::{SourceBone, SourceInfo};
use crate::ui::tool_job::ToolJob;

#[derive(Clone, Debug, Deserialize)]
pub struct FreeModel {
    pub code: String,
    pub base: String,
    pub variant: String,
    pub res_model3d: usize,
}

#[derive(Clone, Debug, Deserialize)]
struct FreeListResponse {
    free_models: Vec<FreeModel>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DonorInfo {
    pub code: String,
    pub has_h: bool,
    pub has_l: bool,
    pub top_scale: f32,
    pub bones: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct ImportResult {
    donor: String,
    staged: Vec<String>,
    npc_list_updated: bool,
    region: i32,
    npc_row: usize,
    #[serde(default)]
    warnings: Vec<String>,
}

pub struct CharacterImportDialog {
    pub open: bool,
    pub donor_code: String,
    pub source_path: String,
    pub scale: f32,
    pub top_scale: f32,
    pub static_prop: bool,
    pub region: i32,
    pub npc_row: usize,
    pub update_npc_list: bool,
    pub free_models: Vec<FreeModel>,
    pub donor_info: Option<DonorInfo>,
    pub source_info: Option<SourceInfo>,
    pub bone_map: BTreeMap<String, String>,
    pub list_job: ToolJob,
    pub donor_job: ToolJob,
    pub source_job: ToolJob,
    pub import_job: ToolJob,
    pub donor_filter: String,
    pub status: String,
    pub error: String,
    pub completed_msg: Option<String>,
}

impl Default for CharacterImportDialog {
    fn default() -> Self {
        Self {
            open: false,
            donor_code: "cha04401c".into(),
            source_path: String::new(),
            scale: 1.0,
            top_scale: 0.96,
            static_prop: false,
            region: 1,
            npc_row: 79,
            update_npc_list: true,
            free_models: Vec::new(),
            donor_info: None,
            source_info: None,
            bone_map: BTreeMap::new(),
            list_job: ToolJob::default(),
            donor_job: ToolJob::default(),
            source_job: ToolJob::default(),
            import_job: ToolJob::default(),
            donor_filter: String::new(),
            status: String::new(),
            error: String::new(),
            completed_msg: None,
        }
    }
}

impl CharacterImportDialog {
    pub fn open_for(&mut self, root: &Path, region: i32, npc_row: usize, current_model: &str) {
        self.open = true;
        self.region = region.max(1);
        self.npc_row = npc_row;
        self.error.clear();
        self.status.clear();
        if self.free_models.is_empty() && !self.list_job.running() {
            self.list_job
                .start(root, "Listing free character models", "tools.character_import", vec!["list-free".into()], None);
        }
        if !current_model.is_empty() && self.free_models.iter().any(|m| m.code == current_model) {
            self.donor_code = current_model.to_string();
        }
        if self.donor_info.as_ref().is_none_or(|d| d.code != self.donor_code) {
            self.start_inspect_donor(root);
        }
    }

    fn start_inspect_donor(&mut self, root: &Path) {
        let code = self.donor_code.trim();
        if code.is_empty() || self.donor_job.running() {
            return;
        }
        self.error.clear();
        self.status = format!("Inspecting donor {code}\u{2026}");
        self.donor_job.start(
            root,
            "Inspecting character donor",
            "tools.character_import",
            vec!["inspect-donor".into(), code.into()],
            None,
        );
    }

    fn start_inspect_source(&mut self, root: &Path) {
        let path = self.source_path.trim();
        if path.is_empty() || self.source_job.running() {
            return;
        }
        self.error.clear();
        self.status = "Inspecting glTF/GLB model\u{2026}".into();
        self.source_job
            .start(root, "Inspecting source model", "tools.monster_import", vec!["inspect-source".into(), path.into()], None);
    }

    fn auto_map(&mut self) {
        if let (Some(src), Some(don)) = (&self.source_info, &self.donor_info) {
            self.bone_map = auto_map_character_bones(&src.bones, &don.bones);
        }
    }

    fn start_import(&mut self, root: &Path) {
        if self.import_job.running() || self.donor_code.trim().is_empty() || self.source_path.trim().is_empty() {
            return;
        }
        let spec = serde_json::json!({
            "source": self.source_path.trim(),
            "donor": self.donor_code.trim(),
            "scale": self.scale.max(0.001),
            "top_scale": self.top_scale.max(0.01),
            "static_prop": self.static_prop,
            "bone_map": self.bone_map,
            "region": self.region,
            "npc_row": self.npc_row,
            "update_npc_list": self.update_npc_list,
        });
        self.error.clear();
        self.status = format!("Building and staging {}\u{2026}", self.donor_code.trim());
        self.import_job.start(
            root,
            "Importing character model",
            "tools.character_import",
            vec!["import".into(), "--spec".into(), "-".into()],
            Some(spec.to_string()),
        );
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.list_job.running() || self.donor_job.running() || self.source_job.running() || self.import_job.running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
        if let Some(res) = self.list_job.poll() {
            if res.ok {
                if let Ok(parsed) = serde_json::from_str::<FreeListResponse>(&res.stdout) {
                    self.free_models = parsed.free_models;
                }
            } else {
                self.error = res.summary();
            }
        }
        if let Some(res) = self.donor_job.poll() {
            if res.ok {
                match serde_json::from_str::<DonorInfo>(&res.stdout) {
                    Ok(info) => {
                        self.donor_info = Some(info);
                        self.auto_map();
                        self.error.clear();
                        self.status = "Inspected donor character skeleton.".into();
                    }
                    Err(e) => self.error = format!("Could not parse donor info: {e}"),
                }
            } else {
                self.error = res.summary();
            }
        }
        if let Some(res) = self.source_job.poll() {
            if res.ok {
                match serde_json::from_str::<SourceInfo>(&res.stdout) {
                    Ok(info) => {
                        self.source_info = Some(info);
                        self.auto_map();
                        self.error.clear();
                        self.status = "Inspected source model.".into();
                    }
                    Err(e) => self.error = format!("Could not parse source info: {e}"),
                }
            } else {
                self.error = res.summary();
            }
        }
        if let Some(res) = self.import_job.poll() {
            if res.ok {
                match serde_json::from_str::<ImportResult>(&res.stdout) {
                    Ok(out) => {
                        let npc_note = if out.npc_list_updated {
                            format!(", updated region {} row #{}", out.region, out.npc_row)
                        } else {
                            String::new()
                        };
                        let warn = if out.warnings.is_empty() {
                            String::new()
                        } else {
                            format!(" ({})", out.warnings.join("; "))
                        };
                        self.completed_msg = Some(format!(
                            "Imported character onto {} ({} pack(s) staged{npc_note}){warn}",
                            out.donor,
                            out.staged.len()
                        ));
                        self.open = false;
                        self.error.clear();
                        self.status.clear();
                    }
                    Err(e) => self.error = format!("Could not parse import result: {e}"),
                }
            } else {
                self.error = res.summary();
            }
        }
    }
}

fn pick_donor_bone(donor_bones: &[String], candidates: &[&str]) -> Option<String> {
    for c in candidates {
        if let Some(hit) = donor_bones.iter().find(|b| b.eq_ignore_ascii_case(c)) {
            return Some(hit.clone());
        }
    }
    None
}

pub fn auto_map_character_bones(source_bones: &[SourceBone], donor_bones: &[String]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for sb in source_bones {
        let lo = sb.name.to_ascii_lowercase();
        let is_left = lo.contains("_l") || lo.contains("left") || lo.starts_with("l_");
        let is_right = lo.contains("_r") || lo.contains("right") || lo.starts_with("r_");

        let hit = if lo.contains("head") || lo.contains("hat") || lo.contains("skull") {
            pick_donor_bone(donor_bones, &["Head", "HeadAim"])
        } else if lo.contains("hand") || lo.contains("wrist") {
            if is_left {
                pick_donor_bone(donor_bones, &["L_Hand", "L_ForeArm", "Spine02"])
            } else if is_right {
                pick_donor_bone(donor_bones, &["R_Hand", "R_ForeArm", "Spine02"])
            } else {
                pick_donor_bone(donor_bones, &["Spine02"])
            }
        } else if lo.contains("forearm") || lo.contains("elbow") || lo.contains("sleeve") {
            if is_left {
                pick_donor_bone(donor_bones, &["L_ForeArm", "L_Arm", "Spine02"])
            } else if is_right {
                pick_donor_bone(donor_bones, &["R_ForeArm", "R_Arm", "Spine02"])
            } else {
                pick_donor_bone(donor_bones, &["Spine02"])
            }
        } else if lo.contains("arm") || lo.contains("shoulder") {
            if is_left {
                pick_donor_bone(donor_bones, &["L_Arm", "Spine02"])
            } else if is_right {
                pick_donor_bone(donor_bones, &["R_Arm", "Spine02"])
            } else {
                pick_donor_bone(donor_bones, &["Spine02"])
            }
        } else if lo.contains("foot") || lo.contains("ankle") || lo.contains("toe") {
            if is_left {
                pick_donor_bone(donor_bones, &["L_Foot", "L_Leg", "L_UpLeg"])
            } else if is_right {
                pick_donor_bone(donor_bones, &["R_Foot", "R_Leg", "R_UpLeg"])
            } else {
                pick_donor_bone(donor_bones, &["Hips"])
            }
        } else if lo.contains("upleg") || lo.contains("thigh") || lo.contains("hip_l") || lo.contains("hip_r") {
            if is_left {
                pick_donor_bone(donor_bones, &["L_UpLeg"])
            } else if is_right {
                pick_donor_bone(donor_bones, &["R_UpLeg"])
            } else {
                pick_donor_bone(donor_bones, &["Hips"])
            }
        } else if lo.contains("leg") || lo.contains("shin") || lo.contains("calf") || lo.contains("knee") || lo.contains("pants") {
            if is_left {
                pick_donor_bone(donor_bones, &["L_Leg", "L_UpLeg"])
            } else if is_right {
                pick_donor_bone(donor_bones, &["R_Leg", "R_UpLeg"])
            } else {
                pick_donor_bone(donor_bones, &["Hips"])
            }
        } else if lo.contains("spine") || lo.contains("chest") || lo.contains("torso") || lo.contains("body") || lo.contains("jacket") {
            pick_donor_bone(donor_bones, &["Spine02", "Spine02Aim", "Hips"])
        } else if lo.contains("hips") || lo.contains("pelvis") || lo.contains("root") {
            pick_donor_bone(donor_bones, &["Hips", "Spine02"])
        } else {
            None
        };

        if let Some(db) = hit {
            map.insert(sb.name.clone(), db);
        }
    }
    map
}

pub fn apply_rigid_arms_preset(bone_map: &mut BTreeMap<String, String>, donor_bones: &[String]) {
    let Some(torso) = pick_donor_bone(donor_bones, &["Spine02", "Spine02Aim", "Hips"]) else {
        return;
    };
    for (src, dst) in bone_map.iter_mut() {
        let lo = src.to_ascii_lowercase();
        if lo.contains("arm") || lo.contains("hand") || lo.contains("sleeve") {
            *dst = torso.clone();
        }
    }
}

pub fn show_dialog(ui: &egui::Ui, root: &Path, dlg: &mut CharacterImportDialog) {
    if !dlg.open {
        return;
    }
    let mut open = true;
    crate::ui::window::AppWindow::modal("character_import", "Import Character / Static Prop Model")
        .width(760.0)
        .show(ui.ctx(), &mut open, |ui| {
            egui::Grid::new("char_imp_hdr").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label(theme::dim_label("Donor model slot"))
                    .on_hover_text("Unused retail character model variant to replace (LayeredFS cannot add new files). cha04401c is the proven townsman donor.");
                ui.horizontal(|ui| {
                    let mut picked: Option<String> = None;
                    let cur_label = if dlg.donor_code.is_empty() {
                        "Pick unused character model\u{2026}".into()
                    } else if let Some(fm) = dlg.free_models.iter().find(|m| m.code == dlg.donor_code) {
                        format!("{} (unused variant {})", fm.code, fm.variant)
                    } else {
                        dlg.donor_code.clone()
                    };
                    egui::ComboBox::from_id_salt("char_imp_donor")
                        .selected_text(cur_label)
                        .width(260.0)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show_ui(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut dlg.donor_filter)
                                        .hint_text("Search model code\u{2026}")
                                        .desired_width(200.0),
                                );
                                if !dlg.donor_filter.is_empty() && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Clear filter").clicked() {
                                    dlg.donor_filter.clear();
                                }
                            });
                            ui.separator();
                            let q = dlg.donor_filter.trim().to_ascii_lowercase();
                            egui::ScrollArea::vertical().max_height(240.0).auto_shrink([false, true]).show(ui, |ui| {
                                for fm in &dlg.free_models {
                                    if !q.is_empty() && !fm.code.to_ascii_lowercase().contains(&q) {
                                        continue;
                                    }
                                    let lbl = if fm.code == "cha04401c" {
                                        format!("{}  (proven townsman donor)", fm.code)
                                    } else {
                                        fm.code.clone()
                                    };
                                    if ui
                                        .selectable_label(fm.code == dlg.donor_code, lbl)
                                        .on_hover_text(format!("Base {} variant {}, res_model3d #{}", fm.base, fm.variant, fm.res_model3d))
                                        .clicked()
                                    {
                                        ui.close();
                                        picked = Some(fm.code.clone());
                                    }
                                }
                            });
                        });
                    if let Some(code) = picked {
                        dlg.donor_code = code;
                        dlg.donor_info = None;
                        dlg.start_inspect_donor(root);
                    }
                    if ui.add_enabled(!dlg.donor_job.running(), egui::Button::new("Inspect donor")).clicked() {
                        dlg.start_inspect_donor(root);
                    }
                });
                ui.end_row();

                ui.label(theme::dim_label("Source model"))
                    .on_hover_text("Path to a rigged .glb or .gltf character model");
                ui.horizontal(|ui| {
                    crate::ui::file_pick::path_field(ui, "character_source", &mut dlg.source_path, "a rigged .glb or .gltf model", "Choose the character model", crate::ui::file_pick::Pick::File(crate::ui::file_pick::GLTF), 300.0);
                    let can = !dlg.source_path.trim().is_empty() && !dlg.source_job.running();
                    if ui.add_enabled(can, egui::Button::new("Inspect model")).clicked() {
                        dlg.start_inspect_source(root);
                    }
                });
                ui.end_row();

                ui.label(theme::dim_label("Height & scale"));
                ui.horizontal(|ui| {
                    ui.label(theme::dim_label("Mesh scale"));
                    ui.add(egui::DragValue::new(&mut dlg.scale).range(0.001..=100.0).speed(0.02).max_decimals(3));
                    ui.add_space(10.0);
                    ui.label(theme::dim_label("Top bone scale"))
                        .on_hover_text("Donor Top rest scale (0.96 = hero height ~1.7 u; cha04401c default is 1.18)");
                    ui.add(egui::DragValue::new(&mut dlg.top_scale).range(0.1..=5.0).speed(0.01).max_decimals(3));
                });
                ui.end_row();

                ui.label(theme::dim_label("Character table row"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut dlg.update_npc_list, "Point character row at this model")
                        .on_hover_text("Updates the level region's character list (param/region/r<region+1>/npc_list.bxon) in the mod so this NPC uses the imported variant");
                    if dlg.update_npc_list {
                        ui.label(theme::faint_label(format!("Region {} row #{}", dlg.region, dlg.npc_row)));
                    }
                });
                ui.end_row();
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if let Some(src) = &dlg.source_info {
                    let tris: usize = src.meshes.iter().map(|m| m.triangles).sum();
                    ui.label(theme::faint_label(format!(
                        "Model: {} bone(s), {} tris, {:.2} \u{00d7} {:.2} u",
                        src.bones.len(),
                        tris,
                        src.bounds.width * dlg.scale,
                        src.bounds.height * dlg.scale
                    )));
                }
                if let Some(don) = &dlg.donor_info {
                    ui.label(theme::faint_label(format!(
                        "  \u{b7}  Donor {}: {} skeleton bones (retail Top scale {:.2})",
                        don.code,
                        don.bones.len(),
                        don.top_scale
                    )));
                }
            });

            ui.separator();

            egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                if let (Some(src), Some(don)) = (dlg.source_info.clone(), dlg.donor_info.clone()) {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::dim_label("Rigging mode:"));
                        if ui
                            .selectable_label(!dlg.static_prop, "Animated character")
                            .on_hover_text("Map source bones onto the donor NPC skeleton so retail idle & talk animations play")
                            .clicked()
                        {
                            dlg.static_prop = false;
                            if (dlg.top_scale - 1.0).abs() < 0.001 {
                                dlg.top_scale = 0.96;
                            }
                        }
                        if ui
                            .selectable_label(dlg.static_prop, "Static prop (rigid on Top)")
                            .on_hover_text("Bind all geometry directly to root bone Top (index 0) so NPC idle breathing animations never sway or tilt it — ideal for portals, statues, eggs, and interactive world props")
                            .clicked()
                        {
                            dlg.static_prop = true;
                            dlg.top_scale = 1.0;
                        }
                    });
                    ui.add_space(4.0);
                    if dlg.static_prop {
                        egui::Frame::NONE
                            .fill(egui::Color32::from_rgba_unmultiplied(80, 190, 120, 22))
                            .stroke(egui::Stroke::new(1.0, theme::OK))
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new("Static prop mode active — all vertices skin rigidly to root bone Top (0).")
                                        .color(theme::OK)
                                        .strong()
                                        .size(12.0),
                                );
                                ui.label(theme::dim_label(
                                    "Works for both rigged and unskinned .glb/.gltf props. Tip: enable \"Don't turn when spoken to\" in Level Events if players can interact with this prop so it stays fixed in place.",
                                ));
                            });
                    } else {
                        ui.horizontal(|ui| {
                            if crate::ui::widgets::btn_small(ui, "Auto-map humanoid bones").clicked() {
                                dlg.bone_map = auto_map_character_bones(&src.bones, &don.bones);
                            }
                            if crate::ui::widgets::btn_small(ui, "Hanging arms (rigid models)")
                                .on_hover_text("Binds arm bones to Spine02 instead of L_Arm/R_Arm so rigid T-pose arms hang down cleanly during NPC idle animations")
                                .clicked()
                            {
                                apply_rigid_arms_preset(&mut dlg.bone_map, &don.bones);
                            }
                        });
                        ui.add_space(4.0);
                        egui::Grid::new("char_bone_map_grid").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                            for sb in &src.bones {
                                ui.label(format!("{} ({} verts)", sb.name, sb.vertex_count));
                                let cur = dlg.bone_map.get(&sb.name).cloned().unwrap_or_default();
                                egui::ComboBox::from_id_salt(("char_bm", sb.index))
                                    .selected_text(if cur.is_empty() { "(inherit parent)" } else { cur.as_str() })
                                    .width(220.0)
                                    .show_ui(ui, |ui| {
                                        if ui.selectable_label(cur.is_empty(), "(inherit parent)").clicked() {
                                            dlg.bone_map.remove(&sb.name);
                                        }
                                        for db in &don.bones {
                                            if ui.selectable_label(cur == *db, db).clicked() {
                                                dlg.bone_map.insert(sb.name.clone(), db.clone());
                                            }
                                        }
                                    });
                                ui.end_row();
                            }
                        });
                    }
                } else {
                    ui.label(theme::faint_label(
                        "Inspect both a donor model slot and a source .glb/.gltf file to map bones.",
                    ));
                }
            });

            ui.separator();
            if !dlg.error.is_empty() {
                ui.label(egui::RichText::new(&dlg.error).color(theme::ERR));
            } else if !dlg.status.is_empty() {
                ui.label(theme::dim_label(&dlg.status));
            }

            ui.horizontal(|ui| {
                let busy = dlg.import_job.running() || dlg.source_job.running() || dlg.donor_job.running();
                let ready = dlg.source_info.is_some()
                    && dlg.donor_info.as_ref().is_some_and(|d| d.has_h && d.has_l)
                    && !busy;
                if ui
                    .add_enabled(ready, theme::filled_button("Import & Stage to Mod", theme::ACCENT))
                    .clicked()
                {
                    dlg.start_import(root);
                }
                if crate::ui::widgets::btn(ui, "Close").clicked() {
                    dlg.open = false;
                }
            });
        });
    if !open {
        dlg.open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_map_character_bones_and_rigid_arms_preset_work() {
        let src_bones = vec![
            SourceBone { index: 0, name: "Hips".into(), parent: -1, vertex_count: 10 },
            SourceBone { index: 1, name: "Torso_Spine".into(), parent: 0, vertex_count: 50 },
            SourceBone { index: 2, name: "Head".into(), parent: 1, vertex_count: 30 },
            SourceBone { index: 3, name: "Arm_L".into(), parent: 1, vertex_count: 20 },
            SourceBone { index: 4, name: "Arm_R".into(), parent: 1, vertex_count: 20 },
            SourceBone { index: 5, name: "Leg_L".into(), parent: 0, vertex_count: 20 },
            SourceBone { index: 6, name: "Foot_R".into(), parent: 0, vertex_count: 10 },
        ];
        let donor: Vec<String> = [
            "Hips", "L_UpLeg", "L_Leg", "L_Foot", "R_UpLeg", "R_Leg", "R_Foot", "Spine02", "Head", "L_Arm", "R_Arm",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();

        let mut map = auto_map_character_bones(&src_bones, &donor);
        assert_eq!(map.get("Hips").map(String::as_str), Some("Hips"));
        assert_eq!(map.get("Torso_Spine").map(String::as_str), Some("Spine02"));
        assert_eq!(map.get("Head").map(String::as_str), Some("Head"));
        assert_eq!(map.get("Arm_L").map(String::as_str), Some("L_Arm"));
        assert_eq!(map.get("Arm_R").map(String::as_str), Some("R_Arm"));
        assert_eq!(map.get("Leg_L").map(String::as_str), Some("L_Leg"));
        assert_eq!(map.get("Foot_R").map(String::as_str), Some("R_Foot"));

        apply_rigid_arms_preset(&mut map, &donor);
        assert_eq!(map.get("Arm_L").map(String::as_str), Some("Spine02"));
        assert_eq!(map.get("Arm_R").map(String::as_str), Some("Spine02"));
    }
}
