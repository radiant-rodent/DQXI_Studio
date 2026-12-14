// BchBuild clipdump <motion.bch> [clip]: curve layout of skeletal clips.
// BchBuild anims <motion.bch> <spec.json> <out.bch>: replace the bone curves of skeletal clips.
//   spec: { "clips": { "<clip name>": { "<bone>": { "rx": [[frame, value], ...], "ry": .., "rz": .., "tx": .., "sx": .. } } },
//           "keep": ["N_ALL"] }      bones in "keep" keep their retail curves; all other retail elements are dropped
// Each clip keeps its name, frame count and loop flag; curves are linear, one key per given sample.
using System.Text.Json;
using SPICA.Formats.Common;
using SPICA.Formats.CtrH3D;
using SPICA.Formats.CtrH3D.Animation;

static class Anims
{
    public static int Dump(string path, string clip)
    {
        var h = H3D.Open(File.ReadAllBytes(path));
        foreach (var a in h.SkeletalAnimations)
        {
            if (clip != null && a.Name != clip) continue;
            Console.WriteLine($"{a.Name} frames {a.FramesCount} flags {a.AnimationFlags} els {a.Elements.Count} curves {a.CurvesCount}");
            if (clip == null) continue;
            foreach (var e in a.Elements)
            {
                Console.Write($"  {e.Name} {e.TargetType}={(int)e.TargetType} {e.PrimitiveType}={(int)e.PrimitiveType}");
                if (e.Content is H3DAnimTransform t)
                {
                    var g = new[] { ("sx", t.ScaleX), ("sy", t.ScaleY), ("sz", t.ScaleZ), ("rx", t.RotationX), ("ry", t.RotationY), ("rz", t.RotationZ), ("tx", t.TranslationX), ("ty", t.TranslationY), ("tz", t.TranslationZ) };
                    foreach (var (n, k) in g)
                        if (k.Exists) Console.Write($" {n}:{k.KeyFrames.Count}/{k.InterpolationType}/{k.Quantization}/{k.StartFrame}-{k.EndFrame}/{k.PreRepeat}{k.PostRepeat}[{k.KeyFrames[0].Value:F3}]#{k.CurveIndex}");
                }
                Console.WriteLine();
            }
        }
        return 0;
    }

    public static int Run(string motion, string specPath, string outPath)
    {
        var spec = JsonDocument.Parse(File.ReadAllText(specPath)).RootElement;
        var h = H3D.Open(File.ReadAllBytes(motion));
        var keep = spec.TryGetProperty("keep", out var kp) ? kp.EnumerateArray().Select(x => x.GetString()).ToHashSet() : new HashSet<string>();
        var clips = spec.GetProperty("clips");
        // optional "quant": key format of animated curves (default Hermite128); the retail clips use UnifiedHermite96/48
        var inplace = spec.TryGetProperty("inplace", out var ip) && ip.GetBoolean();
        var quant = spec.TryGetProperty("quant", out var qv) ? Enum.Parse<KeyFrameQuantization>(qv.GetString()) : KeyFrameQuantization.Hermite128;
        int done = 0;
        foreach (var a in h.SkeletalAnimations)
        {
            if (!clips.TryGetProperty(a.Name, out var cs)) continue;
            // "inplace": curves go into the clip's existing elements of the same name (all other retail elements stay);
            // the field ignored newly created elements (emulator 2026-11-23), retail ones in the same file applied
            var old = a.Elements.ToList();
            if (!inplace)
            {
                a.Elements.Clear();
                foreach (var e in old.Where(e => keep.Contains(e.Name))) a.Elements.Add(e);
            }
            foreach (var bone in cs.EnumerateObject())
            {
                var hit = inplace ? old.FirstOrDefault(e => e.Name == bone.Name && e.Content is H3DAnimTransform) : null;
                var t = hit != null ? (H3DAnimTransform)hit.Content : new H3DAnimTransform();
                var map = new Dictionary<string, H3DFloatKeyFrameGroup>
                {
                    ["sx"] = t.ScaleX, ["sy"] = t.ScaleY, ["sz"] = t.ScaleZ,
                    ["rx"] = t.RotationX, ["ry"] = t.RotationY, ["rz"] = t.RotationZ,
                    ["tx"] = t.TranslationX, ["ty"] = t.TranslationY, ["tz"] = t.TranslationZ,
                };
                if (hit != null)    // in place: channels the spec leaves out are dropped (no leftover retail curves)
                    foreach (var g0 in map.Values) g0.KeyFrames.Clear();
                foreach (var ch in bone.Value.EnumerateObject())
                {
                    var g = map[ch.Name];
                    g.KeyFrames.Clear();
                    // like the retail clips: Hermite curves, full-float keys, no pre/post repeat (the game loops by the clip flag)
                    var ks = ch.Value.EnumerateArray().Select(k => (f: (float)k[0].GetDouble(), v: (float)k[1].GetDouble())).ToList();
                    if (ks.All(k => k.v == ks[0].v)) { g.KeyFrames.Add(new KeyFrame(0, ks[0].v)); g.InterpolationType = H3DInterpolationType.Step; g.Quantization = KeyFrameQuantization.Hermite128; continue; }
                    g.InterpolationType = H3DInterpolationType.Hermite;
                    g.Quantization = quant;
                    g.StartFrame = 0; g.EndFrame = a.FramesCount;
                    g.PreRepeat = H3DLoopType.None; g.PostRepeat = H3DLoopType.None;
                    for (int i = 0; i < ks.Count; i++)
                    {
                        int i0 = Math.Max(0, i - 1), i1 = Math.Min(ks.Count - 1, i + 1);
                        float slope = i1 == i0 ? 0 : (ks[i1].v - ks[i0].v) / (ks[i1].f - ks[i0].f);
                        g.KeyFrames.Add(new KeyFrame(ks[i].f, ks[i].v, slope, slope));
                    }
                }
                if (hit == null) a.Elements.Add(new H3DAnimationElement
                {
                    Name = bone.Name, TargetType = H3DTargetType.Bone, PrimitiveType = H3DPrimitiveType.Transform, Content = t
                });
            }
            // every animated (non-constant) curve gets its own CurveIndex, numbered in element order, and the clip's
            // CurvesCount covers them, as in the retail clips (constants keep index 0). Whether the game needs it is not
            // proven (renumbering alone did not make the field animate; see "inplace").
            ushort ci = 0;
            foreach (var e in a.Elements)
                if (e.Content is H3DAnimTransform tr)
                    foreach (var g in new[] { tr.ScaleX, tr.ScaleY, tr.ScaleZ, tr.RotationX, tr.RotationY, tr.RotationZ, tr.TranslationX, tr.TranslationY, tr.TranslationZ })
                        if (g.Exists) g.CurveIndex = g.KeyFrames.Count > 1 ? ci++ : (ushort)0;
            a.CurvesCount = ci;
            done++;
        }
        H3D.Save(outPath, h);
        Console.WriteLine($"wrote {outPath}: {done} of {h.SkeletalAnimations.Count} clips replaced");
        return 0;
    }
}
