//! Animated pieces of a 2D map, as the game plays them:
//! * chip animations: a chip's animation byte (ChipInfos byte 4, 1-based) picks a loop of 8x8 frames of the rgba
//!   sheet (.chp AnimRGBA / AnimData; `chipmap.json` "anims"), e.g. the Cobblestone church braziers;
//! * effects: level2d +0x178 records (light rays, window glow, lamp flames) drawn with their sprite's .bspa
//!   animation (`sprites2d.json` "anims", tools/map2d.py `parse_bspa`): layers of frame / offset / scale / alpha
//!   keys, each layer additive or alpha-blended by its alpha keys' blend byte (GPU-measured, tools/emu/fxblend_probe).
//!
//! Times are in frames; the game's 60 per second is assumed.
use std::collections::HashMap;
use std::path::Path;

use eframe::egui;

pub const FPS: f64 = 60.0;

/// Frame number of the editor clock.
pub fn now_frames(ctx: &egui::Context) -> u64 {
    (crate::ui::preview_clock::now(ctx) * FPS) as u64
}

#[derive(Clone, Debug, Default)]
pub struct ChipAnim {
    pub len: u32,
    /// x, y px of the 8x8 tile in the rgba sheet, duration in frames
    pub frames: Vec<(u16, u16, u32)>,
}

impl ChipAnim {
    pub fn parse(v: &serde_json::Value) -> Vec<ChipAnim> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .map(|e| ChipAnim {
                        len: e["len"].as_u64().unwrap_or(0) as u32,
                        frames: e["frames"]
                            .as_array()
                            .map(|f| {
                                f.iter()
                                    .filter_map(|k| Some((k.get(0)?.as_u64()? as u16, k.get(1)?.as_u64()? as u16, k.get(2)?.as_u64()? as u32)))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Sheet tile (column, row) shown at frame `t`.
    pub fn tile_at(&self, t: u64) -> Option<(u8, u8)> {
        // the durations add up to the loop length (AnimRGBA +0) in every map; the sum wins if they ever differ
        let total: u32 = Some(self.frames.iter().map(|f| f.2).sum()).filter(|s| *s > 0).unwrap_or(self.len);
        let first = self.frames.first()?;
        if total == 0 {
            return Some(((first.0 / 8) as u8, (first.1 / 8) as u8));
        }
        let mut at = (t % total as u64) as u32;
        for f in &self.frames {
            if at < f.2 {
                return Some(((f.0 / 8) as u8, (f.1 / 8) as u8));
            }
            at -= f.2;
        }
        Some(((first.0 / 8) as u8, (first.1 / 8) as u8))
    }
}

#[derive(Clone, Debug)]
pub struct Key {
    pub t: u32,
    pub v: [f32; 2],
    /// interpolate towards the next key (else hold this value)
    pub linear: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SpriteLayer {
    /// time, [x, y, w, h, pivot x, pivot y], orientation bits (bits 0..1 = CW quarter-turns, bit 2 = flip_x, bit 3 = flip_y)
    pub frames: Vec<(u32, [f32; 6], u8)>,
    pub add: bool,
    pub parent: Option<usize>,
    pub offset: Vec<Key>,
    pub scale: Vec<Key>,
    pub order: Vec<(u32, i32)>,
    pub alpha: Vec<Key>,
}

#[derive(Clone, Debug, Default)]
pub struct SpriteAnim {
    pub len: u32,
    pub layers: Vec<SpriteLayer>,
}

/// One drawn layer of an effect: the sheet rect (px), where it goes (map px), its rotation/flip, alpha and blend.
#[derive(Clone, Debug)]
pub struct Quad {
    pub src: egui::Rect,
    pub dst: egui::Rect,
    pub rot: u8,
    pub flip: (bool, bool),
    pub alpha: f32,
    pub add: bool,
}

fn f(v: &serde_json::Value, i: usize) -> f32 {
    v.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32
}

fn keys(v: &serde_json::Value, two: bool, always_linear: bool) -> Vec<Key> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|k| {
                    let t = f(k, 0) as u32;
                    if two {
                        Key { t, v: [f(k, 1), f(k, 2)], linear: always_linear }
                    } else {
                        Key { t, v: [f(k, 2), 0.0], linear: always_linear || f(k, 1) != 0.0 }
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// sprites2d.json "anims": animation stem (g0850) -> its animations.
pub fn load_sprite_anims(root: &Path) -> HashMap<String, Vec<SpriteAnim>> {
    let mut out = HashMap::new();
    let Some(v) = std::fs::read_to_string(root.join("game_assets/maps/sprites2d.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else {
        return out;
    };
    let Some(all) = v.get("anims").and_then(|a| a.as_object()) else { return out };
    for (stem, list) in all {
        out.insert(stem.clone(), parse_anims(list));
    }
    out
}

pub fn parse_anims(list: &serde_json::Value) -> Vec<SpriteAnim> {
    list.as_array()
        .map(|a| {
            a.iter()
                .map(|an| SpriteAnim {
                    len: an["len"].as_u64().unwrap_or(0) as u32,
                    layers: an["layers"]
                        .as_array()
                        .map(|ls| {
                            ls.iter()
                                .map(|l| SpriteLayer {
                                    frames: l["frames"]
                                        .as_array()
                                        .map(|fr| {
                                            fr.iter()
                                                .map(|k| (f(k, 0) as u32, [f(k, 1), f(k, 2), f(k, 3), f(k, 4), f(k, 5), f(k, 6)], (f(k, 7) as u8) & 15))
                                                .collect()
                                        })
                                        .unwrap_or_default(),
                                    add: l["add"].as_bool().unwrap_or(false),
                                    parent: l.get("parent").and_then(|p| p.as_u64()).map(|p| p as usize),
                                    offset: keys(&l["offset"], true, true),
                                    scale: keys(&l["scale"], true, true),
                                    order: l["order"].as_array().map(|o| o.iter().map(|k| (f(k, 0) as u32, f(k, 1) as i32)).collect()).unwrap_or_default(),
                                    // the alpha key byte is the blend mode (exported as "add"); alpha always interpolates (GPU capture)
                                    alpha: keys(&l["alpha"], false, true),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Value of a key track at time t (frames); `default` when the track is empty.
fn sample(keys: &[Key], t: f32, default: [f32; 2]) -> [f32; 2] {
    let Some(first) = keys.first() else { return default };
    // the last key at or before t (several keys may share a time: the last one wins)
    let Some(i) = keys.iter().rposition(|k| k.t as f32 <= t) else { return first.v };
    let k = &keys[i];
    match keys.get(i + 1) {
        Some(n) if k.linear && n.t > k.t => {
            let s = (t - k.t as f32) / (n.t - k.t) as f32;
            [k.v[0] + (n.v[0] - k.v[0]) * s, k.v[1] + (n.v[1] - k.v[1]) * s]
        }
        _ => k.v,
    }
}

impl SpriteAnim {
    /// The layers to draw at frame `t` for an effect standing at `anchor` (map px: x*8+8, y*8+8), in draw order.
    /// The first visible frame's bottom sits on the anchor and every frame's pivot is drawn at that same point
    /// (plus the offset keys): rays g0850 (16x64, pivot 8,32, offset -16) at y*8-72 and window glows g0801 (16x32)
    /// at y*8-24, as the GPU capture of the Cobblestone church drew them.
    pub fn quads(&self, t_frames: u64, anchor: egui::Pos2) -> Vec<Quad> {
        let t = if self.len > 0 { (t_frames % self.len as u64) as f32 } else { 0.0 };
        let base = self.layers.iter().flat_map(|l| l.frames.iter()).find(|f| f.1[2] > 0.0 && f.1[3] > 0.0).map(|f| (f.1, f.2));
        let Some((base, base_rot)) = base else { return Vec::new() };
        let base_h = if base_rot & 1 == 1 { base[2] } else { base[3] };
        let origin = anchor - egui::vec2(0.0, base_h - base[5]);
        // Pre-sample each layer's local (offset, scale), then accumulate parent-child transforms.
        let local: Vec<([f32; 2], [f32; 2])> = self
            .layers
            .iter()
            .map(|l| (sample(&l.offset, t, [0.0, 0.0]), sample(&l.scale, t, [1.0, 1.0])))
            .collect();
        let mut out: Vec<(i32, usize, Quad)> = Vec::new();
        for (li, l) in self.layers.iter().enumerate() {
            let Some((fr, orient)) = l.frames.iter().rev().find(|f| f.0 as f32 <= t).or(l.frames.first()).map(|f| (f.1, f.2)) else { continue };
            let [x, y, w, h, px, py] = fr;
            let (rot, fx, fy) = (orient & 3, (orient & 4) != 0, (orient & 8) != 0);
            if w <= 0.0 || h <= 0.0 {
                continue;
            }
            let alpha = sample(&l.alpha, t, [1.0, 0.0])[0].clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            // Walk parent chain (root -> ... -> li) to combine offset & scale
            let mut chain = vec![li];
            let mut cur = l.parent;
            while let Some(p) = cur {
                if p >= self.layers.len() || chain.contains(&p) {
                    break;
                }
                chain.push(p);
                cur = self.layers[p].parent;
            }
            let mut off = [0.0f32, 0.0f32];
            let mut sc = [1.0f32, 1.0f32];
            for &ci in chain.iter().rev() {
                let (lo, ls) = local[ci];
                off[0] += lo[0] * sc[0];
                off[1] += lo[1] * sc[1];
                sc[0] *= ls[0];
                sc[1] *= ls[1];
            }
            let order = l.order.iter().rev().find(|o| o.0 as f32 <= t).or(l.order.first()).map(|o| o.1).unwrap_or(li as i32);
            let pivot = origin + egui::vec2(off[0], off[1]);
            // Quarter turns (rot 1 = 90° CW, rot 3 = 270° CW) swap drawn width & height; pivot (px, py) is already in drawn coords.
            let (dw, dh) = if rot & 1 == 1 { (h, w) } else { (w, h) };
            let (sw, sh) = (dw * sc[0].abs(), dh * sc[1].abs());
            let min = pivot - egui::vec2(px * sc[0].abs(), py * sc[1].abs());
            out.push((
                order,
                li,
                Quad {
                    src: egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
                    dst: egui::Rect::from_min_size(min, egui::vec2(sw, sh)),
                    rot,
                    flip: ((sc[0] < 0.0) ^ fx, (sc[1] < 0.0) ^ fy),
                    alpha,
                    add: l.add,
                },
            ));
        }
        out.sort_by_key(|(o, li, _)| (*o, *li));
        out.into_iter().map(|(_, _, q)| q).collect()
    }
}

/// An egui shape for one effect layer. egui blends premultiplied colours (ONE, 1 - SRC_ALPHA), so the game's
/// additive layers (SRC_ALPHA, ONE) are a tint with alpha 0: the texel, scaled by the layer alpha, is added.
pub fn quad_shape(tex: &egui::TextureHandle, q: &Quad, to_screen: impl Fn(egui::Pos2) -> egui::Pos2) -> egui::Shape {
    let [tw, th] = tex.size();
    let (tw, th) = (tw.max(1) as f32, th.max(1) as f32);
    if q.src.min.x >= tw || q.src.min.y >= th {
        return egui::Shape::Noop;
    }
    let r = egui::Rect::from_min_max(to_screen(q.dst.min), to_screen(q.dst.max));
    // half a screen pixel (+ a bit) inside the frame: MSAA shades partly covered edge pixels at their centre, outside
    // the quad, and nearest sampling there would reach the next frame of the sheet
    let texel = (r.width() / q.src.width().max(1.0)).max(0.01);
    let inset = (0.6 / texel).clamp(1.0 / 16.0, 0.45);
    let (ex, ey) = (inset, inset);
    let (mut u0, mut u1) = ((q.src.min.x + ex) / tw, (q.src.max.x - ex) / tw);
    let (mut v0, mut v1) = ((q.src.min.y + ey) / th, (q.src.max.y - ey) / th);
    if q.flip.0 {
        std::mem::swap(&mut u0, &mut u1);
    }
    if q.flip.1 {
        std::mem::swap(&mut v0, &mut v1);
    }
    let k = (q.alpha * 255.0).round() as u8;
    let tint = if q.add { egui::Color32::from_rgba_premultiplied(k, k, k, 0) } else { egui::Color32::from_rgba_premultiplied(k, k, k, k) };
    let (tl, tr, br, bl) = (egui::pos2(u0, v0), egui::pos2(u1, v0), egui::pos2(u1, v1), egui::pos2(u0, v1));
    // Quarter-turn CW rotation: rot 1 = 90° CW, 2 = 180°, 3 = 270° CW
    let uvs = match q.rot & 3 {
        1 => [bl, tl, tr, br],
        2 => [br, bl, tl, tr],
        3 => [tr, br, bl, tl],
        _ => [tl, tr, br, bl],
    };
    let mut mesh = egui::Mesh::with_texture(tex.id());
    for (pos, uv) in [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].into_iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: tint });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    egui::Shape::mesh(mesh)
}

/// Animation stem of a sheet name: g0850a -> g0850.
pub fn stem(sheet: &str) -> &str {
    let s = sheet.trim_end_matches(|c: char| c.is_ascii_lowercase());
    if s.is_empty() { sheet } else { s }
}

/// Is an effect with time word `time` (+0x0C: high byte 1 day, 2 night, 3 always) lit at the editor's time of day?
pub fn lit(time: Option<i64>, time_of_day: &str) -> bool {
    let mask = (time.unwrap_or(0x300) >> 8) & 3;
    let now = if time_of_day == "night" { 2 } else { 1 };
    mask == 0 || mask & now != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rays() -> SpriteAnim {
        let v: serde_json::Value = serde_json::from_str(
            r#"[{"len": 80, "layers": [{"frames": [[0, 16, 0, 16, 64, 8, 32]], "add": true, "offset": [[0, 0.0, -16.0]], "order": [[0, 0]], "alpha": [[0, 1, 0.5], [20, 1, 0.6], [40, 1, 0.7], [60, 1, 0.6], [80, 1, 0.5]]}, {"frames": [[0, 0, 0, 16, 64, 8, 32]], "add": false, "order": [[0, 1]], "alpha": [[0, 0, 0.2], [20, 0, 0.3], [40, 0, 0.2], [60, 0, 0.3], [80, 0, 0.2]]}]}]"#,
        )
        .unwrap();
        parse_anims(&v).remove(0)
    }

    #[test]
    fn rays_sit_where_the_gpu_drew_them() {
        // church record (35, 22): the capture drew the rays from y*8-72 = 104
        let q = rays().quads(0, egui::pos2(35.0 * 8.0 + 8.0, 22.0 * 8.0 + 8.0));
        assert_eq!(q.len(), 2);
        assert!(q[0].add && !q[1].add);
        assert_eq!(q[0].dst.min, egui::pos2(280.0, 104.0));
        assert_eq!(q[1].dst.min.y, 120.0);
    }

    #[test]
    fn alpha_interpolates_in_both_blend_modes() {
        // fxblend_probe: alpha-blended layers interpolate too (g0820 0.1 -> 0.2 drawn as 0.175)
        let a = rays();
        let q = a.quads(10, egui::pos2(0.0, 0.0));
        assert!((q[0].alpha - 0.55).abs() < 1e-4, "additive layer");
        assert!((q[1].alpha - 0.25).abs() < 1e-4, "alpha-blended layer");
    }

    #[test]
    fn chip_frames_loop() {
        let a = ChipAnim { len: 36, frames: vec![(464, 0, 9), (472, 0, 9), (480, 0, 9), (488, 0, 9)] };
        assert_eq!(a.tile_at(0), Some((58, 0)));
        assert_eq!(a.tile_at(9), Some((59, 0)));
        assert_eq!(a.tile_at(35), Some((61, 0)));
        assert_eq!(a.tile_at(36), Some((58, 0)));
    }

    #[test]
    fn parent_rot_and_flip_compose() {
        // Parent L0 scrolls by (-100, 0); child L1 inherits offset and carries rot=1 (90 CW) + flip_x (bit 2 -> orient=5).
        let v: serde_json::Value = serde_json::from_str(
            r#"[{"len": 10, "layers": [
                {"frames": [[0, 0, 0, 32, 16, 16, 8]], "add": false, "offset": [[0, -100.0, 0.0]]},
                {"frames": [[0, 0, 0, 32, 16, 8, 16, 5]], "add": false, "parent": 0, "offset": [[0, 20.0, 10.0]]}
            ]}]"#,
        )
        .unwrap();
        let a = parse_anims(&v).remove(0);
        let q = a.quads(0, egui::pos2(0.0, 0.0));
        assert_eq!(q.len(), 2);
        // L1 inherits parent (-100, 0) + local (20, 10) = (-80, 10), swapped dims (16, 32), rot=1, flip=(true, false)
        assert_eq!(q[1].rot, 1);
        assert_eq!(q[1].flip, (true, false));
        assert_eq!(q[1].dst.size(), egui::vec2(16.0, 32.0));
        assert_eq!(q[1].dst.min.x, -80.0 - 8.0);
    }
}

/// sprites2d.json "names": res_model2d sprite names, index = sprite id (g0850 = 446).
pub fn load_sprite_names(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join("game_assets/maps/sprites2d.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("names").and_then(|n| n.as_array()).map(|a| a.iter().map(|s| s.as_str().unwrap_or("").to_string()).collect()))
        .unwrap_or_default()
}
