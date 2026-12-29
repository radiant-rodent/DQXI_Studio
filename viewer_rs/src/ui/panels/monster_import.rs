//! Monster model & animation importer modal (`tools/monster_import.py`, B1).
//!
//! Guides the user through picking a target monster family (highlighting unused
//! placeholder families), inspecting a `.glb`/`.gltf`, mapping source bones onto
//! `enemy_battle` attachment slots and the donor's field skeleton carriers, and
//! mapping source clips onto DQXI field & battle animations.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::theme;
use crate::ui::tool_job::ToolJob;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SourceBone {
    pub index: usize,
    pub name: String,
    pub parent: isize,
    pub vertex_count: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SourceClip {
    pub name: String,
    pub duration: f32,
    pub frames: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SourceMesh {
    pub name: String,
    pub triangles: usize,
    pub vertices: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
pub struct SourceBounds {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SourceInfo {
    pub source: String,
    pub bones: Vec<SourceBone>,
    pub clips: Vec<SourceClip>,
    pub meshes: Vec<SourceMesh>,
    pub bounds: SourceBounds,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DonorClip {
    pub name: String,
    pub frames: usize,
    #[serde(rename = "loop")]
    pub is_loop: bool,
    #[serde(default)]
    pub actions: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FamilyInfo {
    pub family: String,
    pub variant: String,
    pub btl_from: String,
    pub has_model_h: bool,
    pub has_model_l: bool,
    pub has_btl_pack: bool,
    pub has_fld_pack: bool,
    pub has_field_bxon: bool,
    pub field_carriers: Vec<String>,
    pub battle_clips: Vec<DonorClip>,
    pub field_clips: Vec<DonorClip>,
    pub donor_has_focus_point: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AttachBonesOut {
    pub head_bone: String,
    pub root_bone: String,
    pub body_bone: String,
    pub focus_bone: String,
    pub hit_bone: String,
}

#[derive(Clone, Debug, Deserialize)]
struct ImportResult {
    family: String,
    variant: String,
    preview_obj: String,
    attach_bones: AttachBonesOut,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ImportApply {
    pub family_row: usize,
    pub variant: u8,
    pub family_code: String,
    pub preview_obj: PathBuf,
    pub attach_bones: AttachBonesOut,
    pub warnings: Vec<String>,
}

/// One look a monster model can replace. A body (`family`, m002 = the slimes) has up to eight colours, each a model
/// file with its own letter (a = Slime, b = She-slime, c = Metal slime); all of them move with the same movement files.
#[derive(Clone, Debug, Default)]
pub struct ModelChoice {
    /// Row of gamecmn/enemy_category a monster has to point at for this body.
    pub row: usize,
    pub family: String,
    pub variant: u8,
    /// Other monsters with this very look (without the one the model is for).
    pub users: Vec<String>,
    /// Monsters with another colour of the same body.
    pub same_body: Vec<String>,
    /// The monster the model is for looks like this now.
    pub current: bool,
    /// The body has its own movements for battle / for the map.
    pub fights: bool,
    pub walks: bool,
}

/// "Slime, Vicious slime and 3 more"
pub fn some_names(names: &[String], most: usize) -> String {
    match names.len() {
        0 => String::new(),
        n if n > most => format!("{} and {} more", names[..most].join(", "), n - most),
        1 => names[0].clone(),
        n => format!("{} and {}", names[..n - 1].join(", "), names[n - 1]),
    }
}

impl ModelChoice {
    pub fn code(&self) -> String {
        format!("{}{}", self.family, (b'a' + self.variant) as char)
    }

    pub fn title(&self, monster: &str) -> String {
        if self.current {
            return if self.users.is_empty() { format!("{monster} (its own look)") } else { format!("{monster} (its look now), {}", some_names(&self.users, 1)) };
        }
        match (self.users.is_empty(), self.same_body.first()) {
            (false, _) => some_names(&self.users, 2),
            (true, Some(first)) => format!("Unused colour of {first}"),
            (true, None) => format!("Unused monster {}", self.code()),
        }
    }

    /// What else changes in the game when this look is replaced.
    pub fn effects(&self) -> Vec<(bool, String)> {
        let mut out = vec![];
        if self.users.is_empty() {
            out.push((true, "No other monster has this look.".to_string()));
        } else {
            out.push((false, format!("Also gets your model: {}.", some_names(&self.users, 6))));
        }
        if !self.same_body.is_empty() {
            out.push((false, format!("Shares its movements, which your animations replace: {}.", some_names(&self.same_body, 6))));
        }
        if !self.walks {
            out.push((false, "This look has no movements for walking on the map, so your model stands still there.".into()));
        }
        out
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExtraBoneSpec {
    pub name: String,
    pub parent: String,
    pub offset: [f32; 3],
}

pub struct MonsterImportDialog {
    pub open: bool,
    pub family_row: usize,
    pub variant: u8,
    pub btl_from: String,
    pub source_path: String,
    pub scale: f32,
    pub add_field_bxon: bool,
    pub source_info: Option<SourceInfo>,
    pub family_info: Option<FamilyInfo>,
    pub inspected_family_key: String,
    pub bone_map: BTreeMap<String, String>,
    /// [focus, head, body, root, hit] -> source bone name
    pub attach_bones: [String; 5],
    /// Extra script-referenced bones appended to the battle skeleton (e.g. n_buki_r, j_bero_a).
    pub extra_bones: Vec<ExtraBoneSpec>,
    pub field_clip_map: BTreeMap<String, String>,
    pub battle_clip_map: BTreeMap<String, String>,
    pub source_job: ToolJob,
    pub family_job: ToolJob,
    pub import_job: ToolJob,
    pub status: String,
    pub error: String,
    pub family_filter: String,
    /// Name of the monster that gets the model.
    pub monster: String,
    /// The path `source_info` (or the error) belongs to.
    inspected_path: String,
    pub pending_apply: Option<ImportApply>,
}

impl Default for MonsterImportDialog {
    fn default() -> Self {
        Self {
            open: false,
            family_row: 205,
            variant: 0,
            btl_from: String::new(),
            source_path: String::new(),
            scale: 1.0,
            add_field_bxon: true,
            source_info: None,
            family_info: None,
            inspected_family_key: String::new(),
            bone_map: BTreeMap::new(),
            attach_bones: Default::default(),
            extra_bones: Vec::new(),
            field_clip_map: BTreeMap::new(),
            battle_clip_map: BTreeMap::new(),
            source_job: ToolJob::default(),
            family_job: ToolJob::default(),
            import_job: ToolJob::default(),
            status: String::new(),
            error: String::new(),
            family_filter: String::new(),
            monster: String::new(),
            inspected_path: String::new(),
            pending_apply: None,
        }
    }
}

impl MonsterImportDialog {
    pub fn open_for(&mut self, monster: &str, family_row: usize, variant: u8) {
        self.open = true;
        self.monster = monster.to_string();
        self.family_row = family_row;
        self.variant = variant.min(7);
        self.family_filter.clear();
        self.error.clear();
        self.status.clear();
        self.pending_apply = None;
    }

    /// Reads the chosen file and the chosen look as soon as either changes; no button to press for it.
    fn read_what_is_new(&mut self, root: &Path, family_code: &str) {
        if !family_code.is_empty() && !self.family_job.running() && self.inspected_family_key != self.family_key(family_code) {
            self.start_inspect_family(root, family_code);
        }
        let path = self.source_path.trim().to_string();
        if path != self.inspected_path && !self.source_job.running() {
            self.source_info = None;
            let kind = Path::new(&path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if matches!(kind.as_str(), "glb" | "gltf") && root.join(&path).is_file() {
                self.start_inspect_source(root);
            }
        }
    }

    fn family_key(&self, family_code: &str) -> String {
        let var = (b'a' + self.variant.min(7)) as char;
        format!("{family_code}:{var}:{}", self.btl_from.trim())
    }

    fn start_inspect_family(&mut self, root: &Path, family_code: &str) {
        if family_code.is_empty() || self.family_job.running() {
            return;
        }
        let var = ((b'a' + self.variant.min(7)) as char).to_string();
        let mut args = vec!["inspect-family".into(), family_code.into(), "--variant".into(), var];
        let btl = self.btl_from.trim();
        if !btl.is_empty() {
            args.push("--btl-from".into());
            args.push(btl.into());
        }
        self.inspected_family_key = self.family_key(family_code);
        self.family_info = None;
        self.error.clear();
        self.status = "Reading the look you replace\u{2026}".into();
        self.family_job.start(root, "Inspecting donor family", "tools.monster_import", args, None);
    }

    fn start_inspect_source(&mut self, root: &Path) {
        let path = self.source_path.trim();
        if path.is_empty() || self.source_job.running() {
            return;
        }
        self.inspected_path = path.to_string();
        self.error.clear();
        self.status = "Reading your model\u{2026}".into();
        self.source_job
            .start(root, "Inspecting source model", "tools.monster_import", vec!["inspect-source".into(), path.into()], None);
    }

    fn auto_map_all(&mut self) {
        if let Some(src) = &self.source_info {
            self.attach_bones = auto_map_attach_bones(&src.bones);
            if let Some(fam) = &self.family_info {
                self.bone_map = auto_map_bones(&src.bones, &fam.field_carriers);
                self.field_clip_map = auto_map_clips(&fam.field_clips, &src.clips);
                self.battle_clip_map = auto_map_clips(&fam.battle_clips, &src.clips);
            }
        }
    }

    fn start_import(&mut self, root: &Path, family_code: &str) {
        if self.import_job.running() || family_code.is_empty() || self.source_path.trim().is_empty() {
            return;
        }
        let var = ((b'a' + self.variant.min(7)) as char).to_string();
        let attach = serde_json::json!({
            "focus": self.attach_bones[0],
            "head": self.attach_bones[1],
            "body": self.attach_bones[2],
            "root": self.attach_bones[3],
            "hit": self.attach_bones[4],
        });
        let extra_bones: Vec<serde_json::Value> = self
            .extra_bones
            .iter()
            .filter(|eb| !eb.name.trim().is_empty())
            .map(|eb| {
                serde_json::json!({
                    "name": eb.name.trim(),
                    "parent": eb.parent.trim(),
                    "t": eb.offset,
                })
            })
            .collect();
        let spec = serde_json::json!({
            "source": self.source_path.trim(),
            "family": family_code,
            "variant": var,
            "btl_from": if self.btl_from.trim().is_empty() { serde_json::Value::Null } else { serde_json::Value::String(self.btl_from.trim().to_string()) },
            "scale": self.scale.max(0.001),
            "bone_map": self.bone_map,
            "attach_bones": attach,
            "extra_bones": extra_bones,
            "battle_clip_map": self.battle_clip_map,
            "field_clip_map": self.field_clip_map,
            "add_field_bxon": self.add_field_bxon,
        });
        self.error.clear();
        self.status = "Building the model for the game\u{2026}".into();
        self.import_job.start(
            root,
            "Importing monster model",
            "tools.monster_import",
            vec!["import".into(), "--spec".into(), "-".into()],
            Some(spec.to_string()),
        );
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.source_job.running() || self.family_job.running() || self.import_job.running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
        if let Some(res) = self.source_job.poll() {
            if res.ok {
                match serde_json::from_str::<SourceInfo>(&res.stdout) {
                    Ok(info) => {
                        self.source_info = Some(info);
                        self.auto_map_all();
                        self.error.clear();
                        self.status.clear();
                    }
                    Err(e) => self.error = format!("Could not parse source info: {e}"),
                }
            } else {
                self.error = res.summary();
            }
        }
        if let Some(res) = self.family_job.poll() {
            if res.ok {
                match serde_json::from_str::<FamilyInfo>(&res.stdout) {
                    Ok(info) => {
                        self.family_info = Some(info);
                        self.auto_map_all();
                        self.error.clear();
                        self.status.clear();
                    }
                    Err(e) => self.error = format!("Could not parse family info: {e}"),
                }
            } else {
                self.error = res.summary();
            }
        }
        if let Some(res) = self.import_job.poll() {
            if res.ok {
                match serde_json::from_str::<ImportResult>(&res.stdout) {
                    Ok(out) => {
                        self.pending_apply = Some(ImportApply {
                            family_row: self.family_row,
                            variant: self.variant,
                            family_code: format!("{}{}", out.family, out.variant),
                            preview_obj: PathBuf::from(&out.preview_obj),
                            attach_bones: out.attach_bones,
                            warnings: out.warnings,
                        });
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

pub fn auto_map_bones(source_bones: &[SourceBone], carriers: &[String]) -> BTreeMap<String, String> {
    let mut ranked: Vec<&SourceBone> = source_bones.iter().collect();
    if carriers.len() < ranked.len() {
        ranked.sort_by(|a, b| {
            (a.parent >= 0)
                .cmp(&(b.parent >= 0))
                .then(b.vertex_count.cmp(&a.vertex_count))
                .then(a.index.cmp(&b.index))
        });
    }
    let mut map = BTreeMap::new();
    for (bone, carrier) in ranked.into_iter().zip(carriers.iter()) {
        map.insert(bone.name.clone(), carrier.clone());
    }
    map
}

pub fn auto_map_attach_bones(source_bones: &[SourceBone]) -> [String; 5] {
    let find = |needles: &[&str]| -> Option<String> {
        source_bones
            .iter()
            .find(|b| {
                let lo = b.name.to_ascii_lowercase();
                needles.iter().any(|k| lo.contains(k))
            })
            .map(|b| b.name.clone())
    };
    let root = find(&["root", "hips", "pelvis", "base"])
        .or_else(|| source_bones.iter().find(|b| b.parent < 0).map(|b| b.name.clone()))
        .or_else(|| source_bones.first().map(|b| b.name.clone()))
        .unwrap_or_default();
    let body = find(&["body", "spine", "chest", "torso", "kosi"]).unwrap_or_else(|| root.clone());
    let head = find(&["head", "skull", "kao"]).unwrap_or_else(|| body.clone());
    let focus = find(&["focus", "head", "skull", "kao"]).unwrap_or_else(|| head.clone());
    let hit = find(&["hit", "body", "spine", "chest"]).unwrap_or_else(|| body.clone());
    [focus, head, body, root, hit]
}

fn clip_category(text: &str) -> Option<&'static str> {
    let s = text.to_ascii_lowercase();
    if s.contains("sleep_1") || s.contains("sleep_bgn") {
        return Some("sleep_start");
    }
    if s.contains("sleep_3") || s.contains("sleep_end") {
        return Some("sleep_end");
    }
    if s.contains("sleep") {
        return Some("sleep");
    }
    if s.contains("dead") || s.contains("death") || s.contains("die") {
        return Some("death");
    }
    if s.contains("dmag") || s.contains("dmg") || s.contains("damage") || s.contains("hurt") || s.contains("hit") {
        return Some("damage");
    }
    if s.contains("guard") || s.contains("block") || s.contains("defend") {
        return Some("guard");
    }
    if s.contains("walk") {
        return Some("walk");
    }
    if s.contains("run") || s.contains("sprint") || s.contains("dash") {
        return Some("run");
    }
    if s.contains("idle") || s.contains("nut") || s.contains("stand") || s.contains("wait") {
        return Some("idle");
    }
    if s.contains("atk") || s.contains("attack") || s.contains("bite") || s.contains("slash") || s.contains("punch") {
        return Some("attack");
    }
    if s.contains("skl") || s.contains("skill") || s.contains("cast") || s.contains("special") || s.contains("sp") {
        return Some("skill");
    }
    if s.contains("ges") || s.contains("gesture") || s.contains("roar") || s.contains("taunt") {
        return Some("gesture");
    }
    None
}

pub fn auto_map_clips(dqxi_clips: &[DonorClip], source_clips: &[SourceClip]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for dc in dqxi_clips {
        let mut combined = dc.name.clone();
        for a in &dc.actions {
            combined.push(' ');
            combined.push_str(a);
        }
        let target_cat = clip_category(&combined);
        let hit = source_clips.iter().find(|sc| {
            let sl = sc.name.to_ascii_lowercase();
            let dl = dc.name.to_ascii_lowercase();
            sl == dl || target_cat.is_some() && clip_category(&sc.name) == target_cat
        });
        let fallback = if target_cat == Some("skill") {
            source_clips.iter().find(|sc| clip_category(&sc.name) == Some("attack"))
        } else if target_cat == Some("run") {
            source_clips.iter().find(|sc| clip_category(&sc.name) == Some("walk"))
        } else {
            None
        };
        if let Some(sc) = hit.or(fallback) {
            map.insert(dc.name.clone(), sc.name.clone());
        }
    }
    map
}

pub fn readable_clip_label(clip_name: &str, actions: &[String]) -> String {
    let lo = clip_name.to_ascii_lowercase();
    if lo.contains("idle") {
        return "Idle".into();
    }
    if lo.contains("walk") {
        return "Walk".into();
    }
    if lo.contains("run") {
        return "Run".into();
    }
    if lo.contains("ges") {
        return "Gesture / taunt".into();
    }
    if lo.contains("dead") {
        return "Death".into();
    }
    if lo.contains("dmag") {
        return "Hit / damage".into();
    }
    if lo.contains("guard") {
        return "Guard".into();
    }
    if lo.contains("sleep_1") {
        return "Sleep (fall asleep)".into();
    }
    if lo.contains("sleep_2") {
        return "Sleep (loop)".into();
    }
    if lo.contains("sleep_3") {
        return "Sleep (wake up)".into();
    }
    if let Some(rest) = lo.split("atk").nth(1) {
        let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        return match num.parse::<u32>() {
            Ok(n) => format!("Attack {n}"),
            Err(_) => "Attack".into(),
        };
    }
    if let Some(rest) = lo.split("skl").nth(1) {
        let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        return match num.parse::<u32>() {
            Ok(n) => format!("Skill {n}"),
            Err(_) => "Skill".into(),
        };
    }
    if !actions.is_empty() {
        return actions.join(", ");
    }
    clip_name.to_string()
}

/// Step heading: a number and what to do.
fn step(ui: &mut egui::Ui, number: &str, text: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(number).color(theme::ACCENT).strong());
        ui.label(egui::RichText::new(text).strong());
    });
}

fn choice_list(ui: &mut egui::Ui, dlg: &mut MonsterImportDialog, choices: &[ModelChoice]) -> Option<(usize, u8)> {
    let mut picked = None;
    ui.add(egui::TextEdit::singleline(&mut dlg.family_filter).hint_text("Search a monster\u{2026}").desired_width(f32::INFINITY));
    ui.separator();
    let q = dlg.family_filter.trim().to_lowercase();
    egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
        let mut group = "";
        let mut any = false;
        for c in choices {
            let title = c.title(&dlg.monster);
            if !q.is_empty() && !title.to_lowercase().contains(&q) && !c.code().contains(&q) && !c.users.iter().any(|u| u.to_lowercase().contains(&q)) {
                continue;
            }
            any = true;
            let own = if c.current {
                "Its look now"
            } else if c.users.is_empty() {
                "Used by no monster"
            } else {
                "Used by other monsters"
            };
            if own != group {
                group = own;
                ui.label(theme::faint_label(group));
            }
            if ui.selectable_label(c.row == dlg.family_row && c.variant == dlg.variant, title).on_hover_text(c.code()).clicked() {
                picked = Some((c.row, c.variant));
                ui.close();
            }
        }
        if !any {
            ui.label(theme::faint_label("No monster found"));
        }
    });
    picked
}

pub fn show_dialog(ui: &egui::Ui, root: &Path, dlg: &mut MonsterImportDialog, choices: &[ModelChoice]) {
    if !dlg.open {
        return;
    }
    let mut open = true;
    crate::ui::window::AppWindow::modal("monster_import", "Import a monster model")
        .width(720.0)
        .show(ui.ctx(), &mut open, |ui| {
            let chosen = choices.iter().find(|c| c.row == dlg.family_row && c.variant == dlg.variant).cloned();
            let cur_family = chosen.as_ref().map(|c| c.family.clone()).unwrap_or_default();
            dlg.read_what_is_new(root, &cur_family);

            ui.label(theme::dim_label(format!("Gives {} your own 3D model and animations. In 2D mode it keeps its old picture.", dlg.monster)));
            ui.add_space(8.0);
            step(ui, "1", "Your model");
            ui.horizontal(|ui| {
                crate::ui::file_pick::path_field(ui, "monster_source", &mut dlg.source_path, "A .glb or .gltf file with a skeleton", "Choose the monster model", crate::ui::file_pick::Pick::File(crate::ui::file_pick::GLTF), 440.0);
                if !dlg.inspected_path.is_empty()
                    && ui
                        .add_enabled_ui(!dlg.source_job.running(), |ui| crate::ui::widgets::btn(ui, "Read again"))
                        .inner
                        .on_hover_text("Use this after you saved the file again, for example from Blender")
                        .clicked()
                {
                    dlg.inspected_path.clear();
                }
            });
            if let Some(src) = &dlg.source_info {
                let tris: usize = src.meshes.iter().map(|m| m.triangles).sum();
                ui.horizontal(|ui| {
                    ui.label(theme::faint_label(format!("{} bones, {} triangles, {} animations", src.bones.len(), tris, src.clips.len())));
                    ui.add_space(12.0);
                    ui.label(theme::dim_label("Size"));
                    ui.add(egui::DragValue::new(&mut dlg.scale).range(0.001..=100.0).speed(0.02).max_decimals(3))
                        .on_hover_text("1 keeps the size from your file, 2 makes it twice as big");
                    ui.label(theme::faint_label(format!("{:.2} wide, {:.2} high in the game", src.bounds.width * dlg.scale, src.bounds.height * dlg.scale)));
                });
            }

            ui.add_space(10.0);
            step(ui, "2", "Which look should it replace?");
            ui.label(theme::faint_label("Studio cannot add an extra monster model, so yours takes the place of an existing one."));
            let label = chosen.as_ref().map_or("Pick a look\u{2026}".to_string(), |c| c.title(&dlg.monster));
            let mut picked = None;
            egui::ComboBox::from_id_salt("import_target_look")
                .selected_text(label)
                .width(440.0)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(ui, |ui| picked = choice_list(ui, dlg, choices));
            if let Some((row, variant)) = picked {
                dlg.family_row = row;
                dlg.variant = variant;
            }
            if let Some(c) = &chosen {
                for (fine, text) in c.effects() {
                    ui.label(egui::RichText::new(text).size(12.0).color(if fine { theme::OK } else { theme::WARN }));
                }
            }

            ui.add_space(10.0);
            step(ui, "3", "Bones and movements");
            egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                if let Some(src) = dlg.source_info.clone() {
                    ui.label(theme::faint_label("Studio matched them by name. Open a part to check or change it."));
                    let bone_names: Vec<String> = src.bones.iter().map(|b| b.name.clone()).collect();
                    let clip_names: Vec<String> = src.clips.iter().map(|c| c.name.clone()).collect();

                    egui::CollapsingHeader::new(egui::RichText::new("Head, body and feet").strong())
                        .default_open(false)
                        .show(ui, |ui| {
                            let labels = [
                                ("Camera looks at", "Where the battle camera and the target cursor point"),
                                ("Head", "Effects on the head appear here"),
                                ("Body", "Effects on the body appear here"),
                                ("Feet", "The bone on the ground"),
                                ("Hits land on", "Where the flash of a hit appears"),
                            ];
                            egui::Grid::new("import_attach_grid").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                                for (k, (lbl, tip)) in labels.iter().enumerate() {
                                    ui.label(theme::dim_label(*lbl)).on_hover_text(*tip);
                                    let cur = dlg.attach_bones[k].clone();
                                    egui::ComboBox::from_id_salt(("imp_attach", k))
                                        .selected_text(if cur.is_empty() { "(first bone)" } else { cur.as_str() })
                                        .width(220.0)
                                        .show_ui(ui, |ui| {
                                            for bn in &bone_names {
                                                if ui.selectable_label(cur == *bn, bn).clicked() {
                                                    dlg.attach_bones[k] = bn.clone();
                                                }
                                            }
                                        });
                                    ui.end_row();
                                }
                            });
                        });

                    ui.add_space(4.0);
                    let eb_title = if dlg.extra_bones.is_empty() {
                        "Weapon and breath (optional)".to_string()
                    } else {
                        format!("Weapon and breath ({})", dlg.extra_bones.len())
                    };
                    egui::CollapsingHeader::new(egui::RichText::new(eb_title).strong())
                        .default_open(!dlg.extra_bones.is_empty())
                        .show(ui, |ui| {
                            ui.label(theme::faint_label(
                                "Some battle movements put a weapon in the hand or breath fire. They look for a bone with a fixed name: add it here and choose where it sits.",
                            ));
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                let find_bone = |needles: &[&str], fallback: &str| -> String {
                                    bone_names
                                        .iter()
                                        .find(|n| {
                                            let l = n.to_lowercase();
                                            needles.iter().any(|k| l.contains(k))
                                        })
                                        .cloned()
                                        .unwrap_or_else(|| fallback.to_string())
                                };
                                if crate::ui::widgets::btn_small(ui, "+ Weapon hand")
                                    .on_hover_text("The right hand of monsters that swing a weapon (bone n_buki_r)")
                                    .clicked()
                                    && !dlg.extra_bones.iter().any(|e| e.name == "n_buki_r")
                                {
                                    let fallback = bone_names.first().cloned().unwrap_or_default();
                                    let parent = find_bone(&["arm_r", "hand_r", "r_arm", "r_hand", "rightarm", "right_arm"], &fallback);
                                    dlg.extra_bones.push(ExtraBoneSpec {
                                        name: "n_buki_r".into(),
                                        parent,
                                        offset: [0.0; 3],
                                    });
                                }
                                if crate::ui::widgets::btn_small(ui, "+ Breath")
                                    .on_hover_text("The mouth of monsters that breathe fire (bone j_bero_a)")
                                    .clicked()
                                    && !dlg.extra_bones.iter().any(|e| e.name == "j_bero_a")
                                {
                                    let fallback = if dlg.attach_bones[1].is_empty() {
                                        bone_names.first().cloned().unwrap_or_default()
                                    } else {
                                        dlg.attach_bones[1].clone()
                                    };
                                    let parent = find_bone(&["jaw", "mouth", "head"], &fallback);
                                    dlg.extra_bones.push(ExtraBoneSpec {
                                        name: "j_bero_a".into(),
                                        parent,
                                        offset: [0.0; 3],
                                    });
                                }
                                if crate::ui::widgets::btn_small(ui, "+ Other").clicked() {
                                    dlg.extra_bones.push(ExtraBoneSpec {
                                        name: String::new(),
                                        parent: bone_names.first().cloned().unwrap_or_default(),
                                        offset: [0.0; 3],
                                    });
                                }
                            });
                            if !dlg.extra_bones.is_empty() {
                                ui.add_space(4.0);
                                let mut remove_idx: Option<usize> = None;
                                egui::Grid::new("import_extra_bones_grid").num_columns(4).spacing([8.0, 4.0]).show(ui, |ui| {
                                    ui.label(theme::faint_label("Bone name"));
                                    ui.label(theme::faint_label("Sits on"));
                                    ui.label(theme::faint_label("Offset (X, Y, Z)"));
                                    ui.label("");
                                    ui.end_row();
                                    for (ei, eb) in dlg.extra_bones.iter_mut().enumerate() {
                                        ui.add(egui::TextEdit::singleline(&mut eb.name).hint_text("e.g. n_buki_r").desired_width(110.0));
                                        let cur_p = eb.parent.clone();
                                        egui::ComboBox::from_id_salt(("imp_eb_parent", ei))
                                            .selected_text(if cur_p.is_empty() { "N_ALL" } else { cur_p.as_str() })
                                            .width(140.0)
                                            .show_ui(ui, |ui| {
                                                if ui.selectable_label(cur_p.is_empty() || cur_p == "N_ALL", "N_ALL").clicked() {
                                                    eb.parent = "N_ALL".into();
                                                }
                                                for bn in &bone_names {
                                                    if ui.selectable_label(cur_p == *bn, bn).clicked() {
                                                        eb.parent = bn.clone();
                                                    }
                                                }
                                            });
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            for axis in 0..3 {
                                                ui.add(egui::DragValue::new(&mut eb.offset[axis]).speed(0.05).max_decimals(2));
                                            }
                                        });
                                        if crate::ui::widgets::btn_small(ui, "\u{00d7}").on_hover_text("Remove extra bone").clicked() {
                                            remove_idx = Some(ei);
                                        }
                                        ui.end_row();
                                    }
                                });
                                if let Some(ri) = remove_idx {
                                    dlg.extra_bones.remove(ri);
                                }
                            }
                        });

                    if let Some(fam) = dlg.family_info.clone() {
                        ui.add_space(4.0);
                        let carriers = &fam.field_carriers;
                        let mapped_cnt = dlg.bone_map.values().filter(|v| !v.is_empty()).count();
                        egui::CollapsingHeader::new(
                            egui::RichText::new(format!("Bones on the map ({mapped_cnt} of {} used)", carriers.len())).strong(),
                        )
                        .default_open(false)
                        .show(ui, |ui| {
                            if src.bones.len() > carriers.len() {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "On the map this look has {} bones, your model has {}. Bones without a partner move with the one they hang on.",
                                        carriers.len(),
                                        src.bones.len()
                                    ))
                                    .small()
                                    .color(theme::WARN),
                                );
                            }
                            if crate::ui::widgets::btn_small(ui, "Match again").clicked() {
                                dlg.bone_map = auto_map_bones(&src.bones, carriers);
                            }
                            egui::Grid::new("import_bone_map_grid").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                                for sb in &src.bones {
                                    ui.label(format!("{} ({} verts)", sb.name, sb.vertex_count));
                                    let cur = dlg.bone_map.get(&sb.name).cloned().unwrap_or_default();
                                    egui::ComboBox::from_id_salt(("imp_bone_map", sb.index))
                                        .selected_text(if cur.is_empty() { "(moves with its parent)" } else { cur.as_str() })
                                        .width(220.0)
                                        .show_ui(ui, |ui| {
                                            if ui.selectable_label(cur.is_empty(), "(moves with its parent)").clicked() {
                                                dlg.bone_map.remove(&sb.name);
                                            }
                                            for c in carriers {
                                                if ui.selectable_label(cur == *c, c).clicked() {
                                                    dlg.bone_map.insert(sb.name.clone(), c.clone());
                                                }
                                            }
                                        });
                                    ui.end_row();
                                }
                            });
                        });

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if crate::ui::widgets::btn_small(ui, "Match movements by name again").clicked() {
                                dlg.field_clip_map = auto_map_clips(&fam.field_clips, &src.clips);
                                dlg.battle_clip_map = auto_map_clips(&fam.battle_clips, &src.clips);
                            }
                        });

                        egui::CollapsingHeader::new(egui::RichText::new("Movements on the map").strong())
                            .default_open(true)
                            .show(ui, |ui| {
                                clip_mapping_grid(ui, "fld_clip_grid", &fam.field_clips, &clip_names, &mut dlg.field_clip_map);
                            });

                        egui::CollapsingHeader::new(egui::RichText::new("Movements in battle").strong())
                            .default_open(true)
                            .show(ui, |ui| {
                                clip_mapping_grid(ui, "btl_clip_grid", &fam.battle_clips, &clip_names, &mut dlg.battle_clip_map);
                            });
                    }
                } else {
                    ui.label(theme::faint_label("Choose your model first. Its bones and animations then show up here."));
                }
            });

            ui.add_space(6.0);
            egui::CollapsingHeader::new("Advanced").id_salt("import_advanced").default_open(false).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::dim_label("Battle movements from"));
                    let name = |family: &str| choices.iter().filter(|c| c.family == family).find_map(|c| c.users.first().or(c.same_body.first()).cloned()).unwrap_or_else(|| format!("Unused monster {family}"));
                    let now = if dlg.btl_from.is_empty() { "The look it replaces".to_string() } else { name(&dlg.btl_from) };
                    egui::ComboBox::from_id_salt("import_btl_from").selected_text(now).width(240.0).show_ui(ui, |ui| {
                        if ui.selectable_label(dlg.btl_from.is_empty(), "The look it replaces").clicked() {
                            dlg.btl_from.clear();
                        }
                        let mut seen: Vec<&str> = vec![];
                        for c in choices.iter().filter(|c| c.fights) {
                            if !seen.contains(&c.family.as_str()) {
                                seen.push(&c.family);
                                if ui.selectable_label(dlg.btl_from == c.family, name(&c.family)).on_hover_text(&c.family).clicked() {
                                    dlg.btl_from = c.family.clone();
                                }
                            }
                        }
                    });
                })
                .response
                .on_hover_text("Uses the attacks and skills movements of another monster as the base");
                if dlg.family_info.as_ref().is_some_and(|f| f.has_fld_pack && !f.has_field_bxon) {
                    ui.checkbox(&mut dlg.add_field_bxon, "Let it move on the map")
                        .on_hover_text("This look has no list that says which movement is walking or standing. Studio adds one");
                }
            });

            ui.separator();
            let busy = dlg.import_job.running() || dlg.source_job.running() || dlg.family_job.running();
            if !dlg.error.is_empty() {
                ui.label(egui::RichText::new(&dlg.error).color(theme::ERR));
            }
            let missing = if busy {
                Some(dlg.status.clone())
            } else if dlg.source_path.trim().is_empty() {
                Some("Choose your model first".into())
            } else if dlg.source_info.is_none() {
                Some(if dlg.error.is_empty() { "There is no .glb or .gltf file at this place" } else { "Your model could not be read" }.into())
            } else if chosen.is_none() {
                Some("Pick the look it replaces".into())
            } else if dlg.family_info.is_none() {
                Some("The look could not be read, pick another".into())
            } else {
                None
            };
            crate::ui::widgets::button_row(ui, |ui| {
                if ui.add_enabled(missing.is_none(), theme::filled_button("Import model", theme::ACCENT)).clicked() {
                    dlg.start_import(root, &cur_family);
                }
                if crate::ui::widgets::btn(ui, "Cancel").clicked() {
                    dlg.open = false;
                }
                if let Some(m) = missing {
                    ui.label(theme::faint_label(m));
                }
            });
        });
    if !open {
        dlg.open = false;
    }
}

fn clip_mapping_grid(ui: &mut egui::Ui, id: &str, dqxi_clips: &[DonorClip], source_clips: &[String], map: &mut BTreeMap<String, String>) {
    egui::Grid::new(id).num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
        for (i, dc) in dqxi_clips.iter().enumerate() {
            let label = readable_clip_label(&dc.name, &dc.actions);
            let mut tip = format!("Clip: {} ({} frames{})", dc.name, dc.frames, if dc.is_loop { ", looping" } else { "" });
            if !dc.actions.is_empty() {
                tip.push_str(&format!("\nActions: {}", dc.actions.join(", ")));
            }
            ui.label(theme::dim_label(label)).on_hover_text(tip);
            let cur = map.get(&dc.name).cloned().unwrap_or_default();
            egui::ComboBox::from_id_salt((id, i))
                .selected_text(if cur.is_empty() { "(none, stands still)" } else { cur.as_str() })
                .width(240.0)
                .show_ui(ui, |ui| {
                    if ui.selectable_label(cur.is_empty(), "(none, stands still)").clicked() {
                        map.remove(&dc.name);
                    }
                    for sc in source_clips {
                        if ui.selectable_label(cur == *sc, sc).clicked() {
                            map.insert(dc.name.clone(), sc.clone());
                        }
                    }
                });
            ui.end_row();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_map_bones_prefers_roots_and_weighted_bones_within_carrier_limit() {
        let bones = vec![
            SourceBone { index: 0, name: "root".into(), parent: -1, vertex_count: 10 },
            SourceBone { index: 1, name: "tiny_tip".into(), parent: 0, vertex_count: 0 },
            SourceBone { index: 2, name: "body".into(), parent: 0, vertex_count: 250 },
            SourceBone { index: 3, name: "head".into(), parent: 2, vertex_count: 120 },
        ];
        let carriers = vec!["BN_Hips".into(), "BN_Spine1".into(), "BN_Head".into()];
        let mapped = auto_map_bones(&bones, &carriers);
        assert_eq!(mapped.len(), 3);
        assert_eq!(mapped.get("root").map(String::as_str), Some("BN_Hips"));
        assert_eq!(mapped.get("body").map(String::as_str), Some("BN_Spine1"));
        assert_eq!(mapped.get("head").map(String::as_str), Some("BN_Head"));
        assert!(!mapped.contains_key("tiny_tip"));
    }

    #[test]
    fn auto_map_attach_bones_and_clips_match_standard_names() {
        let bones = vec![
            SourceBone { index: 0, name: "Hips".into(), parent: -1, vertex_count: 20 },
            SourceBone { index: 1, name: "Spine_Torso".into(), parent: 0, vertex_count: 100 },
            SourceBone { index: 2, name: "Skull_Head".into(), parent: 1, vertex_count: 60 },
        ];
        assert_eq!(
            auto_map_attach_bones(&bones),
            ["Skull_Head", "Skull_Head", "Spine_Torso", "Hips", "Spine_Torso"]
        );

        let dq_clips = vec![
            DonorClip { name: "cbhm_idle0".into(), frames: 30, is_loop: true, actions: vec!["nut".into()] },
            DonorClip { name: "cblm_walk_f".into(), frames: 34, is_loop: true, actions: vec!["Walk".into()] },
            DonorClip { name: "cbhm_atk1".into(), frames: 41, is_loop: false, actions: vec!["atk1".into()] },
            DonorClip { name: "cbhm_skl01_1".into(), frames: 60, is_loop: false, actions: vec![] },
            DonorClip { name: "cbhm_dead".into(), frames: 80, is_loop: false, actions: vec!["dead".into()] },
        ];
        let src_clips = vec![
            SourceClip { name: "Idle_Loop".into(), duration: 1.0, frames: 30 },
            SourceClip { name: "Walk_Cycle".into(), duration: 1.1, frames: 33 },
            SourceClip { name: "Bite_Attack".into(), duration: 0.8, frames: 24 },
            SourceClip { name: "Death_Fall".into(), duration: 1.5, frames: 45 },
        ];
        let cm = auto_map_clips(&dq_clips, &src_clips);
        assert_eq!(cm.get("cbhm_idle0").map(String::as_str), Some("Idle_Loop"));
        assert_eq!(cm.get("cblm_walk_f").map(String::as_str), Some("Walk_Cycle"));
        assert_eq!(cm.get("cbhm_atk1").map(String::as_str), Some("Bite_Attack"));
        assert_eq!(cm.get("cbhm_skl01_1").map(String::as_str), Some("Bite_Attack")); // fallback from attack
        assert_eq!(cm.get("cbhm_dead").map(String::as_str), Some("Death_Fall"));
        assert_eq!(readable_clip_label("cblm_walk_f", &["Walk".into()]), "Walk");
        assert_eq!(readable_clip_label("cbhm_atk1", &["atk1".into()]), "Attack 1");
        assert_eq!(readable_clip_label("cbhm_skl02_1", &[]), "Skill 2");
    }
}
