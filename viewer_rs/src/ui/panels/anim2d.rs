//! 2D monster animation previewer for the Monsters panel.
//!
//! Decodes DQXI 3DS TamTam `.ani` + `TamTamPackInfo` `.bxon` sprite-composition
//! animations (`2d/battle2/enemy_anim/<code >/sp*.ani`) natively in Rust, and
//! also provides classic Dragon Quest 2D battle motion previews (Attack, Cast
//! Spell, Take Hit, Defeat) for regular single-sprite monsters.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

use crate::theme;
use crate::ui::icons::{self, Icon};

const BASE_FPS: f32 = 30.0;

#[derive(Clone, Debug)]
pub struct Pattern {
    pub x0: u16,
    pub y0: u16,
    pub x1: u16,
    pub y1: u16,
    pub tex_slot: u16,
}

#[derive(Clone, Debug)]
pub struct SpriteSpan {
    pub track: u16,
    pub start: u32,
    pub end: u32,
    pub pat: u16,
    pub x: i16,
    pub y: i16,
    pub z: u16,
    pub sx: u16,
    pub sy: u16,
    pub rot_deg: i16,
    pub flip: u8,
    pub rgba: [u8; 4],
    pub blend: u8,
}

#[derive(Clone, Debug)]
pub struct TamTamClip {
    pub id: String,
    pub skill_id: Option<u16>,
    pub patterns: Vec<Pattern>,
    pub tex_slots: HashMap<u16, String>,
    pub spans: Vec<SpriteSpan>,
    pub total_frames: u32,
    /// Bounding box in 320×240 screen pixels: [min_x, min_y, max_x, max_y]
    pub bounds: [f32; 4],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClassicMotion {
    Static,
    Attack,
    CastSpell,
    TakeHit,
    Defeat,
}

impl ClassicMotion {
    pub const ALL: [ClassicMotion; 5] = [
        ClassicMotion::Static,
        ClassicMotion::Attack,
        ClassicMotion::CastSpell,
        ClassicMotion::TakeHit,
        ClassicMotion::Defeat,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ClassicMotion::Static => "Static sprite",
            ClassicMotion::Attack => "Attack (2D motion)",
            ClassicMotion::CastSpell => "Cast spell (2D motion)",
            ClassicMotion::TakeHit => "Take hit (2D motion)",
            ClassicMotion::Defeat => "Defeat (2D motion)",
        }
    }

    pub fn frames(self) -> u32 {
        match self {
            ClassicMotion::Static => 1,
            ClassicMotion::Attack => 28,
            ClassicMotion::CastSpell => 30,
            ClassicMotion::TakeHit => 26,
            ClassicMotion::Defeat => 36,
        }
    }
}

#[derive(Clone)]
pub enum ClipKind {
    TamTam(TamTamClip),
    Classic(ClassicMotion),
}

#[derive(Clone)]
pub struct ClipEntry {
    pub label: String,
    pub kind: ClipKind,
}

impl ClipEntry {
    pub fn total_frames(&self) -> u32 {
        match &self.kind {
            ClipKind::TamTam(c) => c.total_frames.max(1),
            ClipKind::Classic(m) => m.frames(),
        }
    }

    pub fn is_tamtam(&self) -> bool {
        matches!(self.kind, ClipKind::TamTam(_))
    }
}

/// Parse a `TamTamPackInfo` `.bxon` mapping `tex_slot -> texture_name`.
pub fn parse_tamtam_bxon(bytes: &[u8]) -> HashMap<u16, String> {
    let mut out = HashMap::new();
    if bytes.len() < 0x28 || &bytes[..4] != b"BXON" {
        return out;
    }
    let u32_at = |o: usize| -> Option<u32> {
        bytes.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let count = u32_at(0x20).unwrap_or(0) as usize;
    let rel = u32_at(0x24).unwrap_or(0) as usize;
    let root = 0x24usize.wrapping_add(rel);
    for i in 0..count {
        let rec = root + i * 8;
        if rec + 8 > bytes.len() {
            break;
        }
        let srel = i32::from_le_bytes([bytes[rec], bytes[rec + 1], bytes[rec + 2], bytes[rec + 3]]);
        let slot = bytes[rec + 4] as u16;
        let spos = (rec as isize).wrapping_add(srel as isize);
        if spos >= 0 && (spos as usize) < bytes.len() {
            let start = spos as usize;
            let end = bytes[start..].iter().position(|&b| b == 0).map(|n| start + n).unwrap_or(bytes.len());
            if let Ok(name) = std::str::from_utf8(&bytes[start..end])
                && !name.is_empty()
            {
                out.insert(slot, name.to_string());
            }
        }
    }
    out
}

/// Parse a DQXI TamTam `.ani` file into compiled timed sprite spans.
pub fn parse_tamtam_ani(id: &str, bytes: &[u8], tex_slots: HashMap<u16, String>) -> Option<TamTamClip> {
    if bytes.len() < 0x4C0 {
        return None;
    }
    let mut offs = [0usize; 300];
    for (i, slot) in offs.iter_mut().enumerate() {
        let p = 0x10 + i * 4;
        let rel = u32::from_be_bytes([bytes[p], bytes[p + 1], bytes[p + 2], bytes[p + 3]]) as usize;
        *slot = 0x10usize.saturating_add(rel);
    }
    let first_track = offs[0].min(bytes.len());
    let mut patterns = Vec::new();
    if first_track >= 0x4C0 {
        let mut p = 0x4C0;
        while p + 10 <= first_track {
            let x0 = u16::from_le_bytes([bytes[p], bytes[p + 1]]);
            let y0 = u16::from_le_bytes([bytes[p + 2], bytes[p + 3]]);
            let x1 = u16::from_le_bytes([bytes[p + 4], bytes[p + 5]]);
            let y1 = u16::from_le_bytes([bytes[p + 6], bytes[p + 7]]);
            let tex_slot = u16::from_le_bytes([bytes[p + 8], bytes[p + 9]]);
            patterns.push(Pattern { x0, y0, x1, y1, tex_slot });
            p += 10;
        }
    }

    let mut spans = Vec::new();
    let mut total_frames: u32 = 0;
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;

    for t in 0..300 {
        let s = offs[t];
        let e = if t + 1 < 300 { offs[t + 1] } else { bytes.len() }.min(bytes.len());
        if e <= s || (e - s == 1 && bytes[s] == 0xFF) {
            continue;
        }
        let mut i = s;
        let mut cur_t: u32 = 0;
        let mut dur: u32 = 1;
        let mut blend: u8 = 1;
        let mut x: i16 = 0;
        let mut y: i16 = 0;
        let mut z: u16 = 128;
        let mut flip: u8 = 0;
        let mut rot_deg: i16 = 0;
        let mut rgba: [u8; 4] = [255, 255, 255, 255];
        let mut sx: u16 = 100;
        let mut sy: u16 = 100;

        while i < e {
            let op = bytes[i];
            match op {
                0xFF => break,
                0x80 => {
                    cur_t = cur_t.saturating_add(dur.max(1));
                    i += 1;
                }
                0x81 | 0x82 => i += 1,
                0xFE if i + 1 < e => {
                    dur = bytes[i + 1] as u32;
                    i += 2;
                }
                0xFD if i + 1 < e => {
                    blend = bytes[i + 1];
                    i += 2;
                }
                0xFC if i + 2 < e => {
                    x = i16::from_be_bytes([bytes[i + 1], bytes[i + 2]]);
                    i += 3;
                }
                0xFB if i + 2 < e => {
                    y = i16::from_be_bytes([bytes[i + 1], bytes[i + 2]]);
                    i += 3;
                }
                0xFA if i + 2 < e => {
                    z = u16::from_be_bytes([bytes[i + 1], bytes[i + 2]]);
                    i += 3;
                }
                0xF9 if i + 1 < e => {
                    flip = bytes[i + 1];
                    i += 2;
                }
                0xF8 if i + 2 < e => {
                    rot_deg = i16::from_be_bytes([bytes[i + 1], bytes[i + 2]]);
                    i += 3;
                }
                0xF7 if i + 1 < e => {
                    rgba[0] = bytes[i + 1];
                    i += 2;
                }
                0xF6 if i + 1 < e => {
                    rgba[1] = bytes[i + 1];
                    i += 2;
                }
                0xF5 if i + 1 < e => {
                    rgba[2] = bytes[i + 1];
                    i += 2;
                }
                0xF4 if i + 1 < e => {
                    rgba[3] = bytes[i + 1];
                    i += 2;
                }
                0xF3 if i + 2 < e => {
                    sx = u16::from_be_bytes([bytes[i + 1], bytes[i + 2]]);
                    i += 3;
                }
                0xF2 if i + 2 < e => {
                    sy = u16::from_be_bytes([bytes[i + 1], bytes[i + 2]]);
                    i += 3;
                }
                op if op < 0x80 && i + 1 < e => {
                    let pat = u16::from_be_bytes([bytes[i], bytes[i + 1]]);
                    let step = dur.max(1);
                    let start = cur_t;
                    let end = cur_t.saturating_add(step);
                    cur_t = end;
                    if let Some(pt) = patterns.get(pat as usize) {
                        let pw = (pt.x1.saturating_sub(pt.x0) as f32 + 1.0) * (sx as f32 / 100.0);
                        let ph = (pt.y1.saturating_sub(pt.y0) as f32 + 1.0) * (sy as f32 / 100.0);
                        min_x = min_x.min(x as f32);
                        min_y = min_y.min(y as f32);
                        max_x = max_x.max(x as f32 + pw);
                        max_y = max_y.max(y as f32 + ph);
                    }
                    spans.push(SpriteSpan {
                        track: t as u16,
                        start,
                        end,
                        pat,
                        x,
                        y,
                        z,
                        sx,
                        sy,
                        rot_deg,
                        flip,
                        rgba,
                        blend,
                    });
                    i += 2;
                }
                _ => i += 1,
            }
        }
        total_frames = total_frames.max(cur_t);
    }

    if total_frames == 0 || spans.is_empty() {
        return None;
    }
    if min_x >= max_x || min_y >= max_y {
        min_x = 0.0;
        min_y = 0.0;
        max_x = 320.0;
        max_y = 240.0;
    }
    let skill_id = id.strip_prefix("sp").and_then(|n| n.parse::<u16>().ok());
    Some(TamTamClip {
        id: id.to_string(),
        skill_id,
        patterns,
        tex_slots,
        spans,
        total_frames,
        bounds: [min_x, min_y, max_x, max_y],
    })
}

/// Live 2D animation playback state for the Monsters panel.
pub struct Anim2dPlayer {
    loaded_key: String,
    pub anim_code: String,
    pub clips: Vec<ClipEntry>,
    pub selected: usize,
    pub playing: bool,
    pub frame: f32,
    pub speed: f32,
    last_time: Option<f64>,
    textures: HashMap<String, egui::TextureHandle>,
    pub has_tamtam: bool,
}

impl Default for Anim2dPlayer {
    fn default() -> Self {
        Self {
            loaded_key: String::new(),
            anim_code: String::new(),
            clips: Vec::new(),
            selected: 0,
            playing: true,
            frame: 0.0,
            speed: 1.0,
            last_time: None,
            textures: HashMap::new(),
            has_tamtam: false,
        }
    }
}

fn find_enemy_anim_dir(root: &Path, code: &str) -> Option<PathBuf> {
    if code.is_empty() {
        return None;
    }
    let base = root.join("game_data/packs/2d/battle2/enemy_anim");
    let direct = base.join(code).join(code);
    if direct.is_dir() {
        return Some(direct);
    }
    let m210 = base.join("m210").join(code);
    if m210.is_dir() {
        return Some(m210);
    }
    None
}

fn load_texture_nearest(ctx: &egui::Context, key: &str, path: &Path) -> Option<egui::TextureHandle> {
    let img = crate::utils::decode_image(path, None).ok()?;
    Some(ctx.load_texture(key, img, egui::TextureOptions::NEAREST))
}

fn load_bch_textures(ctx: &egui::Context, key_prefix: &str, bch_bytes: &[u8]) -> HashMap<String, egui::TextureHandle> {
    let mut out = HashMap::new();
    let Ok(parser) = dqxi_formats::bch::BchParser::new(bch_bytes, None) else { return out };
    let Ok(texs) = parser.extract_textures() else { return out };
    for (name, im) in texs {
        let ci = egui::ColorImage::from_rgba_unmultiplied([im.w, im.h], &im.rgba);
        let h = ctx.load_texture(format!("{key_prefix}/{name}"), ci, egui::TextureOptions::NEAREST);
        out.insert(name, h);
    }
    out
}

impl Anim2dPlayer {
    pub fn needs_sync(&self, sprite_2d_code: &str, model_3d_code: &str, has_static_sprite: bool) -> bool {
        let key = format!("{sprite_2d_code}|{model_3d_code}|{has_static_sprite}");
        self.loaded_key != key
    }

    /// Ensure clips & sprite-sheet textures are loaded for the currently selected monster.
    pub fn sync(
        &mut self,
        root: &Path,
        ctx: &egui::Context,
        sprite_2d_code: &str,
        model_3d_code: &str,
        has_static_sprite: bool,
        skill_label: &dyn Fn(u16) -> String,
    ) {
        let key = format!("{sprite_2d_code}|{model_3d_code}|{has_static_sprite}");
        if self.loaded_key == key {
            return;
        }
        self.loaded_key = key;
        self.clips.clear();
        self.textures.clear();
        self.anim_code.clear();
        self.selected = 0;
        self.frame = 0.0;
        self.last_time = None;
        self.has_tamtam = false;

        // 1. Check for real TamTam 2D battle animations (mod pack first, then unpacked retail dir)
        let mut candidates = Vec::new();
        if !sprite_2d_code.is_empty() {
            candidates.push(sprite_2d_code.to_string());
        }
        if !model_3d_code.is_empty() && !model_3d_code.eq_ignore_ascii_case(sprite_2d_code) {
            candidates.push(model_3d_code.to_string());
        }

        let mut tamtam_clips: Vec<TamTamClip> = Vec::new();
        for code in &candidates {
            // Try modded pack first (`mod/romfs/2d/battle2/enemy_anim/<code>.pack`)
            let mod_pack = root.join(format!("mod/romfs/2d/battle2/enemy_anim/{code}.pack"));
            if mod_pack.is_file()
                && let Ok(raw) = std::fs::read(&mod_pack)
                && let Ok(outer) = dqxi_formats::pack::Pack::parse(&raw)
            {
                let mut inner_entries: Vec<(String, Vec<u8>)> = Vec::new();
                for e in &outer.entries {
                    let d = outer.data(e);
                    if e.name.ends_with(".pack")
                        && let Ok(ip) = dqxi_formats::pack::Pack::parse(d)
                    {
                        for ie in &ip.entries {
                            inner_entries.push((ie.name.clone(), ip.data(ie).to_vec()));
                        }
                    } else {
                        inner_entries.push((e.name.clone(), d.to_vec()));
                    }
                }
                let mut bxons: HashMap<String, HashMap<u16, String>> = HashMap::new();
                for (name, data) in &inner_entries {
                    if let Some(stem) = name.strip_suffix(".bxon") {
                        bxons.insert(stem.to_string(), parse_tamtam_bxon(data));
                    } else if name.ends_with(".bch") {
                        self.textures.extend(load_bch_textures(ctx, &format!("anim2d_mod_{code}"), data));
                    }
                }
                for (name, data) in &inner_entries {
                    if let Some(stem) = name.strip_suffix(".ani") {
                        let slots = bxons.get(stem).cloned().unwrap_or_default();
                        if let Some(clip) = parse_tamtam_ani(stem, data, slots) {
                            tamtam_clips.push(clip);
                        }
                    }
                }
                if !tamtam_clips.is_empty() {
                    self.anim_code = code.clone();
                    break;
                }
            }

            // Retail unpacked directory (`game_data/packs/2d/battle2/enemy_anim/<code>/<code>/`)
            if let Some(dir) = find_enemy_anim_dir(root, code) {
                let mut ani_files: Vec<PathBuf> = std::fs::read_dir(&dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("ani"))
                    .collect();
                ani_files.sort();

                for ani_path in ani_files {
                    let stem = ani_path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
                    let bxon_path = dir.join(format!("{stem}.bxon"));
                    let slots = std::fs::read(&bxon_path).ok().map(|b| parse_tamtam_bxon(&b)).unwrap_or_default();
                    if let Ok(raw) = std::fs::read(&ani_path)
                        && let Some(clip) = parse_tamtam_ani(&stem, &raw, slots)
                    {
                        tamtam_clips.push(clip);
                    }
                }

                if !tamtam_clips.is_empty() {
                    self.anim_code = code.clone();
                    // Collect all needed texture names
                    let mut needed: Vec<String> = tamtam_clips
                        .iter()
                        .flat_map(|c| c.tex_slots.values().cloned())
                        .collect();
                    needed.sort();
                    needed.dedup();

                    let png_root = root.join("game_assets/textures/2d_battle_enemy_anims");
                    let mut missing_any = false;
                    for tname in &needed {
                        let p_sub = png_root.join(code).join(format!("{tname}.png"));
                        let p_flat = png_root.join(format!("{code}.png"));
                        let chosen = if p_sub.is_file() {
                            Some(p_sub)
                        } else if p_flat.is_file() && needed.len() == 1 {
                            Some(p_flat)
                        } else {
                            None
                        };
                        if let Some(p) = chosen
                            && let Some(h) = load_texture_nearest(ctx, &format!("anim2d_{code}_{tname}"), &p)
                        {
                            self.textures.insert(tname.clone(), h);
                        } else {
                            missing_any = true;
                        }
                    }
                    // Fallback: decode directly from `{code}.bch` if any sheet PNG wasn't exported
                    if missing_any {
                        let bch_path = dir.join(format!("{code}.bch"));
                        if let Ok(raw) = std::fs::read(&bch_path) {
                            for (k, v) in load_bch_textures(ctx, &format!("anim2d_bch_{code}"), &raw) {
                                self.textures.entry(k).or_insert(v);
                            }
                        }
                    }
                    break;
                }
            }
        }

        tamtam_clips.sort_by(|a, b| a.id.cmp(&b.id));
        self.has_tamtam = !tamtam_clips.is_empty();

        // Populate clip list:
        // - If this monster has TamTam clips and NO static battle sprite (bosses m208a/m209*/m210*), put TamTam clips first.
        // - If it has a static battle sprite (regular monsters + Slime m001a), offer Static + Classic 2D motions, plus any TamTam clips.
        if has_static_sprite {
            for m in ClassicMotion::ALL {
                self.clips.push(ClipEntry {
                    label: m.label().to_string(),
                    kind: ClipKind::Classic(m),
                });
            }
        }
        for c in tamtam_clips {
            let lbl = match c.skill_id {
                Some(0) => format!("{} \u{b7} Basic / Idle ({}f)", c.id, c.total_frames),
                Some(id) => {
                    let sname = skill_label(id);
                    if sname.is_empty() || sname.starts_with("Skill #") {
                        format!("{} ({}f)", c.id, c.total_frames)
                    } else {
                        format!("{} \u{b7} {} ({}f)", c.id, sname, c.total_frames)
                    }
                }
                None => format!("{} ({}f)", c.id, c.total_frames),
            };
            self.clips.push(ClipEntry {
                label: lbl,
                kind: ClipKind::TamTam(c),
            });
        }
    }

    pub fn cur_clip(&self) -> Option<&ClipEntry> {
        self.clips.get(self.selected)
    }

    pub fn tamtam_count(&self) -> usize {
        self.clips.iter().filter(|c| c.is_tamtam()).count()
    }

    fn advance(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let total = self.cur_clip().map(ClipEntry::total_frames).unwrap_or(1);
        if total <= 1 {
            self.frame = 0.0;
            self.last_time = Some(now);
            return;
        }
        if self.playing {
            if let Some(prev) = self.last_time {
                let dt = (now - prev).clamp(0.0, 0.1) as f32;
                self.frame = (self.frame + dt * BASE_FPS * self.speed) % total as f32;
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        self.last_time = Some(now);
    }

    /// Render the animated 2D preview canvas AND compact playback transport bar.
    /// Returns a short caption describing the active sprite/clip.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        vp_w: f32,
        vp_h: f32,
        static_tex: Option<&(egui::TextureHandle, String)>,
        fallback_msg: &str,
    ) -> String {
        self.advance(ui.ctx());
        let mut caption = String::new();

        // Reserve room for the compact transport strip when we have selectable clips
        let has_controls = self.clips.len() > 1 || self.cur_clip().is_some_and(|c| c.total_frames() > 1);
        let canvas_h = if has_controls { (vp_h - 54.0).max(96.0) } else { vp_h };

        egui::Frame::new()
            .fill(Color32::from_rgb(0x0c, 0x10, 0x18))
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(6.0)
            .show(ui, |ui| {
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(vp_w, canvas_h), egui::Sense::click());
                // Clicking the canvas toggles Play/Pause when an animated clip is selected
                if resp.clicked() && self.cur_clip().is_some_and(|c| c.total_frames() > 1) {
                    self.playing = !self.playing;
                }
                let painter = ui.painter_at(rect);

                match self.cur_clip().cloned() {
                    Some(ClipEntry { kind: ClipKind::TamTam(clip), .. }) => {
                        let f = (self.frame as u32) % clip.total_frames.max(1);
                        // If a regular monster (like Slime m001a) also has a static base sprite AND this TamTam
                        // clip is an additive overlay effect, render the static sprite subtly centered behind it.
                        if let Some((stex, _)) = static_tex
                            && clip.spans.iter().all(|s| s.blend == 2)
                        {
                            draw_static_centered(&painter, rect, stex, Color32::WHITE, Vec2::ZERO, 1.0, None);
                        }
                        let drawn = draw_tamtam_frame(&painter, rect, &clip, f, &self.textures);
                        caption = format!(
                            "{} \u{b7} {} \u{b7} frame {}/{} ({drawn} layers)",
                            self.anim_code,
                            clip.id,
                            f + 1,
                            clip.total_frames
                        );
                    }
                    Some(ClipEntry { kind: ClipKind::Classic(motion), .. }) => {
                        if let Some((tex, used_code)) = static_tex {
                            let scale = draw_classic_motion(&painter, rect, tex, motion, self.frame);
                            let nat = tex.size_vec2();
                            caption = if motion == ClassicMotion::Static {
                                format!("{used_code}.png  \u{b7}  {} \u{d7} {} px  ({:.0}x)", nat.x as u32, nat.y as u32, scale)
                            } else {
                                format!(
                                    "{used_code}.png  \u{b7}  {}  \u{b7}  frame {}/{}",
                                    motion.label(),
                                    (self.frame as u32 % motion.frames()) + 1,
                                    motion.frames()
                                )
                            };
                        } else {
                            painter.text(rect.center(), egui::Align2::CENTER_CENTER, fallback_msg, egui::FontId::proportional(12.0), theme::TEXT_FAINT);
                        }
                    }
                    None => {
                        if let Some((tex, used_code)) = static_tex {
                            let scale = draw_static_centered(&painter, rect, tex, Color32::WHITE, Vec2::ZERO, 1.0, None);
                            let nat = tex.size_vec2();
                            caption = format!("{used_code}.png  \u{b7}  {} \u{d7} {} px  ({:.0}x)", nat.x as u32, nat.y as u32, scale);
                        } else {
                            painter.text(rect.center(), egui::Align2::CENTER_CENTER, fallback_msg, egui::FontId::proportional(12.0), theme::TEXT_FAINT);
                        }
                    }
                }
            });

        if has_controls {
            ui.add_space(4.0);
            // Row 1: Clip picker + TamTam badge
            ui.horizontal(|ui| {
                let cur_lbl = self.cur_clip().map(|c| c.label.as_str()).unwrap_or("None");
                let combo_w = (vp_w - if self.has_tamtam { 88.0 } else { 8.0 }).max(120.0);
                let mut picked = self.selected;
                egui::ComboBox::from_id_salt("mob_2d_clip_pick")
                    .selected_text(cur_lbl)
                    .width(combo_w)
                    .show_ui(ui, |ui| {
                        for (i, c) in self.clips.iter().enumerate() {
                            ui.selectable_value(&mut picked, i, &c.label);
                        }
                    });
                if picked != self.selected {
                    self.selected = picked;
                    self.frame = 0.0;
                    self.playing = true;
                }
                if self.has_tamtam {
                    let n = self.tamtam_count();
                    ui.label(
                        egui::RichText::new(format!("{n} game {}", if n == 1 { "anim" } else { "anims" }))
                            .color(theme::ACCENT)
                            .size(10.5),
                    );
                }
            });

            // Row 2: Transport controls (only when active clip has > 1 frame)
            let total = self.cur_clip().map(ClipEntry::total_frames).unwrap_or(1);
            if total > 1 {
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if icons::small_icon_button(ui, Icon::SkipBack, false, "Previous frame").clicked() {
                        self.playing = false;
                        let cur = self.frame.floor() as i32;
                        self.frame = (cur - 1).rem_euclid(total as i32) as f32;
                    }
                    let play_icon = if self.playing { Icon::Pause } else { Icon::Play };
                    let play_tip = if self.playing { "Pause" } else { "Play" };
                    if icons::small_icon_button(ui, play_icon, self.playing, play_tip).clicked() {
                        self.playing = !self.playing;
                    }
                    if icons::small_icon_button(ui, Icon::SkipForward, false, "Next frame").clicked() {
                        self.playing = false;
                        let cur = self.frame.floor() as i32;
                        self.frame = ((cur + 1) % total as i32) as f32;
                    }
                    let mut fi = (self.frame.floor() as u32).min(total - 1);
                    let slider_w = (vp_w - 148.0).max(60.0);
                    ui.spacing_mut().slider_width = slider_w;
                    if ui.add(egui::Slider::new(&mut fi, 0..=(total - 1)).show_value(false)).changed() {
                        self.playing = false;
                        self.frame = fi as f32;
                    }
                    ui.label(theme::faint_label(format!("{}/{}", fi + 1, total)));
                    let spd_lbl = if (self.speed - 0.5).abs() < 0.05 {
                        "0.5x"
                    } else if (self.speed - 2.0).abs() < 0.05 {
                        "2x"
                    } else {
                        "1x"
                    };
                    if crate::ui::widgets::btn_small(ui, &spd_lbl).on_hover_text("Cycle playback speed (0.5x / 1x / 2x)").clicked() {
                        self.speed = if (self.speed - 1.0).abs() < 0.05 {
                            0.5
                        } else if (self.speed - 0.5).abs() < 0.05 {
                            2.0
                        } else {
                            1.0
                        };
                    }
                });
            }
        }

        caption
    }
}

fn draw_static_centered(
    painter: &egui::Painter,
    rect: Rect,
    tex: &egui::TextureHandle,
    tint: Color32,
    offset: Vec2,
    scale_mul: f32,
    clip_bottom_frac: Option<f32>,
) -> f32 {
    let nat = tex.size_vec2();
    let max_w = (rect.width() - 24.0).max(48.0);
    let max_h = (rect.height() - 24.0).max(48.0);
    let fit = (max_w / nat.x.max(1.0)).min(max_h / nat.y.max(1.0));
    let base_scale = if fit >= 1.0 { fit.floor().min(4.0) } else { fit };
    let draw_sz = nat * (base_scale * scale_mul);
    let mut dst = Rect::from_center_size(rect.center() + offset, draw_sz);
    let mut uv = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0));
    if let Some(frac) = clip_bottom_frac {
        let f = frac.clamp(0.0, 1.0);
        dst.min.y = dst.max.y - dst.height() * f;
        uv.min.y = 1.0 - f;
    }
    if dst.height() > 0.5 && dst.width() > 0.5 {
        painter.image(tex.id(), dst, uv, tint);
    }
    base_scale
}

fn draw_classic_motion(
    painter: &egui::Painter,
    rect: Rect,
    tex: &egui::TextureHandle,
    motion: ClassicMotion,
    frame: f32,
) -> f32 {
    let f = frame % motion.frames() as f32;
    match motion {
        ClassicMotion::Static => draw_static_centered(painter, rect, tex, Color32::WHITE, Vec2::ZERO, 1.0, None),
        ClassicMotion::Attack => {
            // Classic DQ 2D attack: brief blink -> quick lunge forward/up -> return
            let visible = !((f >= 2.0 && f < 4.0) || (f >= 6.0 && f < 8.0));
            if !visible {
                return draw_static_centered(painter, rect, tex, Color32::TRANSPARENT, Vec2::ZERO, 1.0, None);
            }
            let (dy, sm) = if (10.0..18.0).contains(&f) {
                let p = ((f - 10.0) / 8.0 * std::f32::consts::PI).sin();
                (p * 10.0, 1.0 + p * 0.14)
            } else {
                (0.0, 1.0)
            };
            draw_static_centered(painter, rect, tex, Color32::WHITE, Vec2::new(0.0, dy), sm, None)
        }
        ClassicMotion::CastSpell => {
            // Classic DQ 2D spell flash: rhythmic bright cyan/white pulse + subtle float
            let pulse = ((f * 0.9).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
            let tint = if (4.0..20.0).contains(&f) && (f as u32) % 2 == 0 {
                Color32::from_rgb(160, 235, 255)
            } else {
                Color32::WHITE
            };
            let dy = -pulse * 4.0;
            draw_static_centered(painter, rect, tex, tint, Vec2::new(0.0, dy), 1.0, None)
        }
        ClassicMotion::TakeHit => {
            // Classic DQ 2D hit reaction: horizontal shake + red tint + blink
            let visible = !((f >= 4.0 && f < 6.0) || (f >= 10.0 && f < 12.0));
            let shake = if f < 14.0 {
                let amp = (1.0 - f / 14.0) * 10.0;
                if (f as u32) % 2 == 0 { amp } else { -amp }
            } else {
                0.0
            };
            let tint = if !visible {
                Color32::TRANSPARENT
            } else if f < 8.0 {
                Color32::from_rgb(255, 110, 110)
            } else {
                Color32::WHITE
            };
            draw_static_centered(painter, rect, tex, tint, Vec2::new(shake, 0.0), 1.0, None)
        }
        ClassicMotion::Defeat => {
            // Classic DQ 2D defeat: rapid flicker then fade out
            if f < 12.0 {
                let tint = if (f as u32) % 2 == 0 {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 220)
                } else {
                    Color32::from_rgba_unmultiplied(255, 180, 180, 70)
                };
                draw_static_centered(painter, rect, tex, tint, Vec2::ZERO, 1.0, None)
            } else if f < 28.0 {
                let t = 1.0 - ((f - 12.0) / 16.0).clamp(0.0, 1.0);
                let a = (t * 255.0) as u8;
                draw_static_centered(
                    painter,
                    rect,
                    tex,
                    Color32::from_rgba_unmultiplied(255, 255, 255, a),
                    Vec2::ZERO,
                    1.0,
                    Some(t),
                )
            } else {
                draw_static_centered(painter, rect, tex, Color32::TRANSPARENT, Vec2::ZERO, 1.0, None)
            }
        }
    }
}

fn draw_tamtam_frame(
    painter: &egui::Painter,
    rect: Rect,
    clip: &TamTamClip,
    frame: u32,
    textures: &HashMap<String, egui::TextureHandle>,
) -> usize {
    let [bx0, by0, bx1, by1] = clip.bounds;
    let bw = (bx1 - bx0).max(16.0);
    let bh = (by1 - by0).max(16.0);
    let max_w = (rect.width() - 20.0).max(32.0);
    let max_h = (rect.height() - 20.0).max(32.0);
    let fit = (max_w / bw).min(max_h / bh);
    let scale = if fit >= 1.0 { fit.floor().min(3.0) } else { fit };
    let cx_src = (bx0 + bx1) * 0.5;
    let cy_src = (by0 + by1) * 0.5;
    let origin = rect.center() - Vec2::new(cx_src * scale, cy_src * scale);

    let mut active: Vec<&SpriteSpan> = clip
        .spans
        .iter()
        .filter(|s| frame >= s.start && frame < s.end)
        .collect();
    // Higher Z = further back; for equal Z, draw lower track index first (higher track index in front)
    active.sort_by(|a, b| b.z.cmp(&a.z).then_with(|| a.track.cmp(&b.track)));

    let mut drawn = 0usize;
    for sp in active {
        let Some(pat) = clip.patterns.get(sp.pat as usize) else { continue };
        let Some(tname) = clip.tex_slots.get(&pat.tex_slot) else { continue };
        let Some(tex) = textures.get(tname) else { continue };
        let tsz = tex.size_vec2();
        if tsz.x <= 0.0 || tsz.y <= 0.0 {
            continue;
        }
        let pw = pat.x1.saturating_sub(pat.x0) as f32 + 1.0;
        let ph = pat.y1.saturating_sub(pat.y0) as f32 + 1.0;
        let dw = pw * (sp.sx as f32 / 100.0) * scale;
        let dh = ph * (sp.sy as f32 / 100.0) * scale;
        if dw <= 0.25 || dh <= 0.25 {
            continue;
        }

        let mut u0 = (pat.x0 as f32 / tsz.x).clamp(0.0, 1.0);
        let mut u1 = ((pat.x1 as f32 + 1.0) / tsz.x).clamp(0.0, 1.0);
        let mut v0 = (pat.y0 as f32 / tsz.y).clamp(0.0, 1.0);
        let mut v1 = ((pat.y1 as f32 + 1.0) / tsz.y).clamp(0.0, 1.0);
        if sp.flip & 1 != 0 {
            std::mem::swap(&mut u0, &mut u1);
        }
        if sp.flip & 2 != 0 {
            std::mem::swap(&mut v0, &mut v1);
        }

        let x0 = origin.x + sp.x as f32 * scale;
        let y0 = origin.y + sp.y as f32 * scale;
        let center = Pos2::new(x0 + dw * 0.5, y0 + dh * 0.5);
        let (sin_r, cos_r) = (sp.rot_deg as f32).to_radians().sin_cos();
        let corners = [
            Vec2::new(-dw * 0.5, -dh * 0.5),
            Vec2::new(dw * 0.5, -dh * 0.5),
            Vec2::new(dw * 0.5, dh * 0.5),
            Vec2::new(-dw * 0.5, dh * 0.5),
        ];
        let uvs = [
            Pos2::new(u0, v0),
            Pos2::new(u1, v0),
            Pos2::new(u1, v1),
            Pos2::new(u0, v1),
        ];
        let [r, g, b, a] = sp.rgba;
        let col = Color32::from_rgba_unmultiplied(r, g, b, a);
        let mut mesh = egui::Mesh::with_texture(tex.id());
        for (c, uv) in corners.iter().zip(uvs.iter()) {
            let pos = Pos2::new(
                center.x + c.x * cos_r - c.y * sin_r,
                center.y + c.x * sin_r + c.y * cos_r,
            );
            mesh.vertices.push(egui::epaint::Vertex { pos, uv: *uv, color: col });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        painter.add(egui::Shape::mesh(mesh));
        drawn += 1;
    }
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_tamtam_m001a_and_m209a() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let p_bxon = root.join("game_data/packs/2d/battle2/enemy_anim/m209a/m209a/sp000.bxon");
        let p_ani = root.join("game_data/packs/2d/battle2/enemy_anim/m209a/m209a/sp000.ani");
        if !p_bxon.is_file() || !p_ani.is_file() {
            return;
        }
        let slots = parse_tamtam_bxon(&std::fs::read(&p_bxon).unwrap());
        assert_eq!(slots.get(&0).map(String::as_str), Some("m209a_1"));
        assert_eq!(slots.get(&1).map(String::as_str), Some("m209a_2"));
        assert_eq!(slots.get(&4).map(String::as_str), Some("m209a_5"));

        let clip = parse_tamtam_ani("sp000", &std::fs::read(&p_ani).unwrap(), slots).expect("parsed m209a/sp000.ani");
        assert_eq!(clip.patterns.len(), 49);
        assert_eq!(clip.total_frames, 50);
        assert!(!clip.spans.is_empty());
    }
}
