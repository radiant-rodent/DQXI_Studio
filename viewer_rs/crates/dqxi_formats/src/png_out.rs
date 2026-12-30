//! PNG writing with tEXt chunks (what Pillow's `PngInfo.add_text` produces).

use crate::paths::Shown;
use std::io::BufWriter;
use std::path::Path;

pub fn write_rgba(path: &Path, w: u32, h: u32, rgba: &[u8], texts: &[(&str, String)]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.shown()))?;
    let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    enc.set_filter(png::Filter::Sub);
    for (k, v) in texts {
        enc.add_text_chunk(k.to_string(), v.clone()).map_err(|e| e.to_string())?;
    }
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())
}
