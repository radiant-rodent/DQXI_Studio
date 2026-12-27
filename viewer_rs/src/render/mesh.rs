//! Wavefront OBJ loading plus robust bounds.
//!
//! Ported from the Python viewer: the extracted environment meshes contain a
//! handful of corrupt vertices (values around 1e30 or NaN) that must not be
//! allowed to blow up camera framing.

use std::collections::HashMap;
use std::path::Path;

use crate::math::Vec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}

impl Bounds {
    pub fn size(&self) -> Vec3 {
        self.max.sub(self.min)
    }
    pub fn center(&self) -> Vec3 {
        self.min.add(self.max).scale(0.5)
    }
    pub fn max_extent(&self) -> f32 {
        let s = self.size();
        s.x.max(s.y).max(s.z)
    }
    pub fn radius(&self) -> f32 {
        let r = self.max_extent() * 0.5;
        if r.is_finite() && r > 0.0 {
            r
        } else {
            1.0
        }
    }
}

/// How the game blends a draw into the frame (`dqxi_blend` in the MTL).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blend {
    #[default]
    Opaque,
    /// src*a + dst*(1-a)
    Alpha,
    /// src*a + dst: glows, mist, light shafts
    Additive,
    /// src*dst: shadows and dirt decals
    Multiply,
}

impl Blend {
    fn parse(word: &str) -> Self {
        match word {
            "alpha" => Blend::Alpha,
            "additive" => Blend::Additive,
            "multiply" => Blend::Multiply,
            _ => Blend::Opaque,
        }
    }
}

/// Sampler wrap of a group's colour texture along one axis (`dqxi_wrap` in the MTL).
/// Mirrored halves of faces and bodies use negative U and need `Mirror`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wrap {
    #[default]
    Repeat,
    Mirror,
    Clamp,
}

impl Wrap {
    fn parse(word: &str) -> Self {
        match word {
            "mirror" => Wrap::Mirror,
            "clamp" => Wrap::Clamp,
            _ => Wrap::Repeat,
        }
    }
}

/// Sampler filter of a group's colour texture (`dqxi_filter <mag> <min>` in the MTL, SPICA names).
/// The game samples nearly everything linearly; a few leaves and outlines use nearest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Nearest,
    Linear,
    NearestMipNearest,
    LinearMipNearest,
    NearestMipLinear,
    LinearMipLinear,
}

impl Filter {
    fn parse(word: &str, default: Filter) -> Self {
        match word {
            "Nearest" => Filter::Nearest,
            "Linear" => Filter::Linear,
            "NearestMipmapNearest" => Filter::NearestMipNearest,
            "LinearMipmapNearest" => Filter::LinearMipNearest,
            "NearestMipmapLinear" => Filter::NearestMipLinear,
            "LinearMipmapLinear" => Filter::LinearMipLinear,
            _ => default,
        }
    }

    /// what most game materials use (mag, min); exports without `dqxi_filter` get it
    pub const DEFAULT: [Filter; 2] = [Filter::Linear, Filter::LinearMipNearest];

    pub fn uses_mips(self) -> bool {
        !matches!(self, Filter::Nearest | Filter::Linear)
    }
}

/// Floats per GPU vertex: position 3, normal 3, uv 2, mask uv 2, vertex alpha 1,
/// vertex colour 3 (baked lighting).
pub const STRIDE: usize = 14;

/// Which channel of the mask texture multiplies the alpha (`dqxi_mask_channel`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MaskChannel {
    #[default]
    None,
    Red,
    OneMinusRed,
    Alpha,
    OneMinusAlpha,
}

impl MaskChannel {
    fn parse(word: &str) -> Self {
        match word {
            "red" | "green" | "blue" => MaskChannel::Red,
            "one_minus_red" | "one_minus_green" | "one_minus_blue" => MaskChannel::OneMinusRed,
            "alpha" => MaskChannel::Alpha,
            "one_minus_alpha" => MaskChannel::OneMinusAlpha,
            _ => MaskChannel::None,
        }
    }

    /// shader code: 0 none, 1 red, 2 1-red, 3 alpha, 4 1-alpha
    pub fn code(self) -> f32 {
        self as u8 as f32
    }
}

/// A monster draw's colour combiner as the GPU runs it (`dqxi_tev_*` in the MTL, see tools/model_tool.py).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tev {
    /// up to six stages, in order
    pub stages: Vec<TevStage>,
    /// texture units 0..2
    pub units: [Option<TevUnit>; 3],
    /// FragmentPrimaryColor = ambient + diffuse * max(N.L, 0), the light travelling along `direction`
    pub ambient: [f32; 3],
    pub diffuse: [f32; 3],
    pub direction: [f32; 3],
    pub cull_back: bool,
    /// outline shell width (`$Outline`, 0 = none): drawn as an inverted hull pushed out by
    /// width * depth / (240 * projection scale), front faces culled
    pub outline: f32,
    /// the draw is only an outline shell (else the body is drawn, then its outline pass)
    pub outline_only: bool,
    /// vertex colour (PrimaryColor) of the outline pass
    pub outline_rgb: [f32; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TevStage {
    /// 0 replace, 1 modulate, 2 add, 3 add signed, 4 interpolate, 5 multiply-add, 6 add-multiply
    pub op: i32,
    /// source * 3 + operand; sources: 0 previous, 1..3 texture 0..2, 4 fragment, 5 vertex, 6 constant;
    /// operands: 0 rgb, 1 alpha, 2 one minus alpha
    pub args: [i32; 3],
    pub scale: f32,
    pub constant: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct TevUnit {
    pub path: std::path::PathBuf,
    /// 0 first UVs, 1 second UVs, 2 camera sphere environment map
    pub mapping: i32,
    pub wrap: [Wrap; 2],
}

impl TevStage {
    /// `<op> <scale> <arg> <arg> <arg> <const r> <g> <b>`
    pub fn parse<'a>(mut it: impl Iterator<Item = &'a str>) -> Option<Self> {
        let name = it.next()?;
        let op = ["Replace", "Modulate", "Add", "AddSigned", "Interpolate", "MultAdd", "AddMult"]
            .iter()
            .position(|&n| n == name)? as i32;
        let scale = it.next()?.parse().ok()?;
        let mut args = [0; 3];
        for arg in &mut args {
            let token = it.next()?;
            let (source, operand) = token.split_once('.').unwrap_or((token, ""));
            let source = ["prev", "t0", "t1", "t2", "frag", "vtx", "const"].iter().position(|&s| s == source)?;
            let operand = ["", "a", "ia"].iter().position(|&s| s == operand)?;
            *arg = (source * 3 + operand) as i32;
        }
        let mut constant = [0.0; 3];
        for c in &mut constant {
            *c = it.next()?.parse().ok()?;
        }
        Some(Self { op, args, scale, constant })
    }
}

#[derive(Clone)]
pub struct MeshGroup {
    pub material: String,
    /// BCH mesh node name (`dqxi_node`), used for animated visibility overrides.
    pub node: String,
    pub color: [f32; 3],
    pub texture_path: Option<std::path::PathBuf>,
    pub blend: Blend,
    /// alpha-test threshold (0 = texture alpha only cuts fully clear texels)
    pub alpha_cutoff: f32,
    /// hidden by default in game, e.g. alternate hand poses (`dqxi_hidden`)
    pub hidden: bool,
    /// baked vertex lighting: draw unshaded with texture * vertex colour * this scale
    /// (0 = the group has no vertex colours)
    pub color_scale: f32,
    /// the game's per-pixel scene light for this draw (None: none, or the file has no light set)
    pub frag_light: Option<FragLight>,
    /// the game's draw priority (`dqxi_priority`): see-through draws are drawn in this order
    pub priority: i32,
    /// second texture whose channel multiplies the alpha, read through the mask UVs
    pub mask_path: Option<std::path::PathBuf>,
    pub mask_channel: MaskChannel,
    /// mask texture wrap (`dqxi_mask_wrap`, the mask unit's own sampler); None: older exports, use `wrap`
    pub mask_wrap: Option<[Wrap; 2]>,
    /// the game's own colour combiner (monsters); replaces the single-texture shading
    pub tev: Option<std::sync::Arc<Tev>>,
    /// colour texture wrap along U and V
    pub wrap: [Wrap; 2],
    /// colour texture sampler filter (mag, min)
    pub filter: [Filter; 2],
    pub index_start: usize,
    pub index_count: usize,
}

/// The game's per-pixel light a draw multiplies in (`dqxi_frag_light`): the BCH's own scene light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FragLight {
    pub ambient: [f32; 3],
    pub diffuse: [f32; 3],
    /// point light at `vec` (model space) instead of a directional light shining along `vec`
    pub point: bool,
    pub vec: [f32; 3],
    /// colour-combiner stage-0 scale applied to light * vertex colour before the clamp
    pub stage0_scale: f32,
}

impl FragLight {
    fn parse<'a>(mut it: impl Iterator<Item = &'a str>) -> Option<Self> {
        let mut f = || it.next().and_then(|t| t.parse::<f32>().ok());
        let ambient = [f()?, f()?, f()?];
        let diffuse = [f()?, f()?, f()?];
        let point = f()? > 0.5;
        let vec = [f()?, f()?, f()?];
        let stage0_scale = f().unwrap_or(1.0);
        Some(Self { ambient, diffuse, point, vec, stage0_scale })
    }
}

#[derive(Clone)]
struct MtlEntry {
    node: String,
    texture: Option<std::path::PathBuf>,
    color: [f32; 3],
    blend: Blend,
    alpha_cutoff: f32,
    hidden: bool,
    mask: Option<std::path::PathBuf>,
    mask_channel: MaskChannel,
    mask_wrap: Option<[Wrap; 2]>,
    tev: Tev,
    color_scale: f32,
    frag_light: Option<FragLight>,
    priority: i32,
    wrap: [Wrap; 2],
    filter: [Filter; 2],
}

impl Default for MtlEntry {
    fn default() -> Self {
        Self {
            node: String::new(),
            texture: None,
            color: [0.80, 0.79, 0.76],
            blend: Blend::Opaque,
            alpha_cutoff: 0.0,
            hidden: false,
            mask: None,
            mask_channel: MaskChannel::None,
            mask_wrap: None,
            tev: Tev::default(),
            color_scale: 1.0,
            frag_light: None,
            priority: 0,
            wrap: [Wrap::Repeat; 2],
            filter: Filter::DEFAULT,
        }
    }
}

#[derive(Clone)]
pub struct Mesh {
    pub name: String,
    pub material: String,
    pub color: [f32; 3],
    /// Interleaved (position, normal, uv, mask uv) tuples: `STRIDE` floats per vertex.
    pub vertices: Vec<f32>,
    pub indices: Vec<u32>,
    pub groups: Vec<MeshGroup>,
    pub vertex_count: usize,
    pub triangle_count: usize,
    pub parts: usize,
    pub bounds: Bounds,
    pub raw_bounds: Bounds,
    pub non_finite: usize,
    pub outliers: usize,
}

impl Mesh {
    pub fn dims_text(&self) -> String {
        let s = self.bounds.size();
        format!("{:.3} x {:.3} x {:.3}", s.x, s.y, s.z)
    }
}

/// Parsed-but-unprocessed OBJ data.
struct Raw {
    verts: Vec<[f64; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    /// `dqxi_vt_mask` per vertex index, for objects that have a mask texture
    mask_uvs: HashMap<usize, [f32; 2]>,
    /// `dqxi_va` per vertex index, for objects whose alpha fades per vertex
    alphas: HashMap<usize, f32>,
    /// `dqxi_vc` per vertex index, for objects with baked vertex lighting
    colours: HashMap<usize, [f32; 3]>,
    groups: Vec<RawGroup>,
    parts: usize,
}

struct RawGroup {
    material: String,
    /// (position index, texcoord index or -1) per corner
    faces: Vec<[(i64, i64); 3]>,
}

pub fn load_obj(path: &Path) -> Result<Mesh, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path:?}: {e}"))?;
    let raw = parse(&text);
    if raw.verts.is_empty() {
        return Err(format!("no vertices in {path:?}"));
    }
    let mtl = read_mtl_map(path);
    let first_material = raw
        .groups
        .first()
        .map(|g| g.material.clone())
        .unwrap_or_else(|| "default_mat".to_string());
    let material = first_material.clone();
    let color = mtl.get(&first_material).map(|m| m.color).unwrap_or([0.80, 0.79, 0.76]);

    let n = raw.verts.len();
    let (bounds, raw_bounds, non_finite, outliers) = robust_bounds(&raw.verts);

    // vertex normals from the OBJ when they line up, else flat per-face normals later
    let has_normals = raw.normals.len() == n;
    let has_uvs = raw.uvs.len() == n;
    // A GPU vertex is a (position, texcoord) pair: baked faces give one corner of a
    // shared position its own texcoord. Plain exports have v == vt, so nothing splits.
    let mut vertices: Vec<f32> = Vec::with_capacity(n * STRIDE);
    let mut slots: HashMap<(usize, i64), u32> = HashMap::with_capacity(n);
    let mut vertex_of = |v: usize, t: i64, vertices: &mut Vec<f32>| -> u32 {
        *slots.entry((v, t)).or_insert_with(|| {
            let (px, py, pz) = sanitize(raw.verts[v]);
            let nrm = if has_normals { raw.normals[v] } else { [0.0, 1.0, 0.0] };
            let uv = if t >= 0 && (t as usize) < raw.uvs.len() {
                raw.uvs[t as usize]
            } else if has_uvs {
                raw.uvs[v]
            } else {
                [0.0, 0.0]
            };
            let mask_uv = raw.mask_uvs.get(&v).copied().unwrap_or([0.0, 0.0]);
            let alpha = raw.alphas.get(&v).copied().unwrap_or(1.0);
            let rgb = raw.colours.get(&v).copied().unwrap_or([1.0, 1.0, 1.0]);
            vertices.extend_from_slice(&[
                px, py, pz, nrm[0], nrm[1], nrm[2], uv[0], uv[1], mask_uv[0], mask_uv[1], alpha, rgb[0], rgb[1],
                rgb[2],
            ]);
            (vertices.len() / STRIDE - 1) as u32
        })
    };

    let mut indices: Vec<u32> = Vec::with_capacity(raw.groups.iter().map(|g| g.faces.len() * 3).sum());
    let mut groups: Vec<MeshGroup> = Vec::new();
    let mut triangles = 0usize;
    for raw_group in &raw.groups {
        let start = indices.len();
        let mut lit = false;
        let mut tinted_vc = false;
        let mut vc_sum = 0.0f32;
        let mut vc_count = 0u32;
        for f in &raw_group.faces {
            if f.iter().any(|&(i, _)| i < 0 || i as usize >= n) {
                continue;
            }
            let (a, b, c) = (f[0].0 as usize, f[1].0 as usize, f[2].0 as usize);
            if a == b || b == c || a == c {
                continue;
            }
            for &(v, t) in f {
                if let Some(&rgb) = raw.colours.get(&(v as usize)) {
                    lit = true;
                    vc_sum += (rgb[0] + rgb[1] + rgb[2]) / 3.0;
                    vc_count += 1;
                    if rgb[0] < 0.99 || rgb[1] < 0.99 || rgb[2] < 0.99 {
                        tinted_vc = true;
                    }
                }
                let index = vertex_of(v as usize, t, &mut vertices);
                indices.push(index);
            }
            triangles += 1;
        }
        if indices.len() > start {
            let entry = mtl
                .get(&raw_group.material)
                .cloned()
                .unwrap_or(MtlEntry { color, ..MtlEntry::default() });
            // An untextured additive pass with no TEV combiner and only flat white (or no) vertex
            // colours is an unexported shader/shimmer layer (e.g. d004_002a sea shimmer) that would
            // otherwise blast the scene to solid white. Real vertex-coloured glow spheres (x004_001a)
            // have non-white vertex colours (`tinted_vc == true`).
            let unexported_additive = entry.texture.is_none()
                && entry.tev.stages.is_empty()
                && entry.blend == Blend::Additive
                && !tinted_vc;
            // Character models with `dqxi_color_scale 2` and no `dqxi_frag_light` store ~1.0 AO
            // vertex colours (e.g. cha16505d, Tockles) intended to be multiplied by dynamic scene
            // lighting (~0.5). Multiplying by 2.0 unlit blows light clothes out to flat #FFFFFF;
            // fall back to standard directional shading instead.
            let unbaked_character_ao = entry.frag_light.is_none()
                && entry.color_scale > 1.0
                && entry.texture.is_some()
                && vc_count > 0
                && (vc_sum / vc_count as f32) > 0.75;
            groups.push(MeshGroup {
                material: raw_group.material.clone(),
                node: entry.node,
                // Textured materials carry their true color in map_Kd; the exported Kd 0.8 placeholder
                // would otherwise darken and grey-out every textured model (especially white Tockles).
                // Untextured draws coloured by their vertices (sky glow) have no Kd colour of their own either.
                color: if entry.texture.is_some() || lit { [1.0, 1.0, 1.0] } else { entry.color },
                texture_path: entry.texture,
                blend: entry.blend,
                alpha_cutoff: entry.alpha_cutoff,
                hidden: entry.hidden || unexported_additive,
                color_scale: if lit && !unbaked_character_ao { entry.color_scale } else { 0.0 },
                frag_light: if lit { entry.frag_light } else { None },
                priority: entry.priority,
                mask_path: entry.mask,
                mask_channel: entry.mask_channel,
                mask_wrap: entry.mask_wrap,
                tev: (!entry.tev.stages.is_empty()).then(|| std::sync::Arc::new(entry.tev)),
                wrap: entry.wrap,
                filter: entry.filter,
                index_start: start,
                index_count: indices.len() - start,
            });
        }
    }

    let vertex_count = vertices.len() / STRIDE;

    // fill in flat normals for meshes that shipped without them
    let mut mesh = Mesh {
        name: path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        material,
        color,
        vertices,
        indices,
        groups,
        vertex_count,
        triangle_count: triangles,
        parts: raw.parts.max(1),
        bounds,
        raw_bounds,
        non_finite,
        outliers,
    };
    if !has_normals {
        mesh.compute_flat_normals();
    }
    predecode_textures(&mesh);
    Ok(mesh)
}

/// Decoded RGBA textures waiting for the GPU upload, keyed by file. `load_obj` runs on a
/// worker thread, so decoding there keeps PNG decoding out of the paint callback (it used to
/// stall the UI for a second or more when a level opened, and a frame per actor model).
struct DecodedCache {
    images: HashMap<std::path::PathBuf, std::sync::Arc<image::RgbaImage>>,
    bytes: usize,
}

/// Decoded textures kept around at most (a big field level is ~100 MB of RGBA).
const DECODED_CAP: usize = 512 << 20;

fn decoded_cache() -> &'static std::sync::Mutex<DecodedCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<DecodedCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(DecodedCache { images: HashMap::new(), bytes: 0 }))
}

/// Every texture file a mesh's groups use (colour, mask, combiner units).
pub fn texture_paths(mesh: &Mesh) -> Vec<std::path::PathBuf> {
    let mut out: Vec<std::path::PathBuf> = Vec::new();
    for g in &mesh.groups {
        let tev = g.tev.iter().flat_map(|t| t.units.iter().flatten().map(|u| &u.path));
        for p in g.texture_path.iter().chain(g.mask_path.iter()).chain(tev) {
            if !out.contains(p) {
                out.push(p.clone());
            }
        }
    }
    out
}

/// Decode the mesh's textures (in parallel) into the cache `decoded_texture` reads.
pub fn predecode_textures(mesh: &Mesh) {
    use rayon::prelude::*;
    let missing: Vec<std::path::PathBuf> = {
        let Ok(cache) = decoded_cache().lock() else { return };
        texture_paths(mesh).into_iter().filter(|p| !cache.images.contains_key(p)).collect()
    };
    let decoded: Vec<(std::path::PathBuf, std::sync::Arc<image::RgbaImage>)> = missing
        .into_par_iter()
        .filter_map(|p| {
            let img = image::open(&p).ok()?.to_rgba8();
            Some((p, std::sync::Arc::new(img)))
        })
        .collect();
    let Ok(mut cache) = decoded_cache().lock() else { return };
    for (p, img) in decoded {
        let size = img.as_raw().len();
        if cache.bytes + size > DECODED_CAP {
            cache.images.clear();
            cache.bytes = 0;
        }
        if cache.images.insert(p, img).is_none() {
            cache.bytes += size;
        }
    }
}

/// Drops decoded textures below `dir`: its files were written again.
pub fn forget_textures(dir: &Path) {
    let Ok(mut cache) = decoded_cache().lock() else { return };
    let mut freed = 0;
    cache.images.retain(|p, img| {
        let keep = !p.starts_with(dir);
        freed += if keep { 0 } else { img.as_raw().len() };
        keep
    });
    cache.bytes = cache.bytes.saturating_sub(freed);
}

/// A texture `predecode_textures` already decoded, if it is still cached.
pub fn decoded_texture(path: &Path) -> Option<std::sync::Arc<image::RgbaImage>> {
    decoded_cache().lock().ok()?.images.get(path).cloned()
}

impl Mesh {
    /// Face normals for meshes without explicit `vn` data.
    pub fn compute_flat_normals(&mut self) {
        let acc = &mut self.vertices;
        let mut normals = vec![Vec3::zero(); self.vertex_count];
        for tri in self.indices.chunks_exact(3) {
            let a = vertex(acc, tri[0] as usize);
            let b = vertex(acc, tri[1] as usize);
            let c = vertex(acc, tri[2] as usize);
            let n = b.sub(a).cross(c.sub(a));
            for &i in tri {
                let slot = &mut normals[i as usize];
                *slot = slot.add(n);
            }
        }
        for (i, n) in normals.iter().enumerate() {
            let n = n.normalized();
            acc[i * STRIDE + 3] = n.x;
            acc[i * STRIDE + 4] = n.y;
            acc[i * STRIDE + 5] = n.z;
        }
    }
}

fn vertex(data: &[f32], i: usize) -> Vec3 {
    Vec3::new(data[i * STRIDE], data[i * STRIDE + 1], data[i * STRIDE + 2])
}

fn parse(text: &str) -> Raw {
    let mut verts: Vec<[f64; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut groups: Vec<RawGroup> = vec![RawGroup {
        material: "default_mat".to_string(),
        faces: Vec::new(),
    }];
    let mut parts = 0usize;
    let mut mask_uvs: HashMap<usize, [f32; 2]> = HashMap::new();
    let mut object_start = 0usize;
    let mut mask_next = 0usize;
    let mut alphas: HashMap<usize, f32> = HashMap::new();
    let mut alpha_next = 0usize;
    let mut colours: HashMap<usize, [f32; 3]> = HashMap::new();
    let mut colour_next = 0usize;
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(tag) = it.next() else { continue };
        match tag {
            "v" => {
                let p: Vec<f64> = it.take(3).filter_map(|t| t.parse().ok()).collect();
                if p.len() == 3 {
                    verts.push([p[0], p[1], p[2]]);
                }
            }
            "vn" => {
                let p: Vec<f32> = it.take(3).filter_map(|t| t.parse().ok()).collect();
                if p.len() == 3 {
                    normals.push([p[0], p[1], p[2]]);
                }
            }
            "vt" => {
                let p: Vec<f32> = it.take(2).filter_map(|t| t.parse().ok()).collect();
                if p.len() == 2 {
                    // OBJ's V axis points up; the renderer samples top-left first.
                    uvs.push([p[0], 1.0 - p[1]]);
                }
            }
            "usemtl" => {
                let material = it.next().unwrap_or("default_mat").to_string();
                if groups.last().map(|g| g.faces.is_empty() && g.material == "default_mat").unwrap_or(false) {
                    if let Some(g) = groups.last_mut() {
                        g.material = material;
                    }
                } else {
                    groups.push(RawGroup { material, faces: Vec::new() });
                }
            }
            "o" | "g" => {
                parts += 1;
                object_start = verts.len();
                mask_next = 0;
                alpha_next = 0;
                colour_next = 0;
            }
            "dqxi_vc" => {
                let p: Vec<f32> = it.take(3).filter_map(|t| t.parse().ok()).collect();
                if p.len() == 3 {
                    colours.insert(object_start + colour_next, [p[0], p[1], p[2]]);
                }
                colour_next += 1;
            }
            "dqxi_va" => {
                if let Some(a) = it.next().and_then(|t| t.parse::<f32>().ok()) {
                    alphas.insert(object_start + alpha_next, a.clamp(0.0, 1.0));
                }
                alpha_next += 1;
            }
            "dqxi_vt_mask" => {
                let p: Vec<f32> = it.take(2).filter_map(|t| t.parse().ok()).collect();
                if p.len() == 2 {
                    mask_uvs.insert(object_start + mask_next, [p[0], 1.0 - p[1]]);
                }
                mask_next += 1;
            }
            "f" => {
                let n = verts.len() as i64;
                let nt = uvs.len() as i64;
                let idx: Vec<(i64, i64)> = it
                    .filter_map(|tok| {
                        let mut parts = tok.split('/');
                        let v = parts.next()?.parse::<i64>().ok()?;
                        let t = parts.next().and_then(|t| t.parse::<i64>().ok());
                        let v = if v > 0 { v - 1 } else { n + v };
                        let t = match t {
                            Some(t) if t > 0 => t - 1,
                            Some(t) if t < 0 => nt + t,
                            _ => -1,
                        };
                        Some((v, t))
                    })
                    .collect();
                let group = groups.last_mut().unwrap();
                for k in 1..idx.len().saturating_sub(1) {
                    group.faces.push([idx[0], idx[k], idx[k + 1]]);
                }
            }
            _ => {}
        }
    }
    Raw {
        verts,
        normals,
        uvs,
        mask_uvs,
        alphas,
        colours,
        groups,
        parts,
    }
}

fn sanitize(v: [f64; 3]) -> (f32, f32, f32) {
    let f = |x: f64| {
        if x.is_finite() && x.abs() < 1e6 {
            x as f32
        } else {
            0.0
        }
    };
    (f(v[0]), f(v[1]), f(v[2]))
}

/// Full finite bounds plus clipped bounds that ignore stray junk vertices.
fn robust_bounds(verts: &[[f64; 3]]) -> (Bounds, Bounds, usize, usize) {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let mut non_finite = 0usize;
    let mut finite: Vec<[f64; 3]> = Vec::with_capacity(verts.len());
    for v in verts {
        if v.iter().all(|c| c.is_finite()) {
            for a in 0..3 {
                min[a] = min[a].min(v[a]);
                max[a] = max[a].max(v[a]);
            }
            finite.push(*v);
        } else {
            non_finite += 1;
        }
    }
    let raw = if finite.is_empty() {
        Bounds {
            min: Vec3::zero(),
            max: Vec3::zero(),
        }
    } else {
        Bounds {
            min: Vec3::new(min[0] as f32, min[1] as f32, min[2] as f32),
            max: Vec3::new(max[0] as f32, max[1] as f32, max[2] as f32),
        }
    };
    if finite.len() < 64 {
        return (raw, raw, non_finite, 0);
    }

    // clip at 2% / 5% / 10% until the box looks sane again
    let mut clipped: Option<(Vec3, Vec3)> = None;
    for pct in [2.0f64, 5.0, 10.0] {
        let lo = percentile(&finite, pct);
        let hi = percentile(&finite, 100.0 - pct);
        let b = (
            Vec3::new(lo[0] as f32, lo[1] as f32, lo[2] as f32),
            Vec3::new(hi[0] as f32, hi[1] as f32, hi[2] as f32),
        );
        let extent = b.1.sub(b.0).x.max(b.1.sub(b.0).y).max(b.1.sub(b.0).z);
        clipped = Some(b);
        if extent.is_finite() && extent <= 1e6 {
            break;
        }
    }
    let mut bounds = raw;
    let mut outliers = 0usize;
    if let Some((lo, hi)) = clipped {
        let full = raw.size();
        let clip = hi.sub(lo);
        let suspicious = full.x > clip.x * 8.0 + 1e-6
            || full.y > clip.y * 8.0 + 1e-6
            || full.z > clip.z * 8.0 + 1e-6;
        if suspicious {
            bounds = Bounds { min: lo, max: hi };
            let l = [lo.x as f64, lo.y as f64, lo.z as f64];
            let h = [hi.x as f64, hi.y as f64, hi.z as f64];
            outliers = finite
                .iter()
                .filter(|v| (0..3).any(|a| v[a] < l[a] || v[a] > h[a]))
                .count();
        }
    }
    // the percentile sweep can still be fooled when a large share of the vertices
    // is corrupt: fall back to splitting the value range at its biggest gap
    if !bounds.max_extent().is_finite() || bounds.max_extent() > 1e6 {
        let (lo, hi) = gap_split(&finite);
        let sane = |v: [f64; 3]| v.iter().all(|c| c.is_finite() && c.abs() < 1e6);
        if sane(lo) && sane(hi) {
            bounds = Bounds {
                min: Vec3::new(lo[0] as f32, lo[1] as f32, lo[2] as f32),
                max: Vec3::new(hi[0] as f32, hi[1] as f32, hi[2] as f32),
            };
            let l = [bounds.min.x as f64, bounds.min.y as f64, bounds.min.z as f64];
            let h = [bounds.max.x as f64, bounds.max.y as f64, bounds.max.z as f64];
            outliers = finite
                .iter()
                .filter(|v| (0..3).any(|a| v[a] < l[a] || v[a] > h[a]))
                .count();
        }
    }
    (bounds, raw, non_finite, outliers)
}

#[allow(clippy::type_complexity)]
fn gap_split(values: &[[f64; 3]]) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::MAX; 3];
    let mut hi = [f64::MIN; 3];
    for axis in 0..3 {
        let mut column: Vec<f64> = values.iter().map(|v| v[axis]).collect();
        column.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median = column[column.len() / 2];
        let mut best_gap = 0.0f64;
        let mut best_index = 0usize;
        let mut gaps: Vec<f64> = Vec::with_capacity(column.len().saturating_sub(1));
        for i in 1..column.len() {
            let gap = column[i] - column[i - 1];
            gaps.push(gap);
            if gap > best_gap {
                best_gap = gap;
                best_index = i;
            }
        }
        let mut sorted_gaps = gaps.clone();
        sorted_gaps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median_gap = sorted_gaps.get(sorted_gaps.len() / 2).copied().unwrap_or(0.0);
        // keep the side of the biggest gap that contains the median
        let (start, end) = if best_gap > median_gap * 8.0 + 1e-9 {
            if median < column[best_index] {
                (0, best_index)
            } else {
                (best_index, column.len())
            }
        } else {
            (0, column.len())
        };
        let slice = &column[start..end.max(start + 1).min(column.len())];
        lo[axis] = slice.iter().copied().fold(f64::MAX, f64::min);
        hi[axis] = slice.iter().copied().fold(f64::MIN, f64::max);
    }
    (lo, hi)
}

fn percentile(values: &[[f64; 3]], pct: f64) -> [f64; 3] {
    let mut out = [0.0f64; 3];
    for a in 0..3 {
        let mut col: Vec<f64> = values.iter().map(|v| v[a]).collect();
        col.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        let idx = ((pct / 100.0) * (col.len() - 1) as f64).round() as usize;
        out[a] = col[idx.min(col.len() - 1)];
    }
    out
}

// ---------------------------------------------------------------------------
// materials
// ---------------------------------------------------------------------------
fn mtl_path(obj: &Path) -> std::path::PathBuf {
    obj.with_extension("mtl")
}

fn read_mtl_map(obj: &Path) -> HashMap<String, MtlEntry> {
    let mut out = HashMap::new();
    let Ok(text) = std::fs::read_to_string(mtl_path(obj)) else {
        return out;
    };
    let mut name = "default_mat".to_string();
    let mut entry = MtlEntry::default();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("newmtl") => {
                out.insert(std::mem::take(&mut name), std::mem::take(&mut entry));
                name = it.next().unwrap_or("default_mat").to_string();
            }
            Some("Kd") => {
                let v: Vec<f32> = it.take(3).filter_map(|t| t.parse().ok()).collect();
                if v.len() == 3 {
                    // exported materials are flat grey: give untinted meshes a little warmth
                    entry.color = [v[0] * 0.98, v[1] * 0.97, v[2] * 0.94];
                }
            }
            Some("dqxi_node") => entry.node = it.next().unwrap_or("").to_string(),
            Some("dqxi_tev_stage") => {
                if let Some(stage) = TevStage::parse(it).filter(|_| entry.tev.stages.len() < 6) {
                    entry.tev.stages.push(stage);
                }
            }
            Some("dqxi_tev_unit") => {
                let unit = it.next().and_then(|t| t.parse::<usize>().ok());
                let mapping = match it.next() {
                    Some("uv2") => 1,
                    Some("env") => 2,
                    _ => 0,
                };
                let wrap = [Wrap::parse(it.next().unwrap_or("")), Wrap::parse(it.next().unwrap_or(""))];
                let file = it.collect::<Vec<_>>().join(" ");
                let path = obj.parent().unwrap_or_else(|| Path::new(".")).join(&file);
                if let Some(slot) = unit.and_then(|u| entry.tev.units.get_mut(u)) {
                    *slot = (!file.is_empty() && path.exists()).then_some(TevUnit { path, mapping, wrap });
                }
            }
            Some("dqxi_tev_light") => {
                let v: Vec<f32> = it.filter_map(|t| t.parse().ok()).collect();
                if v.len() == 9 {
                    entry.tev.ambient = [v[0], v[1], v[2]];
                    entry.tev.diffuse = [v[3], v[4], v[5]];
                    entry.tev.direction = [v[6], v[7], v[8]];
                }
            }
            Some("dqxi_cull") => entry.tev.cull_back = it.next() == Some("back"),
            Some("dqxi_outline") => {
                entry.tev.outline_only = it.next() == Some("only");
                let v: Vec<f32> = it.filter_map(|t| t.parse().ok()).collect();
                if v.len() == 4 {
                    entry.tev.outline = v[0];
                    entry.tev.outline_rgb = [v[1], v[2], v[3]];
                }
            }
            Some("dqxi_blend") => entry.blend = Blend::parse(it.next().unwrap_or("")),
            Some("dqxi_hidden") => entry.hidden = it.next() == Some("1"),
            Some("dqxi_wrap") => {
                entry.wrap = [Wrap::parse(it.next().unwrap_or("")), Wrap::parse(it.next().unwrap_or(""))];
            }
            Some("dqxi_filter") => {
                let mag = Filter::parse(it.next().unwrap_or(""), Filter::DEFAULT[0]);
                entry.filter = [mag, Filter::parse(it.next().unwrap_or(""), Filter::DEFAULT[1])];
            }
            Some("dqxi_color_scale") => {
                entry.color_scale = it.next().and_then(|t| t.parse().ok()).unwrap_or(1.0);
            }
            Some("dqxi_frag_light") => entry.frag_light = FragLight::parse(it),
            Some("dqxi_priority") => entry.priority = it.next().and_then(|t| t.parse().ok()).unwrap_or(0),
            Some("dqxi_mask_wrap") => {
                entry.mask_wrap = Some([Wrap::parse(it.next().unwrap_or("")), Wrap::parse(it.next().unwrap_or(""))]);
            }
            Some("dqxi_mask_channel") => entry.mask_channel = MaskChannel::parse(it.next().unwrap_or("")),
            Some("dqxi_mask_map") => {
                let file = it.collect::<Vec<_>>().join(" ");
                let full = obj.parent().unwrap_or_else(|| Path::new(".")).join(&file);
                if !file.is_empty() && full.exists() {
                    entry.mask = Some(full);
                }
            }
            Some("dqxi_alpha_cutoff") => {
                entry.alpha_cutoff = it.next().and_then(|t| t.parse().ok()).unwrap_or(0.0);
            }
            Some("map_Kd") => {
                let file = it.collect::<Vec<_>>().join(" ");
                if !file.is_empty() {
                    let p = Path::new(&file);
                    let full = if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        obj.parent().unwrap_or_else(|| Path::new(".")).join(p)
                    };
                    if full.exists() {
                        entry.texture = Some(full);
                    }
                }
            }
            _ => {}
        }
    }
    out.insert(name, entry);
    out
}
