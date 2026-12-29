//! Scene Lighting Editor for the 3D Level Editor.
//!
//! Reads the level's background `.bch` `H3DLight` records directly in Rust,
//! previews edits live in the 3D viewport (`RenderOptions::light_override` and
//! `chara_light_override`), persists changes to `editor_projects/<level>.json`,
//! and is written into the background `.bch` on Save to mod (`dqxi_formats::level_extras::patch_lights`, same size).

use std::path::Path;

use eframe::egui;

use super::*;
use crate::render::mesh::FragLight;

#[derive(Clone, Debug, PartialEq)]
pub struct SceneLight {
    pub index: usize,
    pub name: String,
    pub is_point: bool,
    pub enabled: bool,
    pub ambient: [u8; 3],
    pub diffuse: [u8; 3],
    pub direction: [f32; 3],
    pub position: [f32; 3],
}

impl SceneLight {
    pub fn friendly_name(&self) -> String {
        let lower = self.name.to_ascii_lowercase();
        if lower.contains("chara") {
            "Characters".into()
        } else if lower.contains("24h") {
            "Sun / Map".into()
        } else if lower.contains("unq") {
            "Area".into()
        } else if lower.ends_with("_directional") {
            "Map".into()
        } else if self.name.is_empty() {
            format!("Light {}", self.index)
        } else {
            self.name.clone()
        }
    }

    pub fn role_hint(&self) -> &'static str {
        let lower = self.name.to_ascii_lowercase();
        if lower.contains("chara") {
            "Lights 3D characters & monsters (Hero, party, NPCs) in this level."
        } else if lower.contains("24h") {
            "Main sun/world light for map geometry (buildings, terrain, walls)."
        } else if lower.contains("unq") {
            "Secondary area light used by special/accent materials in this map."
        } else if lower.ends_with("_directional") {
            "Main light for this room's map geometry (walls, floors, props)."
        } else if self.is_point {
            "Local point light shining outward from its 3D position."
        } else {
            "Directional scene light stored in the background BCH."
        }
    }

    pub fn is_chara(&self) -> bool {
        self.name.to_ascii_lowercase().contains("chara")
    }

    pub fn to_frag_light(&self) -> FragLight {
        if !self.enabled {
            return FragLight {
                ambient: [0.0; 3],
                diffuse: [0.0; 3],
                point: self.is_point,
                vec: if self.is_point { self.position } else { self.direction },
                stage0_scale: 1.0,
            };
        }
        FragLight {
            ambient: [
                self.ambient[0] as f32 / 255.0,
                self.ambient[1] as f32 / 255.0,
                self.ambient[2] as f32 / 255.0,
            ],
            diffuse: [
                self.diffuse[0] as f32 / 255.0,
                self.diffuse[1] as f32 / 255.0,
                self.diffuse[2] as f32 / 255.0,
            ],
            point: self.is_point,
            vec: if self.is_point { self.position } else { self.direction },
            stage0_scale: 1.0,
        }
    }
}

#[derive(Clone)]
pub struct LightDrag {
    pub index: usize,
    pub is_point: bool,
    pub pointer: egui::Pos2,
    pub start_tip: Vec3,
    pub origin: Vec3,
    pub start_pos: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DayCyclePhase {
    pub bg_main_amb: [f32; 3],
    pub bg_main_dif: [f32; 3],
    pub bg_area_amb: [f32; 3],
    pub bg_area_dif: [f32; 3],
    pub sky_top: [f32; 3],
    pub sky_horizon: [f32; 3],
    pub chara_amb: [f32; 3],
    pub chara_dif: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct DayCyclePreset {
    pub raw_index: usize,
    pub label: &'static str,
    /// `[Morning, Day, Evening, Night]` from `level_3dBGTime.bxon` & `level_3dCharaTime.bxon`.
    pub phases: [DayCyclePhase; 4],
}

#[derive(Clone, Debug)]
pub struct DayCycleTable {
    pub presets: Vec<DayCyclePreset>,
    /// Phase durations from `field_time_zone.bxon` (`[Morning, Day, Evening, Night]`, default `[360, 720, 360, 720]`).
    pub durations: [u32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct DayCycleSample {
    pub bg_main: FragLight,
    pub bg_area: FragLight,
    pub chara: FragLight,
    pub direction: [f32; 3],
    pub sky_color: egui::Color32,
    pub phase_name: &'static str,
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn to_u8_rgb(c: [f32; 3]) -> [u8; 3] {
    [
        (c[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (c[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (c[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

/// Compute a smooth, continuous 24-hour sun/moon light-travel direction for `hour` in `[0, 24)`.
/// Zero discontinuities at dawn, dusk, or midnight:
/// - `06:00`: East (`yaw = -90°`, low `pitch = -18°`)
/// - `12:00`: Overhead (`yaw = 0°`, high `pitch = -70°`)
/// - `18:00`: West (`yaw = +90°`, low `pitch = -18°`)
/// - `00:00`: North moonlight (`yaw = ±180°`, `pitch = -46°`)
pub fn sun_direction_for_hour(hour: f32) -> [f32; 3] {
    let h = hour.rem_euclid(24.0);
    let yaw = ((h - 12.0) / 24.0) * 360.0;
    let c = (((h - 12.0) / 12.0) * std::f32::consts::PI).cos();
    let day_arc = c.max(0.0);
    let night_arc = (-c).max(0.0);
    let pitch = -18.0 - 52.0 * day_arc * day_arc - 28.0 * night_arc * night_arc;
    yaw_pitch_to_dir(yaw, pitch)
}

impl DayCycleTable {
    pub fn load(root: &Path) -> Self {
        let mut durations = [360u32, 720, 360, 720];
        if let Ok(raw) = std::fs::read(root.join("game_data/packs/fieldcmn/field_time_zone.bxon"))
            && raw.len() >= 0x2C + 16
        {
            for i in 0..4 {
                if let Some(v) = u32_at(&raw, 0x2C + i * 4)
                    && v > 0
                {
                    durations[i] = v;
                }
            }
        }

        let bg_raw = std::fs::read(root.join("game_data/packs/gamecmn/level_3dBGTime.bxon")).ok();
        let ch_raw = std::fs::read(root.join("game_data/packs/gamecmn/level_3dCharaTime.bxon")).ok();

        let read_f32s = |raw: &Option<Vec<u8>>, off_floats: usize, count: usize| -> Option<Vec<f32>> {
            let d = raw.as_ref()?;
            let byte_off = 0x2C + off_floats * 4;
            if byte_off + count * 4 > d.len() {
                return None;
            }
            let mut out = Vec::with_capacity(count);
            for i in 0..count {
                out.push(f32_at(d, byte_off + i * 4)?);
            }
            Some(out)
        };

        // Distinct presets in level_3dBGTime.bxon (presets 7..13 duplicate 0..6, preset 3 duplicates 2).
        let specs: [(usize, &'static str); 6] = [
            (0, "Clear (Default)"),
            (1, "Overcast / Rain"),
            (2, "Warm / Arid"),
            (4, "Night Only"),
            (5, "Act 2 Ruin"),
            (6, "Dark / Storm"),
        ];

        let mut presets = Vec::with_capacity(specs.len());
        for (pidx, label) in specs {
            if let (Some(bg), Some(ch)) = (read_f32s(&bg_raw, pidx * 72, 72), read_f32s(&ch_raw, pidx * 24, 24)) {
                let mut phases = [DayCyclePhase {
                    bg_main_amb: [0.4, 0.53, 0.6],
                    bg_main_dif: [0.65, 0.6, 0.5],
                    bg_area_amb: [1.0, 1.0, 1.0],
                    bg_area_dif: [1.0, 1.0, 1.0],
                    sky_top: [0.0, 0.6, 1.0],
                    sky_horizon: [1.0, 1.0, 1.0],
                    chara_amb: [0.48, 0.55, 0.65],
                    chara_dif: [0.45, 0.38, 0.3],
                }; 4];
                for ph in 0..4 {
                    let b = ph * 18;
                    let c = ph * 6;
                    phases[ph] = DayCyclePhase {
                        bg_main_amb: [bg[b], bg[b + 1], bg[b + 2]],
                        bg_main_dif: [bg[b + 3], bg[b + 4], bg[b + 5]],
                        bg_area_amb: [bg[b + 6], bg[b + 7], bg[b + 8]],
                        bg_area_dif: [bg[b + 9], bg[b + 10], bg[b + 11]],
                        sky_top: [bg[b + 12], bg[b + 13], bg[b + 14]],
                        sky_horizon: [bg[b + 15], bg[b + 16], bg[b + 17]],
                        chara_amb: [ch[c], ch[c + 1], ch[c + 2]],
                        chara_dif: [ch[c + 3], ch[c + 4], ch[c + 5]],
                    };
                }
                presets.push(DayCyclePreset { raw_index: pidx, label, phases });
            }
        }

        if presets.is_empty() {
            // Fallback if game_data BXONs aren't present
            presets.push(DayCyclePreset {
                raw_index: 0,
                label: "Clear (Default)",
                phases: [
                    DayCyclePhase {
                        bg_main_amb: [0.32, 0.40, 0.70],
                        bg_main_dif: [0.40, 0.55, 0.70],
                        bg_area_amb: [0.82, 0.83, 0.90],
                        bg_area_dif: [0.82, 0.83, 0.90],
                        sky_top: [0.65, 0.50, 0.80],
                        sky_horizon: [0.92, 0.90, 1.0],
                        chara_amb: [0.40, 0.50, 0.60],
                        chara_dif: [0.35, 0.40, 0.55],
                    },
                    DayCyclePhase {
                        bg_main_amb: [0.40, 0.53, 0.60],
                        bg_main_dif: [0.65, 0.60, 0.50],
                        bg_area_amb: [1.0, 1.0, 1.0],
                        bg_area_dif: [1.0, 1.0, 1.0],
                        sky_top: [0.0, 0.60, 1.0],
                        sky_horizon: [1.0, 1.0, 1.0],
                        chara_amb: [0.48, 0.55, 0.65],
                        chara_dif: [0.45, 0.38, 0.30],
                    },
                    DayCyclePhase {
                        bg_main_amb: [0.32, 0.30, 0.40],
                        bg_main_dif: [0.60, 0.55, 0.45],
                        bg_area_amb: [1.0, 0.60, 0.35],
                        bg_area_dif: [1.0, 0.60, 0.35],
                        sky_top: [0.50, 0.30, 0.60],
                        sky_horizon: [0.83, 0.33, 0.21],
                        chara_amb: [0.50, 0.40, 0.50],
                        chara_dif: [0.45, 0.40, 0.32],
                    },
                    DayCyclePhase {
                        bg_main_amb: [0.25, 0.35, 0.80],
                        bg_main_dif: [0.02, 0.10, 0.20],
                        bg_area_amb: [0.20, 0.25, 0.50],
                        bg_area_dif: [0.0, 0.035, 0.15],
                        sky_top: [0.10, 0.25, 0.40],
                        sky_horizon: [0.12, 0.25, 0.53],
                        chara_amb: [0.45, 0.50, 0.90],
                        chara_dif: [0.10, 0.10, 0.20],
                    },
                ],
            });
        }

        Self { presets, durations }
    }

    /// Sample smoothly interpolated 24-hour lighting at `hour` in `[0, 24)`.
    /// Phase centers match `field_time_zone.bxon` (`[360, 720, 360, 720]`):
    /// Night `00:00`, Morning `06:00`, Day `12:00`, Evening `18:00`.
    pub fn sample(&self, hour: f32, preset_idx: usize) -> DayCycleSample {
        let preset = &self.presets[preset_idx.min(self.presets.len().saturating_sub(1))];
        let h = hour.rem_euclid(24.0);
        // Keyframe anchors: (hour, phase_index)
        let (a_idx, b_idx, raw_t) = if h < 6.0 {
            (3, 0, h / 6.0)
        } else if h < 12.0 {
            (0, 1, (h - 6.0) / 6.0)
        } else if h < 18.0 {
            (1, 2, (h - 12.0) / 6.0)
        } else {
            (2, 3, (h - 18.0) / 6.0)
        };
        let t = raw_t * raw_t * (3.0 - 2.0 * raw_t);
        let a = preset.phases[a_idx];
        let b = preset.phases[b_idx];

        let dir = sun_direction_for_hour(h);
        let bg_main = FragLight {
            ambient: lerp3(a.bg_main_amb, b.bg_main_amb, t),
            diffuse: lerp3(a.bg_main_dif, b.bg_main_dif, t),
            point: false,
            vec: dir,
            stage0_scale: 1.0,
        };
        let bg_area = FragLight {
            ambient: lerp3(a.bg_area_amb, b.bg_area_amb, t),
            diffuse: lerp3(a.bg_area_dif, b.bg_area_dif, t),
            point: false,
            vec: dir,
            stage0_scale: 1.0,
        };
        let chara = FragLight {
            ambient: lerp3(a.chara_amb, b.chara_amb, t),
            diffuse: lerp3(a.chara_dif, b.chara_dif, t),
            point: false,
            vec: dir,
            stage0_scale: 1.0,
        };
        let sky = lerp3(
            lerp3(a.sky_top, a.sky_horizon, 0.45),
            lerp3(b.sky_top, b.sky_horizon, 0.45),
            t,
        );
        let [sr, sg, sb] = to_u8_rgb(sky);
        let total = self.durations.iter().map(|&d| d as f32).sum::<f32>().max(1.0);
        let d_morn = self.durations[0] as f32 / total * 24.0;
        let d_day = self.durations[1] as f32 / total * 24.0;
        let d_eve = self.durations[2] as f32 / total * 24.0;
        // Phase boundaries starting from 04:00 dawn (default [360,720,360,720] -> 4h / 8h / 4h / 8h)
        let b_morn = 4.0;
        let b_day = b_morn + d_morn;
        let b_eve = b_day + d_day;
        let b_night = (b_eve + d_eve) % 24.0;
        let phase_name = if h >= b_morn && h < b_day {
            "Morning"
        } else if h >= b_day && h < b_eve {
            "Day"
        } else if h >= b_eve && h < b_night {
            "Evening"
        } else {
            "Night"
        };
        DayCycleSample {
            bg_main,
            bg_area,
            chara,
            direction: dir,
            sky_color: egui::Color32::from_rgb(sr, sg, sb),
            phase_name,
        }
    }
}

pub struct LightState {
    pub loaded_for: String,
    pub original: Vec<SceneLight>,
    pub lights: Vec<SceneLight>,
    pub selected: usize,
    pub live_preview: bool,
    pub section_open: bool,
    pub drag: Option<LightDrag>,
    pub undo: Vec<Vec<SceneLight>>,
    undo_open: bool,
    /// `0` = Level Lights (BCH), `1` = 24h Cycle (Global)
    pub tab: u8,
    /// Retail & editable 24h day-cycle lighting tables (`level_3dBGTime.bxon` & `level_3dCharaTime.bxon`).
    pub original_day_cycle: Option<DayCycleTable>,
    pub day_cycle: Option<DayCycleTable>,
    pub sim_enabled: bool,
    pub sim_hour: f32,
    pub sim_playing: bool,
    pub sim_speed: f32,
    pub sim_preset: usize,
    pub edit_phase: usize,
}

impl Default for LightState {
    fn default() -> Self {
        Self {
            loaded_for: String::new(),
            original: Vec::new(),
            lights: Vec::new(),
            selected: 0,
            live_preview: true,
            section_open: false,
            drag: None,
            undo: Vec::new(),
            undo_open: false,
            tab: 0,
            original_day_cycle: None,
            day_cycle: None,
            sim_enabled: false,
            sim_hour: 12.0,
            sim_playing: false,
            sim_speed: 2.0,
            sim_preset: 0,
            edit_phase: 1,
        }
    }
}

impl LightState {
    pub fn ensure_loaded(&mut self, root: &Path, level: &str, drafts: &super::Drafts) {
        if self.day_cycle.is_none() {
            let tbl = DayCycleTable::load(root);
            self.original_day_cycle = Some(tbl.clone());
            self.day_cycle = Some(tbl);
            self.load_day_cycle_saved(root);
        }
        if self.loaded_for == level {
            return;
        }
        self.loaded_for = level.to_string();
        self.original = load_bch_lights(root, level);
        self.lights = self.original.clone();
        self.selected = 0;
        self.undo.clear();
        self.undo_open = false;
        self.load_saved(&drafts.project(root, level));
        // Auto-select the lighting tab that this level actually uses in-game
        let uses_24h = crate::ui::panels::level_kind::level_kind(level).map(|k| k.uses_24h).unwrap_or(false);
        self.tab = if uses_24h { 1 } else { 0 };
        self.sim_enabled = uses_24h;
        self.sim_playing = false;
    }

    pub fn day_cycle_changed_count(&self) -> usize {
        let (Some(cur), Some(orig)) = (&self.day_cycle, &self.original_day_cycle) else { return 0 };
        let mut n = 0usize;
        for (p, op) in cur.presets.iter().zip(orig.presets.iter()) {
            for ph in 0..4 {
                if p.phases[ph] != op.phases[ph] {
                    n += 1;
                }
            }
        }
        n
    }

    /// The changed day and night colours as `day_cycle.json` has them; `None` before they are loaded.
    pub fn day_cycle_entries(&self) -> Option<Vec<serde_json::Value>> {
        let (Some(cur), Some(orig)) = (&self.day_cycle, &self.original_day_cycle) else { return None };
        let mut entries = Vec::new();
        for (p, op) in cur.presets.iter().zip(orig.presets.iter()) {
            for ph in 0..4 {
                if p.phases[ph] != op.phases[ph] {
                    let v = p.phases[ph];
                    entries.push(serde_json::json!({
                        "preset": p.raw_index,
                        "phase": ph,
                        "bg_main_amb": v.bg_main_amb,
                        "bg_main_dif": v.bg_main_dif,
                        "bg_area_amb": v.bg_area_amb,
                        "bg_area_dif": v.bg_area_dif,
                        "chara_amb": v.chara_amb,
                        "chara_dif": v.chara_dif,
                    }));
                }
            }
        }
        Some(entries)
    }

    pub fn save_day_cycle(&self, root: &Path) {
        let Some(entries) = self.day_cycle_entries() else { return };
        let path = root.join("editor_projects").join("day_cycle.json");
        if entries.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let doc = serde_json::json!({ "entries": entries });
        if let Ok(s) = serde_json::to_string_pretty(&doc) {
            let _ = std::fs::write(&path, s);
        }
    }

    fn load_day_cycle_saved(&mut self, root: &Path) {
        let path = root.join("editor_projects").join("day_cycle.json");
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let Ok(doc) = serde_json::from_str::<serde_json::Value>(&text) else { return };
        let Some(arr) = doc.get("entries").and_then(|v| v.as_array()) else { return };
        let Some(cur) = self.day_cycle.as_mut() else { return };
        let read3 = |item: &serde_json::Value, key: &str| -> Option<[f32; 3]> {
            let a = item.get(key)?.as_array()?;
            if a.len() < 3 {
                return None;
            }
            Some([
                a[0].as_f64()? as f32,
                a[1].as_f64()? as f32,
                a[2].as_f64()? as f32,
            ])
        };
        for item in arr {
            let Some(raw_p) = item.get("preset").and_then(|v| v.as_u64()).map(|n| n as usize) else { continue };
            let Some(ph) = item.get("phase").and_then(|v| v.as_u64()).map(|n| n as usize) else { continue };
            if ph >= 4 {
                continue;
            }
            let Some(preset) = cur.presets.iter_mut().find(|p| p.raw_index == raw_p) else { continue };
            let slot = &mut preset.phases[ph];
            if let Some(v) = read3(item, "bg_main_amb") { slot.bg_main_amb = v; }
            if let Some(v) = read3(item, "bg_main_dif") { slot.bg_main_dif = v; }
            if let Some(v) = read3(item, "bg_area_amb") { slot.bg_area_amb = v; }
            if let Some(v) = read3(item, "bg_area_dif") { slot.bg_area_dif = v; }
            if let Some(v) = read3(item, "chara_amb") { slot.chara_amb = v; }
            if let Some(v) = read3(item, "chara_dif") { slot.chara_dif = v; }
        }
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.sim_enabled && self.sim_playing {
            let dt = ctx.input(|i| i.stable_dt).clamp(0.0, 0.1);
            self.sim_hour = (self.sim_hour + dt * self.sim_speed).rem_euclid(24.0);
            ctx.request_repaint();
        }
    }

    pub fn current_day_sample(&self) -> Option<DayCycleSample> {
        self.day_cycle.as_ref().map(|t| t.sample(self.sim_hour, self.sim_preset))
    }

    pub fn changed_count(&self) -> usize {
        self.lights
            .iter()
            .zip(self.original.iter())
            .filter(|(a, b)| a != b)
            .count()
    }

    pub fn is_changed(&self, i: usize) -> bool {
        self.lights.get(i) != self.original.get(i)
    }

    pub fn push_undo(&mut self) {
        self.undo.push(self.lights.clone());
        if self.undo.len() > 80 {
            self.undo.remove(0);
        }
    }

    pub fn undo(&mut self) -> bool {
        if let Some(prev) = self.undo.pop() {
            self.lights = prev;
            true
        } else {
            false
        }
    }

    /// Per-light `(original, edited)` overrides for map geometry (`dqxi_frag_light`).
    /// Only materials whose retail `frag_light` matches `original` are overridden!
    pub fn map_overrides(&self) -> [Option<(FragLight, FragLight)>; 4] {
        let mut out = [None; 4];
        if !self.live_preview || self.lights.is_empty() {
            return out;
        }
        if self.sim_enabled
            && let Some(sample) = self.current_day_sample()
        {
            let mut slot = 0usize;
            for (i, orig) in self.original.iter().enumerate() {
                if slot >= out.len() {
                    break;
                }
                if !orig.is_chara() && !orig.is_point {
                    let target = if orig.name.to_ascii_lowercase().contains("unq") {
                        sample.bg_area
                    } else {
                        sample.bg_main
                    };
                    let _ = i;
                    out[slot] = Some((orig.to_frag_light(), target));
                    slot += 1;
                }
            }
            return out;
        }
        let mut slot = 0usize;
        for (i, l) in self.lights.iter().enumerate() {
            if slot >= out.len() {
                break;
            }
            if !l.is_chara() && self.is_changed(i)
                && let Some(orig) = self.original.get(i)
            {
                out[slot] = Some((orig.to_frag_light(), l.to_frag_light()));
                slot += 1;
            }
        }
        out
    }

    /// Count how many draw groups in the loaded map mesh match `original[i]`'s baked `frag_light`.
    pub fn matching_map_draws(&self, i: usize, mesh: Option<&crate::render::mesh::Mesh>) -> usize {
        let (Some(orig), Some(m)) = (self.original.get(i), mesh) else { return 0 };
        if orig.is_chara() {
            return 0;
        }
        let o = orig.to_frag_light();
        m.groups
            .iter()
            .filter(|g| {
                g.frag_light.is_some_and(|fl| {
                    (fl.ambient[0] - o.ambient[0]).abs()
                        + (fl.ambient[1] - o.ambient[1]).abs()
                        + (fl.ambient[2] - o.ambient[2]).abs()
                        + (fl.diffuse[0] - o.diffuse[0]).abs()
                        + (fl.diffuse[1] - o.diffuse[1]).abs()
                        + (fl.diffuse[2] - o.diffuse[2]).abs()
                        < 0.08
                })
            })
            .count()
    }

    /// Live preview override for 3D character/actor TEV lighting (`chara_directional`).
    pub fn chara_override(&self) -> Option<FragLight> {
        if !self.live_preview {
            return None;
        }
        if self.sim_enabled
            && let Some(sample) = self.current_day_sample()
        {
            return Some(sample.chara);
        }
        if self.lights.is_empty() {
            return None;
        }
        for (i, l) in self.lights.iter().enumerate() {
            if l.is_chara() && self.is_changed(i) {
                return Some(l.to_frag_light());
            }
        }
        None
    }

    /// Serialize modified lights for `editor_projects/<level>.json`.
    pub fn project_json(&self) -> Vec<serde_json::Value> {
        self.lights
            .iter()
            .enumerate()
            .filter(|(i, _)| self.is_changed(*i))
            .map(|(_, l)| {
                serde_json::json!({
                    "index": l.index,
                    "name": l.name,
                    "enabled": l.enabled,
                    "ambient": l.ambient,
                    "diffuse": l.diffuse,
                    "direction": l.direction,
                    "position": l.position,
                })
            })
            .collect()
    }

    fn load_saved(&mut self, doc: &serde_json::Value) {
        let Some(arr) = doc.get("lights").and_then(|v| v.as_array()) else { return };
        for item in arr {
            let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let idx = item.get("index").and_then(|v| v.as_u64()).map(|n| n as usize);
            let target = if !name.is_empty() {
                self.lights.iter_mut().find(|l| l.name == name)
            } else {
                idx.and_then(|i| self.lights.get_mut(i))
            };
            let Some(l) = target else { continue };
            if let Some(en) = item.get("enabled").and_then(|v| v.as_bool()) {
                l.enabled = en;
            }
            if let Some(a) = item.get("ambient").and_then(|v| v.as_array())
                && a.len() >= 3
            {
                l.ambient = [
                    a[0].as_u64().unwrap_or(0).min(255) as u8,
                    a[1].as_u64().unwrap_or(0).min(255) as u8,
                    a[2].as_u64().unwrap_or(0).min(255) as u8,
                ];
            }
            if let Some(d) = item.get("diffuse").and_then(|v| v.as_array())
                && d.len() >= 3
            {
                l.diffuse = [
                    d[0].as_u64().unwrap_or(0).min(255) as u8,
                    d[1].as_u64().unwrap_or(0).min(255) as u8,
                    d[2].as_u64().unwrap_or(0).min(255) as u8,
                ];
            }
            if let Some(dir) = item.get("direction").and_then(|v| v.as_array())
                && dir.len() == 3
            {
                l.direction = [
                    dir[0].as_f64().unwrap_or(0.0) as f32,
                    dir[1].as_f64().unwrap_or(-1.0) as f32,
                    dir[2].as_f64().unwrap_or(0.0) as f32,
                ];
            }
            if let Some(pos) = item.get("position").and_then(|v| v.as_array())
                && pos.len() == 3
            {
                l.position = [
                    pos[0].as_f64().unwrap_or(0.0) as f32,
                    pos[1].as_f64().unwrap_or(0.0) as f32,
                    pos[2].as_f64().unwrap_or(0.0) as f32,
                ];
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust BCH light reader (exact match to tools/bch_light_patch.py)
// ---------------------------------------------------------------------------

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

fn f32_at(d: &[u8], o: usize) -> Option<f32> {
    Some(f32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

/// Resolve the background pack name for `level` (own pack, else the `a` sibling).
fn bg_pack_name(root: &Path, level: &str) -> String {
    let dir = root.join("game_data/packs/3d/bg");
    if !level.is_empty() && dir.join(level).is_dir() {
        level.to_string()
    } else if level.len() > 1 {
        format!("{}a", &level[..level.len() - 1])
    } else {
        level.to_string()
    }
}

pub fn load_bch_lights(root: &Path, level: &str) -> Vec<SceneLight> {
    let bg = bg_pack_name(root, level);
    let path = root.join("game_data/packs/3d/bg").join(&bg).join(format!("{bg}.bch"));
    let Ok(raw) = std::fs::read(&path) else { return Vec::new() };
    parse_bch_lights(&raw)
}

/// Parse `H3DLight` records from raw BCH bytes.
pub fn parse_bch_lights(data: &[u8]) -> Vec<SceneLight> {
    if data.len() < 0x44 || &data[0..4] != b"BCH\0" {
        return Vec::new();
    }
    let bcomp = data[4];
    let Some(hdr_off) = u32_at(data, 0x08).map(|v| v as usize) else { return Vec::new() };
    let Some(str_off) = u32_at(data, 0x0C).map(|v| v as usize) else { return Vec::new() };
    let Some(cmd_off) = u32_at(data, 0x10).map(|v| v as usize) else { return Vec::new() };
    let Some(data_off) = u32_at(data, 0x14).map(|v| v as usize) else { return Vec::new() };
    let Some(reloc_off) = u32_at(data, 0x1C).map(|v| v as usize) else { return Vec::new() };
    let Some(reloc_len) = u32_at(data, 0x34).map(|v| v as usize) else { return Vec::new() };

    let legacy_sec = |sec: u32| -> u32 {
        if bcomp > 7 && bcomp < 0x21 && sec >= 6 {
            sec - 1
        } else if bcomp < 7 && sec >= 3 {
            sec + 1
        } else {
            sec
        }
    };
    let sec_base = |sec: u32| -> Option<u32> {
        match sec {
            0 => Some(hdr_off as u32),
            1 => Some(str_off as u32),
            2 | 3 => Some(cmd_off as u32),
            4..=8 => Some(data_off as u32 | if sec == 7 { 1 << 31 } else { 0 }),
            _ => None,
        }
    };

    // Relocate pointers in a working copy (only entries targeting Contents / Strings matter for Lights).
    let mut rel = data.to_vec();
    let mut off = 0usize;
    while off + 4 <= reloc_len && reloc_off + off + 4 <= data.len() {
        let v = u32_at(data, reloc_off + off).unwrap_or(0);
        off += 4;
        let mut ptr = (v & 0x01FF_FFFF) as usize;
        let target = legacy_sec((v >> 25) & 0xF);
        let source = v >> 29;
        if source != 0 {
            continue; // Lights & H3D header live in Contents (section 0)
        }
        if target != 1 {
            ptr <<= 2;
        }
        let (Some(sb), Some(db)) = (sec_base(source), sec_base(target)) else { continue };
        let addr = (sb & 0x7FFF_FFFF) as usize + ptr;
        if addr + 4 <= rel.len() {
            let val = u32_at(&rel, addr).unwrap_or(0);
            rel[addr..addr + 4].copy_from_slice(&val.wrapping_add(db).to_le_bytes());
        }
    }

    // H3D dict #5 = Lights (at hdr_off + 5 * 12)
    let dict_off = hdr_off + 5 * 12;
    let (Some(ptr), Some(cnt)) = (u32_at(&rel, dict_off), u32_at(&rel, dict_off + 4)) else {
        return Vec::new();
    };
    let ptr = ptr as usize;
    let cnt = (cnt as usize).min(64);
    if cnt == 0 || ptr + cnt * 4 > rel.len() {
        return Vec::new();
    }

    let mut out = Vec::new();
    for i in 0..cnt {
        let Some(lp) = u32_at(&rel, ptr + i * 4).map(|v| v as usize) else { continue };
        if lp + 0x4C > rel.len() {
            continue;
        }
        let ltype = rel[lp + 0x28];
        if (ltype & 0x08) == 0 {
            continue; // only fragment lights
        }
        let name_off = u32_at(&rel, lp).unwrap_or(0) as usize;
        let name = if name_off > 0 && name_off < rel.len() {
            let end = rel[name_off..].iter().position(|&b| b == 0).unwrap_or(0);
            String::from_utf8_lossy(&rel[name_off..name_off + end]).to_string()
        } else {
            String::new()
        };
        let enabled = rel[lp + 0x29] != 0;
        let is_point = (ltype & 0x03) == 2;
        let position = [
            f32_at(&rel, lp + 0x1C).unwrap_or(0.0),
            f32_at(&rel, lp + 0x20).unwrap_or(0.0),
            f32_at(&rel, lp + 0x24).unwrap_or(0.0),
        ];
        let ambient = [rel[lp + 0x30], rel[lp + 0x31], rel[lp + 0x32]];
        let diffuse = [rel[lp + 0x34], rel[lp + 0x35], rel[lp + 0x36]];
        let direction = [
            f32_at(&rel, lp + 0x40).unwrap_or(0.0),
            f32_at(&rel, lp + 0x44).unwrap_or(-1.0),
            f32_at(&rel, lp + 0x48).unwrap_or(0.0),
        ];
        out.push(SceneLight { index: i, name, is_point, enabled, ambient, diffuse, direction, position });
    }
    out
}

// ---------------------------------------------------------------------------
// Direction <-> (Yaw, Pitch) helpers
// ---------------------------------------------------------------------------

/// Convert a unit light-travel direction vector into `(yaw_deg, pitch_deg)`.
/// `pitch = -90°` shines straight down (`[0, -1, 0]`), `pitch = 0°` is horizontal.
pub fn dir_to_yaw_pitch(dir: [f32; 3]) -> (f32, f32) {
    let mag = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(1e-6);
    let nx = dir[0] / mag;
    let ny = (dir[1] / mag).clamp(-1.0, 1.0);
    let nz = dir[2] / mag;
    let pitch = ny.asin().to_degrees();
    let yaw = nx.atan2(nz).to_degrees();
    (yaw, pitch)
}

pub fn yaw_pitch_to_dir(yaw_deg: f32, pitch_deg: f32) -> [f32; 3] {
    let y = yaw_deg.to_radians();
    let p = pitch_deg.clamp(-89.0, 89.0).to_radians();
    let cp = p.cos();
    [cp * y.sin(), p.sin(), cp * y.cos()]
}

// ---------------------------------------------------------------------------
// 3D Viewport Helper (drawn only when the Lighting section is expanded)
// ---------------------------------------------------------------------------

/// World-space position of the draggable tip (for directional lights: tip of the direction arrow; for point lights: bulb).
fn handle_world_pos(p: &EditorPanel, l: &SceneLight) -> Vec3 {
    if l.is_point {
        Vec3::new(l.position[0], l.position[1], l.position[2])
    } else {
        let len = (p.camera.distance * 0.28).clamp(2.0, 12.0);
        let dir = Vec3::new(l.direction[0], l.direction[1], l.direction[2]).normalized();
        p.camera.target.add(dir.scale(len))
    }
}

/// True when `ptr` is hovering the draggable 3D light arrow tip / point-light bulb.
pub fn handle_hit(p: &EditorPanel, camera: &Camera, rect: egui::Rect, ptr: egui::Pos2) -> bool {
    if !p.lights.section_open || p.lights.sim_enabled || rect.width() <= 1.0 {
        return false;
    }
    let Some(l) = p.lights.lights.get(p.lights.selected) else { return false };
    let mvp = camera.mvp(rect.width() / rect.height());
    let wp = handle_world_pos(p, l);
    project(mvp, wp, rect).is_some_and(|sp| sp.distance(ptr) <= 13.0)
}

pub fn begin_drag(p: &mut EditorPanel, pointer: egui::Pos2) -> bool {
    let sel = p.lights.selected;
    let Some(l) = p.lights.lights.get(sel).cloned() else { return false };
    p.lights.push_undo();
    let origin = p.camera.target;
    let start_tip = handle_world_pos(p, &l);
    p.lights.drag = Some(LightDrag {
        index: sel,
        is_point: l.is_point,
        pointer,
        start_tip,
        origin,
        start_pos: l.position,
    });
    true
}

pub fn update_drag(p: &mut EditorPanel, camera: &Camera, rect: egui::Rect, ptr: egui::Pos2) {
    let Some(d) = p.lights.drag.clone() else { return };
    let Some(l) = p.lights.lights.get_mut(d.index) else { return };
    let sd = ptr - d.pointer;
    let eye = camera.eye();
    let fwd = camera.target.sub(eye).normalized();
    let right = fwd.cross(Vec3::new(0.0, 1.0, 0.0)).normalized();
    let up = right.cross(fwd).normalized();
    let ref_pt = if d.is_point {
        Vec3::new(d.start_pos[0], d.start_pos[1], d.start_pos[2])
    } else {
        d.start_tip
    };
    let depth = ref_pt.sub(eye).dot(fwd).max(0.1);
    let units_per_px = (2.0 * depth * (camera.fov.to_radians() * 0.5).tan()) / rect.height().max(1.0);
    let mv = right.scale(sd.x * units_per_px).add(up.scale(-sd.y * units_per_px));
    if d.is_point {
        let snap = p.snap;
        let step = p.snap_step.max(0.001);
        let snap_v = |v: f32| if snap { (v / step).round() * step } else { v };
        l.position = [
            d.start_pos[0] + snap_v(mv.x),
            d.start_pos[1] + snap_v(mv.y),
            d.start_pos[2] + snap_v(mv.z),
        ];
    } else {
        // Screen-plane 1:1 drag of the arrow tip around `d.origin`, then normalize to unit light direction.
        let new_tip = d.start_tip.add(mv);
        let v = new_tip.sub(d.origin);
        let len = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
        if len > 1e-4 {
            l.direction = [v.x / len, v.y / len, v.z / len];
        }
    }
    p.dirty = true;
}

pub fn draw_overlay(p: &EditorPanel, painter: &egui::Painter, camera: &Camera, mvp: crate::math::Mat4, rect: egui::Rect, hover: Option<egui::Pos2>) {
    if !p.lights.section_open {
        return;
    }
    if p.lights.sim_enabled
        && let Some(sample) = p.lights.current_day_sample()
    {
        let origin = p.camera.target;
        let len = (p.camera.distance * 0.28).clamp(2.0, 12.0);
        let dir = Vec3::new(sample.direction[0], sample.direction[1], sample.direction[2]).normalized();
        let tip = origin.add(dir.scale(len));
        let [dr, dg, db] = to_u8_rgb(sample.bg_main.diffuse);
        let col = egui::Color32::from_rgb(dr.max(120), dg.max(120), db.max(120));
        if let (Some(a), Some(b)) = (project(mvp, origin, rect), project(mvp, tip, rect)) {
            painter.circle_filled(a, 3.5, col.gamma_multiply(0.8));
            painter.line_segment([a, b], egui::Stroke::new(2.0, col));
            let sd = (b - a).normalized();
            let side = egui::vec2(-sd.y, sd.x);
            painter.add(egui::Shape::convex_polygon(
                vec![b + sd * 6.0, b - sd * 6.0 + side * 5.0, b - sd * 6.0 - side * 5.0],
                col,
                egui::Stroke::NONE,
            ));
            let hh = p.lights.sim_hour.floor() as u32 % 24;
            let mm = ((p.lights.sim_hour.fract()) * 60.0).floor() as u32 % 60;
            painter.text(
                b + egui::vec2(10.0, 0.0),
                egui::Align2::LEFT_CENTER,
                format!("{hh:02}:{mm:02} · {}", sample.phase_name),
                egui::FontId::proportional(11.0),
                col,
            );
        }
        return;
    }
    let Some(l) = p.lights.lights.get(p.lights.selected) else { return };
    let hot = p.lights.drag.is_some() || hover.is_some_and(|pt| handle_hit(p, camera, rect, pt));
    if l.is_point {
        let pos = Vec3::new(l.position[0], l.position[1], l.position[2]);
        let col = egui::Color32::from_rgb(l.diffuse[0].max(90), l.diffuse[1].max(90), l.diffuse[2].max(90));
        if let Some(sp) = project(mvp, pos, rect) {
            painter.circle_filled(sp, if hot { 8.5 } else { 7.0 }, col);
            painter.circle_stroke(sp, if hot { 13.0 } else { 11.0 }, egui::Stroke::new(if hot { 2.0 } else { 1.5 }, if hot { theme::ACCENT } else { col.gamma_multiply(0.7) }));
            painter.text(
                sp + egui::vec2(14.0, 0.0),
                egui::Align2::LEFT_CENTER,
                format!("Light: {} (drag to move)", l.friendly_name()),
                egui::FontId::proportional(11.0),
                col,
            );
        }
        let foot = Vec3::new(l.position[0], 0.0, l.position[2]);
        if let (Some(a), Some(b)) = (project(mvp, pos, rect), project(mvp, foot, rect)) {
            painter.line_segment([a, b], egui::Stroke::new(1.0, col.gamma_multiply(0.45)));
        }
    } else {
        // Directional light: origin at camera target, arrow pointing along light travel direction, draggable handle at its tip.
        let origin = p.camera.target;
        let tip = handle_world_pos(p, l);
        let col = egui::Color32::from_rgb(l.diffuse[0].max(110), l.diffuse[1].max(110), l.diffuse[2].max(110));
        if let (Some(a), Some(b)) = (project(mvp, origin, rect), project(mvp, tip, rect)) {
            painter.circle_filled(a, 3.5, col.gamma_multiply(0.8));
            painter.line_segment([a, b], egui::Stroke::new(if hot { 2.5 } else { 2.0 }, col));
            let sd = (b - a).normalized();
            let side = egui::vec2(-sd.y, sd.x);
            painter.add(egui::Shape::convex_polygon(
                vec![b + sd * 6.0, b - sd * 6.0 + side * 5.0, b - sd * 6.0 - side * 5.0],
                if hot { theme::ACCENT } else { col },
                egui::Stroke::NONE,
            ));
            painter.circle_stroke(b, if hot { 11.0 } else { 8.5 }, egui::Stroke::new(if hot { 2.0 } else { 1.2 }, if hot { theme::ACCENT } else { col.gamma_multiply(0.7) }));
            if hot {
                painter.text(
                    b + egui::vec2(13.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    "Drag tip to aim light",
                    egui::FontId::proportional(11.0),
                    theme::ACCENT,
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Inspector UI
// ---------------------------------------------------------------------------

pub fn section_ui(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let before = app.panels.editor.lights.lights.clone();
    let undo_len_before = app.panels.editor.lights.undo.len();
    section_ui_inner(app, ui);
    let after = app.panels.editor.lights.lights.clone();
    let down = ui.input(|i| i.pointer.any_down());
    let ls = &mut app.panels.editor.lights;
    let already_pushed = ls.undo.len() != undo_len_before;
    if after != before {
        // Any manual BCH light edit automatically exits the 24h preview so the edit is immediately visible.
        ls.sim_enabled = false;
        ls.sim_playing = false;
        app.panels.editor.dirty = true;
        if !already_pushed {
            if !(down && ls.undo_open) {
                ls.undo.push(before);
                if ls.undo.len() > 80 {
                    ls.undo.remove(0);
                }
            }
            ls.undo_open = down;
        }
    } else if !down {
        ls.undo_open = false;
    }
}

fn section_ui_inner(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let count = app.panels.editor.lights.lights.len();
    let bch_changed = app.panels.editor.lights.changed_count();
    let dc_changed = app.panels.editor.lights.day_cycle_changed_count();
    let total_changed = bch_changed + dc_changed;
    let summary = match (count, total_changed) {
        (0, _) => String::new(),
        (c, 0) => format!("{c} light{}", if c == 1 { "" } else { "s" }),
        (c, e) => format!("{c} light{}, {e} edited", if c == 1 { "" } else { "s" }),
    };
    let header_resp = crate::ui::widgets::tool_section(ui, "lighting_section", "Lighting", &summary, total_changed > 0, false, false, |ui| {
            let root = app.dirs.root.clone();
            let level_id = app.panels.editor.lights.loaded_for.clone();
            let kind = crate::ui::panels::level_kind::level_kind(&level_id);
            let uses_24h = kind.map(|k| k.uses_24h).unwrap_or(false);
            let ls = &mut app.panels.editor.lights;

            // Level lighting mode bar: shows which lighting system this level ACTUALLY uses in-game + one-click switch
            if let Some(k) = kind {
                let mut do_switch = false;
                let dot_col = if uses_24h {
                    egui::Color32::from_rgb(0xf2, 0xb8, 0x4b)
                } else {
                    egui::Color32::from_rgb(0x6d, 0xb3, 0xf2)
                };
                egui::Frame::new()
                    .fill(theme::BG_INPUT)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(5.0)
                    .inner_margin(egui::Margin::symmetric(7, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (dr, _) = ui.allocate_exact_size(egui::vec2(8.0, 14.0), egui::Sense::hover());
                            ui.painter().circle_filled(dr.center(), 3.5, dot_col);
                            let mode_lbl = if uses_24h { "Uses: 24h Cycle" } else { "Uses: Fixed (BCH)" };
                            let tip = if uses_24h {
                                format!("{} (map type {}) — outdoor 24h time-of-day cycle is active in-game.", k.name, k.map_type)
                            } else {
                                format!("{} (map type {}) — static BCH lights are used directly in-game.", k.name, k.map_type)
                            };
                            ui.label(egui::RichText::new(mode_lbl).strong().size(11.5)).on_hover_text(tip);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let next_t = crate::ui::panels::level_kind::toggle_24h_map_type(k.map_type);
                                let (next_name, _) = crate::ui::panels::level_kind::type_name(next_t);
                                let btn_lbl = if uses_24h { "Use Fixed" } else { "Use 24h" };
                                let btn_tip = format!(
                                    "Switch this level's map type from {} ({}) to {} ({}) in syscmn/level_map.bxon (staged to mod immediately)",
                                    k.name, k.map_type, next_name, next_t
                                );
                                if crate::ui::widgets::button(
                                    ui,
                                    crate::ui::widgets::BtnKind::Secondary,
                                    btn_lbl,
                                    None,
                                    None,
                                    false,
                                    true,
                                    true,
                                )
                                .on_hover_text(btn_tip)
                                .clicked()
                                {
                                    do_switch = true;
                                }
                            });
                        });
                    });
                if do_switch {
                    let next_t = crate::ui::panels::level_kind::toggle_24h_map_type(k.map_type);
                    // in process (dqxi_formats level_settings), into the project's mod folder like the Details card
                    let (mt, md) = (next_t.to_string(), super::level_events::mod_dir(&root));
                    let out = dqxi_formats::tools::run_args(&root, "level_settings", &["set", &level_id, "--map-type", &mt, "--mod", &md]);
                    match out {
                        out if out.code == 0 => {
                            crate::ui::panels::level_kind::reload_overrides(&root);
                            let now_24h = crate::ui::panels::level_kind::level_kind(&level_id).map(|nk| nk.uses_24h).unwrap_or(!uses_24h);
                            ls.tab = if now_24h { 1 } else { 0 };
                            ls.sim_enabled = now_24h;
                            ls.sim_playing = false;
                            app.panels.editor.status = format!(
                                "Switched {level_id} to {} (map type {next_t})",
                                if now_24h { "24h Cycle lighting" } else { "Fixed BCH lighting" }
                            );
                        }
                        out => {
                            app.panels.editor.status = format!("Failed to switch lighting mode: {}", out.stderr.trim());
                        }
                    }
                    return;
                }
                ui.add_space(5.0);
            }

            // Top-level 2-tab switch: Level Lights (static BCH) vs Global 24h Cycle (outdoor BXONs)
            let bch_lbl = if bch_changed > 0 { format!("Level (BCH) *") } else { "Level (BCH)".into() };
            let dc_lbl = if dc_changed > 0 { format!("24h Cycle *") } else { "24h Cycle".into() };
            if let Some(pick) = crate::ui::icons::segmented(
                ui,
                &[
                    (&bch_lbl, ls.tab == 0, true, "Edit this level's static BCH lights (used directly by indoor rooms & dungeons)"),
                    (&dc_lbl, ls.tab == 1, true, "Preview and edit the global 24-hour time-of-day colors (used by outdoor towns & fields)"),
                ],
            ) {
                ls.tab = pick as u8;
                if ls.tab == 0 {
                    ls.sim_enabled = false;
                    ls.sim_playing = false;
                } else {
                    ls.sim_enabled = true;
                    ls.live_preview = true;
                }
            }
            // Clear notice when viewing the lighting tab that this level does NOT currently use
            if kind.is_some() && ((ls.tab == 0 && uses_24h) || (ls.tab == 1 && !uses_24h)) {
                ui.add_space(4.0);
                let msg = if uses_24h {
                    "This level uses 24h Cycle in-game. Click 'Use Fixed' above if you want these static BCH colors to apply."
                } else {
                    "This level uses Fixed (BCH) in-game. Click 'Use 24h' above to enable 24h Cycle lighting here."
                };
                ui.add(egui::Label::new(egui::RichText::new(msg).size(11.0).color(theme::ACCENT)).wrap());
            }
            ui.add_space(6.0);

            if ls.tab == 1 {
                // --- Global 24-Hour Day Cycle Editor & Preview ---
                let Some(table_snap) = ls.day_cycle.clone() else {
                    ui.label(theme::faint_label("Day cycle tables not loaded."));
                    return;
                };
                let sample = table_snap.sample(ls.sim_hour, ls.sim_preset);
                let hh = ls.sim_hour.floor() as u32 % 24;
                let mm = ((ls.sim_hour.fract()) * 60.0).floor() as u32 % 60;

                // Top transport bar: clock + Play/Pause icon + speed
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{hh:02}:{mm:02}  \u{b7}  {}", sample.phase_name))
                            .font(egui::FontId::monospace(11.5))
                            .color(theme::TEXT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let spd_lbl = if ls.sim_speed < 1.5 {
                            "1\u{d7}"
                        } else if ls.sim_speed < 3.0 {
                            "2\u{d7}"
                        } else {
                            "4\u{d7}"
                        };
                        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, spd_lbl, None, None, false, true, true)
                            .on_hover_text("Playback speed (1× = 24s/day, 2× = 12s/day, 4× = 6s/day)")
                            .clicked()
                        {
                            ls.sim_speed = if ls.sim_speed < 1.5 {
                                2.0
                            } else if ls.sim_speed < 3.0 {
                                4.0
                            } else {
                                1.0
                            };
                        }
                        let playing = ls.sim_playing;
                        let play_icon = if playing { crate::ui::icons::Icon::Pause } else { crate::ui::icons::Icon::Play };
                        if crate::ui::widgets::button(
                            ui,
                            if playing { crate::ui::widgets::BtnKind::Tinted } else { crate::ui::widgets::BtnKind::Secondary },
                            "",
                            Some(play_icon),
                            None,
                            false,
                            true,
                            true,
                        )
                        .on_hover_text(if playing { "Pause 24-hour cycle" } else { "Play 24-hour day/night cycle" })
                        .clicked()
                        {
                            ls.sim_enabled = true;
                            ls.live_preview = true;
                            ls.sim_playing = !playing;
                        }
                    });
                });

                ui.add_space(4.0);

                // Interactive 24h sky-gradient scrubber bar
                let bar_w = ui.available_width().max(120.0);
                let (bar_rect, bar_resp) = ui.allocate_exact_size(egui::vec2(bar_w, 22.0), egui::Sense::click_and_drag());
                if bar_resp.hovered() || bar_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if (bar_resp.clicked() || bar_resp.dragged())
                    && let Some(pos) = bar_resp.interact_pointer_pos()
                {
                    let u = ((pos.x - bar_rect.left()) / bar_rect.width().max(1.0)).clamp(0.0, 0.9999);
                    ls.sim_hour = u * 24.0;
                    ls.sim_enabled = true;
                    ls.live_preview = true;
                    // Sync edit_phase to nearest phase keyframe
                    ls.edit_phase = if (3.0..9.0).contains(&ls.sim_hour) {
                        0
                    } else if (9.0..15.0).contains(&ls.sim_hour) {
                        1
                    } else if (15.0..21.0).contains(&ls.sim_hour) {
                        2
                    } else {
                        3
                    };
                }
                if ui.is_rect_visible(bar_rect) {
                    let p = ui.painter();
                    let steps = 48usize;
                    let seg_w = bar_rect.width() / steps as f32;
                    for i in 0..steps {
                        let h = (i as f32 + 0.5) / steps as f32 * 24.0;
                        let c = table_snap.sample(h, ls.sim_preset).sky_color;
                        let r = egui::Rect::from_min_max(
                            egui::pos2(bar_rect.left() + i as f32 * seg_w, bar_rect.top()),
                            egui::pos2(bar_rect.left() + (i + 1) as f32 * seg_w + 0.5, bar_rect.bottom()),
                        );
                        p.rect_filled(r, 0.0, c);
                    }
                    p.rect_stroke(bar_rect, 4.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
                    for &(hr, lbl) in &[(6.0, "6h"), (12.0, "12h"), (18.0, "18h")] {
                        let x = bar_rect.left() + (hr / 24.0) * bar_rect.width();
                        p.line_segment(
                            [egui::pos2(x, bar_rect.top() + 1.0), egui::pos2(x, bar_rect.top() + 5.0)],
                            egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 110)),
                        );
                        p.text(
                            egui::pos2(x, bar_rect.bottom() - 2.0),
                            egui::Align2::CENTER_BOTTOM,
                            lbl,
                            egui::FontId::proportional(9.5),
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 170),
                        );
                    }
                    let hx = bar_rect.left() + (ls.sim_hour / 24.0) * bar_rect.width();
                    p.line_segment(
                        [egui::pos2(hx, bar_rect.top()), egui::pos2(hx, bar_rect.bottom())],
                        egui::Stroke::new(2.0, egui::Color32::WHITE),
                    );
                    p.circle_filled(egui::pos2(hx, bar_rect.center().y), 4.5, theme::ACCENT);
                    p.circle_stroke(egui::pos2(hx, bar_rect.center().y), 4.5, egui::Stroke::new(1.2, egui::Color32::WHITE));
                }

                ui.add_space(5.0);
                // Weather / atmosphere preset selector + Reset phase button
                let pi = ls.sim_preset.min(table_snap.presets.len().saturating_sub(1));
                let ph = ls.edit_phase.min(3);
                let phase_edited = ls
                    .original_day_cycle
                    .as_ref()
                    .and_then(|o| o.presets.get(pi))
                    .is_some_and(|op| op.phases[ph] != table_snap.presets[pi].phases[ph]);
                ui.horizontal(|ui| {
                    ui.label(theme::dim_label("Weather"));
                    egui::ComboBox::from_id_salt("day_cycle_preset")
                        .selected_text(table_snap.presets[pi].label)
                        .width(126.0)
                        .show_ui(ui, |ui| {
                            for (idx, p) in table_snap.presets.iter().enumerate() {
                                if ui.selectable_value(&mut ls.sim_preset, idx, p.label).clicked() {
                                    ls.sim_enabled = true;
                                    ls.live_preview = true;
                                }
                            }
                        });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if phase_edited
                            && crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "Reset", None, None, false, true, true)
                                .on_hover_text("Revert this phase's colors to retail game values")
                                .clicked()
                            && let (Some(cur), Some(orig)) = (&mut ls.day_cycle, &ls.original_day_cycle)
                            && let (Some(cp), Some(op)) = (cur.presets.get_mut(pi), orig.presets.get(pi))
                        {
                            cp.phases[ph] = op.phases[ph];
                            app.panels.editor.dirty = true;
                        }
                    });
                });

                ui.add_space(5.0);
                // Full-width segmented phase selector (jumps clock AND selects phase for editing)
                if let Some(pick) = crate::ui::icons::segmented(
                    ui,
                    &[
                        ("Morning", ph == 0, true, "Jump to & edit 06:00 Morning lighting"),
                        ("Day", ph == 1, true, "Jump to & edit 12:00 Day lighting"),
                        ("Evening", ph == 2, true, "Jump to & edit 18:00 Evening lighting"),
                        ("Night", ph == 3, true, "Jump to & edit 00:00 Night lighting"),
                    ],
                ) {
                    ls.edit_phase = pick;
                    ls.sim_hour = [6.0, 12.0, 18.0, 0.0][pick];
                    ls.sim_enabled = true;
                    ls.sim_playing = false;
                    ls.live_preview = true;
                }

                ui.add_space(6.0);
                // Direct color editors for the selected phase (edits level_3dBGTime + level_3dCharaTime!)
                if let Some(cur) = ls.day_cycle.as_mut()
                    && let Some(preset) = cur.presets.get_mut(pi)
                {
                    let slot = &mut preset.phases[ph];
                    let mut edited_any = false;
                    let mut color_row = |ui: &mut egui::Ui, lbl: &str, rgb: &mut [f32; 3]| {
                        let mut srgb = to_u8_rgb(*rgb);
                        ui.horizontal(|ui| {
                            ui.add_sized([86.0, 20.0], egui::Label::new(theme::dim_label(lbl)));
                            if ui.color_edit_button_srgb(&mut srgb).changed() {
                                *rgb = [srgb[0] as f32 / 255.0, srgb[1] as f32 / 255.0, srgb[2] as f32 / 255.0];
                                edited_any = true;
                            }
                            ui.label(theme::mono(format!("#{:02X}{:02X}{:02X}", srgb[0], srgb[1], srgb[2])));
                        });
                    };
                    color_row(ui, "Map Ambient", &mut slot.bg_main_amb);
                    color_row(ui, "Map Diffuse", &mut slot.bg_main_dif);
                    color_row(ui, "Chara Ambient", &mut slot.chara_amb);
                    color_row(ui, "Chara Diffuse", &mut slot.chara_dif);
                    if edited_any {
                        ls.sim_hour = [6.0, 12.0, 18.0, 0.0][ph];
                        ls.sim_enabled = true;
                        ls.sim_playing = false;
                        ls.live_preview = true;
                        app.panels.editor.dirty = true;
                    }
                }

                ui.add_space(4.0);
                ui.add(egui::Label::new(theme::faint_label("Edits here save to gamecmn/level_3dBGTime & level_3dCharaTime on Save to mod (applies to all outdoor maps).")).wrap());
                return;
            }

            if ls.lights.is_empty() {
                ui.label(theme::faint_label("No BCH scene lights found for this level."));
                return;
            }
            if ls.selected >= ls.lights.len() {
                ls.selected = 0;
            }

            // Light selector tabs
            let labels: Vec<String> = ls
                .lights
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    if ls.is_changed(i) {
                        format!("{}*", l.friendly_name())
                    } else {
                        l.friendly_name()
                    }
                })
                .collect();
            let tips: Vec<String> = ls
                .lights
                .iter()
                .map(|l| format!("BCH light: {} ({})", l.name, if l.is_point { "Point" } else { "Directional" }))
                .collect();
            let items: Vec<(&str, bool, bool, &str)> = labels
                .iter()
                .zip(tips.iter())
                .enumerate()
                .map(|(i, (lbl, tip))| (lbl.as_str(), ls.selected == i, true, tip.as_str()))
                .collect();
            if items.len() <= 3 {
                if let Some(pick) = crate::ui::icons::segmented(ui, &items) {
                    ls.selected = pick;
                }
            } else {
                ui.horizontal_wrapped(|ui| {
                    for (i, (lbl, active, _, tip)) in items.iter().enumerate() {
                        if ui.selectable_label(*active, *lbl).on_hover_text(*tip).clicked() {
                            ls.selected = i;
                        }
                    }
                });
            }
            ui.add_space(4.0);

            let sel = ls.selected;
            let draw_count = ls.matching_map_draws(sel, app.panels.editor.mesh.as_deref());
            let usage = if ls.lights[sel].is_chara() {
                "Applies to 3D characters, party & monsters in this level.".to_string()
            } else if draw_count > 0 {
                format!("{} (used by {draw_count} map draw(s))", ls.lights[sel].role_hint())
            } else {
                format!("{} (0 map draws reference this light here)", ls.lights[sel].role_hint())
            };
            ui.label(theme::faint_label(usage));
            ui.add_space(4.0);

            // Live preview + Undo + Reset row
            let sel_changed = ls.is_changed(sel);
            ui.horizontal(|ui| {
                ui.checkbox(&mut ls.live_preview, "Live preview")
                    .on_hover_text("Apply edited lighting directly in the 3D viewport (uncheck to compare against retail)");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if sel_changed
                        && crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "Reset", None, None, false, true, true)
                            .on_hover_text("Revert this light to the retail BCH value")
                            .clicked()
                    {
                        ls.push_undo();
                        if let Some(orig) = ls.original.get(sel).cloned() {
                            ls.lights[sel] = orig;
                        }
                    }
                    if !ls.undo.is_empty()
                        && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Undo, true, "Undo lighting edit  (Ctrl+Z)").clicked()
                    {
                        ls.undo();
                    }
                });
            });

            // Mood presets
            ui.add_space(2.0);
            ui.label(theme::section_label("MOOD PRESETS"));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                let presets: [(&str, [u8; 3], [u8; 3], f32, f32); 5] = [
                    ("Day", [115, 130, 150], [235, 228, 210], -35.0, -55.0),
                    ("Sunset", [110, 68, 78], [255, 150, 82], -75.0, -22.0),
                    ("Night", [38, 48, 86], [84, 112, 178], 40.0, -50.0),
                    ("Torch", [86, 56, 36], [240, 172, 96], -20.0, -60.0),
                    ("Cave", [46, 62, 78], [118, 154, 180], 15.0, -70.0),
                ];
                for (name, amb, dif, yaw, pitch) in presets {
                    if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, name, None, None, false, true, true).clicked() {
                        ls.push_undo();
                        let l = &mut ls.lights[sel];
                        l.enabled = true;
                        l.ambient = amb;
                        l.diffuse = dif;
                        if !l.is_point {
                            l.direction = yaw_pitch_to_dir(yaw, pitch);
                        }
                    }
                }
            });

            ui.add_space(6.0);
            let l = &mut ls.lights[sel];
            ui.horizontal(|ui| {
                ui.checkbox(&mut l.enabled, "Enabled");
                ui.label(theme::faint_label(format!("{} ({})", l.name, if l.is_point { "Point" } else { "Directional" })));
            });

            // Ambient & Diffuse color pickers
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_sized([62.0, 20.0], egui::Label::new(theme::dim_label("Ambient")));
                ui.color_edit_button_srgb(&mut l.ambient);
                ui.label(theme::mono(format!("#{:02X}{:02X}{:02X}", l.ambient[0], l.ambient[1], l.ambient[2])));
            });
            ui.horizontal(|ui| {
                ui.add_sized([62.0, 20.0], egui::Label::new(theme::dim_label("Diffuse")));
                ui.color_edit_button_srgb(&mut l.diffuse);
                ui.label(theme::mono(format!("#{:02X}{:02X}{:02X}", l.diffuse[0], l.diffuse[1], l.diffuse[2])));
            });

            ui.add_space(4.0);
            if l.is_point {
                ui.horizontal(|ui| {
                    ui.label(theme::dim_label("Position"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let t = app.panels.editor.camera.target;
                        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Ghost, "At camera", None, None, false, true, true)
                            .on_hover_text("Move this point light to the current camera target")
                            .clicked()
                        {
                            l.position = [t.x, t.y, t.z];
                        }
                    });
                });
                crate::ui::widgets::vec3_drag(ui, &mut l.position, 0.25, " m");
            } else {
                let (mut yaw, mut pitch) = dir_to_yaw_pitch(l.direction);
                let (y0, p0) = (yaw, pitch);
                ui.horizontal(|ui| {
                    ui.add_sized([62.0, 20.0], egui::Label::new(theme::dim_label("Yaw")));
                    ui.add(egui::Slider::new(&mut yaw, -180.0..=180.0).suffix("\u{b0}").fixed_decimals(0));
                });
                ui.horizontal(|ui| {
                    ui.add_sized([62.0, 20.0], egui::Label::new(theme::dim_label("Pitch")));
                    ui.add(egui::Slider::new(&mut pitch, -89.0..=89.0).suffix("\u{b0}").fixed_decimals(0));
                });
                if (yaw - y0).abs() > 1e-3 || (pitch - p0).abs() > 1e-3 {
                    l.direction = yaw_pitch_to_dir(yaw, pitch);
                }
            }

            // Convenience: copy current map light to character light so NPCs match the room mood
            let is_chara = ls.lights[sel].is_chara();
            let chara_idx = ls.lights.iter().position(|x| x.is_chara());
            if !is_chara
                && let Some(ci) = chara_idx
            {
                ui.add_space(4.0);
                if crate::ui::widgets::button(
                    ui,
                    crate::ui::widgets::BtnKind::Secondary,
                    "Match Characters to this light",
                    None,
                    None,
                    false,
                    true,
                    true,
                )
                .on_hover_text("Copy ambient, diffuse, and direction to chara_directional so NPCs match the map lighting")
                .clicked()
                {
                    ls.push_undo();
                    let src = ls.lights[sel].clone();
                    let dst = &mut ls.lights[ci];
                    dst.enabled = src.enabled;
                    dst.ambient = src.ambient;
                    dst.diffuse = src.diffuse;
                    if !src.is_point {
                        dst.direction = src.direction;
                    }
                }
            }
        });
    app.panels.editor.lights.section_open = header_resp.is_some();
    ui.add_space(6.0);
}
