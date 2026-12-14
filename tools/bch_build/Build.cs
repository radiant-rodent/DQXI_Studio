// BchBuild build <spec.json> <out.bch>: replace a donor BCH's textures / materials / meshes.
//
// spec: { "donor": bch, "model": 0, "keep_meshes": false, "keep_textures": false, "keep_materials": false,
//         "textures": [{"name", "png", "format": "RGBA8"}],
//         "materials": [{"name", "template", "tex0", "nearest": true, "wrap": "repeat", "alpha_test": 0..255, "cull": "back|none"}],
//         "skeleton": [{"name","parent","t":[3],"r":[3],"s":[3]}]   optional: replaces the skeleton (smooth skinning, model space)
//         "meshes": [{"material", "template_mesh": 0, "node": 0, "layer": 0, "priority": 0, "skin": "none|smooth", "bone": 0,
//                     "verts": [[x,y,z, u,v, nx,ny,nz, r,g,b,a, (bone)]], "tris": [i,...]}] }
using System.Numerics;
using System.Text.Json;
using SixLabors.ImageSharp;
using SixLabors.ImageSharp.PixelFormats;
using SPICA.Formats.CtrH3D;
using SPICA.Formats.CtrH3D.Model;
using SPICA.Formats.CtrH3D.Model.Material;
using SPICA.Formats.CtrH3D.Model.Mesh;
using SPICA.Formats.CtrH3D.Texture;
using SPICA.PICA.Commands;
using SPICA.PICA.Converters;
using SPICA.Math3D;

static class Build
{
    static float F(JsonElement e) => (float)e.GetDouble();

    public static Matrix4x4 Local(H3DBone b) =>
        Matrix4x4.CreateScale(b.Scale) * Matrix4x4.CreateRotationX(b.Rotation.X) * Matrix4x4.CreateRotationY(b.Rotation.Y)
        * Matrix4x4.CreateRotationZ(b.Rotation.Z) * Matrix4x4.CreateTranslation(b.Translation);

    public static int Run(string specPath, string outPath)
    {
        var spec = JsonDocument.Parse(File.ReadAllText(specPath)).RootElement;
        string donor = spec.GetProperty("donor").GetString();
        byte[] donorBytes = File.ReadAllBytes(donor);
        var h = H3D.Open((byte[])donorBytes.Clone());
        int mi = spec.TryGetProperty("model", out var me) ? me.GetInt32() : 0;
        var model = h.Models[mi];

        if (!(spec.TryGetProperty("keep_textures", out var kt) && kt.GetBoolean())) h.Textures.Clear();
        foreach (var t in spec.GetProperty("textures").EnumerateArray())
        {
            var img = Image.Load<Rgba32>(t.GetProperty("png").GetString());
            var fmt = Enum.Parse<PICATextureFormat>(t.TryGetProperty("format", out var f) ? f.GetString() : "RGBA8");
            string name = t.GetProperty("name").GetString();
            if (h.Textures.Contains(name)) h.Textures.Remove(h.Textures[name]);
            h.Textures.Add(new H3DTexture(name, img, fmt));
        }

        // materials: each one a fresh copy of a donor material (re-read the donor so no object is shared)
        var newMats = new List<H3DMaterial>();
        foreach (var m in spec.GetProperty("materials").EnumerateArray())
        {
            var fresh = H3D.Open((byte[])donorBytes.Clone()).Models[mi];
            var mat = fresh.Materials[m.GetProperty("template").GetString()];
            mat.Name = m.GetProperty("name").GetString();
            mat.Texture0Name = m.GetProperty("tex0").GetString();
            if (m.TryGetProperty("tex1", out var t1)) mat.Texture1Name = t1.GetString();
            if (m.TryGetProperty("nearest", out var nr) && nr.GetBoolean())
            {
                for (int i = 0; i < mat.TextureMappers.Length; i++)
                {
                    mat.TextureMappers[i].MagFilter = H3DTextureMagFilter.Nearest;
                    mat.TextureMappers[i].MinFilter = H3DTextureMinFilter.Nearest;
                }
            }
            if (m.TryGetProperty("wrap", out var wr) && wr.GetString() == "repeat")
            {
                mat.TextureMappers[0].WrapU = PICATextureWrap.Repeat;
                mat.TextureMappers[0].WrapV = PICATextureWrap.Repeat;
            }
            if (m.TryGetProperty("alpha_test", out var at) && at.ValueKind == JsonValueKind.Number)
            {
                var a = mat.MaterialParams.AlphaTest;
                a.Enabled = true; a.Function = PICATestFunc.Greater; a.Reference = (byte)at.GetInt32();
                mat.MaterialParams.AlphaTest = a;
            }
            if (m.TryGetProperty("unlit", out var ul) && ul.GetBoolean())
            {
                // colour = vertex colour x texture x 2, no scene light, no fog
                mat.MaterialParams.Flags &= ~(H3DMaterialFlags.IsFogEnabled | H3DMaterialFlags.IsFragmentLightingEnabled);
                var s0 = mat.MaterialParams.TexEnvStages[0];
                s0.Source.Color[0] = SPICA.PICA.Commands.PICATextureCombinerSource.PrimaryColor;
                s0.Source.Color[1] = SPICA.PICA.Commands.PICATextureCombinerSource.PrimaryColor;
                s0.Combiner.Color = SPICA.PICA.Commands.PICATextureCombinerMode.Replace;
                mat.MaterialParams.TexEnvStages[0] = s0;
            }
            if (m.TryGetProperty("cull", out var cu))
                mat.MaterialParams.FaceCulling = cu.GetString() == "none" ? PICAFaceCulling.Never : PICAFaceCulling.BackFace;
            newMats.Add(mat);
        }
        bool keepMats = spec.TryGetProperty("keep_materials", out var km) && km.GetBoolean();
        if (!keepMats) model.Materials.Clear();
        foreach (var mat in newMats)
        {
            if (model.Materials.Contains(mat.Name)) model.Materials.Remove(model.Materials[mat.Name]);
            model.Materials.Add(mat);
        }

        if (spec.TryGetProperty("skeleton", out var sk))
        {
            model.Skeleton.Clear();
            foreach (var b in sk.EnumerateArray())
            {
                var bone = new H3DBone();
                bone.Name = b.GetProperty("name").GetString();
                bone.ParentIndex = (short)b.GetProperty("parent").GetInt32();
                var tt = b.GetProperty("t"); bone.Translation = new Vector3(F(tt[0]), F(tt[1]), F(tt[2]));
                bone.Rotation = b.TryGetProperty("r", out var rr) ? new Vector3(F(rr[0]), F(rr[1]), F(rr[2])) : Vector3.Zero;
                bone.Scale = b.TryGetProperty("s", out var ss) ? new Vector3(F(ss[0]), F(ss[1]), F(ss[2])) : Vector3.One;
                model.Skeleton.Add(bone);
            }
        }
        // inverse bind matrices from the rest pose (also for a kept skeleton, so they are consistent)
        if (spec.TryGetProperty("skeleton", out _))
        {
            var world = new Matrix4x4[model.Skeleton.Count];
            for (int i = 0; i < model.Skeleton.Count; i++)
            {
                var b = model.Skeleton[i];
                world[i] = b.ParentIndex >= 0 ? Local(b) * world[b.ParentIndex] : Local(b);
                Matrix4x4.Invert(world[i], out var inv);
                b.InverseTransform = new Matrix3x4(inv);
            }
        }

        // extra bones appended to the donor skeleton (their own inverse binds), and donor bones moved under them
        if (spec.TryGetProperty("append_bones", out var ab))
        {
            Matrix4x4 World(int i)
            {
                Matrix4x4.Invert(model.Skeleton[i].InverseTransform.ToMatrix4x4(), out var w);
                return w;
            }
            void Bind(H3DBone bone)
            {
                var w = Local(bone) * World(bone.ParentIndex);
                Matrix4x4.Invert(w, out var inv);
                bone.InverseTransform = new Matrix3x4(inv);
            }
            // the engine walks bones in index order, so a moved bone (e.g. FocusPoint) is appended as a new bone
            // after its new parent; the old one is renamed so lookups by name find the new one
            foreach (var b in ab.EnumerateArray())
            {
                string name = b.GetProperty("name").GetString();
                int old = model.Skeleton.Find(name);
                if (old >= 0)
                {
                    // the name index (patricia tree) is built on Add: rebuild it after the rename
                    model.Skeleton[old].Name = name + "_old";
                    var all = model.Skeleton.ToList();
                    model.Skeleton.Clear();
                    foreach (var x in all) model.Skeleton.Add(x);
                }
                var bone = new H3DBone();
                bone.Name = name;
                bone.ParentIndex = (short)model.Skeleton.Find(b.GetProperty("parent").GetString());
                if (bone.ParentIndex < 0) throw new Exception("no parent bone " + b.GetProperty("parent").GetString());
                var tt = b.GetProperty("t"); bone.Translation = new Vector3(F(tt[0]), F(tt[1]), F(tt[2]));
                bone.Rotation = b.TryGetProperty("r", out var rr) ? new Vector3(F(rr[0]), F(rr[1]), F(rr[2])) : Vector3.Zero;
                bone.Scale = b.TryGetProperty("s", out var ss) ? new Vector3(F(ss[0]), F(ss[1]), F(ss[2])) : Vector3.One;
                bone.Flags = bone.Scale == Vector3.One
                    ? (H3DBoneFlags.IsScaleUniform | H3DBoneFlags.IsScaleVolumeOne)
                    : (bone.Scale.X == bone.Scale.Y && bone.Scale.Y == bone.Scale.Z ? H3DBoneFlags.IsScaleUniform : 0);
                model.Skeleton.Add(bone);
                Bind(bone);
            }
        }

        // rest scale of named bones, inverse binds unchanged: "Top": 0.96 shrinks a whole model built at the old scale
        if (spec.TryGetProperty("bone_scale", out var bsc))
            foreach (var e in bsc.EnumerateObject())
            {
                int bi = model.Skeleton.Find(e.Name);
                if (bi >= 0) { float v = F(e.Value); model.Skeleton[bi].Scale = new Vector3(v, v, v); }
            }

        bool keepMeshes = spec.TryGetProperty("keep_meshes", out var kmsh) && kmsh.GetBoolean();
        bool appendMeshes = spec.TryGetProperty("append_meshes", out var amsh) && amsh.GetBoolean();
        if (!keepMeshes || appendMeshes)
        {
            var templates = model.Meshes.ToList();
            if (!appendMeshes) model.ClearMeshes();
            foreach (var m in spec.GetProperty("meshes").EnumerateArray())
            {
                bool smooth = m.TryGetProperty("skin", out var sv) && sv.GetString() == "smooth";
                var attrs = new List<PICAAttribute>
                {
                    new() { Name = PICAAttributeName.Position, Format = PICAAttributeFormat.Float, Elements = 3, Scale = 1 },
                    new() { Name = PICAAttributeName.TexCoord0, Format = PICAAttributeFormat.Float, Elements = 2, Scale = 1 },
                    new() { Name = PICAAttributeName.Normal, Format = PICAAttributeFormat.Float, Elements = 3, Scale = 1 },
                    new() { Name = PICAAttributeName.Color, Format = PICAAttributeFormat.Ubyte, Elements = 4, Scale = 1f / 255 },
                };
                if (smooth)
                {
                    attrs.Add(new() { Name = PICAAttributeName.BoneIndex, Format = PICAAttributeFormat.Ubyte, Elements = 1, Scale = 1 });
                    attrs.Add(new() { Name = PICAAttributeName.BoneWeight, Format = PICAAttributeFormat.Ubyte, Elements = 1, Scale = 0.01f });
                }
                var verts = new List<PICAVertex>();
                var palette = new List<ushort>();
                foreach (var v in m.GetProperty("verts").EnumerateArray())
                {
                    var pv = new PICAVertex();
                    pv.Position = new Vector4(F(v[0]), F(v[1]), F(v[2]), 1);
                    pv.TexCoord0 = new Vector4(F(v[3]), F(v[4]), 0, 0);
                    pv.Normal = new Vector4(F(v[5]), F(v[6]), F(v[7]), 0);
                    pv.Color = new Vector4(F(v[8]), F(v[9]), F(v[10]), F(v[11]));
                    if (smooth)
                    {
                        if (v.GetArrayLength() >= 16)
                        {
                            ushort b0 = (ushort)v[12].GetInt32();
                            float w0 = F(v[13]);
                            ushort b1 = (ushort)v[14].GetInt32();
                            float w1 = F(v[15]);
                            int p0 = palette.IndexOf(b0);
                            if (p0 < 0) { palette.Add(b0); p0 = palette.Count - 1; }
                            int p1 = palette.IndexOf(b1);
                            if (p1 < 0) { palette.Add(b1); p1 = palette.Count - 1; }
                            pv.Indices[0] = p0; pv.Weights[0] = w0;
                            pv.Indices[1] = p1; pv.Weights[1] = w1;
                        }
                        else
                        {
                            ushort bone = (ushort)v[12].GetInt32();
                            int pi = palette.IndexOf(bone);
                            if (pi < 0) { palette.Add(bone); pi = palette.Count - 1; }
                            pv.Indices[0] = pi; pv.Weights[0] = 1f;
                            pv.Indices[1] = pi; pv.Weights[1] = 0f;
                        }
                    }
                    verts.Add(pv);
                }
                var idx = m.GetProperty("tris").EnumerateArray().Select(x => (ushort)x.GetInt32()).ToArray();
                if (palette.Count > 20) throw new Exception("more than 20 bones in one mesh");
                var sub = smooth ? new H3DSubMesh(idx, palette.ToArray(), H3DSubMeshSkinning.Smooth)
                                 : new H3DSubMesh(idx, new ushort[] { (ushort)(m.TryGetProperty("bone", out var bo) ? bo.GetInt32() : 0) }, H3DSubMeshSkinning.None);
                H3DMesh mesh;
                if (!smooth)
                {
                    // static mesh: a fresh copy of a donor mesh keeps every hidden field; only the buffers change.
                    // Same vertex format as the retail backgrounds: float position, short UV, byte normal, ubyte colour (24 bytes)
                    int tplIndex = m.TryGetProperty("template_mesh", out var tmi) ? tmi.GetInt32() : 1;
                    mesh = H3D.Open((byte[])donorBytes.Clone()).Models[mi].Meshes[tplIndex];
                    float uvScale = 1f / 1024;
                    attrs = new List<PICAAttribute>
                    {
                        new() { Name = PICAAttributeName.Position, Format = PICAAttributeFormat.Float, Elements = 3, Scale = 1 },
                        new() { Name = PICAAttributeName.TexCoord0, Format = PICAAttributeFormat.Short, Elements = 2, Scale = uvScale },
                        new() { Name = PICAAttributeName.Normal, Format = PICAAttributeFormat.Byte, Elements = 3, Scale = 1f / 127 },
                        new() { Name = PICAAttributeName.Color, Format = PICAAttributeFormat.Ubyte, Elements = 4, Scale = 1f / 255 },
                    };
                    mesh.Attributes = attrs;
                    mesh.FixedAttributes.RemoveAll(f => attrs.Any(x => x.Name == f.Name));
                    mesh.VertexStride = 24;
                    mesh.RawBuffer = VerticesConverter.GetBuffer(verts, attrs, 24);
                    mesh.SubMeshes[0].Indices = idx;
                    if (m.TryGetProperty("bone", out var fb)) mesh.SubMeshes[0].BoneIndices = new ushort[] { (ushort)fb.GetInt32() };
                    sub = mesh.SubMeshes[0];
                }
                else
                {
                    // skinned mesh: a fresh copy of a donor skinned mesh (keeps shader switches), buffers replaced
                    int tplIndex = m.TryGetProperty("template_mesh", out var tmi) ? tmi.GetInt32() : 0;
                    mesh = H3D.Open((byte[])donorBytes.Clone()).Models[mi].Meshes[tplIndex];
                    attrs = new List<PICAAttribute>
                    {
                        new() { Name = PICAAttributeName.Position, Format = PICAAttributeFormat.Float, Elements = 3, Scale = 1 },
                        new() { Name = PICAAttributeName.Normal, Format = PICAAttributeFormat.Short, Elements = 3, Scale = 1f / 32767 },
                        new() { Name = PICAAttributeName.TexCoord0, Format = PICAAttributeFormat.Short, Elements = 2, Scale = 1f / 1024 },
                        new() { Name = PICAAttributeName.BoneIndex, Format = PICAAttributeFormat.Ubyte, Elements = 2, Scale = 1 },
                        new() { Name = PICAAttributeName.BoneWeight, Format = PICAAttributeFormat.Ubyte, Elements = 2, Scale = 0.01f },
                    };
                    for (int vi = 0; vi < verts.Count; vi++)
                    {
                        var pv = verts[vi];
                        if (pv.Weights[1] == 0f && pv.Weights[0] == 1f)
                        {
                            pv.Indices[1] = pv.Indices[0];
                            verts[vi] = pv;
                        }
                    }
                    int stride = VerticesConverter.CalculateStride(attrs);
                    mesh.Attributes = attrs;
                    mesh.FixedAttributes.RemoveAll(f => attrs.Any(x => x.Name == f.Name));
                    mesh.VertexStride = stride;
                    mesh.RawBuffer = VerticesConverter.GetBuffer(verts, attrs, stride);
                    var s0 = mesh.SubMeshes[0];
                    s0.Indices = idx;
                    s0.BoneIndices = palette.ToArray();
                    mesh.SubMeshes = new List<H3DSubMesh> { s0 };
                    sub = s0;
                }
                var tpl = templates[m.TryGetProperty("template_mesh", out var tm) ? tm.GetInt32() : 0];

                mesh.MaterialIndex = (ushort)model.Materials.Find(m.GetProperty("material").GetString());
                mesh.NodeIndex = (ushort)(m.TryGetProperty("node", out var nd) ? nd.GetInt32() : tpl.NodeIndex);
                mesh.Layer = m.TryGetProperty("layer", out var ly) ? ly.GetInt32() : tpl.Layer;
                mesh.Priority = m.TryGetProperty("priority", out var pr) ? pr.GetInt32() : tpl.Priority;
                

                var c = Vector3.Zero;
                foreach (var v in verts) c += new Vector3(v.Position.X, v.Position.Y, v.Position.Z);
                mesh.MeshCenter = verts.Count > 0 ? c / verts.Count : Vector3.Zero;
                mesh.Parent = model;
                model.AddMesh(mesh);
            }
        }
        if (spec.TryGetProperty("clear_other_models", out var com) && com.GetBoolean())
            for (int k = 0; k < h.Models.Count; k++)
                if (k != mi) h.Models[k].ClearMeshes();
        H3D.Save(outPath, h);
        Console.WriteLine($"wrote {outPath}: {model.Meshes.Count} meshes, {model.Materials.Count} materials, {h.Textures.Count} textures, {model.Skeleton.Count} bones");
        return 0;
    }
}
