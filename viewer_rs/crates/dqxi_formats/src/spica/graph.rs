//! The H3D object graph: what SPICA's `H3D.Open` builds in memory. Objects, lists and arrays are nodes (reference
//! identity, like C# objects); strings and numbers are values. Each class's [Ignore] state (what its custom
//! deserializer decodes from PICA command buffers) is typed `Ext` data.

use std::rc::Rc;

use super::schema::{Cls, El, T};

pub type Id = u32;

#[derive(Clone, Debug, PartialEq)]
pub enum V {
    Null,
    U8(u8), I8(i8), U16(u16), I16(i16), U32(u32), I32(i32), F32(f32), Bool(bool),
    Vec2([f32; 2]), Vec3([f32; 3]), Vec4([f32; 4]),
    M33(Box<[f32; 9]>), M34(Box<[f32; 12]>), M44(Box<[f32; 16]>),
    Rgba([u8; 4]),
    Str(Rc<str>),
    N(Id),
}

impl V {
    pub fn is_null(&self) -> bool { matches!(self, V::Null) }
    pub fn id(&self) -> Option<Id> { if let V::N(i) = self { Some(*i) } else { None } }
    /// Convert.ToUInt32 of an enum / integer field
    pub fn as_u32(&self) -> u32 {
        match *self {
            V::U8(x) => x as u32, V::I8(x) => x as i32 as u32, V::U16(x) => x as u32, V::I16(x) => x as i32 as u32,
            V::U32(x) => x, V::I32(x) => x as u32, V::Bool(b) => b as u32,
            _ => 0,
        }
    }
    pub fn f32(&self) -> f32 { if let V::F32(x) = self { *x } else { 0.0 } }
    pub fn str(&self) -> Option<&Rc<str>> { if let V::Str(s) = self { Some(s) } else { None } }
}

#[derive(Clone, Debug)]
pub enum Seq {
    Vals(Vec<V>),
    U8(Vec<u8>),
    I8(Vec<i8>),
    U16(Vec<u16>),
    I16(Vec<i16>),
    U32(Vec<u32>),
    I32(Vec<i32>),
    F32(Vec<f32>),
    Bool(Vec<bool>),
}

impl Seq {
    pub fn len(&self) -> usize {
        match self {
            Seq::Vals(v) => v.len(), Seq::U8(v) => v.len(), Seq::I8(v) => v.len(), Seq::U16(v) => v.len(),
            Seq::I16(v) => v.len(), Seq::U32(v) => v.len(), Seq::I32(v) => v.len(), Seq::F32(v) => v.len(),
            Seq::Bool(v) => v.len(),
        }
    }
    pub fn empty_for(el: El) -> Seq {
        match el {
            El::U8 => Seq::U8(vec![]), El::I8 => Seq::I8(vec![]), El::U16 => Seq::U16(vec![]), El::I16 => Seq::I16(vec![]),
            El::U32 => Seq::U32(vec![]), El::I32 => Seq::I32(vec![]), El::F32 => Seq::F32(vec![]), El::Bool => Seq::Bool(vec![]),
            El::Str | El::Obj(_) => Seq::Vals(vec![]),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ty { Obj(Cls), List(El), Array(El) }

#[derive(Clone, Debug)]
pub enum Data { Obj(Vec<V>), Seq(Seq) }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KeyFrame { pub frame: f32, pub value: f32, pub in_slope: f32, pub out_slope: f32 }

#[derive(Clone, Debug, Default)]
pub struct TreeNode { pub ref_bit: u32, pub left: u16, pub right: u16, pub name: Option<Rc<str>> }

#[derive(Clone, Debug, Default)]
pub struct Tree { pub nodes: Vec<TreeNode>, pub names: Vec<Option<Rc<str>>>, pub rebuild: bool }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Attr { pub name: u32, pub format: u32, pub elements: i32, pub scale: f32 }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FixedAttr { pub name: u32, pub words: [u32; 3] }

#[derive(Clone, Debug, Default)]
pub struct MeshExt {
    pub raw_buffer: Option<Id>,
    pub vertex_stride: i32,
    pub buffer_address: u32,
    pub attributes: Vec<Attr>,
    pub fixed: Vec<FixedAttr>,
    pub position_offset: [f32; 4],
}

#[derive(Clone, Debug, Default)]
pub struct SubMeshExt { pub bool_uniforms: u16, pub indices: Option<Id>, pub primitive_mode: u32, pub index_buffer_address: u32 }

/// PICA texture combiner stage, each register kept as SPICA re-encodes it (decode + ToUInt32)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TexEnvStage {
    pub source: u32,
    pub operand: u32,
    pub combiner: u32,
    pub color: u32,
    pub scale: u32,
    pub update_color: bool,
    pub update_alpha: bool,
    pub constant: i32,
}

#[derive(Clone, Debug)]
pub struct ParamsExt {
    pub lut_abs: u32,
    pub lut_sel: u32,
    pub lut_scale: u32,
    pub stages: [TexEnvStage; 6],
    pub buffer_color: u32,
    pub color_op: u32,
    pub blend_func: u32,
    pub logic_op: u32,
    pub alpha_test: u32,
    pub stencil_test: u32,
    pub stencil_op: u32,
    pub depth_color_mask: u32,
    pub face_culling: u32,
    pub color_read: bool,
    pub color_write: bool,
    pub stencil_read: bool,
    pub stencil_write: bool,
    pub depth_read: bool,
    pub depth_write: bool,
    pub texture_sources: [f32; 4],
    /// GetAllUsedUniforms: index -> (x, y, z, w), in first-use order
    pub vtx_uniforms: Vec<(u32, [f32; 4])>,
}

impl Default for ParamsExt {
    fn default() -> Self {
        ParamsExt {
            // new PICALUTInAbs(): every input "not absolute" -> those bits set by ToUInt32
            lut_abs: 0x0222_2222,
            lut_sel: 0,
            lut_scale: 0,
            stages: [TexEnvStage::default(); 6],
            buffer_color: 0,
            color_op: 0,
            blend_func: 0,
            logic_op: 0,
            alpha_test: 0,
            stencil_test: 0,
            stencil_op: 0,
            depth_color_mask: 0,
            face_culling: 0,
            color_read: false,
            color_write: false,
            stencil_read: false,
            stencil_write: false,
            depth_read: false,
            depth_write: false,
            texture_sources: [0.0; 4],
            vtx_uniforms: vec![],
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TextureExt { pub faces: [Option<Id>; 6], pub width: i32, pub height: i32 }

#[derive(Clone, Debug)]
pub enum Ext {
    None,
    H3D { bc: u8, fc: u8, conv: u16, flags: u8 },
    Tree(Box<Tree>),
    Mesh(Box<MeshExt>),
    SubMesh(SubMeshExt),
    Material { enabled: [bool; 4] },
    Params(Box<ParamsExt>),
    Texture(Box<TextureExt>),
    Lut(Box<[f32; 256]>),
    Utf16(Option<String>),
    Kfg(Vec<KeyFrame>),
    /// H3DAnimFloat / Vector2D / Vector3D / RGBA / Transform: the H3DFloatKeyFrameGroup nodes
    Groups(Vec<Id>),
    CullFace(Vec<u16>),
    /// H3DBone.InverseTransform built by Matrix3x4(Matrix4x4): SPICA keeps the whole 4x4 in memory
    FullMatrix(Box<[f32; 16]>),
}

#[derive(Clone, Debug)]
pub struct Node { pub ty: Ty, pub data: Data, pub ext: Ext }

#[derive(Default, Debug)]
pub struct Graph { pub nodes: Vec<Node> }

impl Graph {
    pub fn add(&mut self, n: Node) -> Id {
        self.nodes.push(n);
        (self.nodes.len() - 1) as Id
    }
    pub fn node(&self, id: Id) -> &Node { &self.nodes[id as usize] }
    pub fn node_mut(&mut self, id: Id) -> &mut Node { &mut self.nodes[id as usize] }
    pub fn cls(&self, id: Id) -> Option<Cls> { if let Ty::Obj(c) = self.node(id).ty { Some(c) } else { None } }

    pub fn seq(&self, id: Id) -> &Seq {
        match &self.node(id).data { Data::Seq(s) => s, _ => panic!("node {id} is not a list") }
    }
    pub fn seq_mut(&mut self, id: Id) -> &mut Seq {
        match &mut self.node_mut(id).data { Data::Seq(s) => s, _ => panic!("node {id} is not a list") }
    }
    pub fn fields(&self, id: Id) -> &Vec<V> {
        match &self.node(id).data { Data::Obj(f) => f, _ => panic!("node {id} is not an object") }
    }
    pub fn get(&self, id: Id, name: &str) -> &V {
        let c = self.cls(id).expect("object");
        &self.fields(id)[c.info().idx(name)]
    }
    pub fn set(&mut self, id: Id, name: &str, v: V) {
        let c = self.cls(id).expect("object");
        let i = c.info().idx(name);
        if let Data::Obj(f) = &mut self.node_mut(id).data { f[i] = v; }
    }
    pub fn ext(&self, id: Id) -> &Ext { &self.node(id).ext }
    pub fn ext_mut(&mut self, id: Id) -> &mut Ext { &mut self.node_mut(id).ext }

    pub fn new_seq(&mut self, ty: Ty, s: Seq) -> Id { self.add(Node { ty, data: Data::Seq(s), ext: Ext::None }) }
    pub fn new_u32s(&mut self, v: Vec<u32>) -> Id { self.new_seq(Ty::Array(El::U32), Seq::U32(v)) }
    pub fn new_bytes(&mut self, v: Vec<u8>) -> Id { self.new_seq(Ty::Array(El::U8), Seq::U8(v)) }
    pub fn new_u16s(&mut self, v: Vec<u16>) -> Id { self.new_seq(Ty::Array(El::U16), Seq::U16(v)) }
    pub fn list_ids(&self, id: Id) -> Vec<Id> {
        match self.seq(id) { Seq::Vals(v) => v.iter().filter_map(|x| x.id()).collect(), _ => vec![] }
    }
    pub fn u32s(&self, id: Id) -> &[u32] { if let Seq::U32(v) = self.seq(id) { v } else { &[] } }

    /// `new T()`: the C# constructor's field values (what stays when the file's pointer is null)
    pub fn new_obj(&mut self, c: Cls) -> Id {
        let info = c.info();
        let mut fields: Vec<V> = info.fields.iter().map(|f| default_value(f.t)).collect();
        let ext = match c {
            Cls::H3D => Ext::H3D { bc: 0x21, fc: 0x21, conv: 42607, flags: 1 },
            Cls::Tree => Ext::Tree(Box::new(Tree { nodes: vec![TreeNode::default()], names: vec![], rebuild: false })),
            Cls::Mesh => Ext::Mesh(Box::default()),
            Cls::SubMesh => Ext::SubMesh(SubMeshExt::default()),
            Cls::Material => Ext::Material { enabled: [false; 4] },
            Cls::MatParams => Ext::Params(Box::default()),
            Cls::Texture => {
                let raw = self.new_bytes(vec![0; 16 * 16 * 4]);
                Ext::Texture(Box::new(TextureExt { faces: [Some(raw), None, None, None, None, None], width: 16, height: 16 }))
            }
            Cls::LutSampler => Ext::Lut(Box::new([0.0; 256])),
            Cls::Utf16 => Ext::Utf16(None),
            Cls::Kfg => Ext::Kfg(vec![]),
            Cls::AnimFloat | Cls::AnimVec2 | Cls::AnimVec3 | Cls::AnimRgba | Cls::AnimTransform => {
                let n = match c { Cls::AnimFloat => 1, Cls::AnimVec2 => 2, Cls::AnimVec3 => 3, Cls::AnimRgba => 4, _ => 9 };
                Ext::Groups((0..n).map(|_| self.new_obj(Cls::Kfg)).collect())
            }
            Cls::CullFace => Ext::CullFace(vec![]),
            _ => Ext::None,
        };
        // reference fields the constructor fills (the rest stay null)
        let mut ctor = |name: &str, v: V| fields[info.idx(name)] = v;
        let mut lists: Vec<(&str, El)> = vec![];
        let mut objs: Vec<(&str, Cls)> = vec![];
        match c {
            d if d.dict_elem().is_some() => {
                lists.push(("Values", El::Obj(d.dict_elem().unwrap())));
                objs.push(("NameTree", Cls::Tree));
            }
            Cls::Model => {
                for n in ["Meshes", "MeshesLayer0", "MeshesLayer1", "MeshesLayer2", "MeshesLayer3"] {
                    lists.push((n, El::Obj(Cls::Mesh)));
                }
                lists.push(("SubMeshCullings", El::Obj(Cls::SubMeshCulling)));
                lists.push(("MeshNodesVisibility", El::Bool));
                objs.push(("MeshNodesTree", Cls::Tree));
                ctor("WorldTransform", V::M34(Box::new([1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.])));
            }
            Cls::Mesh => lists.push(("SubMeshes", El::Obj(Cls::SubMesh))),
            Cls::Material => objs.push(("MaterialParams", Cls::MatParams)),
            Cls::Lut => lists.push(("Samplers", El::Obj(Cls::LutSampler))),
            Cls::Anim | Cls::MatAnim | Cls::CamAnim => {
                lists.push(("Elements", El::Obj(Cls::Elem)));
                if c == Cls::MatAnim { lists.push(("TextureNames", El::Str)); }
            }
            Cls::AnimBool => lists.push(("Values", El::Bool)),
            Cls::Camera => {
                objs.push(("View", Cls::ViewRot));
                objs.push(("Projection", Cls::ProjPersp));
                ctor("ViewType", V::U8(2));
            }
            Cls::Scene => {
                lists.push(("Cameras", El::Obj(Cls::IdxName)));
                lists.push(("LightSets", El::Obj(Cls::IdxNameArr)));
                lists.push(("Fogs", El::Obj(Cls::IdxName)));
            }
            Cls::IdxNameArr => lists.push(("Names", El::Str)),
            Cls::Light => {
                objs.push(("Content", Cls::FragLight));
                ctor("Enabled", V::U8(1));
                ctor("Type", V::U8(8));
            }
            _ => {}
        }
        drop(ctor);
        for (name, el) in lists {
            let id = self.new_seq(Ty::List(el), Seq::empty_for(el));
            fields[info.idx(name)] = V::N(id);
        }
        for (name, oc) in objs {
            let id = self.new_obj(oc);
            fields[info.idx(name)] = V::N(id);
        }
        match c {
            Cls::Material => {
                // TextureMappers = new H3DTextureMapper[3]
                let maps: Vec<V> = (0..3).map(|_| V::N(self.new_obj(Cls::TexMapper))).collect();
                let id = self.new_seq(Ty::Array(El::Obj(Cls::TexMapper)), Seq::Vals(maps));
                fields[info.idx("TextureMappers")] = V::N(id);
            }
            Cls::MatParams => {
                let tcs: Vec<V> = (0..3).map(|_| V::N(self.new_obj(Cls::TexCoord))).collect();
                let id = self.new_seq(Ty::Array(El::Obj(Cls::TexCoord)), Seq::Vals(tcs));
                fields[info.idx("TextureCoords")] = V::N(id);
            }
            Cls::SubMesh => {
                let id = self.new_u16s(vec![0; 20]);
                fields[info.idx("_BoneIndices")] = V::N(id);
            }
            Cls::CamAnim => {
                let id = self.new_seq(Ty::Array(El::I8), Seq::I8(vec![0; 10]));
                fields[info.idx("ElementIndices")] = V::N(id);
            }
            Cls::ProjPersp => {
                fields[0] = V::F32(1.0);
                fields[1] = V::F32(10000.0);
                fields[2] = V::F32(1.667);
                fields[3] = V::F32(0.785398);
            }
            Cls::ProjOrtho => {
                fields[0] = V::F32(1.0);
                fields[1] = V::F32(10000.0);
                fields[2] = V::F32(1.667);
                fields[3] = V::F32(1.0);
            }
            Cls::ViewLookAt => fields[1] = V::Vec3([0.0, 1.0, 0.0]),
            _ => {}
        }
        self.add(Node { ty: Ty::Obj(c), data: Data::Obj(fields), ext })
    }
}

/// default(T) for a field
pub fn default_value(t: T) -> V {
    match t {
        T::U8 => V::U8(0), T::I8 => V::I8(0), T::U16 => V::U16(0), T::I16 => V::I16(0), T::U32 => V::U32(0),
        T::I32 => V::I32(0), T::F32 => V::F32(0.0), T::Bool => V::Bool(false),
        T::Vec2 => V::Vec2([0.0; 2]), T::Vec3 => V::Vec3([0.0; 3]), T::Vec4 => V::Vec4([0.0; 4]),
        T::M33 => V::M33(Box::new([0.0; 9])), T::M34 => V::M34(Box::new([0.0; 12])), T::M44 => V::M44(Box::new([0.0; 16])),
        T::Rgba => V::Rgba([0; 4]),
        // a struct field holds a default struct: built by the reader before it is overwritten
        _ => V::Null,
    }
}
