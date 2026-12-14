//! DQXI Explorer & Level Editor - native, GPU-accelerated project browser and editor.

mod app;
mod data;
mod math;
mod render;
mod theme;
mod ui;
mod utils;
#[cfg(test)]
mod tests;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        depth_buffer: 24,   // the 3D viewport needs a real depth buffer
        multisampling: 4,   // smooth mesh edges
        viewport: egui::ViewportBuilder::default()
            .with_title("DQXI Explorer & Level Editor \u{2014} Dragon Quest XI (3DS)")
            .with_inner_size([1560.0, 940.0])
            .with_min_inner_size([1120.0, 700.0])
            .with_icon(std::sync::Arc::new(icon())),
        ..Default::default()
    };
    eframe::run_native(
        "dqxi-explorer",
        options,
        Box::new(|cc| Ok(Box::new(app::ViewerApp::new(cc)))),
    )
}

/// Anti-aliased 64×64 "XI" monogram icon (dark rounded squircle, gold accent bar,
/// crisp off-white X and gold I), 4×4 supersampled for razor-sharp edges at 16/32/64px.
fn icon() -> egui::IconData {
    let size = 64usize;
    let mut rgba = vec![0u8; size * size * 4];

    fn sd_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
        let qx = (px - cx).abs() - (hw - r);
        let qy = (py - cy).abs() - (hh - r);
        let out = qx.max(0.0).hypot(qy.max(0.0));
        let inside = qx.max(qy).min(0.0);
        out + inside - r
    }

    fn point_in_poly(px: f32, py: f32, pts: &[(f32, f32)]) -> bool {
        let mut inside = false;
        let mut j = pts.len() - 1;
        for i in 0..pts.len() {
            let (xi, yi) = pts[i];
            let (xj, yj) = pts[j];
            if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi) {
                inside = !inside;
            }
            j = i;
        }
        inside
    }

    const X_POLY: &[(f32, f32)] = &[
        (15.0, 20.0), (22.0, 20.0), (27.0, 29.0), (32.0, 20.0), (39.0, 20.0),
        (31.0, 33.0), (40.0, 48.0), (33.0, 48.0), (27.0, 37.5), (21.0, 48.0),
        (14.0, 48.0), (23.0, 33.0),
    ];

    let bg: [f32; 3] = [0x17 as f32, 0x1b as f32, 0x24 as f32];
    let border: [f32; 3] = [0x3d as f32, 0x46 as f32, 0x5b as f32];
    let gold: [f32; 3] = [0xe8 as f32, 0xb8 as f32, 0x4b as f32];
    let white: [f32; 3] = [0xe8 as f32, 0xeb as f32, 0xf2 as f32];

    for y in 0..size {
        for x in 0..size {
            let mut acc = [0.0f32; 4];
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = x as f32 + (sx as f32 + 0.5) * 0.25;
                    let py = y as f32 + (sy as f32 + 0.5) * 0.25;
                    let d_outer = sd_rounded_box(px, py, 32.0, 32.0, 30.0, 30.0, 14.0);
                    if d_outer > 0.0 {
                        continue;
                    }
                    let col = if d_outer > -2.4 {
                        border
                    } else if sd_rounded_box(px, py, 32.0, 11.6, 20.0, 1.6, 1.5) <= 0.0 {
                        gold
                    } else if sd_rounded_box(px, py, 47.25, 34.0, 3.25, 14.0, 1.5) <= 0.0 {
                        gold
                    } else if point_in_poly(px, py, X_POLY) {
                        white
                    } else {
                        bg
                    };
                    acc[0] += col[0];
                    acc[1] += col[1];
                    acc[2] += col[2];
                    acc[3] += 255.0;
                }
            }
            let idx = (y * size + x) * 4;
            if acc[3] > 0.0 {
                let cov = acc[3] / (16.0 * 255.0);
                // un-premultiply RGB so alpha-blended edges stay clean
                let inv = 255.0 / acc[3];
                rgba[idx] = (acc[0] * inv).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = (acc[1] * inv).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = (acc[2] * inv).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = (cov * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    egui::IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

