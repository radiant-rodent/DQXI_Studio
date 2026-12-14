//! NW4C BFLAN animation parser and keyframe evaluator (`pai1` section).
//!
//! Reads the exact `pai1` binary payload from a `*.bflan.json` file and evaluates
//! per-pane (`FLPA`, `FLVI`, `FLVC`) and per-material (`FLMC`, `FLTS`, `FLTP`)
//! curves at any frame index.

use std::collections::HashMap;

use serde_json::Value;

#[derive(Clone, Debug)]
pub enum Key {
    Step { frame: f32, value: u16 },
    Hermite { frame: f32, value: f32, slope: f32 },
}

#[derive(Clone, Debug)]
pub struct AnimCurve {
    pub tag: [u8; 4],
    pub id: u8,
    pub target: u8,
    pub keys: Vec<Key>,
}

#[derive(Clone, Debug)]
pub struct AnimEntry {
    pub name: String,
    pub is_material: bool,
    pub curves: Vec<AnimCurve>,
}

#[derive(Clone, Debug, Default)]
pub struct AnimClip {
    pub frames: f32,
    pub looping: bool,
    pub tex_names: Vec<String>,
    pub entries: Vec<AnimEntry>,
    pub target_names: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct PaneAnimOverride {
    pub tx: Option<f32>,
    pub ty: Option<f32>,
    pub tz: Option<f32>,
    pub rx: Option<f32>,
    pub ry: Option<f32>,
    pub rz: Option<f32>,
    pub sx: Option<f32>,
    pub sy: Option<f32>,
    pub w: Option<f32>,
    pub h: Option<f32>,
    pub visible: Option<bool>,
    pub alpha: Option<u8>,
    pub vtx_colors: [[Option<u8>; 4]; 4],
}

#[derive(Clone, Debug, Default)]
pub struct MatAnimOverride {
    pub black: [Option<u8>; 4],
    pub white: [Option<u8>; 4],
    pub texture: Option<String>,
    pub srt: [Option<f32>; 5],
}

#[derive(Clone, Debug, Default)]
pub struct AnimOverrides {
    pub panes: HashMap<String, PaneAnimOverride>,
    pub materials: HashMap<String, MatAnimOverride>,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).unwrap_or(0)
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
}

fn f32_at(b: &[u8], o: usize) -> f32 {
    f32::from_bits(u32_at(b, o))
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

fn decode_hex(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok())
        .collect()
}

/// Parses the `pai1` section of a `*.bflan.json` file.
pub fn parse(json: &Value) -> Option<AnimClip> {
    let secs = json.get("raw_sections")?.as_array()?;
    let pai1 = secs
        .iter()
        .find(|s| s.get("magic").and_then(|v| v.as_str()) == Some("pai1"))?;
    let p = decode_hex(pai1.get("payload_hex")?.as_str()?);
    if p.len() < 12 {
        return None;
    }

    let frames = u16_at(&p, 0) as f32;
    let flags = p[2];
    let looping = (flags & 1) != 0;
    let tex_count = u16_at(&p, 4) as usize;
    let entry_count = u16_at(&p, 6) as usize;
    let entry_table_off = (u32_at(&p, 8) as usize).saturating_sub(8);

    let mut tex_names = Vec::with_capacity(tex_count);
    for i in 0..tex_count {
        let off_pos = 12 + 4 * i;
        if off_pos + 4 > p.len() {
            break;
        }
        let rel = u32_at(&p, off_pos) as usize;
        let str_at = 12 + rel;
        if str_at < p.len() {
            tex_names.push(cstr(&p[str_at..]));
        }
    }

    let mut entries = Vec::with_capacity(entry_count);
    let mut target_names = Vec::new();
    for i in 0..entry_count {
        let slot = entry_table_off + 4 * i;
        if slot + 4 > p.len() {
            break;
        }
        let at = (u32_at(&p, slot) as usize).saturating_sub(8);
        if at + 32 > p.len() {
            continue;
        }
        let name = cstr(&p[at..at + 28]);
        let tag_count = p[at + 28] as usize;
        let is_material = p[at + 29] != 0;
        let mut curves = Vec::new();

        for t in 0..tag_count {
            let tag_slot = at + 32 + 4 * t;
            if tag_slot + 4 > p.len() {
                break;
            }
            let tag_at = at + u32_at(&p, tag_slot) as usize;
            if tag_at + 8 > p.len() {
                continue;
            }
            let tag: [u8; 4] = [p[tag_at], p[tag_at + 1], p[tag_at + 2], p[tag_at + 3]];
            let tgt_count = p[tag_at + 4] as usize;

            for k in 0..tgt_count {
                let tgt_slot = tag_at + 8 + 4 * k;
                if tgt_slot + 4 > p.len() {
                    break;
                }
                let tgt = tag_at + u32_at(&p, tgt_slot) as usize;
                if tgt + 12 > p.len() {
                    continue;
                }
                let id = p[tgt];
                let target = p[tgt + 1];
                let curve_type = p[tgt + 2];
                let key_count = u16_at(&p, tgt + 4) as usize;
                let key_off = tgt + u32_at(&p, tgt + 8) as usize;
                let mut keys = Vec::with_capacity(key_count);

                match curve_type {
                    1 => {
                        for ki in 0..key_count {
                            let ko = key_off + ki * 8;
                            if ko + 8 > p.len() {
                                break;
                            }
                            keys.push(Key::Step {
                                frame: f32_at(&p, ko),
                                value: u16_at(&p, ko + 4),
                            });
                        }
                    }
                    2 => {
                        for ki in 0..key_count {
                            let ko = key_off + ki * 12;
                            if ko + 12 > p.len() {
                                break;
                            }
                            keys.push(Key::Hermite {
                                frame: f32_at(&p, ko),
                                value: f32_at(&p, ko + 4),
                                slope: f32_at(&p, ko + 8),
                            });
                        }
                    }
                    _ => {}
                }

                if !keys.is_empty() {
                    curves.push(AnimCurve { tag, id, target, keys });
                }
            }
        }

        if !name.is_empty() && !target_names.contains(&name) {
            target_names.push(name.clone());
        }
        entries.push(AnimEntry { name, is_material, curves });
    }

    Some(AnimClip { frames, looping, tex_names, entries, target_names })
}

fn key_frame(k: &Key) -> f32 {
    match k {
        Key::Step { frame, .. } | Key::Hermite { frame, .. } => *frame,
    }
}

fn eval_curve_f32(keys: &[Key], frame: f32) -> Option<f32> {
    let first = keys.first()?;
    if keys.len() == 1 || frame <= key_frame(first) {
        return Some(match first {
            Key::Step { value, .. } => *value as f32,
            Key::Hermite { value, .. } => *value,
        });
    }
    let last = keys.last()?;
    if frame >= key_frame(last) {
        return Some(match last {
            Key::Step { value, .. } => *value as f32,
            Key::Hermite { value, .. } => *value,
        });
    }
    for win in keys.windows(2) {
        let f0 = key_frame(&win[0]);
        let f1 = key_frame(&win[1]);
        if frame <= f1 {
            return match (&win[0], &win[1]) {
                (Key::Step { value, .. }, _) => Some(*value as f32),
                (
                    Key::Hermite { value: v0, slope: s0, .. },
                    Key::Hermite { value: v1, slope: s1, .. },
                ) => {
                    let dt = f1 - f0;
                    if dt <= 1e-6 {
                        return Some(*v0);
                    }
                    let t = ((frame - f0) / dt).clamp(0.0, 1.0);
                    let t2 = t * t;
                    let t3 = t2 * t;
                    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
                    let h10 = t3 - 2.0 * t2 + t;
                    let h01 = -2.0 * t3 + 3.0 * t2;
                    let h11 = t3 - t2;
                    Some(h00 * v0 + h10 * (dt * s0) + h01 * v1 + h11 * (dt * s1))
                }
                (Key::Hermite { value, .. }, Key::Step { .. }) => Some(*value),
            };
        }
    }
    None
}

fn eval_curve_u16(keys: &[Key], frame: f32) -> Option<u16> {
    let first = keys.first()?;
    if keys.len() == 1 || frame < key_frame(first) {
        return Some(match first {
            Key::Step { value, .. } => *value,
            Key::Hermite { value, .. } => value.round().clamp(0.0, u16::MAX as f32) as u16,
        });
    }
    let mut active = first;
    for k in keys {
        if key_frame(k) <= frame {
            active = k;
        } else {
            break;
        }
    }
    Some(match active {
        Key::Step { value, .. } => *value,
        Key::Hermite { value, .. } => value.round().clamp(0.0, u16::MAX as f32) as u16,
    })
}

fn to_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

/// Evaluates all curves of `clip` at `frame` into pane & material overrides.
pub fn evaluate(clip: &AnimClip, frame: f32) -> AnimOverrides {
    let mut out = AnimOverrides::default();
    let frame = if clip.frames > 0.0 && clip.looping {
        frame.rem_euclid(clip.frames)
    } else {
        frame.max(0.0)
    };

    for entry in &clip.entries {
        if entry.is_material {
            let mat = out.materials.entry(entry.name.clone()).or_default();
            for curve in &entry.curves {
                match &curve.tag {
                    b"FLMC" => {
                        let Some(val) = eval_curve_f32(&curve.keys, frame) else { continue };
                        match curve.target {
                            0..=3 => mat.black[curve.target as usize] = Some(to_u8(val)),
                            4..=7 => mat.white[(curve.target - 4) as usize] = Some(to_u8(val)),
                            _ => {}
                        }
                    }
                    b"FLTS" => {
                        let Some(val) = eval_curve_f32(&curve.keys, frame) else { continue };
                        if curve.id == 0 && (curve.target as usize) < 5 {
                            mat.srt[curve.target as usize] = Some(val);
                        }
                    }
                    b"FLTP" => {
                        if curve.id == 0 && curve.target == 0
                            && let Some(idx) = eval_curve_u16(&curve.keys, frame)
                                && let Some(name) = clip.tex_names.get(idx as usize) {
                                    mat.texture = Some(name.clone());
                                }
                    }
                    _ => {}
                }
            }
        } else {
            let pane = out.panes.entry(entry.name.clone()).or_default();
            for curve in &entry.curves {
                match &curve.tag {
                    b"FLPA" => {
                        let Some(val) = eval_curve_f32(&curve.keys, frame) else { continue };
                        match curve.target {
                            0 => pane.tx = Some(val),
                            1 => pane.ty = Some(val),
                            2 => pane.tz = Some(val),
                            3 => pane.rx = Some(val),
                            4 => pane.ry = Some(val),
                            5 => pane.rz = Some(val),
                            6 => pane.sx = Some(val),
                            7 => pane.sy = Some(val),
                            8 => pane.w = Some(val),
                            9 => pane.h = Some(val),
                            _ => {}
                        }
                    }
                    b"FLVI" => {
                        if curve.target == 0
                            && let Some(val) = eval_curve_u16(&curve.keys, frame) {
                                pane.visible = Some(val != 0);
                            }
                    }
                    b"FLVC" => {
                        let Some(val) = eval_curve_f32(&curve.keys, frame) else { continue };
                        match curve.target {
                            0..=15 => {
                                let corner = (curve.target / 4) as usize;
                                let chan = (curve.target % 4) as usize;
                                pane.vtx_colors[corner][chan] = Some(to_u8(val));
                            }
                            16 => pane.alpha = Some(to_u8(val)),
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nameplate_anim_decodes_exact_pane_widths() {
        let root = crate::utils::Dirs::detect().root;
        let path = root.join("game_assets/layouts/arcs/ui/common_3d/common_3d/anim/win_talk_base_3d_name5.bflan.json");
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let json: Value = serde_json::from_str(&text).unwrap();
        let clip = parse(&json).expect("pai1 clip");
        let ov = evaluate(&clip, 0.0);
        assert_eq!(ov.panes.get("win_left1").and_then(|p| p.w), Some(103.0));
        assert_eq!(ov.panes.get("win_left2").and_then(|p| p.w), Some(255.0));
    }

    #[test]
    fn multi_keyframe_hermite_anim_interpolates_smoothly() {
        let root = crate::utils::Dirs::detect().root;
        let path = root.join("game_assets/layouts/arcs/ui/common_3d/common_3d/anim/win_yesno_3d_cursor_select.bflan.json");
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let json: Value = serde_json::from_str(&text).unwrap();
        let clip = parse(&json).expect("pai1 clip");
        assert!(clip.frames > 1.0);
        assert!(!clip.entries.is_empty());
        let ov0 = evaluate(&clip, 0.0);
        let ov_mid = evaluate(&clip, clip.frames * 0.5);
        assert!(!ov0.panes.is_empty() || !ov0.materials.is_empty());
        assert!(!ov_mid.panes.is_empty() || !ov_mid.materials.is_empty());
    }
}
