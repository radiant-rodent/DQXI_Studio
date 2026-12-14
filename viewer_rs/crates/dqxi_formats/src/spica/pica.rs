//! SPICA's PICACommandReader / PICACommandWriter (PICA200 GPU command buffers) and PICAVectorFloat24.

pub mod reg {
    pub const DUMMY: u32 = 0x0000;
    pub const FACECULLING_CONFIG: u32 = 0x0040;
    pub const TEXUNIT_CONFIG: u32 = 0x0080;
    pub const TEXUNIT0_BORDER_COLOR: u32 = 0x0081;
    pub const TEXUNIT0_DIM: u32 = 0x0082;
    pub const TEXUNIT0_PARAM: u32 = 0x0083;
    pub const TEXUNIT0_LOD: u32 = 0x0084;
    pub const TEXUNIT0_ADDR1: u32 = 0x0085;
    pub const TEXUNIT0_ADDR6: u32 = 0x008A;
    pub const TEXUNIT0_TYPE: u32 = 0x008E;
    pub const TEXUNIT1_BORDER_COLOR: u32 = 0x0091;
    pub const TEXUNIT1_DIM: u32 = 0x0092;
    pub const TEXUNIT1_PARAM: u32 = 0x0093;
    pub const TEXUNIT1_LOD: u32 = 0x0094;
    pub const TEXUNIT1_ADDR: u32 = 0x0095;
    pub const TEXUNIT1_TYPE: u32 = 0x0096;
    pub const TEXUNIT2_BORDER_COLOR: u32 = 0x0099;
    pub const TEXUNIT2_DIM: u32 = 0x009A;
    pub const TEXUNIT2_PARAM: u32 = 0x009B;
    pub const TEXUNIT2_LOD: u32 = 0x009C;
    pub const TEXUNIT2_ADDR: u32 = 0x009D;
    pub const TEXUNIT2_TYPE: u32 = 0x009E;
    pub const TEXENV0_SOURCE: u32 = 0x00C0;
    pub const TEXENV_UPDATE_BUFFER: u32 = 0x00E0;
    pub const TEXENV_BUFFER_COLOR: u32 = 0x00FD;
    pub const COLOR_OPERATION: u32 = 0x0100;
    pub const BLEND_FUNC: u32 = 0x0101;
    pub const LOGIC_OP: u32 = 0x0102;
    pub const BLEND_COLOR: u32 = 0x0103;
    pub const FRAGOP_ALPHA_TEST: u32 = 0x0104;
    pub const STENCIL_TEST: u32 = 0x0105;
    pub const STENCIL_OP: u32 = 0x0106;
    pub const DEPTH_COLOR_MASK: u32 = 0x0107;
    pub const FRAMEBUFFER_INVALIDATE: u32 = 0x0110;
    pub const FRAMEBUFFER_FLUSH: u32 = 0x0111;
    pub const COLORBUFFER_READ: u32 = 0x0112;
    pub const COLORBUFFER_WRITE: u32 = 0x0113;
    pub const DEPTHBUFFER_READ: u32 = 0x0114;
    pub const DEPTHBUFFER_WRITE: u32 = 0x0115;
    pub const LIGHTING_LUT_INDEX: u32 = 0x01C5;
    pub const LIGHTING_LUT_DATA0: u32 = 0x01C8;
    pub const LIGHTING_LUT_DATA7: u32 = 0x01CF;
    pub const LIGHTING_LUTINPUT_ABS: u32 = 0x01D0;
    pub const LIGHTING_LUTINPUT_SELECT: u32 = 0x01D1;
    pub const LIGHTING_LUTINPUT_SCALE: u32 = 0x01D2;
    pub const ATTRIBBUFFERS_LOC: u32 = 0x0200;
    pub const ATTRIBBUFFERS_FORMAT_LOW: u32 = 0x0201;
    pub const ATTRIBBUFFERS_FORMAT_HIGH: u32 = 0x0202;
    pub const ATTRIBBUFFER0_OFFSET: u32 = 0x0203;
    pub const ATTRIBBUFFER0_CONFIG1: u32 = 0x0204;
    pub const ATTRIBBUFFER0_CONFIG2: u32 = 0x0205;
    pub const INDEXBUFFER_CONFIG: u32 = 0x0227;
    pub const NUMVERTICES: u32 = 0x0228;
    pub const DRAWELEMENTS: u32 = 0x022F;
    pub const VTX_FUNC: u32 = 0x0231;
    pub const FIXEDATTRIB_INDEX: u32 = 0x0232;
    pub const FIXEDATTRIB_DATA0: u32 = 0x0233;
    pub const FIXEDATTRIB_DATA1: u32 = 0x0234;
    pub const FIXEDATTRIB_DATA2: u32 = 0x0235;
    pub const CMDBUF_JUMP1: u32 = 0x023D;
    pub const VSH_NUM_ATTR: u32 = 0x0242;
    pub const START_DRAW_FUNC0: u32 = 0x0245;
    pub const PRIMITIVE_CONFIG: u32 = 0x025E;
    pub const RESTART_PRIMITIVE: u32 = 0x025F;
    pub const GSH_FLOATUNIFORM_INDEX: u32 = 0x0290;
    pub const GSH_FLOATUNIFORM_DATA0: u32 = 0x0291;
    pub const GSH_FLOATUNIFORM_DATA7: u32 = 0x0298;
    pub const VSH_BOOLUNIFORM: u32 = 0x02B0;
    pub const VSH_INPUTBUFFER_CONFIG: u32 = 0x02B9;
    pub const VSH_ATTRIBUTES_PERMUTATION_LOW: u32 = 0x02BB;
    pub const VSH_ATTRIBUTES_PERMUTATION_HIGH: u32 = 0x02BC;
    pub const VSH_FLOATUNIFORM_INDEX: u32 = 0x02C0;
    pub const VSH_FLOATUNIFORM_DATA0: u32 = 0x02C1;
    pub const VSH_FLOATUNIFORM_DATA7: u32 = 0x02C8;
}

#[derive(Clone, Debug)]
pub struct Cmd { pub reg: u32, pub params: Vec<u32>, pub mask: u32 }

/// PICAVectorFloat24 words
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct F24 { pub w0: u32, pub w1: u32, pub w2: u32 }

pub fn float24(v: u32) -> f32 {
    let bits = if v & 0x7f_ffff != 0 {
        let mantissa = v & 0xffff;
        let exponent = ((v >> 16) & 0x7f) + 64;
        let sign = (v >> 23) & 1;
        (mantissa << 7) | (exponent << 23) | (sign << 31)
    } else {
        (v & 0x80_0000) << 8
    };
    f32::from_bits(bits)
}

impl F24 {
    pub fn x(&self) -> f32 { float24(self.w2 & 0xff_ffff) }
    pub fn y(&self) -> f32 { float24((self.w2 >> 24) | ((self.w1 & 0xffff) << 8)) }
    pub fn z(&self) -> f32 { float24((self.w1 >> 16) | ((self.w0 & 0xff) << 16)) }
    pub fn w(&self) -> f32 { float24(self.w0 >> 8) }
    pub fn vec4(&self) -> [f32; 4] { [self.x(), self.y(), self.z(), self.w()] }
}

struct Uniforms {
    u: Vec<[f32; 4]>,
    used: Vec<u32>,
    used_set: [bool; 96],
    f24: F24,
    index: u32,
    bits32: bool,
}

impl Uniforms {
    fn new() -> Self { Uniforms { u: vec![[0.0; 4]; 96], used: vec![], used_set: [false; 96], f24: F24::default(), index: 0, bits32: false } }
    fn set_index(&mut self, cmd: u32) {
        self.index = (cmd & 0xff) << 2;
        self.bits32 = (cmd >> 31) != 0;
    }
    fn set_values(&mut self, params: &[u32]) {
        for &p in params {
            let ui = ((self.index >> 2) & 0x5f) as usize;
            if !self.used_set[ui] {
                self.used_set[ui] = true;
                self.used.push(ui as u32);
            }
            if self.bits32 {
                let v = f32::from_bits(p);
                match self.index & 3 { 0 => self.u[ui][3] = v, 1 => self.u[ui][2] = v, 2 => self.u[ui][1] = v, _ => self.u[ui][0] = v }
            } else {
                match self.index & 3 { 0 => self.f24.w0 = p, 1 => self.f24.w1 = p, 2 => self.f24.w2 = p, _ => {} }
                if self.index & 3 == 2 {
                    self.index += 1;
                    self.u[ui] = self.f24.vec4();
                }
            }
            self.index = self.index.wrapping_add(1);
        }
    }
}

pub struct Reader {
    pub cmds: Vec<Cmd>,
    vtx: Uniforms,
    geo: Uniforms,
}

impl Reader {
    pub fn new(buf: &[u32]) -> Result<Reader, String> {
        let mut r = Reader { cmds: vec![], vtx: Uniforms::new(), geo: Uniforms::new() };
        let mut i = 0usize;
        let get = |i: usize| buf.get(i).copied().ok_or_else(|| "PICA command buffer: index out of range".to_string());
        while i < buf.len() {
            let mut param = get(i)?;
            let command = get(i + 1)?;
            i += 2;
            let mut id = command & 0xffff;
            let mask = (command >> 16) & 0xf;
            let extra = (command >> 20) & 0x7ff;
            let consecutive = (command >> 31) != 0;
            if consecutive {
                for k in 0..extra + 1 {
                    let c = Cmd { reg: id, params: vec![param], mask };
                    id += 1;
                    r.check(&c);
                    r.cmds.push(c);
                    if k < extra {
                        param = get(i)?;
                        i += 1;
                    }
                }
            } else {
                let mut params = vec![param];
                for _ in 0..extra {
                    params.push(get(i)?);
                    i += 1;
                }
                let c = Cmd { reg: id, params, mask };
                r.check(&c);
                r.cmds.push(c);
            }
            if i & 1 != 0 { i += 1; }
        }
        Ok(r)
    }
    fn check(&mut self, c: &Cmd) {
        if c.reg == reg::VSH_FLOATUNIFORM_INDEX {
            self.vtx.set_index(c.params[0]);
        } else if (reg::VSH_FLOATUNIFORM_DATA0..=reg::VSH_FLOATUNIFORM_DATA7).contains(&c.reg) {
            self.vtx.set_values(&c.params);
        }
        if c.reg == reg::GSH_FLOATUNIFORM_INDEX {
            self.geo.set_index(c.params[0]);
        } else if (reg::GSH_FLOATUNIFORM_DATA0..=reg::GSH_FLOATUNIFORM_DATA7).contains(&c.reg) {
            self.geo.set_values(&c.params);
        }
    }
    /// VtxShaderUniforms[i] as (X, Y, Z, W)
    pub fn vtx_uniform(&self, i: usize) -> [f32; 4] { self.vtx.u[i] }
    pub fn vtx_used(&self) -> Vec<(u32, [f32; 4])> { self.vtx.used.iter().map(|&i| (i, self.vtx.u[i as usize])).collect() }
}

#[derive(Default)]
pub struct Writer { pub c: Vec<u32> }

impl Writer {
    pub fn new() -> Self { Writer { c: vec![] } }
    pub fn index(&self) -> usize { self.c.len() }
    /// SetCommand(Register, uint Param, uint Mask = 0xf)
    pub fn cmd(&mut self, r: u32, p: u32, mask: u32) {
        self.c.push(p);
        self.c.push(r | (mask << 16));
    }
    /// SetCommand(Register, params bool[]) -> Mask 1
    pub fn cmd_bools(&mut self, r: u32, bits: &[bool]) {
        let mut p = 0u32;
        for (b, &v) in bits.iter().enumerate() {
            if v { p |= 1 << b; }
        }
        self.cmd(r, p, 1);
    }
    /// SetCommands(Register, Consecutive, Mask, params uint[])
    pub fn cmds(&mut self, r: u32, consecutive: bool, mask: u32, params: &[u32]) {
        self.c.push(params[0]);
        let extra = ((params.len() as u32).wrapping_sub(1) & 0x7ff) << 20;
        let cbit = if consecutive { 1u32 << 31 } else { 0 };
        self.c.push(r | (mask << 16) | extra | cbit);
        self.c.extend_from_slice(&params[1..]);
        if self.c.len() & 1 != 0 { self.c.push(0); }
    }
    pub fn cmds_f(&mut self, r: u32, consecutive: bool, params: &[f32]) {
        let p: Vec<u32> = params.iter().map(|f| f.to_bits()).collect();
        self.cmds(r, consecutive, 0xf, &p);
    }
    pub fn end(&mut self) {
        if self.index() & 3 == 0 { self.cmd(reg::DUMMY, 0, 0); }
        self.cmd(reg::CMDBUF_JUMP1, 1, 0xf);
    }
}
