//! The H3D type schema: every serialized field of every SPICA class the game's BCH files use, in SPICA's
//! reflection order (base class first, declaration order, [Ignore] and auto-property fields left out). The
//! generic deserializer / serializer walk this table exactly like SPICA's BinaryDeserializer / BinarySerializer
//! walk the C# fields; the [Ignore] state of each class lives in typed `Ext` data owned by its hooks.

use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Cls {
    H3D,
    DictModel, DictMatParams, DictShader, DictTexture, DictLut, DictLight, DictCamera, DictFog, DictAnim,
    DictMatAnim, DictLightAnim, DictCameraAnim, DictScene, DictMaterial, DictBone, DictMeta,
    Tree, TreeNode,
    Model, Mesh, SubMesh, SubMeshCulling, CullNode, Bounding, CullFace,
    Material, MatParams, MatShader, TexCoord, TexMapper, Texture,
    Lut, LutSampler, Shader,
    Light, FragLight, HemiLight, AmbLight, VtxLight,
    Camera, ViewAim, ViewLookAt, ViewRot, ProjPersp, ProjOrtho,
    Fog, Scene, IdxName, IdxNameArr,
    Anim, MatAnim, CamAnim, LightAnim, Elem, Kfg,
    AnimFloat, AnimVec2, AnimVec3, AnimRgba, AnimTransform, AnimBool, AnimQuat, AnimMtx,
    Meta, MetaVal, Utf16, BBox, VertexData,
    Bone,
}

/// Element type of a List<T> / T[].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum El { U8, I8, U16, I16, U32, I32, F32, Bool, Str, Obj(Cls) }

/// Field type.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum T {
    U8, I8, U16, I16, U32, I32, F32, Bool,
    Vec2, Vec3, Vec4, M33, M34, M44, Rgba,
    Str, Obj(Cls), List(El), Array(El),
    /// System.Collections.IList (H3DMetaDataValue.Values), resolved by a TypeChoice
    IList,
    /// System.Object (TypeChoice content)
    Object,
}

impl El {
    pub fn t(self) -> T {
        match self {
            El::U8 => T::U8, El::I8 => T::I8, El::U16 => T::U16, El::I16 => T::I16, El::U32 => T::U32,
            El::I32 => T::I32, El::F32 => T::F32, El::Bool => T::Bool, El::Str => T::Str, El::Obj(c) => T::Obj(c),
        }
    }
    /// Type.IsValueType || IsEnum || [Inline] (list element written by value)
    pub fn is_value(self) -> bool {
        match self { El::Str => false, El::Obj(c) => !c.info().class || c.info().inline, _ => true }
    }
    /// Type.IsClass (strings and classes)
    pub fn is_class(self) -> bool {
        match self { El::Str => true, El::Obj(c) => c.info().class, _ => false }
    }
}

impl T {
    pub fn is_list(self) -> bool { matches!(self, T::List(_) | T::Array(_) | T::IList) }
    /// Type.IsValueType || Type.IsEnum
    pub fn is_value_type(self) -> bool {
        match self {
            T::Str | T::List(_) | T::Array(_) | T::IList | T::Object => false,
            T::Obj(c) => !c.info().class,
            _ => true,
        }
    }
    /// Type.IsDefined(typeof(InlineAttribute))
    pub fn type_inline(self) -> bool { matches!(self, T::Obj(c) if c.info().inline) }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmp { Eq, Gt, Ge, Lt, Le }

pub const INL: u8 = 1;
pub const RANGE: u8 = 2;
pub const REPEAT: u8 = 4;
pub const VERSION: u8 = 8;

#[derive(Debug)]
pub struct F {
    pub name: &'static str,
    pub t: T,
    pub fl: u8,
    pub pad: u8,
    pub fixed: Option<u32>,
    pub ver: Option<(Cmp, u32)>,
    /// TypeChoiceName field + (type value, chosen type)
    pub choice: Option<(&'static str, Vec<(u32, T)>)>,
    /// CustomLength(BeforePtr, Short)
    pub short_before: bool,
}

impl F {
    pub fn inline(&self) -> bool { self.fl & INL != 0 }
    pub fn range(&self) -> bool { self.fl & RANGE != 0 }
    pub fn repeat(&self) -> bool { self.fl & REPEAT != 0 }
    pub fn ver_ok(&self, rev: u32) -> bool {
        match self.ver {
            None => true,
            Some((c, v)) => match c { Cmp::Eq => rev == v, Cmp::Gt => rev > v, Cmp::Ge => rev >= v, Cmp::Lt => rev < v, Cmp::Le => rev <= v },
        }
    }
    pub fn len_size(&self) -> usize { if self.short_before { 2 } else { 4 } }
}

fn f(name: &'static str, t: T) -> F {
    F { name, t, fl: 0, pad: 0, fixed: None, ver: None, choice: None, short_before: false }
}
impl F {
    fn inl(mut self) -> F { self.fl |= INL; self }
    fn range_(mut self) -> F { self.fl |= RANGE; self }
    fn repeat_(mut self) -> F { self.fl |= REPEAT; self }
    fn pad_(mut self, n: u8) -> F { self.pad = n; self }
    fn fixed_(mut self, n: u32) -> F { self.fixed = Some(n); self }
    fn ver_(mut self, c: Cmp, v: u32) -> F { self.ver = Some((c, v)); self }
    fn choice_(mut self, field: &'static str, opts: Vec<(u32, T)>) -> F { self.choice = Some((field, opts)); self }
    fn short_(mut self) -> F { self.short_before = true; self }
}

pub struct ClsInfo {
    pub name: &'static str,
    /// reference type (class) - false for C# structs
    pub class: bool,
    /// [Inline] on the class
    pub inline: bool,
    /// ICustomSerialization
    pub custom: bool,
    /// ICustomSerializeCmd
    pub cmd: bool,
    /// not ported (no game BCH uses it): reading or writing one is an error
    pub unsupported: bool,
    pub fields: Vec<F>,
}

impl ClsInfo {
    pub fn idx(&self, name: &str) -> usize {
        self.fields.iter().position(|f| f.name == name).unwrap_or_else(|| panic!("{}.{} not in schema", self.name, name))
    }
}

const ALL: &[Cls] = &[
    Cls::H3D,
    Cls::DictModel, Cls::DictMatParams, Cls::DictShader, Cls::DictTexture, Cls::DictLut, Cls::DictLight, Cls::DictCamera,
    Cls::DictFog, Cls::DictAnim, Cls::DictMatAnim, Cls::DictLightAnim, Cls::DictCameraAnim, Cls::DictScene,
    Cls::DictMaterial, Cls::DictBone, Cls::DictMeta,
    Cls::Tree, Cls::TreeNode,
    Cls::Model, Cls::Mesh, Cls::SubMesh, Cls::SubMeshCulling, Cls::CullNode, Cls::Bounding, Cls::CullFace,
    Cls::Material, Cls::MatParams, Cls::MatShader, Cls::TexCoord, Cls::TexMapper, Cls::Texture,
    Cls::Lut, Cls::LutSampler, Cls::Shader,
    Cls::Light, Cls::FragLight, Cls::HemiLight, Cls::AmbLight, Cls::VtxLight,
    Cls::Camera, Cls::ViewAim, Cls::ViewLookAt, Cls::ViewRot, Cls::ProjPersp, Cls::ProjOrtho,
    Cls::Fog, Cls::Scene, Cls::IdxName, Cls::IdxNameArr,
    Cls::Anim, Cls::MatAnim, Cls::CamAnim, Cls::LightAnim, Cls::Elem, Cls::Kfg,
    Cls::AnimFloat, Cls::AnimVec2, Cls::AnimVec3, Cls::AnimRgba, Cls::AnimTransform, Cls::AnimBool, Cls::AnimQuat,
    Cls::AnimMtx,
    Cls::Meta, Cls::MetaVal, Cls::Utf16, Cls::BBox, Cls::VertexData,
    Cls::Bone,
];

static INFO: OnceLock<Vec<ClsInfo>> = OnceLock::new();

impl Cls {
    pub fn info(self) -> &'static ClsInfo {
        let v = INFO.get_or_init(|| ALL.iter().map(|&c| build(c)).collect());
        &v[ALL.iter().position(|&c| c == self).unwrap()]
    }
    pub fn dict_elem(self) -> Option<Cls> {
        Some(match self {
            Cls::DictModel => Cls::Model, Cls::DictMatParams => Cls::MatParams, Cls::DictShader => Cls::Shader,
            Cls::DictTexture => Cls::Texture, Cls::DictLut => Cls::Lut, Cls::DictLight => Cls::Light,
            Cls::DictCamera => Cls::Camera, Cls::DictFog => Cls::Fog, Cls::DictAnim => Cls::Anim,
            Cls::DictMatAnim => Cls::MatAnim, Cls::DictLightAnim => Cls::LightAnim, Cls::DictCameraAnim => Cls::CamAnim,
            Cls::DictScene => Cls::Scene, Cls::DictMaterial => Cls::Material, Cls::DictBone => Cls::Bone,
            Cls::DictMeta => Cls::MetaVal,
            _ => return None,
        })
    }
}

fn anim_fields() -> Vec<F> {
    vec![
        f("_Name", T::Str), f("AnimationFlags", T::U8), f("AnimationType", T::U8), f("CurvesCount", T::U16),
        f("FramesCount", T::F32), f("Elements", T::List(El::Obj(Cls::Elem))), f("MetaData", T::Obj(Cls::Meta)),
    ]
}

fn curve_fields() -> Vec<F> {
    vec![f("StartFrame", T::F32), f("EndFrame", T::F32), f("PreRepeat", T::U8), f("PostRepeat", T::U8), f("CurveIndex", T::U16)]
}

fn rgba(names: &[&'static str]) -> Vec<F> { names.iter().map(|n| f(n, T::Rgba)).collect() }

fn build(c: Cls) -> ClsInfo {
    let mut class = true;
    let mut inline = false;
    let mut custom = false;
    let mut cmd = false;
    let mut unsupported = false;
    let o = T::Obj;
    let meta = || f("MetaData", T::Obj(Cls::Meta));
    let fields: Vec<F> = match c {
        Cls::H3D => {
            custom = true;
            vec![
                f("Models", o(Cls::DictModel)), f("Materials", o(Cls::DictMatParams)), f("Shaders", o(Cls::DictShader)),
                f("Textures", o(Cls::DictTexture)), f("LUTs", o(Cls::DictLut)), f("Lights", o(Cls::DictLight)),
                f("Cameras", o(Cls::DictCamera)), f("Fogs", o(Cls::DictFog)), f("SkeletalAnimations", o(Cls::DictAnim)),
                f("MaterialAnimations", o(Cls::DictMatAnim)), f("VisibilityAnimations", o(Cls::DictAnim)),
                f("LightAnimations", o(Cls::DictLightAnim)), f("CameraAnimations", o(Cls::DictCameraAnim)),
                f("FogAnimations", o(Cls::DictAnim)), f("Scenes", o(Cls::DictScene)),
                f("UninitShaderDataSize", T::I32), f("UninitShaderCommandSize", T::I32),
            ]
        }
        d if d.dict_elem().is_some() => {
            inline = true;
            vec![f("Values", T::List(El::Obj(d.dict_elem().unwrap()))), f("NameTree", o(Cls::Tree))]
        }
        Cls::Tree => { custom = true; vec![] }
        Cls::TreeNode => {
            class = false;
            vec![f("_ReferenceBit", T::U32), f("_LeftNodeIndex", T::U16), f("_RightNodeIndex", T::U16), f("_Name", T::Str)]
        }
        Cls::Model => {
            custom = true;
            vec![
                f("Flags", T::U8), f("BoneScaling", T::U8), f("SilhouetteMaterialsCount", T::U16), f("WorldTransform", T::M34),
                f("Materials", o(Cls::DictMaterial)), f("Meshes", T::List(El::Obj(Cls::Mesh))),
                f("MeshesLayer0", T::List(El::Obj(Cls::Mesh))).range_(), f("MeshesLayer1", T::List(El::Obj(Cls::Mesh))).range_(),
                f("MeshesLayer2", T::List(El::Obj(Cls::Mesh))).range_(), f("MeshesLayer3", T::List(El::Obj(Cls::Mesh))).range_(),
                f("SubMeshCullings", T::List(El::Obj(Cls::SubMeshCulling))).ver_(Cmp::Gt, 5),
                f("Skeleton", o(Cls::DictBone)), f("MeshNodesVisibility", T::List(El::Bool)), f("_Name", T::Str),
                f("MeshNodesCount", T::I32), f("MeshNodesTree", o(Cls::Tree)), f("UserDefinedAddress", T::U32), meta(),
            ]
        }
        Cls::Mesh => {
            inline = true; custom = true; cmd = true;
            vec![
                f("MaterialIndex", T::U16), f("Flags", T::U8).pad_(2), f("NodeIndex", T::U16), f("Key", T::U16),
                f("EnableCommands", T::Array(El::U32)), f("SubMeshes", T::List(El::Obj(Cls::SubMesh))),
                f("DisableCommands", T::Array(El::U32)), f("MeshCenter", T::Vec3), f("Parent", o(Cls::Model)),
                f("UserDefinedAddress", T::U32), meta(),
            ]
        }
        Cls::SubMesh => {
            inline = true; custom = true; cmd = true;
            vec![
                f("Skinning", T::U8).pad_(2), f("BoneIndicesCount", T::U16),
                f("_BoneIndices", T::Array(El::U16)).fixed_(20).inl(), f("Commands", T::Array(El::U32)),
            ]
        }
        Cls::SubMeshCulling => {
            class = false;
            vec![
                f("CullingNodes", T::List(El::Obj(Cls::CullNode))), f("Boundings", T::List(El::Obj(Cls::Bounding))),
                f("SubMeshes", T::List(El::Obj(Cls::CullFace))), f("BoolUniforms", T::U16), f("BoneIndex", T::I16),
            ]
        }
        Cls::CullNode => {
            inline = true;
            vec![f("Left", T::U8), f("Right", T::U8), f("Next", T::U8), f("SubMeshIndex", T::U8), f("SubMeshCount", T::U32)]
        }
        Cls::Bounding => { inline = true; vec![f("Center", T::Vec3), f("Extent", T::Vec3)] }
        Cls::CullFace => { inline = true; custom = true; vec![f("BufferAddress", T::U32), f("BufferCount", T::U32)] }
        Cls::Material => {
            inline = true; custom = true;
            vec![
                f("MaterialParams", o(Cls::MatParams)), f("Texture0", o(Cls::Texture)), f("Texture1", o(Cls::Texture)),
                f("Texture2", o(Cls::Texture)), f("TextureCommands", T::Array(El::U32)),
                f("TextureMappers", T::Array(El::Obj(Cls::TexMapper))).fixed_(3).ver_(Cmp::Ge, 0x21),
                f("TextureMappersCompat", T::Array(El::Obj(Cls::TexMapper))).fixed_(3).ver_(Cmp::Lt, 0x21).inl(),
                f("Texture0Name", T::Str), f("Texture1Name", T::Str), f("Texture2Name", T::Str), f("_Name", T::Str),
            ]
        }
        Cls::MatParams => {
            custom = true;
            let mut v = vec![
                f("UniqueId", T::U32), f("Flags", T::U16), f("FragmentFlags", T::U8), f("FrameAccessOffset", T::U8),
                f("MaterialShader", o(Cls::MatShader)), f("TextureCoords", T::Array(El::Obj(Cls::TexCoord))).inl().fixed_(3),
                f("LightSetIndex", T::U16), f("FogIndex", T::U16),
            ];
            v.extend(rgba(&[
                "EmissionColor", "AmbientColor", "DiffuseColor", "Specular0Color", "Specular1Color", "Constant0Color",
                "Constant1Color", "Constant2Color", "Constant3Color", "Constant4Color", "Constant5Color", "BlendColor",
            ]));
            v.push(f("ColorScale", T::F32));
            for n in ["Dist0SamplerPtr", "Dist1SamplerPtr", "FresnelSamplerPtr", "ReflecRSamplerPtr", "ReflecGSamplerPtr", "ReflecBSamplerPtr"] {
                v.push(f(n, T::U32));
            }
            v.extend([
                f("LayerConfig", T::U8), f("FresnelSelector", T::U8), f("BumpMode", T::U8), f("BumpTexture", T::U8),
                f("LUTConfigCommands", T::Array(El::U32)).inl().fixed_(6), f("ConstantColors", T::I32),
                f("PolygonOffsetUnit", T::F32), f("FragmentShaderCommands", T::Array(El::U32)).ver_(Cmp::Ge, 7).repeat_(),
                f("FragmentShaderCommandsCompat", T::Array(El::U32)).ver_(Cmp::Lt, 7),
            ]);
            for n in [
                "LUTDist0TableName", "LUTDist1TableName", "LUTFresnelTableName", "LUTReflecRTableName", "LUTReflecGTableName",
                "LUTReflecBTableName", "LUTDist0SamplerName", "LUTDist1SamplerName", "LUTFresnelSamplerName",
                "LUTReflecRSamplerName", "LUTReflecGSamplerName", "LUTReflecBSamplerName", "ShaderReference", "ModelReference",
            ] {
                v.push(f(n, T::Str));
            }
            v.push(meta().ver_(Cmp::Ge, 7));
            v
        }
        Cls::MatShader => vec![],
        Cls::TexCoord => {
            class = false;
            vec![
                f("Flags", T::U8), f("TransformType", T::U8), f("MappingType", T::U8), f("ReferenceCameraIndex", T::I8),
                f("Scale", T::Vec2), f("Rotation", T::F32), f("Translation", T::Vec2),
            ]
        }
        Cls::TexMapper => {
            class = false;
            vec![
                f("SamplerType", T::U8), f("_WrapU", T::U8), f("_WrapV", T::U8), f("MagFilter", T::U8), f("MinFilter", T::U8),
                f("MinLOD", T::U8).pad_(4), f("LODBias", T::F32), f("BorderColor", T::Rgba),
            ]
        }
        Cls::Texture => {
            custom = true; cmd = true;
            vec![
                f("Texture0Commands", T::Array(El::U32)), f("Texture1Commands", T::Array(El::U32)),
                f("Texture2Commands", T::Array(El::U32)), f("_Format", T::U8), f("MipmapSize", T::U8).pad_(4), f("_Name", T::Str),
            ]
        }
        Cls::Lut => vec![f("Samplers", T::List(El::Obj(Cls::LutSampler))), f("_Name", T::Str)],
        Cls::LutSampler => {
            inline = true; custom = true;
            vec![f("Flags", T::U8).pad_(4), f("Commands", T::Array(El::U32)), f("_Name", T::Str)]
        }
        Cls::Shader => vec![
            f("Program", T::Array(El::U8)), f("ShaderAllCommands", T::Array(El::U32)), f("ShaderProgramCommands", T::Array(El::U32)),
            f("ShaderSetupCommands", T::Array(El::U32)), f("VtxShaderIndex", T::I16), f("GeoShaderIndex", T::I16),
            f("BindingAddress", T::U32), f("_Name", T::Str), f("UserDefinedAddress", T::U32),
        ],
        Cls::Light => vec![
            f("_Name", T::Str), f("TransformScale", T::Vec3), f("TransformRotation", T::Vec3), f("TransformTranslation", T::Vec3),
            f("Type", T::U8), f("Enabled", T::U8), f("Flags", T::U8), f("LUTConfig", T::U8), meta(),
            f("Content", T::Object).inl().choice_("Type", vec![
                (1, o(Cls::HemiLight)), (2, o(Cls::AmbLight)), (4, o(Cls::VtxLight)), (5, o(Cls::VtxLight)), (6, o(Cls::VtxLight)),
                (7, o(Cls::VtxLight)), (8, o(Cls::FragLight)), (9, o(Cls::FragLight)), (10, o(Cls::FragLight)), (11, o(Cls::FragLight)),
            ]),
        ],
        Cls::FragLight => {
            let mut v = rgba(&["AmbientColor", "DiffuseColor", "Specular0Color", "Specular1Color"]);
            v.extend([
                f("Direction", T::Vec3), f("DistanceSamplerPtr", T::U32), f("AngleSamplerPtr", T::U32),
                f("AttenuationStart", T::F32), f("AttenuationEnd", T::F32), f("DistanceLUTTableName", T::Str),
                f("DistanceLUTSamplerName", T::Str), f("AngleLUTTableName", T::Str), f("AngleLUTSamplerName", T::Str),
            ]);
            v
        }
        Cls::HemiLight | Cls::AmbLight | Cls::VtxLight | Cls::LightAnim | Cls::AnimQuat | Cls::AnimMtx | Cls::VertexData => {
            unsupported = true;
            if c == Cls::VertexData { class = false; }
            vec![]
        }
        Cls::Camera => vec![
            f("_Name", T::Str), f("TransformScale", T::Vec3), f("TransformRotation", T::Vec3), f("TransformTranslation", T::Vec3),
            f("ViewType", T::U8), f("ProjectionType", T::U8), f("Flags", T::U8).pad_(2), f("WScale", T::F32),
            f("View", T::Object).choice_("ViewType", vec![(0, o(Cls::ViewAim)), (1, o(Cls::ViewLookAt)), (2, o(Cls::ViewRot))]),
            f("Projection", T::Object).choice_("ProjectionType", vec![(0, o(Cls::ProjPersp)), (1, o(Cls::ProjOrtho))]),
            meta(),
        ],
        Cls::ViewAim => vec![f("Target", T::Vec3), f("Twist", T::F32)],
        Cls::ViewLookAt => vec![f("Target", T::Vec3), f("UpVector", T::Vec3)],
        Cls::ViewRot => vec![f("Rotation", T::Vec3)],
        Cls::ProjPersp => vec![f("ZNear", T::F32), f("ZFar", T::F32), f("AspectRatio", T::F32), f("FOVY", T::F32)],
        Cls::ProjOrtho => vec![f("ZNear", T::F32), f("ZFar", T::F32), f("AspectRatio", T::F32), f("Height", T::F32)],
        Cls::Fog => vec![
            f("_Name", T::Str), f("TransformScale", T::Vec3), f("TransformRotation", T::Vec3), f("TransformTranslation", T::Vec3),
            f("Type", T::U8), f("Flags", T::U8).pad_(4), f("Color", T::Rgba), f("MinDepth", T::F32), f("MaxDepth", T::F32),
            f("Density", T::F32), meta(),
        ],
        Cls::Scene => vec![
            f("_Name", T::Str), f("Cameras", T::List(El::Obj(Cls::IdxName))), f("LightSets", T::List(El::Obj(Cls::IdxNameArr))),
            f("Fogs", T::List(El::Obj(Cls::IdxName))), meta(),
        ],
        Cls::IdxName => { inline = true; vec![f("Index", T::I32), f("_Name", T::Str)] }
        Cls::IdxNameArr => { inline = true; vec![f("Index", T::I32), f("Names", T::List(El::Str))] }
        Cls::Anim => anim_fields(),
        Cls::MatAnim => {
            let mut v = anim_fields();
            v.push(f("TextureNames", T::List(El::Str)));
            v
        }
        Cls::CamAnim => {
            custom = true;
            let mut v = anim_fields();
            v.extend([
                f("ViewType", T::U8), f("ProjectionType", T::U8),
                f("ElementIndices", T::Array(El::I8)).inl().fixed_(10).pad_(4),
            ]);
            v
        }
        Cls::Elem => {
            custom = true;
            vec![
                f("_Name", T::Str), f("TargetType", T::U16), f("PrimitiveType", T::U16),
                f("_Content", T::Object).inl().choice_("PrimitiveType", vec![
                    (0, o(Cls::AnimFloat)), (2, o(Cls::AnimVec2)), (3, o(Cls::AnimVec3)), (4, o(Cls::AnimTransform)),
                    (5, o(Cls::AnimRgba)), (6, o(Cls::AnimFloat)), (7, o(Cls::AnimQuat)), (8, o(Cls::AnimBool)),
                    (9, o(Cls::AnimMtx)),
                ]),
            ]
        }
        Cls::Kfg => {
            custom = true;
            let mut v = curve_fields();
            for (n, t) in [
                ("InterpolationType", T::U8), ("Quantization", T::U8), ("Count", T::U16), ("ValueScale", T::F32),
                ("ValueOffset", T::F32), ("FrameScale", T::F32), ("InvDuration", T::F32),
            ] {
                v.push(f(n, t).ver_(Cmp::Gt, 0x20));
            }
            v
        }
        Cls::AnimFloat | Cls::AnimVec2 | Cls::AnimVec3 | Cls::AnimRgba => { custom = true; vec![] }
        Cls::AnimTransform => { custom = true; vec![f("Flags", T::U32)] }
        Cls::AnimBool => {
            let mut v = curve_fields();
            v.push(f("Values", T::List(El::Bool)));
            v
        }
        Cls::Meta => vec![f("Values", o(Cls::DictMeta))],
        Cls::MetaVal => {
            inline = true;
            vec![
                f("_Name", T::Str), f("Type", T::U16),
                f("Values", T::IList).short_().choice_("Type", vec![
                    (0, T::List(El::I32)), (1, T::List(El::F32)), (2, T::List(El::Str)), (3, T::List(El::Obj(Cls::Utf16))),
                    (4, T::List(El::Obj(Cls::BBox))), (5, T::List(El::Obj(Cls::VertexData))),
                ]),
            ]
        }
        Cls::Utf16 => { custom = true; vec![] }
        Cls::BBox => { class = false; vec![f("Center", T::Vec3), f("Orientation", T::M33), f("Size", T::Vec3)] }
        Cls::Bone => {
            inline = true;
            vec![
                f("_Flags", T::U32), f("ParentIndex", T::I16).pad_(4), f("Scale", T::Vec3), f("Rotation", T::Vec3),
                f("Translation", T::Vec3), f("InverseTransform", T::M34), f("_Name", T::Str), meta(),
            ]
        }
        _ => unreachable!("{c:?}"),
    };
    ClsInfo { name: cls_name(c), class, inline, custom, cmd, unsupported, fields }
}

fn cls_name(c: Cls) -> &'static str {
    match c {
        Cls::H3D => "H3D", Cls::Tree => "H3DPatriciaTree", Cls::TreeNode => "H3DPatriciaTreeNode", Cls::Model => "H3DModel",
        Cls::Mesh => "H3DMesh", Cls::SubMesh => "H3DSubMesh", Cls::SubMeshCulling => "H3DSubMeshCulling",
        Cls::CullNode => "CullingNodeData", Cls::Bounding => "BoundingData", Cls::CullFace => "SubMeshCullingFace",
        Cls::Material => "H3DMaterial", Cls::MatParams => "H3DMaterialParams", Cls::MatShader => "H3DMaterialShader",
        Cls::TexCoord => "H3DTextureCoord", Cls::TexMapper => "H3DTextureMapper", Cls::Texture => "H3DTexture",
        Cls::Lut => "H3DLUT", Cls::LutSampler => "H3DLUTSampler", Cls::Shader => "H3DShader", Cls::Light => "H3DLight",
        Cls::FragLight => "H3DFragmentLight", Cls::HemiLight => "H3DHemisphereLight", Cls::AmbLight => "H3DAmbientLight",
        Cls::VtxLight => "H3DVertexLight", Cls::Camera => "H3DCamera", Cls::ViewAim => "H3DCameraViewAim",
        Cls::ViewLookAt => "H3DCameraViewLookAt", Cls::ViewRot => "H3DCameraViewRotation",
        Cls::ProjPersp => "H3DCameraProjectionPerspective", Cls::ProjOrtho => "H3DCameraProjectionOrthogonal",
        Cls::Fog => "H3DFog", Cls::Scene => "H3DScene", Cls::IdxName => "IndexedName", Cls::IdxNameArr => "IndexedNameArray",
        Cls::Anim => "H3DAnimation", Cls::MatAnim => "H3DMaterialAnim", Cls::CamAnim => "H3DCameraAnim",
        Cls::LightAnim => "H3DLightAnim", Cls::Elem => "H3DAnimationElement", Cls::Kfg => "H3DFloatKeyFrameGroup",
        Cls::AnimFloat => "H3DAnimFloat", Cls::AnimVec2 => "H3DAnimVector2D", Cls::AnimVec3 => "H3DAnimVector3D",
        Cls::AnimRgba => "H3DAnimRGBA", Cls::AnimTransform => "H3DAnimTransform", Cls::AnimBool => "H3DAnimBoolean",
        Cls::AnimQuat => "H3DAnimQuatTransform", Cls::AnimMtx => "H3DAnimMtxTransform", Cls::Meta => "H3DMetaData",
        Cls::MetaVal => "H3DMetaDataValue", Cls::Utf16 => "H3DStringUtf16", Cls::BBox => "H3DBoundingBox",
        Cls::VertexData => "H3DVertexData", Cls::Bone => "H3DBone",
        _ => "H3DDict",
    }
}
