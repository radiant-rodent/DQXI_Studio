//! Visual Per-Material UV Editor & Vertex Glow / Tint Editor for the 3D Level Editor.
//!
//! Features:
//! - Material list with live 18×18 texture thumbnails and `[glow]` tags
//! - Interactive 2D UV canvas rendering the real texture + live UV wireframe + clickable UV vertex dots:
//!   - Click / Shift+click / LMB-box-drag to select individual UV vertices or vertex groups
//!   - LMB-drag any UV vertex dot to move that vertex (or selected group) 1:1 with live 3D texture updates
//!   - Scroll wheel zooms the UV canvas (consuming scroll so the Inspector never scrolls underneath)
//!   - Right-drag or Middle-drag pans the UV canvas; `Fit` frames the material's UVs
//!   - Prominent `Reset UV`, `Flip U`, `Flip V`, `+90°`, `Weld`, and `Expand` pop-out window
//! - Vertex Glow & Tint controls (Tint color, Glow/Brightness, Opacity, Light Set)
//! - Live 60fps 3D viewport preview, persistence in `editor_projects/<level>.json`,
//!   and same-size in-place BCH export on Save to mod (`dqxi_formats::level_extras::patch_materials`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use eframe::egui;

use super::*;
use crate::render::gpu::MatAnimOverride;
use crate::render::mesh::{Mesh, STRIDE};

const MAT_STRIDE: usize = 0x2C;

#[derive(Clone, Debug, PartialEq)]
pub struct SceneMaterial {
    pub index: usize,
    pub name: String,
    pub tex0: String,
    pub uv_scale: [f32; 2],
    pub uv_rot: f32,
    pub uv_offset: [f32; 2],
    pub light_set: u16,
    /// Per-material vertex color tint (RGB 0..255, default white = no change)
    pub tint: [u8; 3],
    /// Per-material vertex glow / brightness multiplier (default 1.0)
    pub brightness: f32,
    /// Per-material vertex alpha / opacity multiplier (default 1.0)
    pub alpha: f32,
    /// Per-vertex UV deltas keyed by mesh vertex index `vi` (`[du, dv]`)
    pub uv_vert_deltas: BTreeMap<usize, [f32; 2]>,
}

impl SceneMaterial {
    pub fn is_glow_like(&self) -> bool {
        let n = self.name.to_ascii_lowercase();
        let t = self.tex0.to_ascii_lowercase();
        n.contains("light") || n.contains("fire") || n.contains("glow") || n.contains("torch") || n.contains("lamp")
            || t.contains("light") || t.contains("fire") || t.contains("glow")
    }

    pub fn delta_override(&self, orig: &SceneMaterial) -> MatAnimOverride {
        let sx = if orig.uv_scale[0].abs() > 1e-4 { self.uv_scale[0] / orig.uv_scale[0] } else { self.uv_scale[0] };
        let sy = if orig.uv_scale[1].abs() > 1e-4 { self.uv_scale[1] / orig.uv_scale[1] } else { self.uv_scale[1] };
        let dr = self.uv_rot - orig.uv_rot;
        let dx = self.uv_offset[0] - orig.uv_offset[0];
        let dy = self.uv_offset[1] - orig.uv_offset[1];
        let (s, c) = dr.sin_cos();
        let m00 = c * sx;
        let m01 = -s * sx;
        let m10 = s * sy;
        let m11 = c * sy;
        let tx = 0.5 - 0.5 * (m00 + m01) + dx;
        let ty = 0.5 - 0.5 * (m10 + m11) + dy;
        let color = [
            (self.tint[0] as f32 / 255.0) * self.brightness,
            (self.tint[1] as f32 / 255.0) * self.brightness,
            (self.tint[2] as f32 / 255.0) * self.brightness,
            self.alpha,
        ];
        MatAnimOverride {
            uv0: [m00, m01, m10, m11, tx, ty],
            uv1: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            color,
        }
    }
}

#[derive(Clone)]
struct UvVertDrag {
    pointer: egui::Pos2,
    start_deltas: Vec<(usize, [f32; 2])>,
}

pub struct MatState {
    pub loaded_for: String,
    pub original: Vec<SceneMaterial>,
    pub materials: Vec<SceneMaterial>,
    pub selected: usize,
    pub filter: String,
    pub live_preview: bool,
    pub section_open: bool,
    pub popout_open: bool,
    pub weld_uvs: bool,
    /// Selected mesh vertex indices on the currently selected material's UV canvas
    pub selected_uv_verts: Vec<usize>,
    /// 2D UV canvas view zoom (`1.0` = `[0..1]` tile fills ~72% of canvas) and pan (UV center offset)
    pub canvas_zoom: f32,
    pub canvas_pan: [f32; 2],
    uv_drag: Option<UvVertDrag>,
    uv_marquee: Option<egui::Pos2>,
    /// Bumped whenever any per-vertex UV delta changes so the GPU map VBO re-uploads cleanly
    pub uv_vert_serial: u64,
    pub undo: Vec<Vec<SceneMaterial>>,
    undo_open: bool,
    tex_cache: HashMap<PathBuf, Option<egui::TextureHandle>>,
}

impl Default for MatState {
    fn default() -> Self {
        Self {
            loaded_for: String::new(),
            original: Vec::new(),
            materials: Vec::new(),
            selected: 0,
            filter: String::new(),
            live_preview: true,
            section_open: false,
            popout_open: false,
            weld_uvs: true,
            selected_uv_verts: Vec::new(),
            canvas_zoom: 1.0,
            canvas_pan: [0.5, 0.5],
            uv_drag: None,
            uv_marquee: None,
            uv_vert_serial: 1,
            undo: Vec::new(),
            undo_open: false,
            tex_cache: HashMap::new(),
        }
    }
}

impl MatState {
    pub fn ensure_loaded(&mut self, root: &Path, level: &str) {
        if self.loaded_for == level {
            return;
        }
        self.loaded_for = level.to_string();
        self.original = load_bch_materials(root, level);
        self.materials = self.original.clone();
        self.selected = 0;
        self.filter.clear();
        self.selected_uv_verts.clear();
        self.canvas_zoom = 1.0;
        self.canvas_pan = [0.5, 0.5];
        self.uv_drag = None;
        self.uv_marquee = None;
        self.uv_vert_serial = self.uv_vert_serial.wrapping_add(1);
        self.undo.clear();
        self.undo_open = false;
        self.tex_cache.clear();
        self.load_saved(root, level);
    }

    pub fn select_material(&mut self, i: usize, mesh: Option<&Mesh>) {
        if self.selected != i {
            self.selected = i;
            self.selected_uv_verts.clear();
            self.uv_drag = None;
            self.uv_marquee = None;
            self.fit_canvas(mesh);
        }
    }

    pub fn fit_canvas(&mut self, mesh: Option<&Mesh>) {
        let Some(m) = self.materials.get(self.selected) else {
            self.canvas_zoom = 1.0;
            self.canvas_pan = [0.5, 0.5];
            return;
        };
        let (_, tris) = mesh_uv_data(mesh, m);
        if tris.is_empty() {
            self.canvas_zoom = 1.0;
            self.canvas_pan = [0.5, 0.5];
            return;
        }
        let mut lo = [f32::MAX; 2];
        let mut hi = [f32::MIN; 2];
        for t in &tris {
            for &(vi, a_uv) in t {
                let d = m.uv_vert_deltas.get(&vi).copied().unwrap_or([0.0; 2]);
                // `Mesh::vertices` stores top-down `a_uv.y`; convert to BCH bottom-up space (matching `gpu.rs:45`).
                let p = [a_uv[0] + d[0], 1.0 - (a_uv[1] + d[1])];
                lo[0] = lo[0].min(p[0]);
                lo[1] = lo[1].min(p[1]);
                hi[0] = hi[0].max(p[0]);
                hi[1] = hi[1].max(p[1]);
            }
        }
        let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(0.25);
        self.canvas_pan = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
        self.canvas_zoom = (0.85 / span).clamp(0.15, 8.0);
    }

    pub fn is_changed(&self, i: usize) -> bool {
        self.materials.get(i) != self.original.get(i)
    }

    pub fn changed_count(&self) -> usize {
        self.materials
            .iter()
            .zip(self.original.iter())
            .filter(|(a, b)| a != b)
            .count()
    }

    pub fn has_uv_vert_edits(&self) -> bool {
        self.live_preview && self.materials.iter().any(|m| !m.uv_vert_deltas.is_empty())
    }

    /// Apply all active per-vertex UV deltas into a flat `Mesh::vertices` buffer (`STRIDE` floats/vertex).
    pub fn apply_uv_verts(&self, vertices: &mut [f32]) {
        if !self.live_preview {
            return;
        }
        for m in &self.materials {
            for (&vi, &[du, dv]) in &m.uv_vert_deltas {
                let off = vi * STRIDE;
                if off + 8 <= vertices.len() {
                    vertices[off + 6] += du;
                    vertices[off + 7] += dv;
                }
            }
        }
    }

    pub fn push_undo(&mut self) {
        self.undo.push(self.materials.clone());
        if self.undo.len() > 80 {
            self.undo.remove(0);
        }
    }

    pub fn undo(&mut self) -> bool {
        if let Some(prev) = self.undo.pop() {
            self.materials = prev;
            self.uv_vert_serial = self.uv_vert_serial.wrapping_add(1);
            true
        } else {
            false
        }
    }

    fn get_texture(&mut self, ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
        if let Some(cached) = self.tex_cache.get(path) {
            return cached.clone();
        }
        let handle = image::open(path).ok().map(|img| {
            let rgba = img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            ctx.load_texture(
                format!("uv_tex:{}", path.display()),
                color_img,
                egui::TextureOptions {
                    magnification: egui::TextureFilter::Linear,
                    minification: egui::TextureFilter::Linear,
                    wrap_mode: egui::TextureWrapMode::Repeat,
                    mipmap_mode: None,
                },
            )
        });
        self.tex_cache.insert(path.to_path_buf(), handle.clone());
        handle
    }

    pub fn apply_overrides(&self, out: &mut HashMap<(String, String), MatAnimOverride>) {
        if !self.live_preview {
            return;
        }
        for (i, m) in self.materials.iter().enumerate() {
            if !self.is_changed(i) {
                continue;
            }
            let Some(orig) = self.original.get(i) else { continue };
            let ov = m.delta_override(orig);
            let tex = m.tex0.clone();
            if !tex.is_empty() {
                compose_override(out, (String::new(), tex.clone()), ov);
            }
            if !m.name.is_empty() {
                compose_override(out, (m.name.clone(), tex), ov);
            }
        }
    }

    pub fn project_json(&self, mesh: Option<&Mesh>) -> Vec<serde_json::Value> {
        self.materials
            .iter()
            .enumerate()
            .filter(|(i, _)| self.is_changed(*i))
            .map(|(_, m)| {
                let mut uv_verts_export = Vec::new();
                let mut uv_vert_indices = serde_json::Map::new();
                for (&vi, &delta) in &m.uv_vert_deltas {
                    uv_vert_indices.insert(vi.to_string(), serde_json::json!(delta));
                    if let Some(mesh) = mesh {
                        let off = vi * STRIDE;
                        if off + 8 <= mesh.vertices.len() {
                            // Convert top-down OBJ `a_uv.y` to BCH bottom-up V for `tools/bch_mat_patch.py`.
                            let orig = [mesh.vertices[off + 6], 1.0 - mesh.vertices[off + 7]];
                            let bch_delta = [delta[0], -delta[1]];
                            uv_verts_export.push(serde_json::json!({"orig": orig, "delta": bch_delta}));
                        }
                    }
                }
                let mut obj = serde_json::json!({
                    "index": m.index,
                    "name": m.name,
                    "uv_scale": m.uv_scale,
                    "uv_rot": m.uv_rot,
                    "uv_offset": m.uv_offset,
                    "light_set": m.light_set,
                    "tint": m.tint,
                    "brightness": m.brightness,
                    "alpha": m.alpha,
                });
                if !uv_verts_export.is_empty() {
                    obj["uv_verts"] = serde_json::Value::Array(uv_verts_export);
                }
                if !uv_vert_indices.is_empty() {
                    obj["uv_vert_indices"] = serde_json::Value::Object(uv_vert_indices);
                }
                obj
            })
            .collect()
    }

    fn load_saved(&mut self, root: &Path, level: &str) {
        let path = root.join("editor_projects").join(format!("{level}.json"));
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let Ok(doc) = serde_json::from_str::<serde_json::Value>(&text) else { return };
        let Some(arr) = doc.get("materials").and_then(|v| v.as_array()) else { return };
        for item in arr {
            let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let idx = item.get("index").and_then(|v| v.as_u64()).map(|n| n as usize);
            let target = if !name.is_empty() {
                self.materials.iter_mut().find(|m| m.name == name)
            } else {
                idx.and_then(|i| self.materials.get_mut(i))
            };
            let Some(m) = target else { continue };
            if let Some(a) = item.get("uv_scale").and_then(|v| v.as_array())
                && a.len() == 2
            {
                m.uv_scale = [a[0].as_f64().unwrap_or(1.0) as f32, a[1].as_f64().unwrap_or(1.0) as f32];
            }
            if let Some(r) = item.get("uv_rot").and_then(|v| v.as_f64()) {
                m.uv_rot = r as f32;
            }
            if let Some(a) = item.get("uv_offset").and_then(|v| v.as_array())
                && a.len() == 2
            {
                m.uv_offset = [a[0].as_f64().unwrap_or(0.0) as f32, a[1].as_f64().unwrap_or(0.0) as f32];
            }
            if let Some(ls) = item.get("light_set").and_then(|v| v.as_u64()) {
                m.light_set = ls.min(15) as u16;
            }
            if let Some(t) = item.get("tint").and_then(|v| v.as_array())
                && t.len() >= 3
            {
                m.tint = [
                    t[0].as_u64().unwrap_or(255).min(255) as u8,
                    t[1].as_u64().unwrap_or(255).min(255) as u8,
                    t[2].as_u64().unwrap_or(255).min(255) as u8,
                ];
            }
            if let Some(b) = item.get("brightness").and_then(|v| v.as_f64()) {
                m.brightness = (b as f32).clamp(0.0, 4.0);
            }
            if let Some(a) = item.get("alpha").and_then(|v| v.as_f64()) {
                m.alpha = (a as f32).clamp(0.0, 1.0);
            }
            if let Some(map) = item.get("uv_vert_indices").and_then(|v| v.as_object()) {
                for (k, v) in map {
                    if let (Ok(vi), Some(a)) = (k.parse::<usize>(), v.as_array())
                        && a.len() == 2
                    {
                        m.uv_vert_deltas.insert(vi, [a[0].as_f64().unwrap_or(0.0) as f32, a[1].as_f64().unwrap_or(0.0) as f32]);
                    }
                }
            }
        }
    }
}

fn compose_override(map: &mut HashMap<(String, String), MatAnimOverride>, key: (String, String), ov: MatAnimOverride) {
    if let Some(existing) = map.get_mut(&key) {
        let a = existing.uv0;
        let b = ov.uv0;
        existing.uv0 = [
            b[0] * a[0] + b[1] * a[2],
            b[0] * a[1] + b[1] * a[3],
            b[2] * a[0] + b[3] * a[2],
            b[2] * a[1] + b[3] * a[3],
            b[0] * a[4] + b[1] * a[5] + b[4],
            b[2] * a[4] + b[3] * a[5] + b[5],
        ];
        for c in 0..4 {
            existing.color[c] *= ov.color[c];
        }
    } else {
        map.insert(key, ov);
    }
}

/// Find the texture PNG path and UV triangles `(mesh_vert_index, orig_uv)` in `mesh` belonging to `m`.
fn mesh_uv_data(mesh: Option<&Mesh>, m: &SceneMaterial) -> (Option<PathBuf>, Vec<[(usize, [f32; 2]); 3]>) {
    let Some(mesh) = mesh else { return (None, Vec::new()) };
    let mut tex_path: Option<PathBuf> = None;
    let mut tris: Vec<[(usize, [f32; 2]); 3]> = Vec::new();
    let target_tex = m.tex0.to_ascii_lowercase();
    let target_name = m.name.to_ascii_lowercase();

    for g in &mesh.groups {
        let stem = g
            .texture_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mat_l = g.material.to_ascii_lowercase();
        let matches = (!target_tex.is_empty() && stem == target_tex)
            || (!target_name.is_empty() && mat_l == target_name);
        if !matches {
            continue;
        }
        if tex_path.is_none() {
            tex_path = g.texture_path.clone();
        }
        let end = (g.index_start + g.index_count).min(mesh.indices.len());
        let mut idx = g.index_start;
        while idx + 2 < end && tris.len() < 1500 {
            let vi0 = mesh.indices[idx] as usize;
            let vi1 = mesh.indices[idx + 1] as usize;
            let vi2 = mesh.indices[idx + 2] as usize;
            let (i0, i1, i2) = (vi0 * STRIDE, vi1 * STRIDE, vi2 * STRIDE);
            if i0 + 8 <= mesh.vertices.len() && i1 + 8 <= mesh.vertices.len() && i2 + 8 <= mesh.vertices.len() {
                tris.push([
                    (vi0, [mesh.vertices[i0 + 6], mesh.vertices[i0 + 7]]),
                    (vi1, [mesh.vertices[i1 + 6], mesh.vertices[i1 + 7]]),
                    (vi2, [mesh.vertices[i2 + 6], mesh.vertices[i2 + 7]]),
                ]);
            }
            idx += 3;
        }
    }
    (tex_path, tris)
}

fn find_tex_path(mesh: Option<&Mesh>, m: &SceneMaterial) -> Option<PathBuf> {
    let mesh = mesh?;
    let target_tex = m.tex0.to_ascii_lowercase();
    let target_name = m.name.to_ascii_lowercase();
    for g in &mesh.groups {
        let stem = g
            .texture_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if (!target_tex.is_empty() && stem == target_tex) || (!target_name.is_empty() && g.material.to_ascii_lowercase() == target_name) {
            if let Some(p) = &g.texture_path {
                return Some(p.clone());
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Pure-Rust BCH material reader (exact match to tools/bch_mat_patch.py)
// ---------------------------------------------------------------------------

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

fn f32_at(d: &[u8], o: usize) -> Option<f32> {
    Some(f32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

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

pub fn load_bch_materials(root: &Path, level: &str) -> Vec<SceneMaterial> {
    let bg = bg_pack_name(root, level);
    let path = root.join("game_data/packs/3d/bg").join(&bg).join(format!("{bg}.bch"));
    let Ok(raw) = std::fs::read(&path) else { return Vec::new() };
    parse_bch_materials(&raw)
}

pub fn parse_bch_materials(data: &[u8]) -> Vec<SceneMaterial> {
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

    let mut rel = data.to_vec();
    let mut off = 0usize;
    while off + 4 <= reloc_len && reloc_off + off + 4 <= data.len() {
        let v = u32_at(data, reloc_off + off).unwrap_or(0);
        off += 4;
        let mut ptr = (v & 0x01FF_FFFF) as usize;
        let target = legacy_sec((v >> 25) & 0xF);
        let source = v >> 29;
        if source != 0 {
            continue;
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

    let read_cstr = |o: usize| -> String {
        if o == 0 || o >= rel.len() {
            return String::new();
        }
        let end = rel[o..].iter().position(|&b| b == 0).unwrap_or(0);
        String::from_utf8_lossy(&rel[o..o + end]).to_string()
    };

    let (Some(mptr), Some(mcnt)) = (u32_at(&rel, hdr_off), u32_at(&rel, hdr_off + 4)) else {
        return Vec::new();
    };
    if mcnt == 0 {
        return Vec::new();
    }
    let Some(mod0) = u32_at(&rel, mptr as usize).map(|v| v as usize) else { return Vec::new() };
    let (Some(mat_ptr), Some(mat_cnt)) = (u32_at(&rel, mod0 + 0x34), u32_at(&rel, mod0 + 0x38)) else {
        return Vec::new();
    };
    let mat_ptr = mat_ptr as usize;
    let mat_cnt = (mat_cnt as usize).min(512);
    if mat_cnt == 0 || mat_ptr + mat_cnt * MAT_STRIDE > rel.len() {
        return Vec::new();
    }

    let mut out = Vec::new();
    for i in 0..mat_cnt {
        let base = mat_ptr + i * MAT_STRIDE;
        let Some(mp) = u32_at(&rel, base).map(|v| v as usize) else { continue };
        if mp + 0x90 > rel.len() {
            continue;
        }
        let tex0 = read_cstr(u32_at(&rel, base + 0x1C).unwrap_or(0) as usize);
        let name = read_cstr(u32_at(&rel, base + 0x28).unwrap_or(0) as usize);
        let uv_scale = [f32_at(&rel, mp + 0x10).unwrap_or(1.0), f32_at(&rel, mp + 0x14).unwrap_or(1.0)];
        let uv_rot = f32_at(&rel, mp + 0x18).unwrap_or(0.0);
        let uv_offset = [f32_at(&rel, mp + 0x1C).unwrap_or(0.0), f32_at(&rel, mp + 0x20).unwrap_or(0.0)];
        let light_set = u16_at(&rel, mp + 0x54).unwrap_or(0);
        out.push(SceneMaterial {
            index: i,
            name,
            tex0,
            uv_scale,
            uv_rot,
            uv_offset,
            light_set,
            tint: [255, 255, 255],
            brightness: 1.0,
            alpha: 1.0,
            uv_vert_deltas: BTreeMap::new(),
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Interactive 2D UV Canvas (zoom/pan, vertex click/box-select/drag, live 3D update)
// ---------------------------------------------------------------------------

fn uv_pair_drag(ui: &mut egui::Ui, values: &mut [f32; 2], speed: f32, range: std::ops::RangeInclusive<f32>) -> bool {
    let mut changed = false;
    let row_h = 22.0_f32.max(ui.text_style_height(&egui::TextStyle::Button).ceil() + 4.0);
    let axes = [
        ("U", egui::Color32::from_rgba_unmultiplied(0xe8, 0x6a, 0x5b, 48), egui::Color32::from_rgb(0xf0, 0x86, 0x7a)),
        ("V", egui::Color32::from_rgba_unmultiplied(0x5e, 0xc9, 0x8a, 48), egui::Color32::from_rgb(0x75, 0xd6, 0x9c)),
    ];
    ui.columns(2, |cols| {
        for (i, (axis, bg, fg)) in axes.iter().enumerate() {
            egui::Frame::new()
                .fill(theme::BG_INPUT)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(5.0)
                .inner_margin(egui::Margin::ZERO)
                .show(&mut cols[i], |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.spacing_mut().interact_size.y = row_h;
                    ui.spacing_mut().button_padding = egui::Vec2::new(4.0, 2.0);
                    ui.horizontal(|ui| {
                        let (badge_rect, _) = ui.allocate_exact_size(egui::Vec2::new(18.0, row_h), egui::Sense::hover());
                        if ui.is_rect_visible(badge_rect) {
                            ui.painter().rect_filled(
                                badge_rect,
                                egui::CornerRadius { nw: 4, sw: 4, ne: 0, se: 0 },
                                *bg,
                            );
                            ui.painter().text(
                                badge_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                *axis,
                                egui::FontId::proportional(10.5),
                                *fg,
                            );
                        }
                        ui.scope(|ui| {
                            ui.visuals_mut().widgets.inactive.bg_fill = egui::Color32::TRANSPARENT;
                            ui.visuals_mut().widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                            ui.visuals_mut().widgets.hovered.bg_fill = theme::BG_HOVER;
                            ui.visuals_mut().widgets.hovered.bg_stroke = egui::Stroke::NONE;
                            ui.visuals_mut().widgets.active.bg_stroke = egui::Stroke::NONE;
                            let right_r = egui::CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 };
                            ui.visuals_mut().widgets.inactive.corner_radius = right_r;
                            ui.visuals_mut().widgets.hovered.corner_radius = right_r;
                            ui.visuals_mut().widgets.active.corner_radius = right_r;
                            let dv = egui::DragValue::new(&mut values[i])
                                .speed(speed)
                                .range(range.clone())
                                .max_decimals(3);
                            let resp = ui.add_sized([ui.available_width().max(40.0), row_h], dv);
                            if resp.changed() {
                                changed = true;
                            }
                            let extra_x = crate::ui::widgets::edge_overflow_drag_x(ui, &resp);
                            if extra_x.abs() > 1e-4 {
                                values[i] = (values[i] + extra_x * speed).clamp(*range.start(), *range.end());
                                changed = true;
                            }
                        });
                    });
                });
        }
    });
    changed
}

/// Interactive 2D UV Canvas:
/// - Scroll wheel zooms canvas view (and consumes scroll so the Inspector ScrollArea doesn't scroll!)
/// - Right-drag or Middle-drag pans the canvas view
/// - Click / Shift+click / LMB-box-drag selects UV vertices
/// - LMB-drag on any UV vertex dot moves that vertex (or selected group) live in 2D & 3D
fn draw_uv_canvas(
    ui: &mut egui::Ui,
    tex: Option<&egui::TextureHandle>,
    tris: &[[(usize, [f32; 2]); 3]],
    ms: &mut MatState,
    sel: usize,
    orig: &SceneMaterial,
    size: f32,
) {
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::click_and_drag());
    let px_per_uv = (size * 0.72 * ms.canvas_zoom).max(4.0);
    let center = rect.center();

    // Screen <-> UV space conversions (note: v=0 at bottom of [0..1] tile, v=1 at top)
    let uv_to_screen = |u: f32, v: f32, pan: [f32; 2], scale: f32| -> egui::Pos2 {
        egui::pos2(center.x + (u - pan[0]) * scale, center.y - (v - pan[1]) * scale)
    };
    let screen_to_uv = |p: egui::Pos2, pan: [f32; 2], scale: f32| -> [f32; 2] {
        [pan[0] + (p.x - center.x) / scale, pan[1] - (p.y - center.y) / scale]
    };

    // Consume scroll wheel when hovering the UV canvas so the parent Inspector ScrollArea NEVER scrolls!
    if resp.hovered() {
        let scroll = ui.input_mut(|i| {
            let s = i.smooth_scroll_delta.y;
            if s.abs() > 0.01 {
                i.smooth_scroll_delta.y = 0.0;
                i.events.retain(|e| !matches!(e, egui::Event::MouseWheel { .. }));
            }
            s
        });
        if scroll.abs() > 0.05 {
            let old_zoom = ms.canvas_zoom;
            let new_zoom = (old_zoom * (scroll * 0.0025).exp()).clamp(0.15, 16.0);
            if let Some(hp) = resp.hover_pos() {
                let before_uv = screen_to_uv(hp, ms.canvas_pan, px_per_uv);
                let new_scale = (size * 0.72 * new_zoom).max(4.0);
                let after_uv = screen_to_uv(hp, ms.canvas_pan, new_scale);
                ms.canvas_pan[0] += before_uv[0] - after_uv[0];
                ms.canvas_pan[1] += before_uv[1] - after_uv[1];
            }
            ms.canvas_zoom = new_zoom;
        }
    }

    let px_per_uv = (size * 0.72 * ms.canvas_zoom).max(4.0);

    // Right-drag or Middle-drag pans the UV canvas view
    if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
        let d = resp.drag_delta();
        ms.canvas_pan[0] -= d.x / px_per_uv;
        ms.canvas_pan[1] += d.y / px_per_uv;
    }

    // Collect unique mesh vertices & their live UV positions on this material
    let ov = ms.materials[sel].delta_override(orig);
    let mat = ov.uv0;
    let xform_uv = |uv: [f32; 2]| -> [f32; 2] {
        [
            mat[0] * uv[0] + mat[1] * uv[1] + mat[4],
            mat[2] * uv[0] + mat[3] * uv[1] + mat[5],
        ]
    };

    let mut vert_map: BTreeMap<usize, [f32; 2]> = BTreeMap::new();
    for tri in tris {
        for &(vi, a_uv) in tri {
            vert_map.entry(vi).or_insert_with(|| {
                let d = ms.materials[sel].uv_vert_deltas.get(&vi).copied().unwrap_or([0.0; 2]);
                // Match `gpu.rs:45-47`: convert top-down `a_uv` to bottom-up `uv0_s` before applying `u_uv0_mat`.
                let uv0_s = [a_uv[0] + d[0], 1.0 - (a_uv[1] + d[1])];
                xform_uv(uv0_s)
            });
        }
    }

    let pan = ms.canvas_pan;
    let hit_vert = |ptr: egui::Pos2| -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (&vi, &uv) in &vert_map {
            let sp = uv_to_screen(uv[0], uv[1], pan, px_per_uv);
            let d = sp.distance(ptr);
            if d <= 8.5 && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((vi, d));
            }
        }
        best.map(|(vi, _)| vi)
    };

    let coincident_uvs = |target_vi: usize, weld: bool| -> Vec<usize> {
        if !weld {
            return vec![target_vi];
        }
        let Some(&tuv) = vert_map.get(&target_vi) else { return vec![target_vi] };
        vert_map
            .iter()
            .filter(|(_, uv)| (uv[0] - tuv[0]).hypot(uv[1] - tuv[1]) < 1e-3)
            .map(|(&vi, _)| vi)
            .collect()
    };

    let hover = resp.hover_pos();
    let pointer = resp.interact_pointer_pos();
    let hot_vi = hover.and_then(hit_vert);

    // Primary drag: if starting on a UV vertex dot -> drag that vertex / group; else -> box-select UVs
    if resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(p) = pointer {
            if let Some(vi) = hit_vert(p) {
                if !ms.selected_uv_verts.contains(&vi) {
                    ms.selected_uv_verts = coincident_uvs(vi, ms.weld_uvs);
                }
                ms.push_undo();
                let start_deltas: Vec<(usize, [f32; 2])> = ms
                    .selected_uv_verts
                    .iter()
                    .map(|&k| (k, ms.materials[sel].uv_vert_deltas.get(&k).copied().unwrap_or([0.0; 2])))
                    .collect();
                ms.uv_drag = Some(UvVertDrag { pointer: p, start_deltas });
                ms.uv_marquee = None;
            } else {
                ms.uv_drag = None;
                ms.uv_marquee = Some(p);
            }
        }
    }
    if resp.dragged_by(egui::PointerButton::Primary)
        && let (Some(drag), Some(ptr)) = (ms.uv_drag.clone(), pointer)
    {
        let sd = ptr - drag.pointer;
        let du = sd.x / px_per_uv;
        let dv = -sd.y / px_per_uv;
        // Convert screen-space delta back through inverse linear part of `mat` so dragging tracks cursor 1:1 even when flipped/rotated
        let det = mat[0] * mat[3] - mat[1] * mat[2];
        let (ldu, ldv) = if det.abs() > 1e-5 {
            ((mat[3] * du - mat[1] * dv) / det, (-mat[2] * du + mat[0] * dv) / det)
        } else {
            (du, dv)
        };
        let m = &mut ms.materials[sel];
        for &(vi, start_d) in &drag.start_deltas {
            // `uv0_s.y = 1.0 - (a_uv.y + d.y)`, so moving +ldv in bottom-up UV space subtracts ldv from `a_uv.y`.
            let next = [start_d[0] + ldu, start_d[1] - ldv];
            if next[0].abs() < 1e-5 && next[1].abs() < 1e-5 {
                m.uv_vert_deltas.remove(&vi);
            } else {
                m.uv_vert_deltas.insert(vi, next);
            }
        }
        ms.uv_vert_serial = ms.uv_vert_serial.wrapping_add(1);
    }
    if resp.drag_stopped_by(egui::PointerButton::Primary) {
        ms.uv_drag = None;
        if let (Some(start), Some(end)) = (ms.uv_marquee.take(), pointer.or(hover)) {
            let sel_rect = egui::Rect::from_two_pos(start, end);
            let shift = ui.input(|i| i.modifiers.shift);
            if !shift {
                ms.selected_uv_verts.clear();
            }
            for (&vi, &uv) in &vert_map {
                let sp = uv_to_screen(uv[0], uv[1], ms.canvas_pan, px_per_uv);
                if sel_rect.contains(sp) {
                    for k in coincident_uvs(vi, ms.weld_uvs) {
                        if !ms.selected_uv_verts.contains(&k) {
                            ms.selected_uv_verts.push(k);
                        }
                    }
                }
            }
        }
    }
    if resp.clicked()
        && let Some(p) = pointer.or(hover)
    {
        let shift = ui.input(|i| i.modifiers.shift);
        if let Some(vi) = hit_vert(p) {
            let grp = coincident_uvs(vi, ms.weld_uvs);
            if shift {
                let all_in = grp.iter().all(|k| ms.selected_uv_verts.contains(k));
                if all_in {
                    ms.selected_uv_verts.retain(|k| !grp.contains(k));
                } else {
                    for k in grp {
                        if !ms.selected_uv_verts.contains(&k) {
                            ms.selected_uv_verts.push(k);
                        }
                    }
                }
            } else {
                ms.selected_uv_verts = grp;
            }
        } else if !shift {
            ms.selected_uv_verts.clear();
        }
    }

    if resp.hovered() {
        let icon = if ms.uv_drag.is_some() || resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
            egui::CursorIcon::Grabbing
        } else if hot_vi.is_some() {
            egui::CursorIcon::Grab
        } else {
            egui::CursorIcon::Crosshair
        };
        ui.ctx().set_cursor_icon(icon);
    }

    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter_at(rect);

    // Checkerboard backdrop
    painter.rect_filled(rect, 6.0, theme::BG_INPUT);
    let cell = 14.0;
    let cols = (rect.width() / cell).ceil() as i32;
    let rows = (rect.height() / cell).ceil() as i32;
    for r in 0..rows {
        for c in 0..cols {
            if (r + c) % 2 == 0 {
                let cr = egui::Rect::from_min_size(
                    egui::pos2(rect.left() + c as f32 * cell, rect.top() + r as f32 * cell),
                    egui::Vec2::splat(cell),
                )
                .intersect(rect);
                painter.rect_filled(cr, 0.0, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 7));
            }
        }
    }

    // Draw tiled texture across the whole canvas + highlighted [0..1] main tile
    let tl_uv = screen_to_uv(rect.left_top(), ms.canvas_pan, px_per_uv);
    let br_uv = screen_to_uv(rect.right_bottom(), ms.canvas_pan, px_per_uv);
    let tile_rect = egui::Rect::from_two_pos(
        uv_to_screen(0.0, 1.0, ms.canvas_pan, px_per_uv),
        uv_to_screen(1.0, 0.0, ms.canvas_pan, px_per_uv),
    );
    if let Some(tex) = tex {
        // egui image UV has v=0 at top, v=1 at bottom -> invert V when mapping to texture
        let img_uv = egui::Rect::from_min_max(
            egui::pos2(tl_uv[0], 1.0 - tl_uv[1]),
            egui::pos2(br_uv[0], 1.0 - br_uv[1]),
        );
        painter.image(tex.id(), rect, img_uv, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 85));
        let m = &ms.materials[sel];
        let tint_col = egui::Color32::from_rgba_unmultiplied(
            ((m.tint[0] as f32 * m.brightness).min(255.0)) as u8,
            ((m.tint[1] as f32 * m.brightness).min(255.0)) as u8,
            ((m.tint[2] as f32 * m.brightness).min(255.0)) as u8,
            (m.alpha * 255.0).clamp(35.0, 255.0) as u8,
        );
        painter.image(
            tex.id(),
            tile_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            tint_col,
        );
    }
    painter.rect_stroke(tile_rect, 0.0, egui::Stroke::new(1.0, theme::BORDER_LIGHT), egui::StrokeKind::Inside);

    // Draw UV wireframe edges
    let wire_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(0xe8, 0xb8, 0x4b, 175));
    for tri in tris {
        let p = [0, 1, 2].map(|k| {
            let (vi, a_uv) = tri[k];
            let uv = vert_map.get(&vi).copied().unwrap_or_else(|| xform_uv([a_uv[0], 1.0 - a_uv[1]]));
            uv_to_screen(uv[0], uv[1], ms.canvas_pan, px_per_uv)
        });
        painter.line_segment([p[0], p[1]], wire_stroke);
        painter.line_segment([p[1], p[2]], wire_stroke);
        painter.line_segment([p[2], p[0]], wire_stroke);
    }

    // Draw clickable UV vertex dots
    for (&vi, &uv) in &vert_map {
        let sp = uv_to_screen(uv[0], uv[1], ms.canvas_pan, px_per_uv);
        if !rect.contains(sp) {
            continue;
        }
        let is_sel = ms.selected_uv_verts.contains(&vi);
        let is_hot = hot_vi == Some(vi);
        let r = if is_sel { 4.2 } else if is_hot { 3.8 } else { 2.6 };
        let fill = if is_sel {
            egui::Color32::from_rgb(0xff, 0xd8, 0x4d)
        } else if is_hot {
            egui::Color32::WHITE
        } else {
            egui::Color32::from_rgba_unmultiplied(0x7c, 0xd8, 0xff, 210)
        };
        painter.circle_filled(sp, r, fill);
        if is_sel || is_hot {
            painter.circle_stroke(sp, r + 1.3, egui::Stroke::new(1.1, egui::Color32::from_rgb(0x11, 0x13, 0x1a)));
        }
    }

    // Marquee selection box
    if let (Some(start), Some(now)) = (ms.uv_marquee, hover.or(pointer)) {
        let mr = egui::Rect::from_two_pos(start, now);
        painter.rect_filled(mr, 0.0, theme::ACCENT.gamma_multiply(0.16));
        painter.rect_stroke(mr, 0.0, egui::Stroke::new(1.0, theme::ACCENT), egui::StrokeKind::Inside);
    }

    painter.text(
        rect.left_bottom() + egui::vec2(6.0, -4.0),
        egui::Align2::LEFT_BOTTOM,
        "Drag dot: move UV · Drag bg: box select · Right-drag: pan · Wheel: zoom",
        egui::FontId::proportional(9.5),
        egui::Color32::from_rgba_unmultiplied(232, 235, 242, 165),
    );
    painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
}

fn material_controls(
    ui: &mut egui::Ui,
    ms: &mut MatState,
    lights: &[super::light_edit::SceneLight],
    mesh: Option<&Mesh>,
    canvas_size: f32,
    show_popout_btn: bool,
) {
    let sel = ms.selected;
    if sel >= ms.materials.len() {
        return;
    }
    let m_clone = ms.materials[sel].clone();
    let orig_clone = ms.original.get(sel).cloned().unwrap_or_else(|| m_clone.clone());
    let (tex_path, tris) = mesh_uv_data(mesh, &m_clone);
    let tex_handle = tex_path.as_deref().and_then(|p| ms.get_texture(ui.ctx(), p));
    let is_changed = ms.is_changed(sel);

    // Prominent UV toolbar right above the canvas
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "Fit", None, None, false, true, true)
            .on_hover_text("Frame this material's UVs in the canvas")
            .clicked()
        {
            ms.fit_canvas(mesh);
        }
        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "Flip U", None, None, false, true, true).clicked() {
            ms.push_undo();
            ms.materials[sel].uv_scale[0] = -ms.materials[sel].uv_scale[0];
        }
        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "Flip V", None, None, false, true, true).clicked() {
            ms.push_undo();
            ms.materials[sel].uv_scale[1] = -ms.materials[sel].uv_scale[1];
        }
        if crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Secondary, "+90\u{b0}", None, None, false, true, true)
            .on_hover_text("Rotate UVs by 90 degrees")
            .clicked()
        {
            ms.push_undo();
            let m = &mut ms.materials[sel];
            m.uv_rot = ((m.uv_rot.to_degrees() + 90.0 + 180.0).rem_euclid(360.0) - 180.0).to_radians();
        }
        if crate::ui::widgets::button(
            ui,
            if is_changed { crate::ui::widgets::BtnKind::Destructive } else { crate::ui::widgets::BtnKind::Secondary },
            "Reset UV",
            None,
            None,
            false,
            is_changed,
            true,
        )
        .on_hover_text("Revert all UV transform, vertex UV, and glow/tint edits on this material")
        .clicked()
        {
            ms.push_undo();
            if let Some(orig) = ms.original.get(sel).cloned() {
                ms.materials[sel] = orig;
                ms.selected_uv_verts.clear();
                ms.uv_vert_serial = ms.uv_vert_serial.wrapping_add(1);
            }
        }
        if show_popout_btn
            && crate::ui::widgets::button(ui, crate::ui::widgets::BtnKind::Tinted, "Expand", None, None, false, true, true)
                .on_hover_text("Open a larger floating UV Editor window")
                .clicked()
        {
            ms.popout_open = true;
        }
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.checkbox(&mut ms.weld_uvs, "Weld UVs")
            .on_hover_text("Selecting or dragging a UV dot moves all overlapping UV vertices at that spot");
        if crate::ui::widgets::btn_small(ui, "All").clicked() {
            let mut all: Vec<usize> = tris.iter().flat_map(|t| t.iter().map(|(vi, _)| *vi)).collect();
            all.sort_unstable();
            all.dedup();
            ms.selected_uv_verts = all;
        }
        if crate::ui::widgets::btn_small(ui, "None").clicked() {
            ms.selected_uv_verts.clear();
        }
        if !ms.selected_uv_verts.is_empty() {
            ui.label(theme::faint_label(format!("{} verts", ms.selected_uv_verts.len())));
        }
    });
    ui.add_space(4.0);

    // Interactive 2D UV Canvas
    draw_uv_canvas(ui, tex_handle.as_ref(), &tris, ms, sel, &orig_clone, canvas_size);

    ui.add_space(6.0);
    let m = &mut ms.materials[sel];

    // Precision UV inputs (styled U/V badges matching Position/Rotation/Scale)
    ui.label(theme::dim_label("UV Offset"));
    uv_pair_drag(ui, &mut m.uv_offset, 0.005, -16.0..=16.0);
    ui.add_space(3.0);
    ui.label(theme::dim_label("UV Tiling"));
    uv_pair_drag(ui, &mut m.uv_scale, 0.02, -32.0..=32.0);
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        let mut deg = m.uv_rot.to_degrees();
        ui.add_sized([48.0, 20.0], egui::Label::new(theme::dim_label("Rotate")));
        if ui.add(egui::Slider::new(&mut deg, -180.0..=180.0).suffix("\u{b0}").fixed_decimals(0)).changed() {
            m.uv_rot = deg.to_radians();
        }
    });

    // Vertex Glow & Tint controls
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(theme::section_label("VERTEX GLOW & TINT"));
    ui.horizontal(|ui| {
        ui.add_sized([56.0, 20.0], egui::Label::new(theme::dim_label("Tint")));
        ui.color_edit_button_srgb(&mut m.tint);
        ui.label(theme::mono(format!("#{:02X}{:02X}{:02X}", m.tint[0], m.tint[1], m.tint[2])));
    });
    ui.horizontal(|ui| {
        ui.add_sized([56.0, 20.0], egui::Label::new(theme::dim_label("Glow")));
        ui.add(egui::Slider::new(&mut m.brightness, 0.0..=3.0).suffix("\u{d7}").fixed_decimals(2))
            .on_hover_text("Scales the material's baked vertex RGB glow/brightness (0 = off, 1 = retail, >1 = brighter)");
    });
    ui.horizontal(|ui| {
        ui.add_sized([56.0, 20.0], egui::Label::new(theme::dim_label("Opacity")));
        ui.add(egui::Slider::new(&mut m.alpha, 0.0..=1.0).fixed_decimals(2))
            .on_hover_text("Fades material transparency smoothly in the preview (in-game on 3DS, applies to translucent/glow materials)");
    });
    ui.horizontal(|ui| {
        ui.add_sized([56.0, 20.0], egui::Label::new(theme::dim_label("Lit by")));
        let light_label = |idx: u16| -> String {
            match idx {
                0 => lights
                    .iter()
                    .find(|l| l.name.to_ascii_lowercase().contains("24h") || l.name.ends_with("_directional") && !l.is_chara() && !l.name.to_ascii_lowercase().contains("unq"))
                    .map(|l| format!("0 · {} ({})", l.friendly_name(), l.name))
                    .unwrap_or_else(|| "0 · Sun / Map".into()),
                1 => "1 · Characters (chara_directional)".into(),
                2 => lights
                    .iter()
                    .find(|l| l.name.to_ascii_lowercase().contains("unq"))
                    .map(|l| format!("2 · {} ({})", l.friendly_name(), l.name))
                    .unwrap_or_else(|| "2 · Area (unq_directional)".into()),
                other => format!("{other} · Light set #{other}"),
            }
        };
        egui::ComboBox::from_id_salt(("mat_light_set", sel))
            .selected_text(light_label(m.light_set))
            .width(ui.available_width().max(120.0))
            .show_ui(ui, |ui| {
                for idx in 0..=2u16 {
                    ui.selectable_value(&mut m.light_set, idx, light_label(idx));
                }
            })
            .response
            .on_hover_text("Chooses which BCH scene light from the Lighting panel illuminates this material");
    });
}

fn with_undo_wrap(app: &mut ViewerApp, ui: &mut egui::Ui, body: impl FnOnce(&mut ViewerApp, &mut egui::Ui)) {
    let before = app.panels.editor.materials.materials.clone();
    let undo_len_before = app.panels.editor.materials.undo.len();
    body(app, ui);
    let after = app.panels.editor.materials.materials.clone();
    let down = ui.input(|i| i.pointer.any_down());
    let ms = &mut app.panels.editor.materials;
    let already_pushed = ms.undo.len() != undo_len_before;
    if after != before {
        app.panels.editor.dirty = true;
        if !already_pushed {
            if !(down && ms.undo_open) {
                ms.undo.push(before);
                if ms.undo.len() > 80 {
                    ms.undo.remove(0);
                }
            }
            ms.undo_open = down;
        }
    } else if !down {
        ms.undo_open = false;
    }
}

/// Popped-out floating UV Editor window (resizable, with a dynamic 2D UV canvas).
pub fn popout_window(app: &mut ViewerApp, ctx: &egui::Context) {
    if !app.panels.editor.materials.popout_open || app.panels.editor.materials.materials.is_empty() {
        return;
    }
    let mut open = app.panels.editor.materials.popout_open;
    let sel = app.panels.editor.materials.selected.min(app.panels.editor.materials.materials.len() - 1);
    let title = format!("UV Editor — {}", app.panels.editor.materials.materials[sel].name);
    crate::ui::window::AppWindow::floating("mat_uv_popout", &title)
        .size(520.0, 740.0)
        .min_size(360.0, 480.0)
        .show(ctx, &mut open, |ui| {
            with_undo_wrap(app, ui, |app, ui| {
                let mesh = app.panels.editor.mesh.clone();
                let lights = app.panels.editor.lights.lights.clone();
                let avail_w = ui.available_width();
                let avail_h = ui.available_height();
                let canvas_size = avail_w.min((avail_h - 260.0).max(200.0)).max(200.0);
                egui::ScrollArea::vertical().id_salt("uv_popout_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    let ms = &mut app.panels.editor.materials;
                    material_controls(ui, ms, &lights, mesh.as_deref(), canvas_size, false);
                });
            });
        });
    app.panels.editor.materials.popout_open = open;
}

pub fn section_ui(app: &mut ViewerApp, ui: &mut egui::Ui) {
    with_undo_wrap(app, ui, |app, ui| section_ui_inner(app, ui));
}

fn section_ui_inner(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let count = app.panels.editor.materials.materials.len();
    let changed = app.panels.editor.materials.changed_count();
    let summary = match (count, changed) {
        (0, _) => String::new(),
        (c, 0) => format!("{c} material{}", if c == 1 { "" } else { "s" }),
        (c, e) => format!("{c} material{}, {e} edited", if c == 1 { "" } else { "s" }),
    };
    let mesh = app.panels.editor.mesh.clone();
    let header_resp = crate::ui::widgets::tool_section(ui, "materials_uv_section", "Materials & UVs", &summary, changed > 0, false, false, |ui| {
            let ms = &mut app.panels.editor.materials;
            if ms.materials.is_empty() {
                ui.label(theme::faint_label("No BCH materials found for this level."));
                return;
            }
            if ms.selected >= ms.materials.len() {
                ms.selected = 0;
            }

            ui.horizontal(|ui| {
                ui.checkbox(&mut ms.live_preview, "Live preview")
                    .on_hover_text("Preview UV edits and vertex glow/tint live in the 3D viewport");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !ms.undo.is_empty()
                        && crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Undo, true, "Undo material edit  (Ctrl+Z)").clicked()
                    {
                        ms.undo();
                    }
                });
            });

            if ms.materials.len() > 6 {
                ui.add(
                    egui::TextEdit::singleline(&mut ms.filter)
                        .hint_text("Filter materials (e.g. light, fire, wall)…")
                        .desired_width(ui.available_width()),
                );
                ui.add_space(3.0);
            }

            let q = ms.filter.to_ascii_lowercase();
            let thumb_paths: Vec<Option<PathBuf>> = ms
                .materials
                .iter()
                .map(|m| find_tex_path(mesh.as_deref(), m))
                .collect();
            let mut pick_next: Option<usize> = None;
            egui::ScrollArea::vertical().max_height(130.0).id_salt("mat_uv_list").auto_shrink([false, true]).show(ui, |ui| {
                for i in 0..ms.materials.len() {
                    let (name, tex0, is_glow, is_chg) = {
                        let m = &ms.materials[i];
                        (m.name.clone(), m.tex0.clone(), m.is_glow_like(), ms.is_changed(i))
                    };
                    if !q.is_empty()
                        && !name.to_ascii_lowercase().contains(&q)
                        && !tex0.to_ascii_lowercase().contains(&q)
                    {
                        continue;
                    }
                    let thumb = thumb_paths[i].as_deref().and_then(|p| ms.get_texture(ui.ctx(), p));
                    let on = ms.selected == i;
                    let row_w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::new(row_w, 22.0), egui::Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if ui.is_rect_visible(rect) {
                        if on {
                            ui.painter().rect_filled(rect, 5.0, theme::BG_SELECT);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 5.0, theme::BG_HOVER);
                        }
                        let thumb_r = egui::Rect::from_min_size(egui::pos2(rect.left() + 3.0, rect.top() + 2.0), egui::Vec2::splat(18.0));
                        if let Some(t) = thumb {
                            ui.painter().image(
                                t.id(),
                                thumb_r,
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                egui::Color32::WHITE,
                            );
                        } else {
                            ui.painter().rect_filled(thumb_r, 3.0, theme::BG_INPUT);
                        }
                        ui.painter().rect_stroke(thumb_r, 3.0, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
                        let mut lbl = if name.is_empty() { format!("Material {i}") } else { name };
                        if is_glow {
                            lbl.push_str("  [glow]");
                        }
                        if is_chg {
                            lbl.push_str("  *");
                        }
                        let ink = if on { theme::ACCENT } else { theme::TEXT };
                        ui.painter().text(
                            egui::pos2(thumb_r.right() + 6.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            lbl,
                            egui::FontId::proportional(12.0),
                            ink,
                        );
                    }
                    if resp.on_hover_text(format!("Texture: {tex0}")).clicked() {
                        pick_next = Some(i);
                    }
                }
            });
            if let Some(next) = pick_next {
                ms.select_material(next, mesh.as_deref());
            }

            ui.add_space(6.0);
            let lights = app.panels.editor.lights.lights.clone();
            let ms = &mut app.panels.editor.materials;
            let canvas_size = ui.available_width().clamp(180.0, 280.0);
            material_controls(ui, ms, &lights, mesh.as_deref(), canvas_size, true);
        });
    app.panels.editor.materials.section_open = header_resp.is_some();
    ui.add_space(6.0);
}
