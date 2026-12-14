//! Dark palette + egui styling, matching the Tk viewer's look.

use std::sync::Arc;

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle};

pub const BG: Color32 = Color32::from_rgb(0x0e, 0x10, 0x15);
pub const BG_PANEL: Color32 = Color32::from_rgb(0x14, 0x17, 0x1f);
pub const BG_RAISED: Color32 = Color32::from_rgb(0x1c, 0x20, 0x2a);
pub const BG_POPUP: Color32 = Color32::from_rgb(0x21, 0x26, 0x33);
pub const BG_INPUT: Color32 = Color32::from_rgb(0x0c, 0x0e, 0x13);
pub const BG_SOFT: Color32 = Color32::from_rgb(0x20, 0x25, 0x30);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x28, 0x2f, 0x3e);
pub const BG_SELECT: Color32 = Color32::from_rgb(0x2c, 0x35, 0x48);
pub const BORDER: Color32 = Color32::from_rgb(0x28, 0x2e, 0x3c);
pub const TEXT: Color32 = Color32::from_rgb(0xe8, 0xeb, 0xf2);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x9a, 0xa3, 0xb6);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x67, 0x70, 0x84);
pub const ACCENT: Color32 = Color32::from_rgb(0xe8, 0xb8, 0x4b);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xf0, 0xc5, 0x60);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(0x8a, 0x6d, 0x2b);
pub const INFO: Color32 = Color32::from_rgb(0x6d, 0xb3, 0xf2);
pub const WARN: Color32 = Color32::from_rgb(0xe8, 0xa3, 0x3d);
pub const ERR: Color32 = Color32::from_rgb(0xe8, 0x6a, 0x5b);
pub const OK: Color32 = Color32::from_rgb(0x5e, 0xc9, 0x8a);
#[cfg(test)]
pub const JP_TEXT: Color32 = Color32::from_rgb(0x9f, 0xc7, 0xff);
pub const BORDER_LIGHT: Color32 = Color32::from_rgb(0x3a, 0x41, 0x50);
/// Outline of an idle control (text field, drop-down, number box, checkbox, button):
/// visible on every panel colour so it reads as "you can click or type here".
pub const CONTROL_EDGE: Color32 = Color32::from_rgb(0x30, 0x37, 0x47);
/// Outline of a control under the mouse.
pub const CONTROL_EDGE_HOVER: Color32 = Color32::from_rgb(0x4a, 0x53, 0x67);
pub const COL_COMMENT: Color32 = Color32::from_rgb(0x6f, 0x7f, 0x95);
pub const COL_KEYWORD: Color32 = Color32::from_rgb(0xc7, 0x92, 0xea);
pub const COL_TYPE: Color32 = Color32::from_rgb(0xff, 0xcb, 0x6b);
pub const COL_STRING: Color32 = Color32::from_rgb(0xc3, 0xe8, 0x8d);
pub const COL_NUMBER: Color32 = Color32::from_rgb(0xf7, 0x8c, 0x6c);
pub const COL_ADDR: Color32 = Color32::from_rgb(0xe8, 0xb8, 0x4b);
pub const COL_PUNCT: Color32 = Color32::from_rgb(0x88, 0x92, 0xa6);
pub const MONO: Color32 = Color32::from_rgb(0xc9, 0xd3, 0xe0);
// code views (see ui/syntax.rs): calls, definitions, fields, globals, operators, preprocessor
pub const COL_FUNC: Color32 = Color32::from_rgb(0x82, 0xaa, 0xff);
pub const COL_DEF: Color32 = Color32::from_rgb(0x5f, 0xd7, 0xff);
pub const COL_FIELD: Color32 = Color32::from_rgb(0xf0, 0x71, 0x78);
pub const COL_GLOBAL: Color32 = Color32::from_rgb(0xdd, 0xb6, 0xf2);
pub const COL_OPERATOR: Color32 = Color32::from_rgb(0x89, 0xdd, 0xff);
pub const COL_PREPROC: Color32 = Color32::from_rgb(0xc3, 0x9a, 0xc9);
// code view backgrounds: find matches, occurrences of the word under the caret, current line
pub const CODE_FIND: Color32 = Color32::from_rgba_premultiplied(0x5a, 0x48, 0x10, 0xa0);
pub const CODE_FIND_CURRENT: Color32 = Color32::from_rgba_premultiplied(0x8a, 0x6d, 0x18, 0xd0);
pub const CODE_OCCURRENCE: Color32 = Color32::from_rgba_premultiplied(0x2c, 0x3c, 0x58, 0xc0);
pub const CODE_LINE: Color32 = Color32::from_rgba_premultiplied(0x1c, 0x21, 0x2b, 0xff);
pub const CODE_BRACKET: Color32 = Color32::from_rgba_premultiplied(0x2e, 0x50, 0x48, 0xd0);

// ---------------------------------------------------------------------------
// filled controls: readable text on light / saturated backgrounds
// ---------------------------------------------------------------------------

/// Ink for light fills. `#111` (not pure black) keeps the look softer while
/// still clearing WCAG AA on every fill in this palette (amber is ~10:1).
pub const ON_LIGHT: Color32 = Color32::from_rgb(0x11, 0x11, 0x11);
/// Ink for dark fills.
pub const ON_DARK: Color32 = Color32::WHITE;

/// WCAG 2.x relative luminance of an opaque colour (0.0 black .. 1.0 white).
pub fn relative_luminance(color: Color32) -> f32 {
    fn linear(channel: u8) -> f32 {
        let v = channel as f32 / 255.0;
        if v <= 0.039_28 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

/// WCAG contrast ratio between two opaque colours: 1.0 (identical) .. 21.0
/// (black on white). AA body text needs >= 4.5:1.
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Text colour for a filled surface: dark ink on light fills, white on dark
/// ones, whichever actually measures better contrast.
///
/// This exists because `egui::Button::fill` keeps the fill in *every* state
/// (inactive, hovered, pressed), so the default light label can land on amber
/// and drop to ~1.8:1. Deriving the ink from the fill keeps hover and pressed
/// readable too. The theme has no light mode (`apply` uses `Visuals::dark`),
/// but the rule only depends on the fill, so it would hold there as well.
pub fn text_on(fill: Color32) -> Color32 {
    if contrast_ratio(ON_LIGHT, fill) >= contrast_ratio(ON_DARK, fill) {
        ON_LIGHT
    } else {
        ON_DARK
    }
}

/// A filled (saturated) button whose label stays readable in every state.
///
/// Use this instead of `Button::new(..).fill(..)` for `ACCENT`, `WARN`, `OK`,
/// `INFO` and any other light fill. Hover/pressed feedback is the theme's
/// border stroke plus the pointing-hand cursor, because the fill itself is
/// pinned; the label colour is pinned too, so contrast cannot regress.
pub fn filled_button(text: impl Into<String>, fill: Color32) -> egui::Button<'static> {
    let label = egui::RichText::new(text.into())
        .color(text_on(fill))
        .strong();
    egui::Button::new(label)
        .fill(fill)
        .stroke(egui::Stroke::NONE)
        .corner_radius(4.0)
        .min_size(egui::vec2(0.0, 26.0))
}

/// The Save button of a data page: amber with the number of changed cells when there is
/// something to save, a quiet green "Saved" when everything is written.
pub fn save_button(dirty: usize, saving: bool) -> egui::Button<'static> {
    if saving {
        egui::Button::new(egui::RichText::new("Saving\u{2026}").color(TEXT_DIM)).frame(false)
    } else if dirty > 0 {
        filled_button(format!("Save to mod ({dirty})"), ACCENT)
    } else {
        egui::Button::new(egui::RichText::new("\u{2713} Saved").color(OK)).frame(false)
    }
}

/// A remove / delete button: red text on a faint red wash, never a solid red block.
/// "+ New …" for the list header of a data page. Neutral: amber belongs to Save.
pub fn new_button(what: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(format!("+ New {what}")).size(12.5)).min_size(egui::vec2(0.0, 24.0))
}

pub fn danger_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.into()).color(Color32::from_rgb(0xf4, 0x86, 0x79)))
        .fill(Color32::from_rgba_unmultiplied(0xe8, 0x6a, 0x5b, 30))
        .stroke(egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(0xe8, 0x6a, 0x5b, 70)))
        .min_size(egui::vec2(0.0, 26.0))
}

pub fn dim_label(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(TEXT_DIM).size(12.0)
}

pub fn faint_label(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(TEXT_FAINT).size(11.0)
}

pub fn mono(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into())
        .monospace()
        .color(MONO)
        .size(12.0)
}

pub fn heading(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(TEXT).size(14.0).strong()
}

pub fn dock_title(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(TEXT).size(12.5).strong()
}

pub fn section_label(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(TEXT_FAINT).size(10.5).strong()
}

pub fn accent(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(ACCENT).strong()
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = BG_POPUP;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.faint_bg_color = BG_RAISED;
    visuals.window_stroke = egui::Stroke::new(1.0, BORDER_LIGHT);
    visuals.window_corner_radius = egui::CornerRadius::same(8);
    visuals.menu_corner_radius = egui::CornerRadius::same(8);

    // Soft Minimal global widget visuals: quiet borderless fills, 7px corners, zero hover jiggle.
    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, BORDER);
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT_DIM);
    visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::same(6);
    visuals.widgets.noninteractive.expansion = 0.0;

    visuals.widgets.inactive.bg_fill = BG_SOFT;
    visuals.widgets.inactive.weak_bg_fill = BG_SOFT;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, CONTROL_EDGE);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.5, TEXT);
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(7);
    visuals.widgets.inactive.expansion = 0.0;

    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, CONTROL_EDGE_HOVER);
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.5, TEXT);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(7);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = BG_SELECT;
    visuals.widgets.active.weak_bg_fill = BG_SELECT;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, ACCENT);
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.5, TEXT);
    visuals.widgets.active.corner_radius = egui::CornerRadius::same(7);
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = BG_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_HOVER;
    visuals.widgets.open.bg_stroke = egui::Stroke::new(1.0, BORDER_LIGHT);
    visuals.widgets.open.fg_stroke = egui::Stroke::new(1.0, TEXT);
    visuals.widgets.open.corner_radius = egui::CornerRadius::same(7);
    visuals.widgets.open.expansion = 0.0;

    visuals.selection.bg_fill = BG_SELECT;
    visuals.selection.stroke = egui::Stroke::new(1.0, ACCENT);
    visuals.hyperlink_color = ACCENT;
    // sliders show how far along they are, with a round thumb like every other tool
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = egui::style::HandleShape::Circle;
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(135),
    };
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style_of(ctx.theme())).clone();
    style.spacing.item_spacing = egui::vec2(6.0, 5.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size = egui::vec2(36.0, 24.0);
    style.spacing.combo_height = 280.0;
    style.spacing.scroll.bar_width = 9.0;
    // 16 px checkbox / radio box with a 9 px tick: readable at a glance, still compact
    style.spacing.icon_width = 16.0;
    style.spacing.icon_width_inner = 9.0;
    style.spacing.icon_spacing = 6.0;
    // Lists are click targets, not text-selection surfaces. Code/dialogue views
    // opt back into selection in `ui::text_view`.
    style.interaction.selectable_labels = false;
    style.text_styles = [
        (TextStyle::Heading, FontId::new(15.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(12.5, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(12.5, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace)),
    ]
    .into();
    ctx.set_style_of(ctx.theme(), style);
}

/// Install crisp native Windows UI fonts (Segoe UI + Cascadia Mono/Consolas) as
/// primary faces, with a Japanese-capable system font appended as fallback.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    // Primary proportional UI font
    for (name, path) in [
        ("segoe_ui", r"C:\Windows\Fonts\segoeui.ttf"),
        ("arial", r"C:\Windows\Fonts\arial.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(name.to_string(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, name.to_string());
            break;
        }
    }

    // Primary monospace font
    for (name, path) in [
        ("cascadia_mono", r"C:\Windows\Fonts\CascadiaMono.ttf"),
        ("consolas", r"C:\Windows\Fonts\consola.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(name.to_string(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, name.to_string());
            break;
        }
    }

    // Japanese fallback appended to both families
    let jp_candidates = [
        ("meiryo", r"C:\Windows\Fonts\meiryo.ttc"),
        ("yugothic", r"C:\Windows\Fonts\YuGothM.ttc"),
        ("msgothic", r"C:\Windows\Fonts\msgothic.ttc"),
        ("msmincho", r"C:\Windows\Fonts\msmincho.ttc"),
        ("noto", r"C:\Windows\Fonts\NotoSansJP-VF.ttf"),
    ];
    for (name, path) in jp_candidates {
        let Ok(bytes) = std::fs::read(path) else { continue };
        fonts
            .font_data
            .insert(name.to_string(), Arc::new(FontData::from_owned(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push(name.to_string());
        }
        break;
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod contrast_tests {
    use super::*;

    /// Every colour in this module that is used as a filled background behind
    /// text (button fills, badges, chips, selected rows). `text_on` must give
    /// each of them an AA-readable label.
    const FILLS: &[(&str, Color32)] = &[
        ("ACCENT", ACCENT),
        ("ACCENT_DIM", ACCENT_DIM),
        ("INFO", INFO),
        ("WARN", WARN),
        ("ERR", ERR),
        ("OK", OK),
        ("JP_TEXT", JP_TEXT),
        ("BG_SELECT", BG_SELECT),
        ("BG_HOVER", BG_HOVER),
        ("BG_RAISED", BG_RAISED),
        ("BG_PANEL", BG_PANEL),
        ("BG_INPUT", BG_INPUT),
        ("BORDER_LIGHT", BORDER_LIGHT),
        ("COL_STRING", COL_STRING),
        ("COL_KEYWORD", COL_KEYWORD),
        ("COL_TYPE", COL_TYPE),
        ("COL_NUMBER", COL_NUMBER),
        ("COL_ADDR", COL_ADDR),
        ("TEXT_DIM", TEXT_DIM),
        ("TEXT_FAINT", TEXT_FAINT),
    ];

    #[test]
    fn every_fill_gets_aa_readable_text() {
        for (name, fill) in FILLS {
            let ink = text_on(*fill);
            let ratio = contrast_ratio(ink, *fill);
            assert!(
                ratio >= 4.5,
                "{name} ({fill:?}) picks ink {ink:?} at only {ratio:.2}:1 (WCAG AA needs 4.5:1)"
            );
        }
    }

    #[test]
    fn light_fills_use_dark_ink() {
        assert_eq!(text_on(ACCENT), ON_LIGHT);
        assert_eq!(text_on(WARN), ON_LIGHT);
        assert_eq!(text_on(OK), ON_LIGHT);
        assert_eq!(text_on(INFO), ON_LIGHT);
        assert_eq!(text_on(ERR), ON_LIGHT);
        assert_eq!(text_on(COL_STRING), ON_LIGHT);
    }

    #[test]
    fn dark_fills_use_white_ink() {
        assert_eq!(text_on(BG), ON_DARK);
        assert_eq!(text_on(BG_PANEL), ON_DARK);
        assert_eq!(text_on(BG_INPUT), ON_DARK);
        assert_eq!(text_on(BG_SELECT), ON_DARK);
        assert_eq!(text_on(ACCENT_DIM), ON_DARK);
    }

    /// Sanity-check the formula itself so a typo in the constants cannot make
    /// the AA assertions above pass trivially.
    #[test]
    fn luminance_and_ratio_match_known_values() {
        assert!(relative_luminance(Color32::BLACK).abs() < 1e-6);
        assert!((relative_luminance(Color32::WHITE) - 1.0).abs() < 1e-6);
        assert!((contrast_ratio(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(ACCENT, ACCENT) - 1.0).abs() < 1e-6);
        // White on the amber Play button was the reported bug: ~1.8:1.
        assert!(contrast_ratio(Color32::WHITE, ACCENT) < 2.0);
    }

    /// The two normal-text pairs that are not fills still need AA.
    #[test]
    fn body_and_accent_text_read_against_the_panels() {
        assert!(contrast_ratio(TEXT, BG_PANEL) >= 4.5);
        assert!(contrast_ratio(TEXT_DIM, BG_PANEL) >= 4.5);
        assert!(contrast_ratio(ACCENT, BG_PANEL) >= 4.5);
        assert!(contrast_ratio(TEXT, BG_SELECT) >= 4.5);
        assert!(contrast_ratio(ACCENT, BG_SELECT) >= 4.5);
    }
}
