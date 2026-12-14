// BchBuild: SPICA-based BCH writer.
//   BchBuild roundtrip <in.bch> <out.bch>     load with SPICA and save again (format test)
using SPICA.Formats.CtrH3D;

System.Globalization.CultureInfo.DefaultThreadCurrentCulture = System.Globalization.CultureInfo.InvariantCulture;
System.Globalization.CultureInfo.CurrentCulture = System.Globalization.CultureInfo.InvariantCulture;

if (args.Length >= 3 && args[0] == "roundtrip")
{
    var h = H3D.Open(File.ReadAllBytes(args[1]));
    Console.WriteLine($"compat {h.BackwardCompatibility}/{h.ForwardCompatibility} conv {h.ConverterVersion} models {h.Models.Count} tex {h.Textures.Count} mats {h.Materials.Count} shaders {h.Shaders.Count} luts {h.LUTs.Count}");
    H3D.Save(args[2], h);
    Console.WriteLine($"{new FileInfo(args[1]).Length} -> {new FileInfo(args[2]).Length}");
    return 0;
}
static void Readd<T>(SPICA.Formats.CtrH3D.H3DDict<T> d) where T : SPICA.Formats.Common.INamed
{
    var l = d.ToList();
    d.Clear();
    foreach (var x in l) d.Add(x);
}
if (args.Length >= 3 && (args[0] == "roundtrip-hash" || args[0] == "rebuild-hash"))
{
    // rebuild-hash: the same, but every dict (scene dicts, model materials + skeleton) is cleared and re-filled first,
    // so every name tree is rebuilt by SPICA's PatriciaTree.Insert (tests the Rust tree builder)
    bool rebuild = args[0] == "rebuild-hash";
    // BchBuild roundtrip-hash <list.txt> <out.tsv> [keep_dir]: H3D.Open + H3D.Save of every listed BCH (in parallel);
    // per line "path \t size \t sha256 of the saved bytes" or "path \t ERR \t message" (the Rust port's parity reference)
    var paths = File.ReadAllLines(args[1]).Where(l => l.Length > 0).ToArray();
    string keep = args.Length > 3 ? args[3] : null;
    var rows = new string[paths.Length];
    var console = Console.Out;
    Console.SetOut(TextWriter.Null);    // SPICA's serializer prints every object it writes
    Parallel.For(0, paths.Length, new ParallelOptions { MaxDegreeOfParallelism = Environment.ProcessorCount }, i =>
    {
        try
        {
            var h = H3D.Open(File.ReadAllBytes(paths[i]));
            if (rebuild)
            {
                Readd(h.Models); Readd(h.Materials); Readd(h.Shaders); Readd(h.Textures); Readd(h.LUTs); Readd(h.Lights);
                Readd(h.Cameras); Readd(h.Fogs); Readd(h.SkeletalAnimations); Readd(h.MaterialAnimations);
                Readd(h.VisibilityAnimations); Readd(h.LightAnimations); Readd(h.CameraAnimations); Readd(h.FogAnimations);
                Readd(h.Scenes);
                foreach (var m in h.Models) { Readd(m.Materials); Readd(m.Skeleton); }
            }
            using var ms = new MemoryStream();
            H3D.Save(ms, h);
            var bytes = ms.ToArray();
            if (keep != null) File.WriteAllBytes(Path.Combine(keep, $"{i:D5}.bch"), bytes);
            rows[i] = $"{paths[i]}\t{bytes.Length}\t{Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(bytes)).ToLowerInvariant()}";
        }
        catch (Exception e)
        {
            rows[i] = $"{paths[i]}\tERR\t{e.GetType().Name}: {e.Message.Replace('\t', ' ').Replace('\n', ' ')}";
        }
    });
    Console.SetOut(console);
    File.WriteAllLines(args[2], rows);
    Console.WriteLine($"{rows.Length} files, {rows.Count(r => r.Contains("\tERR\t"))} errors -> {args[2]}");
    return 0;
}
if (args.Length >= 2 && args[0] == "nettest2")
{
    // BchBuild nettest2 <out.txt>: System.Numerics results (bits) the Rust Build port must copy
    var o = new List<string>();
    var rnd = new Random(99);
    float R(float a) => (float)(rnd.NextDouble() * 2 - 1) * a;
    string B(System.Numerics.Matrix4x4 m) => string.Join(",", new[] { m.M11, m.M12, m.M13, m.M14, m.M21, m.M22, m.M23, m.M24, m.M31, m.M32, m.M33, m.M34, m.M41, m.M42, m.M43, m.M44 }.Select(f => BitConverter.SingleToUInt32Bits(f).ToString("x8")));
    string F(float f) => BitConverter.SingleToUInt32Bits(f).ToString("x8");
    for (int i = 0; i < 2000; i++)
    {
        var s = new System.Numerics.Vector3(i % 3 == 0 ? 1 : 0.5f + R(0.4f) + 0.5f, i % 3 == 0 ? 1 : 1 + R(0.3f), i % 3 == 0 ? 1 : 1 + R(0.3f));
        var r = new System.Numerics.Vector3(R(3.2f), R(3.2f), R(3.2f));
        var t = new System.Numerics.Vector3(R(100), R(100), R(100));
        var s2 = new System.Numerics.Vector3(1 + R(0.2f), 1, 1); var r2 = new System.Numerics.Vector3(R(3), R(3), R(3)); var t2 = new System.Numerics.Vector3(R(50), R(50), R(50));
        var b = new SPICA.Formats.CtrH3D.Model.H3DBone { Scale = s, Rotation = r, Translation = t };
        var b2 = new SPICA.Formats.CtrH3D.Model.H3DBone { Scale = s2, Rotation = r2, Translation = t2 };
        var l1 = Build.Local(b); var l2 = Build.Local(b2);
        var w = l1 * l2;
        System.Numerics.Matrix4x4.Invert(w, out var inv);
        var a = new SPICA.Math3D.Matrix3x4(inv);
        System.Numerics.Matrix4x4.Invert(a.ToMatrix4x4(), out var back);
        o.Add($"m {F(s.X)},{F(s.Y)},{F(s.Z)},{F(r.X)},{F(r.Y)},{F(r.Z)},{F(t.X)},{F(t.Y)},{F(t.Z)},{F(s2.X)},{F(s2.Y)},{F(s2.Z)},{F(r2.X)},{F(r2.Y)},{F(r2.Z)},{F(t2.X)},{F(t2.Y)},{F(t2.Z)};{B(l1)};{B(w)};{B(inv)};{B(back)}");
        float x = R(1000);
        o.Add($"f {F(x)};{F(MathF.Cos(x))};{F(MathF.Sin(x))};{F((float)Math.Round(x))};{F((float)Math.Round(x * 0.5f + 0.5f))}");
        var v = new System.Numerics.Vector3(R(1000), R(1000), R(1000)); int n = rnd.Next(1, 5000);
        var q = v / n;
        o.Add($"v {F(v.X)},{F(v.Y)},{F(v.Z)},{n};{F(q.X)},{F(q.Y)},{F(q.Z)}");
    }
    File.WriteAllLines(args[1], o);
    return 0;
}
if (args.Length >= 2 && args[0] == "resizetest")
{
    // BchBuild resizetest <dir>: random RGBA pictures resized the way H3DTexture does (ImageSharp Lanczos3), one file
    // per case: w, h, nw, nh (u32) + input RGBA + output RGBA (the Rust port's reference)
    Directory.CreateDirectory(args[1]);
    var rnd = new Random(42);
    int k = 0;
    int[] sizes = { 1, 2, 3, 5, 7, 8, 9, 15, 16, 17, 24, 31, 33, 48, 63, 64, 65, 100, 127, 129, 200, 255, 256, 257, 300, 333, 511, 513, 600, 1000 };
    for (int c = 0; c < 220; c++)
    {
        int w = c < 30 ? sizes[c] : sizes[rnd.Next(sizes.Length)];
        int h = c < 30 ? sizes[(c * 7) % sizes.Length] : sizes[rnd.Next(sizes.Length)];
        if (w * h > 400000) { h = Math.Max(1, 400000 / w); }
        int nw = (int)SPICA.Formats.Common.BitUtils.Pow2RoundDown((uint)w), nh = (int)SPICA.Formats.Common.BitUtils.Pow2RoundDown((uint)h);
        if (c % 5 == 4) { nw = Math.Max(1, rnd.Next(1, 600)); nh = Math.Max(1, rnd.Next(1, 300)); }
        if (nw == w && nh == h) nw = w + 1;
        var px = new byte[w * h * 4];
        int mode = c % 4;
        for (int i = 0; i < w * h; i++)
        {
            for (int ch = 0; ch < 3; ch++) px[i * 4 + ch] = (byte)rnd.Next(256);
            px[i * 4 + 3] = mode == 0 ? (byte)255 : mode == 1 ? (byte)rnd.Next(256) : mode == 2 ? (byte)(rnd.Next(3) == 0 ? 0 : 255) : (byte)((i % w) < w / 2 ? 0 : 255);
        }
        using var img = SixLabors.ImageSharp.Image.LoadPixelData<SixLabors.ImageSharp.PixelFormats.Rgba32>(px, w, h);
        SPICA.ImageSharpTextureHelper.Resize(img, nw, nh);
        var outPx = new byte[nw * nh * 4];
        img.CopyPixelDataTo(outPx);
        using var f = File.Create(Path.Combine(args[1], $"{k++:D3}.bin"));
        foreach (var v in new[] { w, h, nw, nh }) f.Write(BitConverter.GetBytes((uint)v));
        f.Write(px);
        f.Write(outPx);
    }
    Console.WriteLine($"{k} cases -> {args[1]}");
    return 0;
}
if (args.Length >= 2 && args[0] == "nettest3")
{
    // BchBuild nettest3 <out.txt>: float text (ToString, F3, Vector3/Vector4 ToString) the Rust info/clipdump port copies
    var o = new List<string>();
    var rnd = new Random(7);
    var fl = new List<float> { 0f, -0f, 1f, -1f, 0.5f, 1e-5f, 1e-4f, 1e-6f, 1e6f, 1e7f, 1e8f, 1e9f, 1e15f, 1e16f, 123456789f, 1.5707964f,
        float.Epsilon, float.MaxValue, float.MinValue, float.NaN, float.PositiveInfinity, float.NegativeInfinity, 0.0005f, 0.0015f, 2.5f, -2.0005f, 16777216f, 0.1f, 3.4e-39f };
    for (int i = 0; i < 20000; i++)
    {
        int k = i % 4;
        float f = k == 0 ? BitConverter.UInt32BitsToSingle((uint)rnd.NextInt64(0, 1L << 32))
            : k == 1 ? (float)((rnd.NextDouble() * 2 - 1) * Math.Pow(10, rnd.Next(-9, 12)))
            : k == 2 ? (float)Math.Round((rnd.NextDouble() * 2 - 1) * 100, rnd.Next(0, 5))
            : (float)(rnd.Next(-2000, 2000) / 1000.0 + 0.0005);
        fl.Add(f);
    }
    foreach (var f in fl) o.Add($"{BitConverter.SingleToUInt32Bits(f):x8}\t{f}\t{f:F3}");
    o.Add("v3\t" + new System.Numerics.Vector3(1.5f, -0f, 1e-7f));
    o.Add("v4\t" + new System.Numerics.Vector4(1.5f, 2, 1e20f, -3.25f));
    File.WriteAllLines(args[1], o);
    return 0;
}
if (args.Length >= 2 && args[0] == "nettest")
{
    // BchBuild nettest <out.txt>: .NET behaviour the Rust SPICA port must copy: float -> integer casts (runtime values)
    // and List.Sort's order under SPICA's inconsistent RawData comparer (random tag lists, fixed seed).
    var o = new List<string>();
    float[] fs = { -3.5f, -0.5f, 0.7f, 255.9f, 256.0f, 300f, 40000f, -40000f, 70000f, -1f, 3e9f, -3e9f, 5e9f, float.NaN, float.PositiveInfinity, float.NegativeInfinity, 65535.9f, 65536f, 32767.5f, 32768f, -32768.5f, -32769f, 127.5f, 128f, -128.5f, -129f };
    foreach (var fo in fs)
    {
        float f = fo * (args.Length > 5 ? 2f : 1f);
        o.Add($"cast {BitConverter.SingleToUInt32Bits(f):x8} u8={(byte)f} i8={(sbyte)f} u16={(ushort)f} i16={(short)f} u32={(uint)f} i32={(int)f}");
    }
    var rnd = new Random(1234);
    for (int c = 0; c < 3000; c++)
    {
        int n = c < 100 ? c % 40 + 1 : rnd.Next(1, 400);
        var tags = Enumerable.Range(0, n).Select(_ => rnd.Next(0, c % 3 == 0 ? 2 : 3)).ToArray();
        var items = Enumerable.Range(0, n).Select(i => (tag: tags[i], id: i)).ToList();
        items.Sort((l, r) => l.tag == r.tag ? 0 : l.tag == 0 ? -1 : 1);
        o.Add("sort " + string.Join(",", tags) + ";" + string.Join(",", items.Select(x => x.id)));
    }
    File.WriteAllLines(args[1], o);
    return 0;
}
if (args.Length >= 3 && args[0] == "census")
{
    // BchBuild census <list.txt> <out.tsv>: which runtime types / enum values / header versions the listed BCHs use
    // (files per tag), from a reflection walk of the opened H3D graph. Scopes the Rust port.
    var paths = File.ReadAllLines(args[1]).Where(l => l.Length > 0).ToArray();
    var counts = new System.Collections.Concurrent.ConcurrentDictionary<string, int>();
    var example = new System.Collections.Concurrent.ConcurrentDictionary<string, string>();
    var stdout = Console.Out;
    Console.SetOut(TextWriter.Null);
    Parallel.For(0, paths.Length, i =>
    {
        var h = H3D.Open(File.ReadAllBytes(paths[i]));
        var tags = new HashSet<string> { $"BC={h.BackwardCompatibility}", $"FC={h.ForwardCompatibility}", $"Flags={h.Flags}" };
        var seen = new HashSet<object>(ReferenceEqualityComparer.Instance);
        void Walk(object o, int depth)
        {
            if (o == null || depth > 40) return;
            var t = o.GetType();
            if (t.IsPrimitive || o is string || t.IsEnum) return;
            if (!t.IsValueType && !seen.Add(o)) return;
            tags.Add("T " + t.Name + (t.IsGenericType ? "<" + string.Join(",", t.GetGenericArguments().Select(a => a.Name)) + ">" : ""));
            if (o is System.Collections.IEnumerable en && !(o is byte[]) && !(o is ushort[]) && !(o is uint[]) && !(o is float[]))
            {
                foreach (var e in en) Walk(e, depth + 1);
            }
            for (var bt = t; bt != null && bt != typeof(object); bt = bt.BaseType)
                foreach (var f in bt.GetFields(System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.DeclaredOnly))
                {
                    if (f.FieldType.Namespace?.StartsWith("System.Collections.Specialized") == true) continue;
                    object v; try { v = f.GetValue(o); } catch { continue; }
                    if (v == null) continue;
                    if (f.FieldType.IsEnum && f.FieldType.Namespace?.StartsWith("SPICA") == true) tags.Add($"E {bt.Name}.{f.Name}={v}");
                    else if (f.FieldType == typeof(object)) tags.Add($"O {bt.Name}.{f.Name}={v.GetType().Name}");
                    else if (v is System.Collections.ICollection c && c.Count > 0 && !(v is Array)) tags.Add($"N {bt.Name}.{f.Name} nonempty");
                    Walk(v, depth + 1);
                }
        }
        Walk(h, 0);
        foreach (var tg in tags) { counts.AddOrUpdate(tg, 1, (_, n) => n + 1); example.TryAdd(tg, paths[i]); }
    });
    Console.SetOut(stdout);
    File.WriteAllLines(args[2], counts.OrderBy(kv => kv.Key).Select(kv => $"{kv.Key}\t{kv.Value}\t{example[kv.Key]}"));
    Console.WriteLine($"{counts.Count} tags -> {args[2]}");
    return 0;
}
if (args.Length >= 3 && args[0] == "build") return Build.Run(args[1], args[2]);
if (args.Length >= 4 && args[0] == "retex")
{
    // BchBuild retex <in.bch> <png> <out.bch> [format]: every texture of a texture-only BCH (UI icons) replaced by the PNG, same name
    var h = H3D.Open(File.ReadAllBytes(args[1]));
    var fmt = Enum.Parse<SPICA.PICA.Commands.PICATextureFormat>(args.Length > 4 ? args[4] : "RGBA8");
    var names = h.Textures.Select(t => t.Name).ToList();
    foreach (var n in names)
    {
        var img = SixLabors.ImageSharp.Image.Load<SixLabors.ImageSharp.PixelFormats.Rgba32>(args[2]);
        h.Textures.Remove(h.Textures[n]);
        h.Textures.Add(new SPICA.Formats.CtrH3D.Texture.H3DTexture(n, img, fmt));
    }
    H3D.Save(args[3], h);
    Console.WriteLine($"wrote {args[3]}: {names.Count} textures");
    return 0;
}
if (args.Length >= 2 && args[0] == "clipdump") return Anims.Dump(args[1], args.Length > 2 ? args[2] : null);
if (args.Length >= 4 && args[0] == "anims") return Anims.Run(args[1], args[2], args[3]);
if (args.Length >= 3 && args[0] == "matinfo")
{
    var h = H3D.Open(File.ReadAllBytes(args[1]));
    var m = h.Models[0];
    var mt = m.Materials[args[2]];
    var p = mt.MaterialParams;
    Console.WriteLine($"flags {p.Flags} frag {p.FragmentFlags} texcoordcfg {p.TexCoordConfig} layer {p.RenderLayer} cull {p.FaceCulling} alpha {p.AlphaTest.Enabled}");
    Console.WriteLine($"amb {p.AmbientColor} diff {p.DiffuseColor} emis {p.EmissionColor} spec0 {p.Specular0Color} const0 {p.Constant0Color} const1 {p.Constant1Color} const2 {p.Constant2Color} buf {p.TexEnvBufferColor} colorscale {p.ColorScale}");
    for (int i = 0; i < 6; i++) { var st = p.TexEnvStages[i]; Console.WriteLine($" stage {i} src {st.Source.Color[0]},{st.Source.Color[1]},{st.Source.Color[2]} op {st.Operand.Color[0]} comb {st.Combiner.Color} scale {st.Scale.Color} | a {st.Source.Alpha[0]},{st.Source.Alpha[1]} comb {st.Combiner.Alpha} const {st.Color}"); }
    foreach (var me in m.Meshes.Where(x => x.MaterialIndex == m.Materials.Find(args[2])).Take(1))
    {
        var vs = me.GetVertices();
        foreach (var v in vs.Take(8)) Console.WriteLine($"  v {v.Position} col {v.Color} uv {v.TexCoord0}");
    }
    return 0;
}
if (args.Length >= 2 && args[0] == "bounds")
{
    var h = H3D.Open(File.ReadAllBytes(args[1]));
    foreach (var m in h.Models)
    {
        var lo = new System.Numerics.Vector3(1e9f); var hi = new System.Numerics.Vector3(-1e9f);
        foreach (var me in m.Meshes) foreach (var v in me.GetVertices()) { var p3 = new System.Numerics.Vector3(v.Position.X, v.Position.Y, v.Position.Z); lo = System.Numerics.Vector3.Min(lo, p3); hi = System.Numerics.Vector3.Max(hi, p3); }
        Console.WriteLine($"{m.Name} lo {lo} hi {hi}");
    }
    return 0;
}
if (args.Length >= 2 && args[0] == "lights")
{
    var h = H3D.Open(File.ReadAllBytes(args[1]));
    foreach (var l in h.Lights)
    {
        Console.WriteLine($"light {l.Name} type {l.Type} flags {l.Flags} {l.Content?.GetType().Name}");
        Console.WriteLine("   " + System.Text.Json.JsonSerializer.Serialize(l.Content, new System.Text.Json.JsonSerializerOptions { IncludeFields = true }));
    }
    foreach (var s2 in h.Scenes) Console.WriteLine($"scene {s2.Name}");
    return 0;
}
if (args.Length >= 2 && args[0] == "nodes")
{
    var h = H3D.Open(File.ReadAllBytes(args[1]));
    foreach (var m in h.Models)
    {
        Console.WriteLine($"{m.Name} nodes {m.MeshNodesCount} vis {m.MeshNodesVisibility.Count} cullings {m.SubMeshCullings?.Count} meshes {m.Meshes.Count} visanims {h.VisibilityAnimations.Count}");
        var names = m.MeshNodesTree.Select(x => x).ToList();
        foreach (int i in (args.Length > 2 ? args[2].Split(",").Select(int.Parse) : Enumerable.Range(0, Math.Min(12, m.MeshNodesCount)))) Console.WriteLine($"  node {i} {m.MeshNodesTree.Find(i)} vis {m.MeshNodesVisibility[i]}");
    }
    return 0;
}
if (args.Length >= 3 && args[0] == "boneworld")
{
    // rest-pose world position of every bone, from the inverse bind matrices (what skinning uses) -> JSON
    var h = H3D.Open(File.ReadAllBytes(args[1]));
    var m = h.Models[0];
    var list = new List<object>();
    for (int i = 0; i < m.Skeleton.Count; i++)
    {
        var b = m.Skeleton[i];
        var inv = b.InverseTransform.ToMatrix4x4();
        System.Numerics.Matrix4x4.Invert(inv, out var w);
        list.Add(new { i, name = b.Name, parent = (int)b.ParentIndex, pos = new[] { w.M41, w.M42, w.M43 } });
    }
    File.WriteAllText(args[2], System.Text.Json.JsonSerializer.Serialize(list));
    return 0;
}
if (args.Length >= 2 && args[0] == "clips") { Clips(args[1]); return 0; }
if (args.Length >= 2 && args[0] == "info") { Info(args[1], args.Length > 2); return 0; }
if (args.Length >= 3 && args[0] == "text-hash")
{
    // BchBuild text-hash <list.txt> <out.tsv> [keep_dir]: per BCH the sha256 of `info x`, `clips`, `clipdump` and
    // `clipdump` of the first and last clip (the Rust text port's parity reference; "ERR" when the command throws)
    var paths = File.ReadAllLines(args[1]).Where(l => l.Length > 0).ToArray();
    string keep = args.Length > 3 ? args[3] : null;
    var rows = new List<string>();
    var console = Console.Out;
    for (int i = 0; i < paths.Length; i++)
    {
        var p = paths[i];
        var cols = new List<string> { p };
        List<string> clipNames = new();
        Console.SetOut(TextWriter.Null);
        try { clipNames = H3D.Open(File.ReadAllBytes(p)).SkeletalAnimations.Select(a => a.Name).ToList(); } catch { }
        Console.SetOut(console);
        var jobs = new List<(string, Action)> { ("info", () => Info(p, true)), ("clips", () => Clips(p)), ("clipdump", () => Anims.Dump(p, null)) };
        if (clipNames.Count > 0) jobs.Add(("first", () => Anims.Dump(p, clipNames[0])));
        if (clipNames.Count > 1) jobs.Add(("last", () => Anims.Dump(p, clipNames[^1])));
        foreach (var (name, job) in jobs)
        {
            var sw = new StringWriter();
            Console.SetOut(sw);
            string text;
            // SPICA's H3DMaterial prints "Register GPUREG_..." debug lines while opening some files; no caller reads them
            try { job(); text = string.Join("\n", sw.ToString().Replace("\r\n", "\n").Split('\n').Where(l => !l.StartsWith("Register GPUREG"))); } catch (Exception e) { text = "ERR " + e.GetType().Name; }
            Console.SetOut(console);
            if (keep != null) File.WriteAllText(Path.Combine(keep, $"{i:D5}.{name}.txt"), text);
            cols.Add(text.StartsWith("ERR ") ? text : Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(text))).ToLowerInvariant());
        }
        rows.Add(string.Join("\t", cols));
    }
    File.WriteAllLines(args[2], rows);
    Console.WriteLine($"{rows.Count} files -> {args[2]}");
    return 0;
}
Console.Error.WriteLine("usage: BchBuild roundtrip <in> <out>");
return 2;

static void Clips(string path)
{
    var h = H3D.Open(File.ReadAllBytes(path));
    foreach (var a in h.SkeletalAnimations)
    {
        var els = string.Join(",", a.Elements.Take(6).Select(e => $"{e.Name}:{e.PrimitiveType}"));
        Console.WriteLine($"{a.Name} frames {a.FramesCount} loop {a.AnimationFlags} els {a.Elements.Count} [{els}]");
    }
}

static void Info(string path, bool bones)
{
    var h = H3D.Open(File.ReadAllBytes(path));
    Console.WriteLine($"compat {h.BackwardCompatibility}/{h.ForwardCompatibility} models {h.Models.Count} tex {h.Textures.Count} mats {h.Materials.Count} anims {h.SkeletalAnimations.Count}");
    foreach (var t in h.Textures) Console.WriteLine($"  tex {t.Name} {t.Width}x{t.Height} {t.Format} mips {t.MipmapSize}");
    foreach (var m in h.Models)
    {
        Console.WriteLine($" model {m.Name} meshes {m.Meshes.Count} mats {m.Materials.Count} bones {m.Skeleton.Count} flags {m.Flags} layer? ");
        for (int i = 0; i < m.Skeleton.Count && bones; i++) { var b = m.Skeleton[i]; Console.WriteLine($"   bone {i} {b.Name} parent {b.ParentIndex} t {b.Translation} r {b.Rotation} s {b.Scale} flags {b.Flags}"); }
        foreach (var mt in m.Materials) Console.WriteLine($"   mat {mt.Name} tex0 {mt.Texture0Name} tex1 {mt.Texture1Name} shader {mt.MaterialParams.ShaderReference} lut {mt.MaterialParams.LUTDist0TableName}");
        int mi = 0;
        foreach (var me in m.Meshes)
        {
            var attrs = string.Join(" ", me.Attributes.Select(a => $"{a.Name}:{a.Format}x{a.Elements}*{a.Scale}"));
            var fixedA = string.Join(" ", me.FixedAttributes.Select(a => $"{a.Name}={a.Value}"));
            Console.WriteLine($"   mesh {mi++} mat {me.MaterialIndex} node {me.NodeIndex} layer {me.Layer} prio {me.Priority} skin {me.Skinning} stride {me.VertexStride} verts {me.RawBuffer.Length / Math.Max(1, me.VertexStride)} posoff {me.PositionOffset} subs {me.SubMeshes.Count} [{attrs}] fixed [{fixedA}] bones0 [{string.Join(",", me.SubMeshes[0].BoneIndices.Take(me.SubMeshes[0].BoneIndicesCount))}] subskin {me.SubMeshes[0].Skinning} bools 0x{me.SubMeshes[0].BoolUniforms:X} type {me.Type} prim {me.SubMeshes[0].PrimitiveMode}");
        }
    }
}
