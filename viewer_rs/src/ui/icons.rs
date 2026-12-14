//! Crisp vector icons and compact toolbar widgets painted directly with
//! `egui::Painter` so they stay razor-sharp at every UI scale and never fall
//! back to missing-glyph tofu boxes.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Select,
    Move,
    Rotate,
    Scale,
    Snap,
    Focus,
    Add,
    Duplicate,
    Delete,
    Undo,
    Redo,
    History,
    Save,
    Eye,
    More,
    Brush,
    Eraser,
    Eyedropper,
    Marquee,
    Grid,
    Play,
    Pause,
    Stop,
    SkipBack,
    SkipForward,
    Wireframe,
    Axes,
    External,
    Copy,
    AlignLeft,
    AlignCenterH,
    AlignRight,
    AlignTop,
    AlignCenterV,
    AlignBottom,
    TextAlignLeft,
    TextAlignCenter,
    TextAlignRight,
    FlipH,
    FlipV,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Close,
    Plus,
    Minus,
    RotateLeft,
    RotateRight,
    Bucket,
    RectFill,
    Layers,
    Ladder,
    Stairs,
    Rope,
    Ledge,
    Blocked,
    Light,
    /// project files (folder)
    Folder,
    /// scene tree (indented list)
    Tree,
    /// inspector (window with a right-hand properties column)
    Inspector,
    /// fold a panel into the left edge («)
    CollapseLeft,
    /// fold a panel into the right edge (»)
    CollapseRight,
    /// magnifying glass (find / search)
    Search,
}

/// Paint a 16×16-normalized vector glyph centered inside `rect`.
pub fn paint(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let p = |x: f32, y: f32| Pos2::new(c.x + (x - 0.5) * s, c.y + (y - 0.5) * s);
    let sw = (s / 11.0).clamp(1.2, 2.0);
    let stroke = Stroke::new(sw, color);
    let thin = Stroke::new((sw * 0.8).max(1.0), color);

    match icon {
        Icon::Select => {
            // Classic pointer arrow
            let pts = vec![
                p(0.24, 0.14),
                p(0.24, 0.80),
                p(0.42, 0.63),
                p(0.56, 0.86),
                p(0.66, 0.80),
                p(0.52, 0.57),
                p(0.76, 0.57),
            ];
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Move => {
            // 4-way arrows
            painter.line_segment([p(0.50, 0.14), p(0.50, 0.86)], stroke);
            painter.line_segment([p(0.14, 0.50), p(0.86, 0.50)], stroke);
            // Arrowheads
            painter.line_segment([p(0.37, 0.27), p(0.50, 0.14)], stroke);
            painter.line_segment([p(0.63, 0.27), p(0.50, 0.14)], stroke);
            painter.line_segment([p(0.37, 0.73), p(0.50, 0.86)], stroke);
            painter.line_segment([p(0.63, 0.73), p(0.50, 0.86)], stroke);
            painter.line_segment([p(0.27, 0.37), p(0.14, 0.50)], stroke);
            painter.line_segment([p(0.27, 0.63), p(0.14, 0.50)], stroke);
            painter.line_segment([p(0.73, 0.37), p(0.86, 0.50)], stroke);
            painter.line_segment([p(0.73, 0.63), p(0.86, 0.50)], stroke);
        }
        Icon::Rotate => {
            // 270° circular arc + arrowhead
            let r = s * 0.33;
            let n = 18;
            let start = -0.35 * std::f32::consts::PI;
            let end = 1.25 * std::f32::consts::PI;
            let pts: Vec<Pos2> = (0..=n)
                .map(|i| {
                    let a = start + (end - start) * (i as f32 / n as f32);
                    Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r)
                })
                .collect();
            painter.add(egui::Shape::line(pts, stroke));
            let tip = Pos2::new(c.x + start.cos() * r, c.y + start.sin() * r);
            painter.line_segment([tip, tip + Vec2::new(-s * 0.18, -s * 0.03)], stroke);
            painter.line_segment([tip, tip + Vec2::new(s * 0.02, -s * 0.19)], stroke);
        }
        Icon::Scale => {
            // Bounding box + diagonal expand arrow
            let box_r = Rect::from_min_max(p(0.18, 0.42), p(0.58, 0.82));
            painter.rect_stroke(box_r, 1.0, thin, egui::StrokeKind::Middle);
            painter.line_segment([p(0.46, 0.54), p(0.84, 0.16)], stroke);
            painter.line_segment([p(0.62, 0.16), p(0.84, 0.16)], stroke);
            painter.line_segment([p(0.84, 0.38), p(0.84, 0.16)], stroke);
        }
        Icon::Snap => {
            // U-shaped magnet
            let n = 10;
            let r = s * 0.26;
            let mut pts = vec![p(0.24, 0.22), p(0.24, 0.54)];
            for i in 0..=n {
                let a = std::f32::consts::PI - std::f32::consts::PI * (i as f32 / n as f32);
                pts.push(Pos2::new(c.x + a.cos() * r, c.y + 0.04 * s + a.sin() * r));
            }
            pts.push(p(0.76, 0.22));
            painter.add(egui::Shape::line(pts, stroke));
            // Magnet tips
            painter.line_segment([p(0.19, 0.34), p(0.29, 0.34)], stroke);
            painter.line_segment([p(0.71, 0.34), p(0.81, 0.34)], stroke);
        }
        Icon::Focus => {
            // Camera frame corners + center dot
            let corner = 0.20;
            // TL
            painter.line_segment([p(0.16, 0.16 + corner), p(0.16, 0.16)], stroke);
            painter.line_segment([p(0.16, 0.16), p(0.16 + corner, 0.16)], stroke);
            // TR
            painter.line_segment([p(0.84 - corner, 0.16), p(0.84, 0.16)], stroke);
            painter.line_segment([p(0.84, 0.16), p(0.84, 0.16 + corner)], stroke);
            // BL
            painter.line_segment([p(0.16, 0.84 - corner), p(0.16, 0.84)], stroke);
            painter.line_segment([p(0.16, 0.84), p(0.16 + corner, 0.84)], stroke);
            // BR
            painter.line_segment([p(0.84 - corner, 0.84), p(0.84, 0.84)], stroke);
            painter.line_segment([p(0.84, 0.84 - corner), p(0.84, 0.84)], stroke);
            painter.circle_filled(c, s * 0.11, color);
        }
        Icon::Add => {
            painter.line_segment([p(0.50, 0.18), p(0.50, 0.82)], stroke);
            painter.line_segment([p(0.18, 0.50), p(0.82, 0.50)], stroke);
        }
        Icon::Duplicate => {
            // Back square (top-left) + front square (bottom-right)
            painter.line_segment([p(0.18, 0.62), p(0.18, 0.18)], thin);
            painter.line_segment([p(0.18, 0.18), p(0.62, 0.18)], thin);
            let front = Rect::from_min_max(p(0.36, 0.36), p(0.84, 0.84));
            painter.rect_stroke(front, 1.0, stroke, egui::StrokeKind::Middle);
        }
        Icon::Delete => {
            // Trash lid + body
            painter.line_segment([p(0.20, 0.28), p(0.80, 0.28)], stroke);
            painter.line_segment([p(0.38, 0.18), p(0.62, 0.18)], stroke);
            let body = Rect::from_min_max(p(0.28, 0.32), p(0.72, 0.84));
            painter.rect_stroke(body, 1.0, thin, egui::StrokeKind::Middle);
            painter.line_segment([p(0.43, 0.44), p(0.43, 0.72)], thin);
            painter.line_segment([p(0.57, 0.44), p(0.57, 0.72)], thin);
        }
        Icon::Undo => {
            // Curved arrow pointing left
            let pts = vec![p(0.22, 0.40), p(0.60, 0.40), p(0.76, 0.48), p(0.80, 0.62), p(0.72, 0.76), p(0.56, 0.80)];
            painter.add(egui::Shape::line(pts, stroke));
            painter.line_segment([p(0.22, 0.40), p(0.40, 0.23)], stroke);
            painter.line_segment([p(0.22, 0.40), p(0.40, 0.57)], stroke);
        }
        Icon::Redo => {
            // Curved arrow pointing right
            let pts = vec![p(0.78, 0.40), p(0.40, 0.40), p(0.24, 0.48), p(0.20, 0.62), p(0.28, 0.76), p(0.44, 0.80)];
            painter.add(egui::Shape::line(pts, stroke));
            painter.line_segment([p(0.78, 0.40), p(0.60, 0.23)], stroke);
            painter.line_segment([p(0.78, 0.40), p(0.60, 0.57)], stroke);
        }
        Icon::History => {
            painter.circle_stroke(c, s * 0.34, thin);
            painter.line_segment([c, p(0.50, 0.28)], stroke);
            painter.line_segment([c, p(0.68, 0.56)], stroke);
        }
        Icon::Save => {
            // Floppy disk
            let outer = Rect::from_min_max(p(0.18, 0.18), p(0.82, 0.82));
            painter.rect_stroke(outer, 1.5, thin, egui::StrokeKind::Middle);
            let top = Rect::from_min_max(p(0.32, 0.18), p(0.64, 0.42));
            painter.rect_stroke(top, 0.0, thin, egui::StrokeKind::Middle);
            let bottom = Rect::from_min_max(p(0.30, 0.56), p(0.70, 0.82));
            painter.rect_stroke(bottom, 0.0, thin, egui::StrokeKind::Middle);
        }
        Icon::Eye => {
            // Almond eye + pupil
            let top = vec![p(0.12, 0.50), p(0.32, 0.28), p(0.50, 0.24), p(0.68, 0.28), p(0.88, 0.50)];
            let bot = vec![p(0.12, 0.50), p(0.32, 0.72), p(0.50, 0.76), p(0.68, 0.72), p(0.88, 0.50)];
            painter.add(egui::Shape::line(top, thin));
            painter.add(egui::Shape::line(bot, thin));
            painter.circle_filled(c, s * 0.14, color);
        }
        Icon::More => {
            let r = s * 0.09;
            painter.circle_filled(p(0.22, 0.50), r, color);
            painter.circle_filled(p(0.50, 0.50), r, color);
            painter.circle_filled(p(0.78, 0.50), r, color);
        }
        Icon::Brush => {
            // Angled paintbrush handle + bristle tip
            painter.line_segment([p(0.82, 0.18), p(0.42, 0.58)], Stroke::new(sw * 1.4, color));
            let tip = vec![p(0.42, 0.58), p(0.30, 0.62), p(0.18, 0.82), p(0.38, 0.72)];
            painter.add(egui::Shape::convex_polygon(tip, color, Stroke::NONE));
        }
        Icon::Eraser => {
            // Angled eraser block + baseline
            let body = vec![p(0.52, 0.20), p(0.82, 0.50), p(0.48, 0.82), p(0.18, 0.52)];
            painter.add(egui::Shape::closed_line(body, stroke));
            painter.line_segment([p(0.36, 0.36), p(0.66, 0.66)], thin);
            painter.line_segment([p(0.46, 0.82), p(0.84, 0.82)], thin);
        }
        Icon::Eyedropper => {
            // Pipette body + collar + tip
            painter.line_segment([p(0.78, 0.22), p(0.34, 0.66)], Stroke::new(sw * 1.3, color));
            painter.line_segment([p(0.52, 0.26), p(0.74, 0.48)], stroke);
            painter.line_segment([p(0.34, 0.66), p(0.18, 0.82)], stroke);
            painter.circle_filled(p(0.78, 0.22), s * 0.10, color);
        }
        Icon::Marquee => {
            // Dashed selection rectangle
            for (a, b) in [
                (p(0.18, 0.18), p(0.40, 0.18)),
                (p(0.60, 0.18), p(0.82, 0.18)),
                (p(0.18, 0.82), p(0.40, 0.82)),
                (p(0.60, 0.82), p(0.82, 0.82)),
                (p(0.18, 0.18), p(0.18, 0.40)),
                (p(0.18, 0.60), p(0.18, 0.82)),
                (p(0.82, 0.18), p(0.82, 0.40)),
                (p(0.82, 0.60), p(0.82, 0.82)),
            ] {
                painter.line_segment([a, b], stroke);
            }
        }
        Icon::Grid => {
            for t in [0.22, 0.50, 0.78] {
                painter.line_segment([p(t, 0.16), p(t, 0.84)], thin);
                painter.line_segment([p(0.16, t), p(0.84, t)], thin);
            }
        }
        Icon::Play => {
            let tri = vec![p(0.26, 0.16), p(0.82, 0.50), p(0.26, 0.84)];
            painter.add(egui::Shape::convex_polygon(tri, color, Stroke::NONE));
        }
        Icon::Pause => {
            let left = Rect::from_min_max(p(0.24, 0.18), p(0.42, 0.82));
            let right = Rect::from_min_max(p(0.58, 0.18), p(0.76, 0.82));
            painter.rect_filled(left, 1.0, color);
            painter.rect_filled(right, 1.0, color);
        }
        Icon::Stop => {
            let sq = Rect::from_min_max(p(0.24, 0.24), p(0.76, 0.76));
            painter.rect_filled(sq, 1.5, color);
        }
        Icon::SkipBack => {
            // Vertical bar on left + left-pointing triangle
            let bar = Rect::from_min_max(p(0.18, 0.20), p(0.30, 0.80));
            painter.rect_filled(bar, 1.0, color);
            let tri = vec![p(0.80, 0.18), p(0.80, 0.82), p(0.34, 0.50)];
            painter.add(egui::Shape::convex_polygon(tri, color, Stroke::NONE));
        }
        Icon::SkipForward => {
            // Right-pointing triangle + vertical bar on right
            let tri = vec![p(0.20, 0.18), p(0.66, 0.50), p(0.20, 0.82)];
            painter.add(egui::Shape::convex_polygon(tri, color, Stroke::NONE));
            let bar = Rect::from_min_max(p(0.70, 0.20), p(0.82, 0.80));
            painter.rect_filled(bar, 1.0, color);
        }
        Icon::Wireframe => {
            // Wireframe diamond with internal cross-struts
            let pts = vec![p(0.50, 0.14), p(0.86, 0.50), p(0.50, 0.86), p(0.14, 0.50)];
            painter.add(egui::Shape::closed_line(pts, stroke));
            painter.line_segment([p(0.50, 0.14), p(0.50, 0.86)], thin);
            painter.line_segment([p(0.14, 0.50), p(0.86, 0.50)], thin);
        }
        Icon::Axes => {
            // 3-axis gizmo: Y up, Z down-left, X down-right
            let origin = p(0.46, 0.56);
            painter.line_segment([origin, p(0.46, 0.14)], stroke);
            painter.line_segment([origin, p(0.86, 0.66)], stroke);
            painter.line_segment([origin, p(0.16, 0.82)], stroke);
            painter.circle_filled(origin, s * 0.08, color);
            painter.circle_filled(p(0.46, 0.14), s * 0.07, color);
            painter.circle_filled(p(0.86, 0.66), s * 0.07, color);
            painter.circle_filled(p(0.16, 0.82), s * 0.07, color);
        }
        Icon::External => {
            // Open-in-external box + top-right diagonal arrow
            painter.line_segment([p(0.52, 0.22), p(0.18, 0.22)], thin);
            painter.line_segment([p(0.18, 0.22), p(0.18, 0.82)], thin);
            painter.line_segment([p(0.18, 0.82), p(0.78, 0.82)], thin);
            painter.line_segment([p(0.78, 0.82), p(0.78, 0.48)], thin);
            painter.line_segment([p(0.44, 0.56), p(0.84, 0.16)], stroke);
            painter.line_segment([p(0.58, 0.16), p(0.84, 0.16)], stroke);
            painter.line_segment([p(0.84, 0.42), p(0.84, 0.16)], stroke);
        }
        Icon::Copy => {
            // Overlapping document sheets
            painter.line_segment([p(0.18, 0.66), p(0.18, 0.18)], thin);
            painter.line_segment([p(0.18, 0.18), p(0.64, 0.18)], thin);
            let front = Rect::from_min_max(p(0.36, 0.34), p(0.82, 0.84));
            painter.rect_stroke(front, 1.0, stroke, egui::StrokeKind::Middle);
            painter.line_segment([p(0.46, 0.50), p(0.72, 0.50)], thin);
            painter.line_segment([p(0.46, 0.64), p(0.72, 0.64)], thin);
        }
        Icon::AlignLeft => {
            painter.line_segment([p(0.18, 0.14), p(0.18, 0.86)], stroke);
            painter.rect_filled(Rect::from_min_max(p(0.28, 0.24), p(0.84, 0.44)), 1.0, color);
            painter.rect_filled(Rect::from_min_max(p(0.28, 0.56), p(0.64, 0.76)), 1.0, color);
        }
        Icon::AlignCenterH => {
            painter.line_segment([p(0.50, 0.14), p(0.50, 0.86)], thin);
            painter.rect_filled(Rect::from_min_max(p(0.18, 0.24), p(0.82, 0.44)), 1.0, color);
            painter.rect_filled(Rect::from_min_max(p(0.30, 0.56), p(0.70, 0.76)), 1.0, color);
        }
        Icon::AlignRight => {
            painter.line_segment([p(0.82, 0.14), p(0.82, 0.86)], stroke);
            painter.rect_filled(Rect::from_min_max(p(0.16, 0.24), p(0.72, 0.44)), 1.0, color);
            painter.rect_filled(Rect::from_min_max(p(0.36, 0.56), p(0.72, 0.76)), 1.0, color);
        }
        Icon::AlignTop => {
            painter.line_segment([p(0.14, 0.18), p(0.86, 0.18)], stroke);
            painter.rect_filled(Rect::from_min_max(p(0.24, 0.28), p(0.44, 0.84)), 1.0, color);
            painter.rect_filled(Rect::from_min_max(p(0.56, 0.28), p(0.76, 0.64)), 1.0, color);
        }
        Icon::AlignCenterV => {
            painter.line_segment([p(0.14, 0.50), p(0.86, 0.50)], thin);
            painter.rect_filled(Rect::from_min_max(p(0.24, 0.18), p(0.44, 0.82)), 1.0, color);
            painter.rect_filled(Rect::from_min_max(p(0.56, 0.30), p(0.76, 0.70)), 1.0, color);
        }
        Icon::AlignBottom => {
            painter.line_segment([p(0.14, 0.82), p(0.86, 0.82)], stroke);
            painter.rect_filled(Rect::from_min_max(p(0.24, 0.16), p(0.44, 0.72)), 1.0, color);
            painter.rect_filled(Rect::from_min_max(p(0.56, 0.36), p(0.76, 0.72)), 1.0, color);
        }
        Icon::TextAlignLeft => {
            for (y, right) in [(0.22, 0.84), (0.40, 0.64), (0.58, 0.78), (0.76, 0.54)] {
                painter.line_segment([p(0.16, y), p(right, y)], stroke);
            }
        }
        Icon::TextAlignCenter => {
            for (y, half) in [(0.22, 0.34), (0.40, 0.22), (0.58, 0.30), (0.76, 0.18)] {
                painter.line_segment([p(0.50 - half, y), p(0.50 + half, y)], stroke);
            }
        }
        Icon::TextAlignRight => {
            for (y, left) in [(0.22, 0.16), (0.40, 0.36), (0.58, 0.22), (0.76, 0.46)] {
                painter.line_segment([p(left, y), p(0.84, y)], stroke);
            }
        }
        Icon::FlipH => {
            painter.line_segment([p(0.50, 0.14), p(0.50, 0.86)], thin);
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.40, 0.22), p(0.40, 0.78), p(0.14, 0.50)],
                color,
                Stroke::NONE,
            ));
            painter.add(egui::Shape::closed_line(
                vec![p(0.60, 0.22), p(0.60, 0.78), p(0.86, 0.50)],
                thin,
            ));
        }
        Icon::FlipV => {
            painter.line_segment([p(0.14, 0.50), p(0.86, 0.50)], thin);
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.22, 0.40), p(0.78, 0.40), p(0.50, 0.14)],
                color,
                Stroke::NONE,
            ));
            painter.add(egui::Shape::closed_line(
                vec![p(0.22, 0.60), p(0.78, 0.60), p(0.50, 0.86)],
                thin,
            ));
        }
        Icon::ArrowLeft => {
            painter.line_segment([p(0.64, 0.22), p(0.36, 0.50)], stroke);
            painter.line_segment([p(0.36, 0.50), p(0.64, 0.78)], stroke);
        }
        Icon::ArrowRight => {
            painter.line_segment([p(0.36, 0.22), p(0.64, 0.50)], stroke);
            painter.line_segment([p(0.64, 0.50), p(0.36, 0.78)], stroke);
        }
        Icon::ArrowUp => {
            painter.line_segment([p(0.22, 0.64), p(0.50, 0.36)], stroke);
            painter.line_segment([p(0.50, 0.36), p(0.78, 0.64)], stroke);
        }
        Icon::ArrowDown => {
            painter.line_segment([p(0.22, 0.36), p(0.50, 0.64)], stroke);
            painter.line_segment([p(0.50, 0.64), p(0.78, 0.36)], stroke);
        }
        Icon::Close => {
            painter.line_segment([p(0.25, 0.25), p(0.75, 0.75)], stroke);
            painter.line_segment([p(0.75, 0.25), p(0.25, 0.75)], stroke);
        }
        Icon::RotateLeft | Icon::RotateRight => {
            // three-quarter arc with the arrowhead at its end (left: counter-clockwise)
            let left = matches!(icon, Icon::RotateLeft);
            let r = s * 0.30;
            let n = 16;
            let (a0, a1) = (-0.5 * std::f32::consts::PI, 1.0 * std::f32::consts::PI);
            let pt = |a: f32| {
                let x = a.cos() * r;
                Pos2::new(c.x + if left { -x } else { x }, c.y + 0.04 * s + a.sin() * r)
            };
            let pts: Vec<Pos2> = (0..=n).map(|i| pt(a0 + (a1 - a0) * (i as f32 / n as f32))).collect();
            painter.add(egui::Shape::line(pts, stroke));
            let tip = pt(a0);
            let dir = if left { 1.0 } else { -1.0 };
            painter.add(egui::Shape::convex_polygon(
                vec![tip + Vec2::new(dir * s * 0.17, 0.0), tip + Vec2::new(-dir * s * 0.02, -s * 0.13), tip + Vec2::new(-dir * s * 0.02, s * 0.13)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Bucket => {
            // tipped paint bucket with a drop
            let body = vec![p(0.20, 0.42), p(0.50, 0.14), p(0.80, 0.44), p(0.50, 0.74)];
            painter.add(egui::Shape::closed_line(body, stroke));
            painter.add(egui::Shape::convex_polygon(vec![p(0.20, 0.42), p(0.80, 0.44), p(0.50, 0.74)], color.gamma_multiply(0.55), Stroke::NONE));
            painter.line_segment([p(0.36, 0.28), p(0.26, 0.18)], thin);
            painter.circle_filled(p(0.84, 0.74), s * 0.08, color);
        }
        Icon::RectFill => {
            let r = Rect::from_min_max(p(0.18, 0.24), p(0.82, 0.76));
            painter.rect_filled(r.shrink(s * 0.1), 1.0, color.gamma_multiply(0.55));
            painter.rect_stroke(r, 1.0, stroke, egui::StrokeKind::Middle);
        }
        Icon::Layers => {
            let top = vec![p(0.50, 0.16), p(0.86, 0.36), p(0.50, 0.56), p(0.14, 0.36)];
            painter.add(egui::Shape::convex_polygon(top, color, Stroke::NONE));
            painter.add(egui::Shape::line(vec![p(0.14, 0.52), p(0.50, 0.72), p(0.86, 0.52)], thin));
            painter.add(egui::Shape::line(vec![p(0.14, 0.66), p(0.50, 0.86), p(0.86, 0.66)], thin));
        }
        Icon::CollapseLeft | Icon::CollapseRight => {
            let d = if icon == Icon::CollapseLeft { 1.0 } else { -1.0 };
            for x0 in [0.30, 0.56] {
                let x0 = if d > 0.0 { x0 } else { 1.0 - x0 };
                painter.add(egui::Shape::line(vec![p(x0 + 0.16 * d, 0.24), p(x0, 0.50), p(x0 + 0.16 * d, 0.76)], stroke));
            }
        }
        Icon::Folder => {
            let pts = vec![p(0.12, 0.26), p(0.40, 0.26), p(0.48, 0.36), p(0.88, 0.36), p(0.88, 0.80), p(0.12, 0.80), p(0.12, 0.26)];
            painter.add(egui::Shape::line(pts, stroke));
        }
        Icon::Tree => {
            painter.circle_filled(p(0.20, 0.24), s * 0.06, color);
            painter.line_segment([p(0.32, 0.24), p(0.86, 0.24)], stroke);
            painter.add(egui::Shape::line(vec![p(0.20, 0.32), p(0.20, 0.72), p(0.34, 0.72)], thin));
            painter.line_segment([p(0.20, 0.50), p(0.34, 0.50)], thin);
            painter.line_segment([p(0.42, 0.50), p(0.86, 0.50)], stroke);
            painter.line_segment([p(0.42, 0.72), p(0.86, 0.72)], stroke);
        }
        Icon::Inspector => {
            painter.rect_stroke(Rect::from_min_max(p(0.12, 0.18), p(0.88, 0.82)), 1.5, stroke, egui::StrokeKind::Middle);
            painter.rect_filled(Rect::from_min_max(p(0.58, 0.18), p(0.88, 0.82)), 0.0, color);
        }
        Icon::Plus => {
            painter.line_segment([p(0.50, 0.20), p(0.50, 0.80)], stroke);
            painter.line_segment([p(0.20, 0.50), p(0.80, 0.50)], stroke);
        }
        Icon::Minus => {
            painter.line_segment([p(0.20, 0.50), p(0.80, 0.50)], stroke);
        }
        Icon::Ladder => {
            // Two vertical rails + 4 rungs
            painter.line_segment([p(0.30, 0.14), p(0.30, 0.86)], stroke);
            painter.line_segment([p(0.70, 0.14), p(0.70, 0.86)], stroke);
            for y in [0.28, 0.44, 0.60, 0.76] {
                painter.line_segment([p(0.30, y), p(0.70, y)], thin);
            }
        }
        Icon::Stairs => {
            // Ascending 4-step staircase
            let pts = vec![
                p(0.16, 0.82),
                p(0.16, 0.64),
                p(0.34, 0.64),
                p(0.34, 0.48),
                p(0.52, 0.48),
                p(0.52, 0.32),
                p(0.70, 0.32),
                p(0.70, 0.18),
                p(0.84, 0.18),
            ];
            painter.add(egui::Shape::line(pts, stroke));
            painter.line_segment([p(0.16, 0.82), p(0.84, 0.82)], thin);
        }
        Icon::Rope => {
            // Diagonal braided rope with cross-twist ticks
            painter.line_segment([p(0.20, 0.80), p(0.80, 0.20)], Stroke::new(sw * 1.25, color));
            for t in [0.22, 0.40, 0.58, 0.76] {
                let cx = 0.20 + 0.60 * t;
                let cy = 0.80 - 0.60 * t;
                painter.line_segment([p(cx - 0.08, cy - 0.02), p(cx + 0.08, cy + 0.02)], thin);
            }
        }
        Icon::Ledge => {
            // Platform edge + curved jump-down arrow
            painter.line_segment([p(0.14, 0.30), p(0.50, 0.30)], stroke);
            painter.line_segment([p(0.50, 0.30), p(0.50, 0.44)], thin);
            let arc = vec![p(0.46, 0.26), p(0.66, 0.30), p(0.74, 0.46), p(0.74, 0.78)];
            painter.add(egui::Shape::line(arc, stroke));
            painter.line_segment([p(0.60, 0.66), p(0.74, 0.80)], stroke);
            painter.line_segment([p(0.86, 0.66), p(0.74, 0.80)], stroke);
        }
        Icon::Blocked => {
            // Circle with diagonal slash
            painter.circle_stroke(c, s * 0.34, stroke);
            painter.line_segment([p(0.26, 0.26), p(0.74, 0.74)], stroke);
        }
        Icon::Light => {
            // Crisp sun / glow with 8 rays
            painter.circle_stroke(c, s * 0.20, stroke);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let (dx, dy) = (a.cos(), a.sin());
                let p0 = Pos2::new(c.x + dx * s * 0.29, c.y + dy * s * 0.29);
                let p1 = Pos2::new(c.x + dx * s * 0.43, c.y + dy * s * 0.43);
                painter.line_segment([p0, p1], thin);
            }
        }
        Icon::Search => {
            // Crisp magnifying glass
            let lens = p(0.43, 0.43);
            painter.circle_stroke(lens, s * 0.27, stroke);
            painter.line_segment([p(0.62, 0.62), p(0.84, 0.84)], Stroke::new(sw * 1.15, color));
        }
    }
}

/// Compact 20×20 vector icon button (always centered, never relies on fallback font glyphs).
pub fn small_icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    icon_button_sized(ui, icon, egui::vec2(20.0, 20.0), false, enabled, None, tooltip)
}

/// Button with a crisp vector icon painted alongside text (leading or trailing),
/// mathematically centered inside the button rect so it never overflows or misaligns.
pub fn icon_text_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    trailing: bool,
    filled: Option<Color32>,
    enabled: bool,
    small: bool,
) -> egui::Response {
    let font_size = if small { 12.0 } else { 13.0 };
    let height = if small { 20.0 } else { 24.0 };
    let icon_px = if small { 11.0 } else { 12.0 };
    let pad_x = if small { 7.0 } else { 10.0 };
    let gap = 5.0;

    let ink = if filled.is_some() {
        if enabled { theme::ON_LIGHT } else { theme::ON_LIGHT.gamma_multiply(0.55) }
    } else if !enabled {
        theme::TEXT_FAINT
    } else {
        theme::TEXT
    };
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(font_size),
        ink,
    );
    let width = pad_x * 2.0 + icon_px + gap + galley.size().x;
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), sense);
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        let rounding = if filled.is_some() { 4.0 } else { 7.0 };
        let fill = match filled {
            Some(base) => {
                if !enabled {
                    base.gamma_multiply(0.45)
                } else if response.is_pointer_button_down_on() {
                    base.gamma_multiply(0.88)
                } else if response.hovered() {
                    base.gamma_multiply(1.06)
                } else {
                    base
                }
            }
            None => {
                if !enabled {
                    theme::BG_SOFT.gamma_multiply(0.55)
                } else if response.is_pointer_button_down_on() {
                    theme::BG_SELECT
                } else if response.hovered() {
                    theme::BG_HOVER
                } else {
                    theme::BG_SOFT
                }
            }
        };
        ui.painter().rect_filled(rect, rounding, fill);
        let cy = rect.center().y;
        let (icon_cx, text_x) = if trailing {
            let tx = rect.left() + pad_x;
            let icx = tx + galley.size().x + gap + icon_px * 0.5;
            (icx, tx)
        } else {
            let icx = rect.left() + pad_x + icon_px * 0.5;
            let tx = rect.left() + pad_x + icon_px + gap;
            (icx, tx)
        };
        let icon_rect = Rect::from_center_size(Pos2::new(icon_cx, cy), Vec2::splat(icon_px));
        paint(ui.painter(), icon_rect, icon, ink);
        ui.painter().galley(Pos2::new(text_x, cy - galley.size().y * 0.5), galley, ink);
    }
    response
}

/// Compact square icon button (26×24 by default) with clear active/hover/disabled states.
pub fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    active: bool,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    icon_button_sized(ui, icon, egui::vec2(26.0, 24.0), active, enabled, None, tooltip)
}

/// Icon button with an optional status dot (e.g. unsaved indicator on Save).
pub fn icon_button_dot(
    ui: &mut egui::Ui,
    icon: Icon,
    active: bool,
    enabled: bool,
    dot: Option<Color32>,
    tooltip: &str,
) -> egui::Response {
    icon_button_sized(ui, icon, egui::vec2(26.0, 24.0), active, enabled, dot, tooltip)
}

pub fn icon_button_sized(
    ui: &mut egui::Ui,
    icon: Icon,
    size: Vec2,
    active: bool,
    enabled: bool,
    dot: Option<Color32>,
    tooltip: &str,
) -> egui::Response {
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        let fill = if active {
            theme::BG_HOVER
        } else if enabled && response.is_pointer_button_down_on() {
            theme::BG_SELECT
        } else if enabled && response.hovered() {
            theme::BG_HOVER
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, 6.0, fill);
        }
        let ink = if active {
            theme::ACCENT
        } else if !enabled {
            theme::TEXT_FAINT
        } else if response.hovered() {
            theme::TEXT
        } else {
            theme::TEXT_DIM
        };
        let icon_px = (size.x.min(size.y) - 6.0).clamp(10.0, 15.0);
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_px));
        paint(ui.painter(), icon_rect, icon, ink);
        if let Some(dot_color) = dot {
            ui.painter().circle_filled(rect.right_top() + egui::vec2(-4.5, 4.5), 2.8, dot_color);
        }
    }
    if enabled {
        response.on_hover_text(tooltip)
    } else {
        response.on_disabled_hover_text(tooltip).on_hover_text(tooltip)
    }
}

/// Subtle vertical hairline divider for toolbars.
pub fn vsep(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(7.0, 18.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let x = rect.center().x;
        ui.painter().line_segment(
            [Pos2::new(x, rect.top() + 2.0), Pos2::new(x, rect.bottom() - 2.0)],
            Stroke::new(1.0, theme::BORDER_LIGHT),
        );
    }
}

/// Subtle horizontal hairline divider for vertical tool rails.
pub fn hsep(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 7.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let y = rect.center().y;
        ui.painter().line_segment(
            [Pos2::new(rect.left() + 2.0, y), Pos2::new(rect.right() - 2.0, y)],
            Stroke::new(1.0, theme::BORDER_LIGHT),
        );
    }
}

/// Segmented pill control (e.g. `[ 3D | 2D ]`, `[ Objects | Tiles | Collision ]`).
/// Returns the index of any newly clicked option.
pub fn segmented(
    ui: &mut egui::Ui,
    items: &[(&str, bool, bool, &str)], // (label, active, enabled, tooltip)
) -> Option<usize> {
    let mut clicked = None;
    egui::Frame::new()
        .fill(theme::BG_INPUT)
        .corner_radius(7.0)
        .inner_margin(egui::Margin::same(3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().interact_size.y = 22.0;
            ui.horizontal(|ui| {
                for (i, &(label, active, enabled, tip)) in items.iter().enumerate() {
                    let font = egui::FontId::proportional(12.0);
                    let measure = ui.painter().layout_no_wrap(label.to_string(), font.clone(), theme::TEXT);
                    let size = Vec2::new((measure.size().x + 18.0).max(32.0), 22.0);
                    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
                    let (rect, resp) = ui.allocate_exact_size(size, sense);
                    if enabled && resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if ui.is_rect_visible(rect) {
                        let fill = if active {
                            theme::BG_HOVER
                        } else if enabled && resp.hovered() {
                            Color32::from_rgb(0x1e, 0x23, 0x2e)
                        } else {
                            Color32::TRANSPARENT
                        };
                        if fill != Color32::TRANSPARENT {
                            ui.painter().rect_filled(rect, 5.0, fill);
                        }
                        let ink = if active {
                            theme::ACCENT
                        } else if !enabled {
                            theme::TEXT_FAINT
                        } else if resp.hovered() {
                            theme::TEXT
                        } else {
                            theme::TEXT_DIM
                        };
                        let galley = ui.painter().layout_no_wrap(label.to_string(), font, ink);
                        ui.painter().galley(
                            Pos2::new(
                                (rect.center().x - galley.size().x * 0.5).round(),
                                (rect.center().y - galley.size().y * 0.5).round(),
                            ),
                            galley,
                            ink,
                        );
                    }
                    let resp = if enabled {
                        resp.on_hover_text(tip)
                    } else {
                        resp.on_disabled_hover_text(tip).on_hover_text(tip)
                    };
                    if enabled && resp.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        });
    clicked
}

/// Icon/text segmented pill tray for design-tool alignment & justification bars.
pub fn segmented_icons(
    ui: &mut egui::Ui,
    items: &[(Option<Icon>, Option<&str>, bool, bool, &str)],
) -> Option<usize> {
    let mut clicked = None;
    egui::Frame::new()
        .fill(theme::BG_INPUT)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().interact_size.y = 20.0;
            ui.horizontal(|ui| {
                for (i, &(icon, label, active, enabled, tip)) in items.iter().enumerate() {
                    let ink = if active {
                        theme::ON_LIGHT
                    } else if !enabled {
                        theme::TEXT_FAINT
                    } else {
                        theme::TEXT_DIM
                    };
                    let font = egui::FontId::proportional(11.5);
                    let galley = label.map(|l| ui.painter().layout_no_wrap(l.to_string(), font.clone(), ink));
                    let size = match (icon, &galley) {
                        (Some(_), Some(g)) => Vec2::new(22.0 + g.size().x + 8.0, 20.0),
                        (Some(_), None) => Vec2::new(24.0, 20.0),
                        (None, Some(g)) => Vec2::new((g.size().x + 12.0).max(28.0), 20.0),
                        (None, None) => Vec2::new(22.0, 20.0),
                    };
                    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
                    let (rect, resp) = ui.allocate_exact_size(size, sense);
                    if ui.is_rect_visible(rect) {
                        let fill = if active {
                            theme::ACCENT
                        } else if enabled && resp.hovered() {
                            theme::BG_HOVER
                        } else {
                            Color32::TRANSPARENT
                        };
                        if fill != Color32::TRANSPARENT {
                            ui.painter().rect_filled(rect, 3.5, fill);
                        }
                        let draw_ink = if !active && enabled && resp.hovered() {
                            theme::TEXT
                        } else {
                            ink
                        };
                        match (icon, label) {
                            (Some(ic), None) => {
                                paint(
                                    ui.painter(),
                                    Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
                                    ic,
                                    draw_ink,
                                );
                            }
                            (Some(ic), Some(l)) => {
                                let icon_rect = Rect::from_center_size(
                                    Pos2::new(rect.left() + 12.0, rect.center().y),
                                    Vec2::splat(13.0),
                                );
                                paint(ui.painter(), icon_rect, ic, draw_ink);
                                let g = ui.painter().layout_no_wrap(l.to_string(), font, draw_ink);
                                ui.painter().galley(
                                    Pos2::new(rect.left() + 22.0, rect.center().y - g.size().y * 0.5),
                                    g,
                                    draw_ink,
                                );
                            }
                            (None, Some(l)) => {
                                let g = ui.painter().layout_no_wrap(l.to_string(), font, draw_ink);
                                ui.painter().galley(
                                    Pos2::new(
                                        rect.center().x - g.size().x * 0.5,
                                        rect.center().y - g.size().y * 0.5,
                                    ),
                                    g,
                                    draw_ink,
                                );
                            }
                            (None, None) => {}
                        }
                    }
                    let resp = if enabled {
                        resp.on_hover_text(tip)
                    } else {
                        resp.on_disabled_hover_text(tip).on_hover_text(tip)
                    };
                    if resp.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        });
    clicked
}

/// Compact menu button with a painted vector icon and optional text label.
pub fn icon_menu_button(
    ui: &mut egui::Ui,
    id: &str,
    icon: Icon,
    label: Option<&str>,
    tooltip: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let btn_id = ui.make_persistent_id(id);
    let text_galley = label.map(|l| {
        ui.painter().layout_no_wrap(
            l.to_string(),
            egui::FontId::proportional(12.5),
            theme::TEXT,
        )
    });
    let width = match &text_galley {
        Some(g) => 22.0 + g.size().x + 14.0,
        None => 26.0,
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 26.0), egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let is_open = egui::Popup::is_id_open(ui.ctx(), btn_id);
    if ui.is_rect_visible(rect) {
        let fill = if is_open {
            theme::BG_SELECT
        } else if response.hovered() {
            theme::BG_HOVER
        } else if text_galley.is_some() {
            theme::BG_SOFT
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, 7.0, fill);
        }
        let ink = if is_open || response.hovered() { theme::TEXT } else { theme::TEXT_DIM };
        if let Some(g) = text_galley {
            let icon_rect = Rect::from_center_size(Pos2::new(rect.left() + 13.0, rect.center().y), Vec2::splat(14.0));
            paint(ui.painter(), icon_rect, icon, ink);
            ui.painter().galley(
                Pos2::new(rect.left() + 23.0, rect.center().y - g.size().y * 0.5),
                g,
                ink,
            );
            // Tiny downward caret
            let cx = rect.right() - 7.0;
            let cy = rect.center().y + 1.0;
            ui.painter().add(egui::Shape::convex_polygon(
                vec![Pos2::new(cx - 3.0, cy - 2.0), Pos2::new(cx + 3.0, cy - 2.0), Pos2::new(cx, cy + 2.0)],
                ink,
                Stroke::NONE,
            ));
        } else {
            let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(15.0));
            paint(ui.painter(), icon_rect, icon, ink);
        }
    }
    let resp = response.on_hover_text(tooltip);
    egui::Popup::menu(&resp)
        .id(btn_id)
        .gap(2.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(220.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            add_contents(ui);
        });
}
