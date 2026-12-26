//! The game's BFFNT fonts as exported by `tools/font_tool.py` (`game_assets/fonts/`):
//! glyph sheets plus a glyph map, so layout text can be drawn with the real glyphs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{Pos2, Rect};

use crate::data::layout_scene::AutofitMode;

/// Character bitmap for narrow glyph substitution (`0xE200..0xE5FF`),
/// lifted directly from EN patch cave `EN_autofit_007249E4`.
const NARROW_BITMAP: [u32; 8] = [
    0x0000_0000,
    0xFFFF_FFFE,
    0xFFFF_FFFF,
    0x7FFF_FFFF,
    0x0000_0000,
    0x8000_0002,
    0x9F5E_FFF7,
    0x1F5E_FFF7,
];

/// How the active game version lays out text. Each English patch has its own code for text that is too long;
/// the retail game has none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextEngine {
    #[default]
    Retail,
    /// the AI-assisted patch: narrow glyph sets, `fit` marks in the layouts, word wrap
    En,
    /// the World Tree Translation: word wrap, else one-line text drawn narrower
    Wtt,
}

impl TextEngine {
    /// Told by the code itself, so a version made on top of one of the patches is recognised too.
    pub fn of_code(code: &[u8]) -> TextEngine {
        const BASE: usize = 0x10_0000;
        const RETAIL_CALL: u32 = 0xEB06_C2B1; // the call at the end of the text box's width calculation
        let word = code.get(0x53_F5A0 - BASE..0x53_F5A4 - BASE).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let bitmap: Vec<u8> = NARROW_BITMAP.iter().flat_map(|w| w.to_le_bytes()).collect();
        if code.get(0x72_4000 - BASE..0x72_5000 - BASE).is_some_and(|t| t.windows(bitmap.len()).any(|w| w == bitmap)) {
            TextEngine::En
        } else if word.is_some_and(|w| w != RETAIL_CALL) {
            TextEngine::Wtt
        } else {
            TextEngine::Retail
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            TextEngine::Retail => "The original game's rule: a line breaks where the text box ends.",
            TextEngine::En => "This patch wraps long text at spaces and swaps in narrower letters.",
            TextEngine::Wtt => "World Tree Translation's rule: long text wraps at spaces, or is drawn up to 30% narrower.",
        }
    }
}

fn has_narrow_glyph(cp: u32) -> bool {
    cp < 256 && ((NARROW_BITMAP[(cp >> 5) as usize] >> (cp & 31)) & 1) != 0
}

#[derive(Clone, Debug)]
pub struct Glyph {
    pub index: u32,
    pub left: f32,
    pub glyph_w: f32,
    pub char_w: f32,
}

#[derive(Clone, Debug)]
pub struct GameFont {
    pub cell_w: f32,
    pub cell_h: f32,
    pub cols: u32,
    pub rows: u32,
    pub sheet_w: f32,
    pub sheet_h: f32,
    pub line_feed: f32,
    pub width: f32,
    pub height: f32,
    pub sheets: Vec<PathBuf>,
    default: Glyph,
    glyphs: HashMap<u32, Glyph>,
    kerning: HashMap<(u16, u16), i16>,
}

/// One glyph placed in text space: `rect` in font pixels from the line origin
/// (y-down), `uv` on sheet `sheet`.
pub struct Placed {
    pub sheet: usize,
    pub rect: Rect,
    pub uv: Rect,
}

impl GameFont {
    /// `font` is the layout's font name (`2D9.bffnt`); None when it was not exported.
    pub fn load(root: &Path, font: &str) -> Option<GameFont> {
        let stem = Path::new(font).file_stem()?.to_string_lossy().into_owned();
        let dir = root.join("game_assets").join("fonts");
        let meta: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{stem}.font.json"))).ok()?).ok()?;
        let num = |k: &str| meta.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        let triple = |v: &serde_json::Value, i: usize| v.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
        let d = meta.get("default").cloned().unwrap_or_default();
        let glyphs = meta
            .get("glyphs")
            .and_then(|g| g.as_object())
            .map(|g| {
                g.iter()
                    .filter_map(|(cp, v)| {
                        Some((
                            cp.parse::<u32>().ok()?,
                            Glyph { index: v.get(0)?.as_u64()? as u32, left: triple(v, 1), glyph_w: triple(v, 2), char_w: triple(v, 3) },
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let sheets = (0..num("sheets") as usize).map(|i| dir.join(format!("{stem}_sheet{i}.png"))).collect();
        let kerning = std::fs::read(root.join("game_data/romfs/font").join(format!("{stem}.bffnt")))
            .map(|d| dqxi_formats::catalogs::font_kerning(&d))
            .unwrap_or_default();
        Some(GameFont {
            kerning,
            cell_w: num("cell_w"),
            cell_h: num("cell_h"),
            cols: num("cols") as u32,
            rows: num("rows") as u32,
            sheet_w: num("sheet_w"),
            sheet_h: num("sheet_h"),
            line_feed: num("line_feed"),
            width: num("width"),
            height: num("height"),
            sheets,
            default: Glyph { index: 0, left: triple(&d, 0), glyph_w: triple(&d, 1), char_w: triple(&d, 2) },
            glyphs,
        })
    }

    pub fn glyph(&self, ch: char) -> Option<&Glyph> {
        self.glyphs.get(&(ch as u32))
    }

    /// Pixels the font adds between two characters (0 at the start of a line).
    pub fn kern(&self, prev: Option<char>, ch: char) -> f32 {
        let Some(p) = prev.and_then(|p| u16::try_from(p as u32).ok()) else { return 0.0 };
        u16::try_from(ch as u32).ok().and_then(|c| self.kerning.get(&(p, c))).copied().unwrap_or(0) as f32
    }

    /// Glyphs of one line, starting at x = 0 (font pixels, `char_space` in font pixels).
    pub fn place_line(&self, line: &str, char_space: f32) -> (Vec<Placed>, f32) {
        let mut prev = None;
        let mut x = 0.0;
        let mut out = Vec::new();
        let per_sheet = (self.cols * self.rows).max(1);
        for ch in line.chars() {
            x += self.kern(prev, ch);
            prev = Some(ch);
            let Some(g) = self.glyph(ch) else {
                x += self.default.char_w + char_space;
                continue;
            };
            let sheet = (g.index / per_sheet) as usize;
            let cell = g.index % per_sheet;
            // Every cell has its one padding pixel in front: column 0 and row 0 of each (cell + 1) step are empty in
            // all six sheets, and the ink starts in the cell's first column (2D14 "「": left 5, ink in columns 0..3).
            // So the cell starts one pixel in, and it is drawn at the pen position plus the left bearing.
            let (cx, cy) = ((cell % self.cols) as f32 * (self.cell_w + 1.0) + 1.0, (cell / self.cols) as f32 * (self.cell_h + 1.0) + 1.0);
            if g.glyph_w > 0.0 {
                out.push(Placed {
                    sheet,
                    rect: Rect::from_min_size(Pos2::new(x + g.left, 0.0), eframe::egui::vec2(self.cell_w, self.cell_h)),
                    uv: Rect::from_min_max(
                        Pos2::new(cx / self.sheet_w, cy / self.sheet_h),
                        Pos2::new((cx + self.cell_w) / self.sheet_w, (cy + self.cell_h) / self.sheet_h),
                    ),
                });
            }
            x += g.char_w + char_space;
        }
        (out, (x - char_space).max(0.0))
    }

    /// Computes unallocated line advance width in font pixels.
    fn measure_line_width(&self, line: &str, char_space: f32) -> f32 {
        let mut x = 0.0;
        let mut count = 0usize;
        for ch in line.chars() {
            let cw = self.glyph(ch).map(|g| g.char_w).unwrap_or(self.default.char_w);
            x += cw + char_space;
            count += 1;
        }
        if count == 0 {
            0.0
        } else {
            (x - char_space).max(0.0)
        }
    }

    /// Drawn width of a line, kerning included, in font pixels.
    pub fn line_width(&self, line: &str, char_space: f32) -> f32 {
        let mut prev = None;
        let kern: f32 = line.chars().map(|c| self.kern(prev.replace(c), c)).sum();
        self.measure_line_width(line, char_space) + kern
    }

    /// The writer's own rule for a line wider than its box: it goes on in the next line, in the middle of a word.
    fn char_wrap(&self, line: &str, sx: f32, char_space_px: f32, max_w: f32) -> Vec<String> {
        if max_w <= 0.0 || sx <= 0.0 {
            return vec![line.to_string()];
        }
        let (mut out, mut cur, mut x, mut prev) = (Vec::new(), String::new(), 0.0f32, None);
        for ch in line.chars() {
            let adv = self.glyph(ch).map_or(self.default.char_w, |g| g.char_w) * sx;
            let add = adv + if cur.is_empty() { 0.0 } else { self.kern(prev, ch) * sx + char_space_px };
            // a hundredth of a pixel for rounding
            if !cur.is_empty() && x + add > max_w + 0.01 {
                out.push(std::mem::take(&mut cur));
                x = adv;
            } else {
                x += add;
            }
            cur.push(ch);
            prev = Some(ch);
        }
        out.push(cur);
        out
    }

    /// World Tree Translation's word wrap: at the last space of a line that is too wide. `None` when a word
    /// alone is too wide.
    fn wtt_wrap(&self, text: &str, sx: f32, char_space_px: f32, max_w: f32) -> Option<Vec<String>> {
        let cs = char_space_px / sx.max(1e-6);
        let mut out = Vec::new();
        for raw in text.split('\n') {
            let mut rest: Vec<char> = raw.chars().collect();
            loop {
                let (mut space, mut cut) = (None, None);
                for i in 0..rest.len() {
                    let s: String = rest[..=i].iter().collect();
                    // a hyphen inside a word is a place to break too; the patch drops it there
                    let hyphen = rest[i] == '-' && i > 0 && rest[i - 1] != ' ' && rest.get(i + 1).is_some_and(|c| *c > '@');
                    if (rest[i] == ' ' || hyphen) && i > 0 {
                        space = Some(i);
                    }
                    if i > 0 && self.line_width(&s, cs) * sx > max_w {
                        cut = Some(space?);
                        break;
                    }
                }
                let Some(at) = cut else { break };
                out.push(rest[..at].iter().collect());
                rest.drain(..=at);
            }
            out.push(rest.into_iter().collect());
        }
        Some(out)
    }

    /// Remaps eligible Latin-1 characters into narrow glyph plane `0xE100 + (level << 8) + cp`
    /// matching `EN_autofit_00724F98` (`level` 0..=4).
    pub fn remap_narrow(&self, text: &str, level: u8) -> String {
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars();
        while let Some(ch) = chars.next() {
            if ch == '\u{0004}' {
                let _ = chars.next();
                continue;
            }
            let mut cp = ch as u32;
            if (0xE200..0xE600).contains(&cp) {
                cp &= 0xFF;
            }
            if level > 0 && has_narrow_glyph(cp) {
                let mapped_cp = 0xE100 + ((level as u32) << 8) + cp;
                if let Some(mapped_ch) = char::from_u32(mapped_cp)
                    && self.glyph(mapped_ch).is_some() {
                        out.push(mapped_ch);
                        continue;
                    }
            }
            if let Some(norm) = char::from_u32(cp) {
                out.push(norm);
            }
        }
        out
    }

    /// Wraps `text` at ASCII space boundaries whenever adding a word would exceed `max_w`
    /// in layout units (`sx = size_x / font.width`, `char_space` in layout units).
    pub fn word_wrap_lines(&self, text: &str, sx: f32, char_space_px: f32, max_w: f32) -> Vec<String> {
        if max_w <= 0.0 || sx <= 0.0 {
            return text.split('\n').map(str::to_string).collect();
        }
        let cs_font = char_space_px / sx;
        let mut out = Vec::new();
        for raw_line in text.split('\n') {
            if raw_line.is_empty() {
                out.push(String::new());
                continue;
            }
            let mut cur = String::new();
            for word in raw_line.split(' ') {
                if cur.is_empty() {
                    cur.push_str(word);
                    continue;
                }
                let mut cand = String::with_capacity(cur.len() + 1 + word.len());
                cand.push_str(&cur);
                cand.push(' ');
                cand.push_str(word);
                if self.measure_line_width(&cand, cs_font) * sx <= max_w {
                    cur = cand;
                } else {
                    out.push(cur);
                    cur = word.to_string();
                }
            }
            out.push(cur);
        }
        if out.is_empty() {
            out.push(String::new());
        }
        out
    }

    /// Applies EN patch runtime autofit (`fit`/`fim`/`fl1..4`) and word wrapping in layout units.
    #[allow(clippy::too_many_arguments)]
    pub fn fit_layout_text(
        &self,
        text: &str,
        mode: AutofitMode,
        pane_w: f32,
        pane_h: f32,
        size_x: f32,
        size_y: f32,
        char_space: f32,
        line_space: f32,
        engine: TextEngine,
    ) -> FittedText {
        let sx_base = size_x / self.width.max(1.0);
        let sy_base = size_y / self.height.max(1.0);
        let line_h_base = self.line_feed * sy_base + line_space;
        let allow_wrap = engine == TextEngine::En && pane_w > 0.0 && pane_h >= 1.8 * line_h_base.max(1.0);

        let place_lines_vec = |strs: &[String], sx: f32, sy: f32, cs: f32, ls: f32, level: u8, scale_x: f32, scale_y: f32| -> FittedText {
            let cs_font = if sx > 0.0 { cs / sx } else { 0.0 };
            let lines: Vec<(Vec<Placed>, f32)> = strs.iter().map(|l| self.place_line(l, cs_font)).collect();
            let block_w = lines.iter().map(|l| l.1 * sx).fold(0.0, f32::max);
            let line_h = self.line_feed * sy + ls;
            let n = lines.len().max(1) as f32;
            let block_h = (line_h * n - ls).max(0.0);
            FittedText {
                lines,
                sx,
                sy,
                line_h,
                block_w,
                block_h,
                narrow_level: level,
                scale_x,
                scale_y,
            }
        };

        if engine != TextEngine::En {
            let raw: Vec<&str> = text.split('\n').collect();
            let mut sx = sx_base;
            if engine == TextEngine::Wtt && pane_w > 0.0 {
                let cs_font = char_space / sx_base.max(1e-6);
                let widest = raw.iter().max_by(|a, b| self.line_width(a, cs_font).total_cmp(&self.line_width(b, cs_font))).copied().unwrap_or("");
                let w = self.line_width(widest, cs_font) * sx_base;
                if w > pane_w {
                    let height = |n: usize| line_h_base * n as f32 - line_space;
                    if height(2) > pane_h {
                        // room for one line only: narrower letters, the gaps between them stay
                        let gaps = char_space * widest.chars().count().saturating_sub(1) as f32;
                        let ratio = (pane_w - gaps) / (w - gaps);
                        if ratio >= 0.7 {
                            sx *= ratio;
                            // fitted exactly: the box's own line break must not strike on a rounding error
                            let lines: Vec<String> = raw.iter().map(|l| l.to_string()).collect();
                            return place_lines_vec(&lines, sx, sy_base, char_space, line_space, 0, ratio, 1.0);
                        }
                    } else if let Some(lines) = self.wtt_wrap(text, sx_base, char_space, pane_w).filter(|l| height(l.len()) <= pane_h) {
                        return place_lines_vec(&lines, sx_base, sy_base, char_space, line_space, 0, 1.0, 1.0);
                    }
                }
            }
            let lines: Vec<String> = raw.iter().flat_map(|l| self.char_wrap(l, sx, char_space, pane_w)).collect();
            return place_lines_vec(&lines, sx, sy_base, char_space, line_space, 0, 1.0, 1.0);
        }

        match mode {
            AutofitMode::None => {
                let raw = if allow_wrap {
                    self.word_wrap_lines(text, sx_base, char_space, pane_w)
                } else {
                    text.split('\n').map(str::to_string).collect()
                };
                place_lines_vec(&raw, sx_base, sy_base, char_space, line_space, 0, 1.0, 1.0)
            }
            AutofitMode::FixedLevel(lvl) => {
                let remapped = self.remap_narrow(text, lvl.min(4));
                let lines = if allow_wrap {
                    self.word_wrap_lines(&remapped, sx_base, char_space, pane_w)
                } else {
                    remapped.split('\n').map(str::to_string).collect()
                };
                place_lines_vec(&lines, sx_base, sy_base, char_space, line_space, lvl.min(4), 1.0, 1.0)
            }
            AutofitMode::SingleLine => {
                let target_w = pane_w * 0.98;
                let mut chosen_lines = Vec::new();
                let mut chosen_lvl = 0u8;
                let mut max_w = 0.0f32;
                for lvl in 0..=4u8 {
                    let remapped = self.remap_narrow(text, lvl);
                    let raw: Vec<String> = remapped.split('\n').map(str::to_string).collect();
                    let cs_font = if sx_base > 0.0 { char_space / sx_base } else { 0.0 };
                    let w = raw.iter().map(|l| self.measure_line_width(l, cs_font) * sx_base).fold(0.0, f32::max);
                    chosen_lines = raw;
                    chosen_lvl = lvl;
                    max_w = w;
                    if pane_w <= 0.0 || w <= target_w {
                        return place_lines_vec(&chosen_lines, sx_base, sy_base, char_space, line_space, chosen_lvl, 1.0, 1.0);
                    }
                }
                let scale_x = if max_w > 0.0 { (target_w / max_w).clamp(0.55, 1.0) } else { 1.0 };
                place_lines_vec(
                    &chosen_lines,
                    sx_base * scale_x,
                    sy_base,
                    char_space * scale_x,
                    line_space,
                    chosen_lvl,
                    scale_x,
                    1.0,
                )
            }
            AutofitMode::MultiLine => {
                for lvl in 0..=4u8 {
                    let remapped = self.remap_narrow(text, lvl);
                    let wrapped = self.word_wrap_lines(&remapped, sx_base, char_space, pane_w);
                    let cand = place_lines_vec(&wrapped, sx_base, sy_base, char_space, line_space, lvl, 1.0, 1.0);
                    if pane_w <= 0.0 || pane_h <= 0.0 || (cand.block_h <= pane_h && cand.block_w <= pane_w) {
                        return cand;
                    }
                }
                let remapped = self.remap_narrow(text, 4);
                let mut scale = 1.0f32;
                let mut best = place_lines_vec(
                    &self.word_wrap_lines(&remapped, sx_base, char_space, pane_w),
                    sx_base,
                    sy_base,
                    char_space,
                    line_space,
                    4,
                    1.0,
                    1.0,
                );
                for _ in 0..8 {
                    scale = (scale * 0.92).max(0.55);
                    let sx = sx_base * scale;
                    let sy = sy_base * scale;
                    let cs = char_space * scale;
                    let ls = line_space * scale;
                    let wrapped = self.word_wrap_lines(&remapped, sx, cs, pane_w);
                    best = place_lines_vec(&wrapped, sx, sy, cs, ls, 4, scale, scale);
                    if best.block_h <= pane_h && best.block_w <= pane_w {
                        break;
                    }
                    if (scale - 0.55).abs() < 1e-4 {
                        break;
                    }
                }
                best
            }
        }
    }
}

pub struct FittedText {
    pub lines: Vec<(Vec<Placed>, f32)>,
    pub sx: f32,
    pub sy: f32,
    pub line_h: f32,
    pub block_w: f32,
    pub block_h: f32,
    #[cfg_attr(not(test), allow(dead_code))]
    pub narrow_level: u8,
    #[cfg_attr(not(test), allow(dead_code))]
    pub scale_x: f32,
    #[cfg_attr(not(test), allow(dead_code))]
    pub scale_y: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battle_font_places_kana() {
        let root = crate::utils::Dirs::detect().root;
        let Some(font) = GameFont::load(&root, "2D9.bffnt") else { return };
        assert_eq!(font.cell_w, 10.0);
        assert!(font.glyph('あ').is_some(), "2D9 draws hiragana");
        let (glyphs, width) = font.place_line("行動内容を見る", 0.0);
        assert_eq!(glyphs.len(), 7);
        assert!(width > 50.0 && width < 90.0, "seven ~10px glyphs, got {width}");
        assert!(glyphs.iter().all(|g| g.uv.max.x <= 1.0 && g.uv.max.y <= 1.0));
    }

    #[test]
    fn en_autofit_narrows_battle_bind_and_swap_labels() {
        let root = crate::utils::Dirs::detect().root;
        if dqxi_formats::game_version::active(&root) != "en" {
            return; // measured with that patch's own font
        }
        let Some(font) = GameFont::load(&root, "2D9.bffnt") else { return };

        let flee = font.fit_layout_text("Can't flee", AutofitMode::SingleLine, 64.0, 16.0, 11.0, 11.0, 0.0, 0.0, TextEngine::En);
        assert_eq!(flee.narrow_level, 2);
        assert!(flee.block_w <= 64.0 * 0.98 + 1e-4);
        assert_eq!(flee.scale_x, 1.0);

        let armour = font.fit_layout_text("No Armour", AutofitMode::SingleLine, 59.0, 16.0, 11.0, 11.0, 0.0, 0.0, TextEngine::En);
        assert_eq!(armour.narrow_level, 3);
        assert!(armour.block_w <= 59.0 * 0.98 + 1e-4);

        let bashful = font.fit_layout_text("Bashful", AutofitMode::SingleLine, 54.0, 16.0, 11.0, 11.0, 0.0, 0.0, TextEngine::En);
        assert_eq!(bashful.narrow_level, 1);
        assert!(bashful.block_w <= 54.0 * 0.98 + 1e-4);

        let swap_all = font.fit_layout_text("Swap All", AutofitMode::SingleLine, 45.0, 16.0, 11.0, 11.0, 0.0, 0.0, TextEngine::En);
        assert_eq!(swap_all.narrow_level, 3);
        assert!(swap_all.block_w <= 45.0 * 0.98 + 1e-4);

        let long_lbl = font.fit_layout_text(
            "Extraordinarily Long Spell Name",
            AutofitMode::SingleLine,
            60.0,
            16.0,
            11.0,
            11.0,
            0.0,
            0.0,
            TextEngine::En,
        );
        assert_eq!(long_lbl.narrow_level, 4);
        assert!(long_lbl.scale_x >= 0.55 && long_lbl.scale_x < 1.0, "got scale_x={}", long_lbl.scale_x);
        assert_eq!(long_lbl.scale_y, 1.0);
    }
}
