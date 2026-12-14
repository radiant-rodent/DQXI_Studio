//! OpenGL renderer for the model viewport.
//!
//! Everything happens on the GPU: a real depth buffer (no painter's algorithm),
//! per-pixel two-sided lighting, MSAA from the eframe window, and a scale-aware
//! ground grid. Drawing a 20k triangle environment is a single draw call.

use std::path::Path;
use std::sync::Arc;

use eframe::glow::{self, HasContext};

use crate::math::Vec3;
use crate::render::camera::Camera;
use crate::render::mesh::{Blend, Filter, Mesh, Wrap, STRIDE};

const MESH_VS: &str = r#"#version 330 core
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec3 a_normal;
layout(location = 2) in vec2 a_uv;
layout(location = 3) in vec2 a_mask_uv;
layout(location = 4) in float a_alpha;
layout(location = 5) in vec3 a_rgb;
uniform mat4 u_mvp;
uniform mat4 u_model;
uniform mat4 u_view;
// outline shell: push out along the normal by u_outline * depth / (240 * u_proj11) world units, like the game
uniform float u_outline;
uniform float u_proj11;
uniform vec4 u_uv0_mat;
uniform vec2 u_uv0_off;
uniform vec4 u_uv1_mat;
uniform vec2 u_uv1_off;
out vec3 v_normal;
out vec3 v_view_normal;
out vec3 v_world;
out vec2 v_uv;
out vec2 v_mask_uv;
out float v_alpha;
out vec3 v_rgb;
void main() {
    vec4 world = u_model * vec4(a_pos, 1.0);
    v_world = world.xyz;
    v_normal = mat3(u_model) * a_normal;
    v_view_normal = mat3(u_view) * v_normal;
    vec2 uv0_s = vec2(a_uv.x, 1.0 - a_uv.y);
    vec2 uv0_t = vec2(dot(u_uv0_mat.xy, uv0_s) + u_uv0_off.x, dot(u_uv0_mat.zw, uv0_s) + u_uv0_off.y);
    v_uv = vec2(uv0_t.x, 1.0 - uv0_t.y);
    vec2 uv1_s = vec2(a_mask_uv.x, 1.0 - a_mask_uv.y);
    vec2 uv1_t = vec2(dot(u_uv1_mat.xy, uv1_s) + u_uv1_off.x, dot(u_uv1_mat.zw, uv1_s) + u_uv1_off.y);
    v_mask_uv = vec2(uv1_t.x, 1.0 - uv1_t.y);
    v_alpha = a_alpha;
    v_rgb = a_rgb;
    vec3 pos = a_pos;
    if (u_outline > 0.0) {
        float depth = max(-(u_view * world).z, 0.0);
        float scale = max(length(mat3(u_model)[0]), 1e-6);
        float n_len = length(a_normal);
        if (n_len > 0.0) pos += a_normal / n_len * (u_outline * depth / (240.0 * u_proj11)) / scale;
    }
    gl_Position = u_mvp * vec4(pos, 1.0);
}"#;

const MESH_FS: &str = r#"#version 330 core
in vec3 v_normal;
in vec3 v_view_normal;
in vec3 v_world;
in vec2 v_uv;
in vec2 v_mask_uv;
in float v_alpha;
in vec3 v_rgb;
uniform vec3 u_color;
uniform vec3 u_eye;
uniform float u_flat;
uniform float u_highlight;
uniform float u_use_texture;
uniform float u_alpha_cutoff;
uniform float u_unlit;
uniform float u_color_scale;    // > 0: baked vertex lighting, colour = tex * rgb * scale
uniform float u_frag_on;        // 1: the game's per-pixel scene light (stage 0 = clamp(light * rgb * s0))
uniform vec3 u_light_amb;
uniform vec3 u_light_dif;
uniform vec4 u_light_vec;       // xyz = direction (w 0) or point position (w 1), model space
uniform float u_light_s0;
uniform mat4 u_model;
uniform sampler2D u_texture;
uniform sampler2D u_mask;
uniform float u_mask_channel;   // 0 none, 1 red, 2 1-red, 3 alpha, 4 1-alpha
// the game's colour combiner (monsters), see render::mesh::Tev
uniform int u_tev_count;        // 0: not used
uniform ivec4 u_tev_stage[6];   // op, three arguments (source * 3 + operand)
uniform vec4 u_tev_const[6];    // constant rgb, scale
uniform sampler2D u_tev_tex0;
uniform sampler2D u_tev_tex1;
uniform sampler2D u_tev_tex2;
uniform ivec3 u_tev_map;        // per unit: 0 uv, 1 second uv, 2 sphere environment map
uniform vec3 u_tev_amb;
uniform vec3 u_tev_dif;
uniform vec3 u_tev_dir;
uniform vec4 u_tev_vtx;         // w > 0: PrimaryColor override (outline pass)
uniform vec4 u_anim_color;      // animated material RGBA multiplier (default 1,1,1,1)
out vec4 frag;
vec2 tev_uv(int mapping) {
    if (mapping == 2) {
        vec3 vn = normalize(v_view_normal);
        return vec2(vn.x * 0.5 + 0.5, 0.5 - vn.y * 0.5);
    }
    return mapping == 1 ? v_mask_uv : v_uv;
}
vec3 tev_combine() {
    vec4 src[7];
    src[1] = texture(u_tev_tex0, tev_uv(u_tev_map.x));
    src[2] = texture(u_tev_tex1, tev_uv(u_tev_map.y));
    src[3] = texture(u_tev_tex2, tev_uv(u_tev_map.z));
    float n_dot_l = max(dot(normalize(v_normal), -normalize(u_tev_dir)), 0.0);
    src[4] = vec4(clamp(u_tev_amb + u_tev_dif * n_dot_l, 0.0, 1.0), 1.0);
    src[5] = vec4(u_tev_vtx.w > 0.0 ? u_tev_vtx.rgb : v_rgb, 1.0);
    vec3 previous = vec3(0.0);
    for (int i = 0; i < u_tev_count; i++) {
        src[0] = vec4(previous, 1.0);
        src[6] = vec4(u_tev_const[i].rgb, 1.0);
        vec3 a[3];
        for (int k = 0; k < 3; k++) {
            int code = u_tev_stage[i][k + 1];
            vec4 s = src[code / 3];
            int operand = code % 3;
            a[k] = operand == 0 ? s.rgb : vec3(operand == 1 ? s.a : 1.0 - s.a);
        }
        int op = u_tev_stage[i].x;
        vec3 r = a[0];
        if (op == 1) r = a[0] * a[1];
        else if (op == 2) r = a[0] + a[1];
        else if (op == 3) r = a[0] + a[1] - 0.5;
        else if (op == 4) r = a[0] * a[2] + a[1] * (1.0 - a[2]);
        else if (op == 5) r = a[0] * a[1] + a[2];
        else if (op == 6) r = min(a[0] + a[1], 1.0) * a[2];
        previous = clamp(r * u_tev_const[i].a, 0.0, 1.0);
    }
    return previous;
}
// the game's stage-0 colour: vertex rgb, times the per-pixel scene light when the draw has one
vec3 baked_rgb() {
    if (u_frag_on < 0.5) return v_rgb;
    // PICA fragment lighting: ambient + diffuse * max(N.L, 0), then the combiner's stage 0 clamps
    vec3 l = u_light_vec.w > 0.5
        ? normalize((u_model * vec4(u_light_vec.xyz, 1.0)).xyz - v_world)
        : normalize(-(mat3(u_model) * u_light_vec.xyz));
    vec3 nn = normalize(v_normal);
    vec3 light = clamp(u_light_amb + u_light_dif * max(dot(nn, l), 0.0), 0.0, 1.0);
    return clamp(light * v_rgb * u_light_s0, 0.0, 1.0);
}

void main() {
    vec3 base = u_color * u_anim_color.rgb;
    float alpha = u_anim_color.a;
    float tex_alpha = 1.0;
    if (u_use_texture > 0.5) {
        vec4 tex = texture(u_texture, v_uv);
        tex_alpha = tex.a;
        alpha *= tex.a;
        if (u_mask_channel > 0.5) {
            // the game's alpha combiner multiplies by this channel of a second texture
            vec4 m = texture(u_mask, v_mask_uv);
            float c = u_mask_channel < 2.5 ? m.r : m.a;
            alpha *= (u_mask_channel == 2.0 || u_mask_channel == 4.0) ? 1.0 - c : c;
        }
        alpha *= v_alpha;                         // per-vertex fade (1 when not exported)
        // negative cutoff: the game's draw has no alpha test and no blending, so clear texels still draw (monster faces)
        if (u_alpha_cutoff >= 0.0 && alpha <= max(u_alpha_cutoff, 0.02)) discard;
        if (u_alpha_cutoff < 0.0) alpha = u_anim_color.a;
        base *= tex.rgb;
    } else {
        alpha *= v_alpha;
    }
    if (u_unlit > 0.5) {                          // additive / multiply: no shading
        // the game's vertex colour still tints them (sky glow spheres: vertex rgb * constant colour)
        // and so does the scene light (torch glows in b001_101a: light * vertex rgb, then * texture * 2);
        // leaving the light out made every additive glow far too bright and lose its blue cast
        if (u_color_scale > 0.0) base = clamp(base * baked_rgb() * u_color_scale, 0.0, 1.0);
        frag = vec4(clamp(base * u_anim_color.rgb, 0.0, 1.0), clamp(alpha * u_anim_color.a, 0.0, 1.0));
        return;
    }
    vec3 n = normalize(v_normal);
    vec3 v = normalize(u_eye - v_world);
    if (dot(n, v) < 0.0) { n = -n; }              // two sided
    vec3 key = normalize(vec3(0.45, 0.78, 0.55));
    vec3 fill = normalize(vec3(-0.55, -0.25, -0.7));
    float d1 = max(dot(n, key), 0.0);
    float d2 = max(dot(n, fill), 0.0);
    float rim = pow(1.0 - max(dot(n, v), 0.0), 2.5);
    vec3 lit;
    if (u_color_scale > 0.0) {                    // the game's own baked lighting
        lit = clamp(base * baked_rgb() * u_color_scale * u_anim_color.rgb, 0.0, 1.0);
        alpha = clamp(alpha * u_anim_color.a, 0.0, 1.0);
    } else if (u_frag_on > 0.5) {                 // live character light preview on non-TEV instances
        vec3 l = u_light_vec.w > 0.5
            ? normalize((u_model * vec4(u_light_vec.xyz, 1.0)).xyz - v_world)
            : normalize(-(mat3(u_model) * u_light_vec.xyz));
        vec3 light = clamp(u_light_amb + u_light_dif * max(dot(n, l), 0.0), 0.0, 1.0);
        lit = base * light;
    } else {
        lit = base * (0.30 + 0.70 * d1 + 0.22 * d2)
            + vec3(0.20) * pow(max(dot(n, normalize(key + v)), 0.0), 48.0)
            + base * rim * 0.10;
    }
    if (u_tev_count > 0) {
        lit = tev_combine() * u_anim_color.rgb;
    }
    if (u_color_scale <= 0.0 && u_tev_count == 0) {
        lit = mix(lit, base, u_flat);
    }
    lit = mix(lit, vec3(0.95, 0.72, 0.25), u_highlight * 0.45);
    frag = vec4(lit, alpha);
}"#;

const LINE_VS: &str = r#"#version 330 core
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec3 a_color;
uniform mat4 u_mvp;
out vec3 v_color;
void main() {
    v_color = a_color;
    gl_Position = u_mvp * vec4(a_pos, 1.0);
}"#;

const LINE_FS: &str = r#"#version 330 core
in vec3 v_color;
uniform float u_alpha;
out vec4 frag;
void main() { frag = vec4(v_color, u_alpha); }"#;

/// Collision overlay lines: per vertex a front colour, a colour for walls seen from
/// behind, and the triangle normal + centre that pick between them against the eye.
const OVERLAY_VS: &str = r#"#version 330 core
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec4 a_color;
layout(location = 2) in vec4 a_back;
layout(location = 3) in vec3 a_normal;
layout(location = 4) in vec3 a_centre;
uniform mat4 u_mvp;
uniform vec3 u_eye;
out vec4 v_color;
void main() {
    v_color = dot(a_normal, u_eye - a_centre) < 0.0 ? a_back : a_color;
    gl_Position = u_mvp * vec4(a_pos, 1.0);
}"#;

const OVERLAY_FS: &str = r#"#version 330 core
in vec4 v_color;
out vec4 frag;
void main() { frag = v_color; }"#;

/// Floats per overlay vertex (see `OVERLAY_VS`).
pub const OVERLAY_STRIDE: usize = 17;

const BG_VS: &str = r#"#version 330 core
layout(location = 0) in vec2 a_pos;
void main() { gl_Position = vec4(a_pos, 0.0, 1.0); }"#;

const BG_FS: &str = r#"#version 330 core
uniform vec3 u_color;
out vec4 frag;
void main() { frag = vec4(u_color, 1.0); }"#;

#[derive(Clone, Copy, Debug)]
pub struct RenderOptions {
    pub wireframe: bool,
    pub show_grid: bool,
    pub show_axes: bool,
    pub flat: bool,
    pub highlight: bool,
    /// draw parts the game hides by default (alternate hand poses)
    pub show_hidden: bool,
    pub background: [f32; 3],
    /// Live preview overrides for map fragment lights: `(original_bch_light, edited_light)`.
    /// Only draws whose baked `frag_light` matches `original_bch_light` are overridden.
    pub light_overrides: [Option<(super::mesh::FragLight, super::mesh::FragLight)>; 4],
    /// Live preview override for 3D character/actor instances (`chara_directional`).
    pub chara_light_override: Option<super::mesh::FragLight>,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            wireframe: false,
            show_grid: true,
            show_axes: true,
            flat: false,
            highlight: false,
            show_hidden: false,
            background: [0.078, 0.086, 0.106],
            light_overrides: [None; 4],
            chara_light_override: None,
        }
    }
}

struct Buffers {
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    ebo: glow::Buffer,
    vertex_count: i32,
}

/// Per-group animated material override: UV0/UV1 delta affine transforms (in SPICA UV space) + RGBA multiplier.
#[derive(Clone, Copy, Debug)]
pub struct MatAnimOverride {
    /// [m11, m21, m12, m22, m41, m42]
    pub uv0: [f32; 6],
    /// [m11, m21, m12, m22, m41, m42]
    pub uv1: [f32; 6],
    /// RGBA multiplier
    pub color: [f32; 4],
}

impl Default for MatAnimOverride {
    fn default() -> Self {
        Self {
            uv0: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            uv1: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            color: [1.0, 1.0, 1.0, 1.0],
        }
    }
}

struct GpuGroup {
    node: String,
    tex_stem: String,
    texture: Option<glow::Texture>,
    color: [f32; 3],
    blend: Blend,
    alpha_cutoff: f32,
    hidden: bool,
    mask: Option<glow::Texture>,
    mask_channel: f32,
    tev: Option<std::sync::Arc<super::mesh::Tev>>,
    tev_tex: [Option<glow::Texture>; 3],
    color_scale: f32,
    frag_light: Option<super::mesh::FragLight>,
    priority: i32,
    index_start: i32,
    index_count: i32,
}

impl Buffers {
    unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
            gl.delete_buffer(self.ebo);
        }
    }
}

pub struct GlRenderer {
    gl: Arc<glow::Context>,
    mesh_prog: glow::Program,
    mesh_mvp: glow::UniformLocation,
    mesh_model: glow::UniformLocation,
    mesh_view: glow::UniformLocation,
    mesh_color: glow::UniformLocation,
    mesh_eye: glow::UniformLocation,
    mesh_flat: glow::UniformLocation,
    mesh_highlight: glow::UniformLocation,
    mesh_use_texture: glow::UniformLocation,
    mesh_texture: glow::UniformLocation,
    mesh_alpha_cutoff: glow::UniformLocation,
    mesh_mask: glow::UniformLocation,
    mesh_mask_channel: glow::UniformLocation,
    mesh_tev_count: glow::UniformLocation,
    mesh_tev_stage: glow::UniformLocation,
    mesh_tev_const: glow::UniformLocation,
    mesh_tev_tex: [glow::UniformLocation; 3],
    mesh_tev_map: glow::UniformLocation,
    mesh_tev_amb: glow::UniformLocation,
    mesh_tev_dif: glow::UniformLocation,
    mesh_tev_dir: glow::UniformLocation,
    mesh_tev_vtx: glow::UniformLocation,
    mesh_outline: glow::UniformLocation,
    mesh_proj11: glow::UniformLocation,
    mesh_color_scale: glow::UniformLocation,
    mesh_frag_on: glow::UniformLocation,
    mesh_light_amb: glow::UniformLocation,
    mesh_light_dif: glow::UniformLocation,
    mesh_light_vec: glow::UniformLocation,
    mesh_light_s0: glow::UniformLocation,
    mesh_unlit: glow::UniformLocation,
    mesh_uv0_mat: glow::UniformLocation,
    mesh_uv0_off: glow::UniformLocation,
    mesh_uv1_mat: glow::UniformLocation,
    mesh_uv1_off: glow::UniformLocation,
    mesh_anim_color: glow::UniformLocation,
    line_prog: glow::Program,
    line_mvp: glow::UniformLocation,
    line_alpha: glow::UniformLocation,
    overlay_prog: glow::Program,
    overlay_mvp: glow::UniformLocation,
    overlay_eye: glow::UniformLocation,
    /// collision wireframe drawn over the scene, and the key it was built for
    overlay: Option<Buffers>,
    overlay_key: u64,
    bg_prog: glow::Program,
    bg_color: glow::UniformLocation,
    bg_vao: glow::VertexArray,
    mesh: Option<Buffers>,
    groups: Vec<GpuGroup>,
    vis_overrides: std::collections::HashMap<String, bool>,
    mat_overrides: std::collections::HashMap<(String, String), MatAnimOverride>,
    lines: Option<Buffers>,
    axes: Option<Buffers>,
    mesh_color_value: [f32; 3],
    /// extra models drawn at positions (level actors): key -> buffers + groups
    models: std::collections::HashMap<String, (Buffers, Vec<GpuGroup>)>,
    /// this frame's draws: (model key, model matrix)
    instances: Vec<(String, [f32; 16])>,
    /// serial of the animated pose last written into each placed model (`update_model_vertices`)
    model_pose_serial: std::collections::HashMap<String, u64>,
    /// per-model animated material overrides (for placed 3D props/gimmicks)
    model_mat_overrides: std::collections::HashMap<String, std::collections::HashMap<(String, String), MatAnimOverride>>,
    /// per-model visibility overrides
    model_vis_overrides: std::collections::HashMap<String, std::collections::HashMap<String, bool>>,
    pub uploaded_id: u64,
    /// draws with no alpha test and no blending keep their clear texels (set by the Models panel only)
    pub keep_clear_texels: bool,
    /// serial of the last animated vertex set written over the uploaded mesh
    pub pose_serial: u64,
    pub mesh_label: String,
    pub error: Option<String>,
    pub last_drawn: usize,
    pub last_paints: u64,
    pub version: String,
}

/// Globally unique non-zero mesh IDs across all 3D panels (Editor, Models, Monsters)
/// so switching panels can never collide on `GlRenderer::uploaded_id`.
pub fn next_mesh_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl GlRenderer {
    pub fn new(gl: Arc<glow::Context>) -> Result<Self, String> {
        unsafe {
            let mesh_prog = build_program(&gl, MESH_VS, MESH_FS)?;
            let line_prog = build_program(&gl, LINE_VS, LINE_FS)?;
            let bg_prog = build_program(&gl, BG_VS, BG_FS)?;
            let overlay_prog = build_program(&gl, OVERLAY_VS, OVERLAY_FS)?;

            // single oversized triangle covers any viewport during the bg pass
            let bg_vao = gl.create_vertex_array().map_err(|e| e.to_string())?;
            let bg_vbo = gl.create_buffer().map_err(|e| e.to_string())?;
            gl.bind_vertex_array(Some(bg_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(bg_vbo));
            let verts: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, as_bytes(&verts), glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
            gl.bind_vertex_array(None);

            Ok(Self {
                mesh_mvp: uniform(&gl, mesh_prog, "u_mvp")?,
                mesh_model: uniform(&gl, mesh_prog, "u_model")?,
                mesh_view: uniform(&gl, mesh_prog, "u_view")?,
                mesh_color: uniform(&gl, mesh_prog, "u_color")?,
                mesh_eye: uniform(&gl, mesh_prog, "u_eye")?,
                mesh_flat: uniform(&gl, mesh_prog, "u_flat")?,
                mesh_highlight: uniform(&gl, mesh_prog, "u_highlight")?,
                mesh_use_texture: uniform(&gl, mesh_prog, "u_use_texture")?,
                mesh_texture: uniform(&gl, mesh_prog, "u_texture")?,
                mesh_alpha_cutoff: uniform(&gl, mesh_prog, "u_alpha_cutoff")?,
                mesh_mask: uniform(&gl, mesh_prog, "u_mask")?,
                mesh_mask_channel: uniform(&gl, mesh_prog, "u_mask_channel")?,
                mesh_tev_count: uniform(&gl, mesh_prog, "u_tev_count")?,
                mesh_tev_stage: uniform(&gl, mesh_prog, "u_tev_stage[0]")?,
                mesh_tev_const: uniform(&gl, mesh_prog, "u_tev_const[0]")?,
                mesh_tev_tex: [
                    uniform(&gl, mesh_prog, "u_tev_tex0")?,
                    uniform(&gl, mesh_prog, "u_tev_tex1")?,
                    uniform(&gl, mesh_prog, "u_tev_tex2")?,
                ],
                mesh_tev_map: uniform(&gl, mesh_prog, "u_tev_map")?,
                mesh_tev_amb: uniform(&gl, mesh_prog, "u_tev_amb")?,
                mesh_tev_dif: uniform(&gl, mesh_prog, "u_tev_dif")?,
                mesh_tev_dir: uniform(&gl, mesh_prog, "u_tev_dir")?,
                mesh_tev_vtx: uniform(&gl, mesh_prog, "u_tev_vtx")?,
                mesh_outline: uniform(&gl, mesh_prog, "u_outline")?,
                mesh_proj11: uniform(&gl, mesh_prog, "u_proj11")?,
                mesh_color_scale: uniform(&gl, mesh_prog, "u_color_scale")?,
                mesh_frag_on: uniform(&gl, mesh_prog, "u_frag_on")?,
                mesh_light_amb: uniform(&gl, mesh_prog, "u_light_amb")?,
                mesh_light_dif: uniform(&gl, mesh_prog, "u_light_dif")?,
                mesh_light_vec: uniform(&gl, mesh_prog, "u_light_vec")?,
                mesh_light_s0: uniform(&gl, mesh_prog, "u_light_s0")?,
                mesh_unlit: uniform(&gl, mesh_prog, "u_unlit")?,
                mesh_uv0_mat: uniform(&gl, mesh_prog, "u_uv0_mat")?,
                mesh_uv0_off: uniform(&gl, mesh_prog, "u_uv0_off")?,
                mesh_uv1_mat: uniform(&gl, mesh_prog, "u_uv1_mat")?,
                mesh_uv1_off: uniform(&gl, mesh_prog, "u_uv1_off")?,
                mesh_anim_color: uniform(&gl, mesh_prog, "u_anim_color")?,
                line_mvp: uniform(&gl, line_prog, "u_mvp")?,
                line_alpha: uniform(&gl, line_prog, "u_alpha")?,
                bg_color: uniform(&gl, bg_prog, "u_color")?,
                overlay_mvp: uniform(&gl, overlay_prog, "u_mvp")?,
                overlay_eye: uniform(&gl, overlay_prog, "u_eye")?,
                overlay_prog,
                overlay: None,
                overlay_key: 0,
                mesh_prog,
                line_prog,
                bg_prog,
                bg_vao,
                mesh: None,
                groups: Vec::new(),
                vis_overrides: Default::default(),
                mat_overrides: Default::default(),
                lines: None,
                axes: None,
                mesh_color_value: [0.8, 0.79, 0.76],
                models: Default::default(),
                instances: Vec::new(),
                model_pose_serial: Default::default(),
                model_mat_overrides: Default::default(),
                model_vis_overrides: Default::default(),
                uploaded_id: 0,
                keep_clear_texels: false,
                pose_serial: 0,
                mesh_label: String::new(),
                error: None,
                last_drawn: 0,
                last_paints: 0,
                version: gl.get_parameter_string(glow::VERSION),
                gl,
            })
        }
    }

    pub fn has_mesh(&self) -> bool {
        self.mesh.is_some()
    }

    pub fn has_model(&self, key: &str) -> bool {
        self.models.contains_key(key)
    }

    fn build_gpu_group(&self, group: &crate::render::mesh::MeshGroup, keep_clear_texels: bool, hide_default_mat: bool) -> GpuGroup {
        let texture = group
            .texture_path
            .as_deref()
            .and_then(|path| self.load_texture(path, group.wrap, group.filter).ok());
        // Opaque actor meshes with no alpha test or mask keep clear texels (e.g. colored Tockle eyes, monster faces).
        // a combiner draw reads texture alpha as a reflection mask, so clear texels are not holes
        let no_test = (keep_clear_texels || group.tev.is_some()) && group.blend == Blend::Opaque && group.alpha_cutoff == 0.0 && group.mask_path.is_none();
        let tev_tex = std::array::from_fn(|i| {
            let unit = group.tev.as_ref()?.units[i].as_ref()?;
            self.load_texture(&unit.path, unit.wrap, Filter::DEFAULT).ok()
        });
        let tex_stem = group
            .texture_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        GpuGroup {
            node: group.node.clone(),
            tex_stem,
            texture,
            color: group.color,
            blend: group.blend,
            alpha_cutoff: if no_test { -1.0 } else { group.alpha_cutoff },
            // untextured leftovers (ground-shadow decals or water-shimmer additive passes the exporter could not texture)
            // draw as blinding white sheets; untextured draws coloured by their vertices (sky glow spheres, x004_001a)
            // or driven by a TEV combiner are real
            hidden: group.hidden
                || (hide_default_mat
                    && texture.is_none()
                    && group.tev.is_none()
                    && group.color_scale <= 0.0
                    && (group.material == "default_mat" || group.blend == Blend::Additive)),
            mask: group
                .mask_path
                .as_deref()
                .and_then(|path| self.load_texture(path, group.mask_wrap.unwrap_or(group.wrap), Filter::DEFAULT).ok()),
            mask_channel: group.mask_channel.code(),
            tev: group.tev.clone(),
            tev_tex,
            color_scale: group.color_scale,
            frag_light: group.frag_light,
            priority: group.priority,
            index_start: group.index_start as i32,
            index_count: group.index_count as i32,
        }
    }

    fn fallback_group(mesh: &Mesh) -> GpuGroup {
        GpuGroup {
            node: String::new(),
            tex_stem: String::new(),
            texture: None,
            color: mesh.color,
            blend: Blend::Opaque,
            alpha_cutoff: 0.0,
            hidden: false,
            mask: None,
            mask_channel: 0.0,
            tev: None,
            tev_tex: [None; 3],
            color_scale: 0.0,
            frag_light: None,
            priority: 0,
            index_start: 0,
            index_count: mesh.indices.len() as i32,
        }
    }

    pub fn set_vis_overrides(&mut self, vis: Option<&std::collections::HashMap<String, bool>>) {
        self.vis_overrides.clear();
        if let Some(map) = vis {
            self.vis_overrides.extend(map.iter().map(|(k, &v)| (k.clone(), v)));
        }
    }

    pub fn set_mat_overrides(&mut self, mats: Option<&std::collections::HashMap<(String, String), MatAnimOverride>>) {
        self.mat_overrides.clear();
        if let Some(map) = mats {
            self.mat_overrides.extend(map.iter().map(|(k, &v)| (k.clone(), v)));
        }
    }

    pub fn set_model_anim_overrides(
        &mut self,
        mats: std::collections::HashMap<String, std::collections::HashMap<(String, String), MatAnimOverride>>,
        vis: std::collections::HashMap<String, std::collections::HashMap<String, bool>>,
    ) {
        self.model_mat_overrides = mats;
        self.model_vis_overrides = vis;
    }

    /// Uploads a model that is drawn at several positions (see `set_instances`).
    pub fn upload_model(&mut self, key: &str, mesh: &Mesh) -> Result<(), String> {
        let buffers = self.upload_mesh(&mesh.vertices, &mesh.indices)?;
        let mut groups: Vec<GpuGroup> = mesh
            .groups
            .iter()
            .map(|g| self.build_gpu_group(g, true, true))
            .collect();
        if groups.is_empty() {
            groups.push(Self::fallback_group(mesh));
        }
        self.models.insert(key.to_string(), (buffers, groups));
        Ok(())
    }

    /// Overwrites a placed model's vertices (same layout and count) with an animated pose.
    pub fn update_model_vertices(&mut self, key: &str, serial: u64, data: &[f32]) {
        if self.model_pose_serial.get(key) == Some(&serial) {
            return;
        }
        let Some((buffers, _)) = self.models.get(key) else { return };
        if data.len() / STRIDE != buffers.vertex_count as usize {
            return;
        }
        unsafe {
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffers.vbo));
            self.gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, as_bytes(data));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
        self.model_pose_serial.insert(key.to_string(), serial);
    }

    pub fn set_instances(&mut self, instances: Vec<(String, [f32; 16])>) {
        self.instances = instances;
    }

    /// Unload the currently uploaded main mesh, grid, axes and textures from the GPU.
    pub fn clear_mesh(&mut self) {
        unsafe {
            if let Some(old) = self.mesh.take() {
                old.destroy(&self.gl);
            }
            if let Some(old) = self.lines.take() {
                old.destroy(&self.gl);
            }
            if let Some(old) = self.axes.take() {
                old.destroy(&self.gl);
            }
            for group in self.groups.drain(..) {
                for tex in [group.texture, group.mask].into_iter().chain(group.tev_tex).flatten() {
                    self.gl.delete_texture(tex);
                }
            }
        }
        self.vis_overrides.clear();
        self.mat_overrides.clear();
        self.mesh_label.clear();
        self.uploaded_id = 0;
        self.pose_serial = 0;
        self.last_drawn = 0;
    }

    /// Upload a mesh and rebuild the matching ground grid / axes.
    pub fn upload(&mut self, id: u64, mesh: &Mesh) -> Result<(), String> {
        self.clear_mesh();
        self.mesh = Some(self.upload_mesh(&mesh.vertices, &mesh.indices)?);
        let keep_clear = self.keep_clear_texels;
        self.groups = mesh
            .groups
            .iter()
            .map(|g| self.build_gpu_group(g, keep_clear, !keep_clear))
            .collect();
        if self.groups.is_empty() {
            self.groups.push(Self::fallback_group(mesh));
        }
        let (grid, axes) = self.grid_geometry(&mesh.bounds);
        self.lines = Some(self.upload_vertices(&grid, &[])?);
        self.axes = Some(self.upload_vertices(&axes, &[])?);
        self.vis_overrides.clear();
        self.mat_overrides.clear();
        self.mesh_label = mesh.name.clone();
        self.mesh_color_value = mesh.color;
        self.uploaded_id = id;
        self.pose_serial = 0;
        Ok(())
    }

    /// Overwrites the uploaded mesh's vertices (same layout and count) with an
    /// animated pose, without touching textures or indices.
    pub fn update_vertices(&mut self, serial: u64, data: &[f32]) {
        let Some(buffers) = self.mesh.as_ref() else { return };
        if data.len() / STRIDE != buffers.vertex_count as usize {
            return;
        }
        unsafe {
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffers.vbo));
            self.gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, as_bytes(data));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
        self.pose_serial = serial;
    }

    /// Replace the overlay lines (`OVERLAY_STRIDE` floats per vertex, pairs = segments)
    /// unless `key` is the set already uploaded. `None` removes them.
    pub fn set_overlay(&mut self, lines: Option<(u64, &[f32])>) {
        let key = lines.map_or(0, |(k, _)| k);
        if key == self.overlay_key && (key == 0) == self.overlay.is_none() {
            return;
        }
        unsafe {
            if let Some(old) = self.overlay.take() {
                old.destroy(&self.gl);
            }
        }
        self.overlay_key = key;
        let Some((_, data)) = lines else { return };
        if data.is_empty() {
            return;
        }
        unsafe {
            let (Ok(vao), Ok(vbo), Ok(ebo)) = (self.gl.create_vertex_array(), self.gl.create_buffer(), self.gl.create_buffer()) else { return };
            self.gl.bind_vertex_array(Some(vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            self.gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, as_bytes(data), glow::STATIC_DRAW);
            let stride = (OVERLAY_STRIDE * 4) as i32;
            for (location, size, offset) in [(0u32, 3i32, 0i32), (1, 4, 12), (2, 4, 28), (3, 3, 44), (4, 3, 56)] {
                self.gl.enable_vertex_attrib_array(location);
                self.gl.vertex_attrib_pointer_f32(location, size, glow::FLOAT, false, stride, offset);
            }
            self.gl.bind_vertex_array(None);
            self.overlay = Some(Buffers { vao, vbo, ebo, vertex_count: (data.len() / OVERLAY_STRIDE) as i32 });
        }
    }

    fn upload_mesh(&self, data: &[f32], indices: &[u32]) -> Result<Buffers, String> {
        unsafe {
            let vao = self.gl.create_vertex_array().map_err(|e| e.to_string())?;
            let vbo = self.gl.create_buffer().map_err(|e| e.to_string())?;
            let ebo = self.gl.create_buffer().map_err(|e| e.to_string())?;
            self.gl.bind_vertex_array(Some(vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            self.gl
                .buffer_data_u8_slice(glow::ARRAY_BUFFER, as_bytes(data), glow::STATIC_DRAW);
            self.gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
            self.gl
                .buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, as_bytes(indices), glow::STATIC_DRAW);
            let stride = (STRIDE * 4) as i32;
            for (location, size, offset) in [(0, 3, 0), (1, 3, 12), (2, 2, 24), (3, 2, 32), (4, 1, 40), (5, 3, 44)] {
                self.gl.enable_vertex_attrib_array(location);
                self.gl
                    .vertex_attrib_pointer_f32(location, size, glow::FLOAT, false, stride, offset);
            }
            self.gl.bind_vertex_array(None);
            Ok(Buffers {
                vao,
                vbo,
                ebo,
                vertex_count: (data.len() / STRIDE) as i32,
            })
        }
    }

    /// `filter` is the game's sampler filter (mag, min). Nearest everywhere made scrolling glows (torch light
    /// in b001_101a, a 16 px texture) jump texel by texel; the game filters linearly and mips most textures.
    fn load_texture(&self, path: &Path, wrap: [Wrap; 2], filter: [Filter; 2]) -> Result<glow::Texture, String> {
        let gl_wrap = |w: Wrap| match w {
            Wrap::Repeat => glow::REPEAT,
            Wrap::Mirror => glow::MIRRORED_REPEAT,
            Wrap::Clamp => glow::CLAMP_TO_EDGE,
        } as i32;
        let gl_filter = |f: Filter| match f {
            Filter::Nearest => glow::NEAREST,
            Filter::Linear => glow::LINEAR,
            Filter::NearestMipNearest => glow::NEAREST_MIPMAP_NEAREST,
            Filter::LinearMipNearest => glow::LINEAR_MIPMAP_NEAREST,
            Filter::NearestMipLinear => glow::NEAREST_MIPMAP_LINEAR,
            Filter::LinearMipLinear => glow::LINEAR_MIPMAP_LINEAR,
        } as i32;
        // magnification has no mip levels
        let mag = match filter[0] {
            Filter::Nearest | Filter::NearestMipNearest | Filter::NearestMipLinear => glow::NEAREST,
            _ => glow::LINEAR,
        } as i32;
        // normally decoded already by the loader thread (`mesh::predecode_textures`)
        let image = match crate::render::mesh::decoded_texture(path) {
            Some(img) => img,
            None => std::sync::Arc::new(image::open(path).map_err(|e| format!("{path:?}: {e}"))?.to_rgba8()),
        };
        let (width, height) = image.dimensions();
        unsafe {
            let texture = self.gl.create_texture().map_err(|e| e.to_string())?;
            self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, gl_filter(filter[1]));
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, mag);
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, gl_wrap(wrap[0]));
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, gl_wrap(wrap[1]));
            self.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(image.as_raw())),
            );
            if filter[1].uses_mips() {
                self.gl.generate_mipmap(glow::TEXTURE_2D);
            }
            self.gl.bind_texture(glow::TEXTURE_2D, None);
            Ok(texture)
        }
    }

    fn upload_vertices(&self, data: &[f32], indices: &[u32]) -> Result<Buffers, String> {
        unsafe {
            let vao = self.gl.create_vertex_array().map_err(|e| e.to_string())?;
            let vbo = self.gl.create_buffer().map_err(|e| e.to_string())?;
            let ebo = self.gl.create_buffer().map_err(|e| e.to_string())?;
            self.gl.bind_vertex_array(Some(vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            self.gl
                .buffer_data_u8_slice(glow::ARRAY_BUFFER, as_bytes(data), glow::STATIC_DRAW);
            self.gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
            self.gl
                .buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, as_bytes(indices), glow::STATIC_DRAW);
            self.gl.enable_vertex_attrib_array(0);
            self.gl
                .vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
            self.gl.enable_vertex_attrib_array(1);
            self.gl
                .vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, 24, 12);
            self.gl.bind_vertex_array(None);
            Ok(Buffers {
                vao,
                vbo,
                ebo,
                vertex_count: (data.len() / 6) as i32,
            })
        }
    }

    /// A grid sized to the model, plus coloured origin axes.
    fn grid_geometry(&self, bounds: &crate::render::mesh::Bounds) -> (Vec<f32>, Vec<f32>) {
        let radius = bounds.radius().max(1e-3);
        let step = 10f32.powf((radius.max(0.5) / 4.0).log10().floor());
        let extent = (radius * 1.6 / step).ceil() * step;
        let divisions = (extent / step).round().clamp(1.0, 60.0) as i32;
        let base_y = bounds.min.y.min(0.0) - step * 0.001;
        let mut grid: Vec<f32> = Vec::new();
        let mut push = |a: Vec3, b: Vec3, c: [f32; 3]| {
            grid.extend_from_slice(&[a.x, a.y, a.z, c[0], c[1], c[2]]);
            grid.extend_from_slice(&[b.x, b.y, b.z, c[0], c[1], c[2]]);
        };
        let color = [0.42f32, 0.46, 0.54];
        let axis_color = [0.85f32, 0.88, 0.95];
        for i in -divisions..=divisions {
            let t = i as f32 * step;
            let c = if i == 0 { axis_color } else { color };
            push(Vec3::new(t, base_y, -extent), Vec3::new(t, base_y, extent), c);
            push(Vec3::new(-extent, base_y, t), Vec3::new(extent, base_y, t), c);
        }
        let mut axes: Vec<f32> = Vec::new();
        let mut push_axis = |a: Vec3, b: Vec3, c: [f32; 3]| {
            axes.extend_from_slice(&[a.x, a.y, a.z, c[0], c[1], c[2]]);
            axes.extend_from_slice(&[b.x, b.y, b.z, c[0], c[1], c[2]]);
        };
        let o = Vec3::new(0.0, base_y, 0.0);
        let l = radius * 0.85;
        push_axis(o, Vec3::new(l, base_y, 0.0), [0.91, 0.35, 0.32]);
        push_axis(o, Vec3::new(0.0, base_y + l, 0.0), [0.37, 0.83, 0.60]);
        push_axis(o, Vec3::new(0.0, base_y, l), [0.45, 0.65, 0.98]);
        (grid, axes)
    }

    /// Draw every group of one model (opaque first, then see-through) with the uniforms already set.
    /// Returns the index count drawn.
    fn draw_groups(
        &self,
        gl: &glow::Context,
        buffers: &Buffers,
        groups: &[GpuGroup],
        opts: &RenderOptions,
        vis: Option<&std::collections::HashMap<String, bool>>,
        mats: Option<&std::collections::HashMap<(String, String), MatAnimOverride>>,
        is_instance: bool,
    ) -> i32 {
        unsafe {
                    gl.bind_vertex_array(Some(buffers.vao));
                    gl.uniform_1_i32(Some(&self.mesh_texture), 0);
                    gl.uniform_1_i32(Some(&self.mesh_mask), 1);
                    for (i, location) in self.mesh_tev_tex.iter().enumerate() {
                        gl.uniform_1_i32(Some(location), 2 + i as i32);
                    }
                    let mut drawn = 0i32;
                    let lookup_mo = |group: &GpuGroup| -> MatAnimOverride {
                        mats.filter(|m| !m.is_empty())
                            .and_then(|m| {
                                m.get(&(group.node.clone(), group.tex_stem.clone()))
                                    .or_else(|| m.get(&(String::new(), group.tex_stem.clone())))
                                    .or_else(|| m.get(&(group.node.clone(), String::new())))
                            })
                            .copied()
                            .unwrap_or_default()
                    };
                    // the game's order: opaque first, then see-through draws without depth writes
                    let passes = [Blend::Opaque, Blend::Alpha, Blend::Multiply, Blend::Additive];
                    // inside a pass the game's mesh priority decides the order (stable: file order otherwise)
                    let mut ordered: Vec<(Blend, &GpuGroup)> = Vec::with_capacity(groups.len());
                    for pass in passes {
                        let start = ordered.len();
                        ordered.extend(
                            groups
                                .iter()
                                .filter(|g| {
                                    let eff_blend = if g.blend == Blend::Opaque && lookup_mo(g).color[3] < 0.999 {
                                        Blend::Alpha
                                    } else {
                                        g.blend
                                    };
                                    eff_blend == pass
                                })
                                .map(|g| (pass, g)),
                        );
                        if pass != Blend::Opaque {
                            ordered[start..].sort_by_key(|(_, g)| g.priority);
                        }
                    }
                    for (pass, group) in ordered
                    {
                        let hidden = match vis.filter(|_| !group.node.is_empty()) {
                            Some(map) => match map.get(&group.node) {
                                Some(&v) => !v,
                                None => group.hidden && !is_unmentioned_variant_fallback(groups.iter().map(|g| (g.node.as_str(), g.hidden)), map, &group.node),
                            },
                            None => group.hidden,
                        };
                        if group.index_count <= 0 || (hidden && !opts.show_hidden) {
                            continue;
                        }
                        match pass {
                            Blend::Opaque => {
                                gl.disable(glow::BLEND);
                                gl.depth_mask(true);
                            }
                            Blend::Alpha => {
                                gl.enable(glow::BLEND);
                                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                                gl.depth_mask(false);
                            }
                            Blend::Additive => {
                                gl.enable(glow::BLEND);
                                gl.blend_func(glow::SRC_ALPHA, glow::ONE);
                                gl.depth_mask(false);
                            }
                            Blend::Multiply => {
                                gl.enable(glow::BLEND);
                                gl.blend_func(glow::DST_COLOR, glow::ZERO);
                                gl.depth_mask(false);
                            }
                        }
                        let unlit = matches!(pass, Blend::Additive | Blend::Multiply) && !opts.wireframe;
                        gl.uniform_1_f32(Some(&self.mesh_unlit), if unlit { 1.0 } else { 0.0 });
                        gl.uniform_1_f32(Some(&self.mesh_alpha_cutoff), group.alpha_cutoff);
                        // flat shading / wireframe inspect geometry, so they keep the viewer's own light
                        let baked = if opts.flat || opts.wireframe { 0.0 } else { group.color_scale };
                        gl.uniform_1_f32(Some(&self.mesh_color_scale), baked);
                        let eff_fl = if is_instance {
                            if !opts.flat && !opts.wireframe {
                                opts.chara_light_override
                            } else {
                                None
                            }
                        } else {
                            group.frag_light.filter(|_| baked > 0.0).map(|orig| {
                                // Match this draw's baked frag_light against each BCH light override's original color.
                                let mut best: Option<(f32, super::mesh::FragLight)> = None;
                                for entry in opts.light_overrides.iter().flatten() {
                                    let (ref o, edited) = *entry;
                                    let diff = (orig.ambient[0] - o.ambient[0]).abs()
                                        + (orig.ambient[1] - o.ambient[1]).abs()
                                        + (orig.ambient[2] - o.ambient[2]).abs()
                                        + (orig.diffuse[0] - o.diffuse[0]).abs()
                                        + (orig.diffuse[1] - o.diffuse[1]).abs()
                                        + (orig.diffuse[2] - o.diffuse[2]).abs();
                                    if diff < 0.08 && best.is_none_or(|(bd, _)| diff < bd) {
                                        let mut ov = edited;
                                        ov.stage0_scale = orig.stage0_scale;
                                        best = Some((diff, ov));
                                    }
                                }
                                best.map(|(_, ov)| ov).unwrap_or(orig)
                            })
                        };
                        match eff_fl {
                            Some(fl) => {
                                gl.uniform_1_f32(Some(&self.mesh_frag_on), 1.0);
                                gl.uniform_3_f32(Some(&self.mesh_light_amb), fl.ambient[0], fl.ambient[1], fl.ambient[2]);
                                gl.uniform_3_f32(Some(&self.mesh_light_dif), fl.diffuse[0], fl.diffuse[1], fl.diffuse[2]);
                                gl.uniform_4_f32(
                                    Some(&self.mesh_light_vec),
                                    fl.vec[0],
                                    fl.vec[1],
                                    fl.vec[2],
                                    if fl.point { 1.0 } else { 0.0 },
                                );
                                gl.uniform_1_f32(Some(&self.mesh_light_s0), fl.stage0_scale);
                            }
                            None => gl.uniform_1_f32(Some(&self.mesh_frag_on), 0.0),
                        }
                        match group.mask {
                            Some(mask) => {
                                gl.active_texture(glow::TEXTURE1);
                                gl.bind_texture(glow::TEXTURE_2D, Some(mask));
                                gl.uniform_1_f32(Some(&self.mesh_mask_channel), group.mask_channel);
                            }
                            None => gl.uniform_1_f32(Some(&self.mesh_mask_channel), 0.0),
                        }
                        // flat shading / wireframe inspect geometry: no combiner
                        let tev = group.tev.as_deref().filter(|_| !opts.flat && !opts.wireframe);
                        gl.uniform_1_i32(Some(&self.mesh_tev_count), tev.map_or(0, |t| t.stages.len() as i32));
                        // outline shells are inverted hulls: without the game's culling they cover the body
                        if group.tev.as_ref().is_some_and(|t| t.cull_back) && !opts.wireframe {
                            gl.enable(glow::CULL_FACE);
                            gl.cull_face(glow::BACK);
                        } else {
                            gl.disable(glow::CULL_FACE);
                        }
                        if let Some(tev) = tev {
                            let mut stages = [0i32; 24];
                            let mut constants = [0f32; 24];
                            for (i, st) in tev.stages.iter().enumerate() {
                                stages[i * 4..i * 4 + 4].copy_from_slice(&[st.op, st.args[0], st.args[1], st.args[2]]);
                                let c = st.constant;
                                constants[i * 4..i * 4 + 4].copy_from_slice(&[c[0], c[1], c[2], st.scale]);
                            }
                            gl.uniform_4_i32_slice(Some(&self.mesh_tev_stage), &stages);
                            gl.uniform_4_f32_slice(Some(&self.mesh_tev_const), &constants);
                            let mut mapping = [0i32; 3];
                            for (i, (unit, tex)) in tev.units.iter().zip(group.tev_tex).enumerate() {
                                mapping[i] = unit.as_ref().map_or(0, |u| u.mapping);
                                gl.active_texture(glow::TEXTURE2 + i as u32);
                                gl.bind_texture(glow::TEXTURE_2D, tex);
                            }
                            gl.uniform_3_i32(Some(&self.mesh_tev_map), mapping[0], mapping[1], mapping[2]);
                            let [a, d, v] = if let Some(ov) = opts.chara_light_override {
                                [ov.ambient, ov.diffuse, ov.vec]
                            } else {
                                [tev.ambient, tev.diffuse, tev.direction]
                            };
                            gl.uniform_3_f32(Some(&self.mesh_tev_amb), a[0], a[1], a[2]);
                            gl.uniform_3_f32(Some(&self.mesh_tev_dif), d[0], d[1], d[2]);
                            gl.uniform_3_f32(Some(&self.mesh_tev_dir), v[0], v[1], v[2]);
                        }
                        let mo = mats
                            .filter(|m| !m.is_empty())
                            .and_then(|m| {
                                m.get(&(group.node.clone(), group.tex_stem.clone()))
                                    .or_else(|| m.get(&(String::new(), group.tex_stem.clone())))
                                    .or_else(|| m.get(&(group.node.clone(), String::new())))
                            })
                            .copied()
                            .unwrap_or_default();
                        gl.uniform_4_f32(Some(&self.mesh_uv0_mat), mo.uv0[0], mo.uv0[1], mo.uv0[2], mo.uv0[3]);
                        gl.uniform_2_f32(Some(&self.mesh_uv0_off), mo.uv0[4], mo.uv0[5]);
                        gl.uniform_4_f32(Some(&self.mesh_uv1_mat), mo.uv1[0], mo.uv1[1], mo.uv1[2], mo.uv1[3]);
                        gl.uniform_2_f32(Some(&self.mesh_uv1_off), mo.uv1[4], mo.uv1[5]);
                        gl.uniform_4_f32(Some(&self.mesh_anim_color), mo.color[0], mo.color[1], mo.color[2], mo.color[3]);
                        gl.uniform_3_f32(
                            Some(&self.mesh_color),
                            group.color[0],
                            group.color[1],
                            group.color[2],
                        );
                        gl.active_texture(glow::TEXTURE0);
                        match group.texture {
                            Some(tex) => {
                                gl.uniform_1_f32(Some(&self.mesh_use_texture), 1.0);
                                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                            }
                            None => {
                                gl.uniform_1_f32(Some(&self.mesh_use_texture), 0.0);
                                gl.bind_texture(glow::TEXTURE_2D, None);
                            }
                        }
                        let outline = tev.filter(|t| t.outline > 0.0);
                        if !outline.is_some_and(|t| t.outline_only) {
                            gl.draw_elements(glow::TRIANGLES, group.index_count, glow::UNSIGNED_INT, group.index_start * 4);
                        }
                        if let Some(t) = outline {
                            // inverted hull: the shell is the body's own geometry pushed outwards, back faces only
                            gl.uniform_1_f32(Some(&self.mesh_outline), t.outline);
                            let c = t.outline_rgb;
                            gl.uniform_4_f32(Some(&self.mesh_tev_vtx), c[0], c[1], c[2], 1.0);
                            gl.enable(glow::CULL_FACE);
                            gl.cull_face(glow::FRONT);
                            gl.draw_elements(glow::TRIANGLES, group.index_count, glow::UNSIGNED_INT, group.index_start * 4);
                            gl.uniform_1_f32(Some(&self.mesh_outline), 0.0);
                            gl.uniform_4_f32(Some(&self.mesh_tev_vtx), 0.0, 0.0, 0.0, 0.0);
                        }
                        drawn += group.index_count;
                    }
                    gl.disable(glow::CULL_FACE);

            drawn
        }
    }

    /// Draw one frame into an offscreen framebuffer of `w` x `h` and read it back: RGBA rows, top row first.
    /// Used for previews (Level card gallery). Restores the framebuffer, viewport and scissor test it found.
    pub fn render_offscreen(&mut self, w: i32, h: i32, camera: &Camera, opts: &RenderOptions) -> Result<Vec<u8>, String> {
        let gl = self.gl.clone();
        unsafe {
            let prev_fb = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            let mut prev_vp = [0i32; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_vp);
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            let fbo = gl.create_framebuffer()?;
            let color = gl.create_texture()?;
            let depth = gl.create_renderbuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.bind_texture(glow::TEXTURE_2D, Some(color));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(color), 0);
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT24, w, h);
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(depth));
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            let mut out = vec![0u8; (w * h * 4) as usize];
            let result = if status == glow::FRAMEBUFFER_COMPLETE {
                gl.disable(glow::SCISSOR_TEST);
                self.paint([0, 0, w, h], camera, opts);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                gl.read_pixels(0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut out)));
                // GL rows start at the bottom
                let row = (w * 4) as usize;
                let mut flipped = vec![0u8; out.len()];
                for y in 0..h as usize {
                    flipped[y * row..(y + 1) * row].copy_from_slice(&out[(h as usize - 1 - y) * row..(h as usize - y) * row]);
                }
                for px in flipped.chunks_mut(4) {
                    px[3] = 255;
                }
                Ok(flipped)
            } else {
                Err(format!("offscreen framebuffer incomplete (0x{status:X})"))
            };
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fb);
            gl.delete_framebuffer(fbo);
            gl.delete_texture(color);
            gl.delete_renderbuffer(depth);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.viewport(prev_vp[0], prev_vp[1], prev_vp[2], prev_vp[3]);
            if scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
            result
        }
    }

    /// Draw one frame into the current framebuffer viewport.
    ///
    /// `viewport` is `[x, y_from_bottom, width, height]` in physical pixels.
    pub fn paint(
        &mut self,
        viewport: [i32; 4],
        camera: &Camera,
        opts: &RenderOptions,
    ) {
        let gl = self.gl.clone();
        self.last_paints += 1;
        let aspect = viewport[2] as f32 / viewport[3].max(1) as f32;
        let view = camera.view_matrix();
        let mvp = camera.proj_matrix(aspect).mul(view);
        let eye = camera.eye();
        unsafe {
            gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.disable(glow::CULL_FACE);
            gl.depth_mask(true);
            gl.depth_func(glow::LEQUAL);

            // background
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::BLEND);
            gl.use_program(Some(self.bg_prog));
            gl.uniform_3_f32(Some(&self.bg_color), opts.background[0], opts.background[1], opts.background[2]);
            gl.bind_vertex_array(Some(self.bg_vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // grid + axes
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.enable(glow::DEPTH_TEST);
            gl.use_program(Some(self.line_prog));
            gl.uniform_matrix_4_f32_slice(Some(&self.line_mvp), false, &mvp.0);
            if opts.show_grid
                && let Some(b) = &self.lines {
                    gl.uniform_1_f32(Some(&self.line_alpha), 0.5);
                    gl.bind_vertex_array(Some(b.vao));
                    gl.draw_arrays(glow::LINES, 0, b.vertex_count);
                }
            if opts.show_axes
                && let Some(b) = &self.axes {
                    gl.uniform_1_f32(Some(&self.line_alpha), 0.95);
                    gl.bind_vertex_array(Some(b.vao));
                    gl.line_width(2.0);
                    gl.draw_arrays(glow::LINES, 0, b.vertex_count);
                    gl.line_width(1.0);
                }

            // mesh
            if let Some(b) = &self.mesh {
                gl.disable(glow::BLEND);
                gl.use_program(Some(self.mesh_prog));
                gl.uniform_matrix_4_f32_slice(Some(&self.mesh_mvp), false, &mvp.0);
                let model = crate::math::Mat4::identity();
                gl.uniform_matrix_4_f32_slice(Some(&self.mesh_model), false, &model.0);
                gl.uniform_matrix_4_f32_slice(Some(&self.mesh_view), false, &view.0);
                gl.uniform_1_f32(Some(&self.mesh_proj11), 1.0 / (camera.fov.to_radians() * 0.5).tan());
                gl.uniform_3_f32(Some(&self.mesh_eye), eye.x, eye.y, eye.z);
                let color = self.mesh_color_value;
                gl.uniform_3_f32(Some(&self.mesh_color), color[0], color[1], color[2]);
                gl.uniform_1_f32(Some(&self.mesh_flat), if opts.flat { 1.0 } else { 0.0 });
                gl.uniform_1_f32(
                    Some(&self.mesh_highlight),
                    if opts.highlight { 1.0 } else { 0.0 },
                );
                gl.polygon_mode(
                    glow::FRONT_AND_BACK,
                    if opts.wireframe { glow::LINE } else { glow::FILL },
                );
                let drawn = self.draw_groups(&gl, b, &self.groups, opts, Some(&self.vis_overrides), Some(&self.mat_overrides), false);
                self.last_drawn = (drawn / 3).max(0) as usize;
                gl.depth_mask(true);
                // actors and other placed models: same program, a model matrix per instance
                for (key, matrix) in &self.instances {
                    let Some((buffers, groups)) = self.models.get(key) else { continue };
                    let model = crate::math::Mat4(*matrix);
                    let placed = mvp.mul(model);
                    gl.uniform_matrix_4_f32_slice(Some(&self.mesh_mvp), false, &placed.0);
                    gl.uniform_matrix_4_f32_slice(Some(&self.mesh_model), false, &model.0);
                    let m_vis = self.model_vis_overrides.get(key);
                    let m_mat = self.model_mat_overrides.get(key);
                    self.draw_groups(&gl, buffers, groups, opts, m_vis, m_mat, true);
                    gl.depth_mask(true);
                }
                gl.uniform_matrix_4_f32_slice(Some(&self.mesh_mvp), false, &mvp.0);
                gl.disable(glow::BLEND);
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.polygon_mode(glow::FRONT_AND_BACK, glow::FILL);
            }

            // collision wireframe: over everything, like the egui overlay it replaces
            if let Some(b) = &self.overlay {
                gl.disable(glow::DEPTH_TEST);
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                gl.use_program(Some(self.overlay_prog));
                gl.uniform_matrix_4_f32_slice(Some(&self.overlay_mvp), false, &mvp.0);
                gl.uniform_3_f32(Some(&self.overlay_eye), eye.x, eye.y, eye.z);
                gl.bind_vertex_array(Some(b.vao));
                gl.draw_arrays(glow::LINES, 0, b.vertex_count);
            }

            // leave egui a clean slate
            gl.bind_vertex_array(None);
            gl.use_program(None);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::BLEND);
        }
    }
}

fn as_bytes<T>(data: &[T]) -> &[u8] {
    unsafe {
        std::slice::from_raw_parts(data.as_ptr() as *const u8, std::mem::size_of_val(data))
    }
}

unsafe fn build_program(gl: &glow::Context, vs: &str, fs: &str) -> Result<glow::Program, String> {
    unsafe {
        let program = gl.create_program().map_err(|e| e.to_string())?;
        let mut shaders = Vec::new();
        for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
            let shader = gl.create_shader(kind).map_err(|e| e.to_string())?;
            gl.shader_source(shader, src);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                return Err(format!("shader compile error: {}", gl.get_shader_info_log(shader)));
            }
            gl.attach_shader(program, shader);
            shaders.push(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(format!("link error: {}", gl.get_program_info_log(program)));
        }
        for shader in shaders {
            gl.detach_shader(program, shader);
            gl.delete_shader(shader);
        }
        Ok(program)
    }
}

unsafe fn uniform(
    gl: &glow::Context,
    program: glow::Program,
    name: &str,
) -> Result<glow::UniformLocation, String> {
    unsafe {
        gl.get_uniform_location(program, name)
            .ok_or_else(|| format!("missing uniform {name}"))
    }
}

/// Splits a numbered mesh-variant node like `m032_Hand_R_02_MS` or `m032_Hand_R_02_MS_Outline`
/// into `(group_prefix, variant_digits, is_outline)`.
fn split_variant_node(node: &str) -> Option<(&str, &str, bool)> {
    let (base, outline) = match node.strip_suffix("_Outline") {
        Some(b) => (b, true),
        None => (node, false),
    };
    let stem = base.strip_suffix("_MS")?;
    let (prefix, digits) = stem.rsplit_once('_')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((prefix, digits, outline))
}

/// Some retail field `_base` visibility clips (e.g. `m032_fld`, `m057_fld`, `m060_fld`, `m094_fld`)
/// explicitly hide every other variant of a numbered body-part group (`01`, `03`, `04` = `false`) and
/// omit the intended active variant (`02`) because the BCH exporter stripped its constant-`true` track,
/// even though the model BCH marks `02` as initially hidden. When every sibling is hidden and this
/// variant is the sole omitted one, treat it as visible.
fn is_unmentioned_variant_fallback<'a>(
    groups: impl IntoIterator<Item = (&'a str, bool)>,
    map: &std::collections::HashMap<String, bool>,
    node: &str,
) -> bool {
    let Some((prefix, my_num, my_outline)) = split_variant_node(node) else {
        return false;
    };
    let mut any_explicitly_hidden = false;
    for (g_node, g_hidden) in groups {
        let Some((p, num, outline)) = split_variant_node(g_node) else { continue };
        if p != prefix || outline != my_outline {
            continue;
        }
        match map.get(g_node) {
            Some(&true) => return false,
            Some(&false) => any_explicitly_hidden = true,
            None => {
                if !g_hidden || num != my_num {
                    return false;
                }
            }
        }
    }
    any_explicitly_hidden
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omitted_sole_hand_variant_falls_back_to_visible() {
        // m032_fld: 01 is default-visible, 02..04 are dqxi_hidden; cblm_base hides 01, 03, 04 and omits 02
        let groups = [
            ("m032_Hand_R_01_MS", false),
            ("m032_Hand_R_02_MS", true),
            ("m032_Hand_R_03_MS", true),
            ("m032_Hand_R_04_MS", true),
        ];
        let mut vis = std::collections::HashMap::new();
        vis.insert("m032_Hand_R_01_MS".to_string(), false);
        vis.insert("m032_Hand_R_03_MS".to_string(), false);
        vis.insert("m032_Hand_R_04_MS".to_string(), false);
        assert!(is_unmentioned_variant_fallback(groups, &vis, "m032_Hand_R_02_MS"));

        // m042_fld: 01 is explicitly visible, 02 and 03 omitted -> stay hidden
        let mut vis2 = std::collections::HashMap::new();
        vis2.insert("m032_Hand_R_01_MS".to_string(), true);
        assert!(!is_unmentioned_variant_fallback(groups, &vis2, "m032_Hand_R_02_MS"));
    }
}
