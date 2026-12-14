#!/usr/bin/env python3
"""RP3f part 2 parity: tools/bch_build (SPICA, .NET) against `dqxi bch-build` (Rust) on the same inputs.

    python -m tools.parity_bch_build            # build specs found under build/, generated anims + retex cases

Cases:
  build   every BchBuild `build` spec on disk (build/**/*spec*.json whose donor and PNGs exist)
  anims   generated specs on game motion BCHs: replace / in place, kept bones, every key format, constant channels
  retex   texture-only game BCHs with generated PNGs (RGBA, RGB, grey, palette, 16-bit)
Output: build/rp/bch_build/ (both outputs per case, report.json). Developer tool; outputs never go to mod/.
"""
from __future__ import annotations

import hashlib
import json
import random
import struct
import subprocess
import sys
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "build" / "rp" / "bch_build"
CS = ROOT / "tools" / "bch_build" / "bin" / "Release" / "net9.0" / "BchBuild.exe"
RS = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"
QUANTS = ["Hermite128", "Hermite64", "Hermite48", "UnifiedHermite96", "UnifiedHermite48", "UnifiedHermite32", "StepLinear64", "StepLinear32"]


def png(path: Path, w: int, h: int, mode: str, seed: int) -> None:
    """a small PNG writer (no Pillow needed): mode rgba | rgb | grey | greya | pal | rgba16"""
    rnd = random.Random(seed)
    ct, ch, depth = {"rgba": (6, 4, 8), "rgb": (2, 3, 8), "grey": (0, 1, 8), "greya": (4, 2, 8), "pal": (3, 1, 8), "rgba16": (6, 4, 16)}[mode]
    rows = bytearray()
    for y in range(h):
        rows.append(0)
        for x in range(w):
            for c in range(ch):
                v = (x * 37 + y * 11 + c * 53 + rnd.randrange(16)) & (0xFFFF if depth == 16 else 0xFF)
                if mode == "pal":
                    v &= 15
                rows += v.to_bytes(2, "big") if depth == 16 else bytes([v])

    def chunk(t: bytes, d: bytes) -> bytes:
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, depth, ct, 0, 0, 0))
    if mode == "pal":
        data += chunk(b"PLTE", bytes(rnd.randrange(256) for _ in range(48)))
        data += chunk(b"tRNS", bytes(rnd.randrange(256) for _ in range(16)))
    data += chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b"")
    path.write_bytes(data)


def run(cmd: list[str]) -> tuple[int, str]:
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace")
    # stdout only: dqxi prints its timing line on stderr; errors go to the report through the empty result
    return r.returncode, (r.stdout.strip() or r.stderr.strip())


def compare(name: str, cs_cmd: list[str], rs_cmd: list[str], cs_out: Path, rs_out: Path, times: list[float]) -> dict:
    for p in (cs_out, rs_out):
        p.unlink(missing_ok=True)
    t0 = time.time()
    c_code, c_text = run(cs_cmd)
    t1 = time.time()
    r_code, r_text = run(rs_cmd)
    t2 = time.time()
    times[0] += t1 - t0
    times[1] += t2 - t1
    cb = cs_out.read_bytes() if cs_out.is_file() and c_code == 0 else None
    rb = rs_out.read_bytes() if rs_out.is_file() and r_code == 0 else None
    c_line = c_text.splitlines()[-1] if c_text else ""
    r_line = r_text.splitlines()[-1] if r_text else ""
    c_line = c_line.replace(str(cs_out), "OUT")
    r_line = r_line.replace(str(rs_out), "OUT")
    if cb is None and rb is None:
        status = "both failed"
    elif cb is None or rb is None:
        status = "one failed"
    else:
        status = "equal" if cb == rb and c_line == r_line else "DIFFERENT"
    return {"case": name, "status": status, "cs": c_line[-300:], "rs": r_line[-300:],
            "cs_sha": hashlib.sha256(cb).hexdigest() if cb else None, "rs_sha": hashlib.sha256(rb).hexdigest() if rb else None}


def build_cases() -> list[Path]:
    out = []
    for f in sorted((ROOT / "build").rglob("*spec*.json")):
        if OUT in f.parents:
            continue
        try:
            d = json.loads(f.read_text(encoding="utf-8"))
        except Exception:
            continue
        if isinstance(d, dict) and "donor" in d and "meshes" in d and Path(d["donor"]).is_file() \
                and all(Path(t["png"]).is_file() for t in d.get("textures", [])):
            out.append(f)
    return out


def variant_cases(specs: list[Path], n: int) -> list[tuple[str, dict]]:
    """real specs with every material option and mesh field varied (the specs on disk use few of them)"""
    rnd = random.Random(3)
    out = []
    for k in range(n):
        d = json.loads(specs[k % len(specs)].read_text(encoding="utf-8"))
        for m in d["materials"]:
            m["nearest"] = bool(k & 1)
            m["wrap"] = "repeat" if k & 2 else "clamp"
            if k & 4:
                m["alpha_test"] = rnd.randrange(256)
            m["unlit"] = bool(k & 8)
            m["cull"] = "none" if k & 16 else "back"
            if k % 3 == 0:
                m["tex1"] = m["tex0"]
        for i, mesh in enumerate(d["meshes"]):
            if k % 4 == 1:
                mesh["layer"] = (k + i) % 4
                mesh["priority"] = (k * 7 + i) % 200
            if k % 5 == 2:
                mesh["node"] = i
        if k % 6 == 5:
            d["keep_materials"] = True
        out.append((f"variant_{k:03d}", d))
    return out


def clip_names(bch: Path) -> list[str]:
    code, text = run([str(CS), "clips", str(bch)])
    return [l.split(" frames ")[0] for l in text.splitlines() if " frames " in l] if code == 0 else []


def anim_cases(n: int) -> list[tuple[str, Path, dict]]:
    motions = sorted(p for p in (ROOT / "game_data" / "packs").rglob("*.bch") if "motion" in str(p).lower() or "anim" in str(p).lower())
    rnd = random.Random(5)
    rnd.shuffle(motions)
    cases = []
    for m in motions:
        if len(cases) >= n:
            break
        code, text = run([str(CS), "clipdump", str(m)])
        clips = [l.split(" ")[0] for l in text.splitlines() if l and not l.startswith(" ")] if code == 0 else []
        if not clips:
            continue
        clip = rnd.choice(clips)
        code, text = run([str(CS), "clipdump", str(m), clip])
        bones = [l.split()[0] for l in text.splitlines() if l.startswith("  ") and "Transform" in l]
        if not bones:
            continue
        k = len(cases)
        spec_clips = {}
        for c in rnd.sample(clips, min(len(clips), 1 + k % 3)) + [clip]:
            spec = {}
            for b in rnd.sample(bones, min(len(bones), 1 + k % 4)) + ["NoSuchBone" if k % 5 == 0 else bones[0]]:
                chans = {}
                for ch in rnd.sample(["sx", "sy", "sz", "rx", "ry", "rz", "tx", "ty", "tz"], 1 + k % 5):
                    if rnd.random() < 0.2:
                        v = round(rnd.uniform(-2, 2), 4)
                        chans[ch] = [[0, v], [10, v]]
                    else:
                        fr = sorted(rnd.sample(range(60), rnd.randrange(2, 12)))
                        chans[ch] = [[f + (0.5 if k % 7 == 0 else 0), round(rnd.uniform(-3, 3), 5)] for f in fr]
                spec[b] = chans
            spec_clips[c] = spec
        d = {"clips": spec_clips}
        if k % 2:
            d["inplace"] = True
        if k % 3 == 1:
            d["keep"] = rnd.sample(bones, min(2, len(bones)))
        if k % 4:
            d["quant"] = QUANTS[k % len(QUANTS)]
        cases.append((f"anims_{k:03d}", m, d))
    return cases


def retex_cases(n: int) -> list[tuple[str, Path, Path]]:
    tsv = ROOT / "build" / "rp" / "h3d" / "census.tsv"
    allp = [Path(l.strip()) for l in (ROOT / "build" / "rp" / "h3d" / "all.txt").read_text(encoding="utf-8").splitlines() if l.strip()]
    # texture-only files: in the UI / icon packs; take files that BchBuild info reports with 0 models
    rnd = random.Random(11)
    cand = [p for p in allp if "icon" in str(p).lower() or "ui" in str(p).lower()]
    rnd.shuffle(cand)
    out = []
    modes = ["rgba", "rgb", "grey", "greya", "pal", "rgba16"]
    for p in cand:
        if len(out) >= n:
            break
        code, text = run([str(CS), "info", str(p)])
        if code != 0 or " models 0 " not in text or " tex 0 " in text:
            continue
        k = len(out)
        img = OUT / f"retex_{k:03d}.png"
        size = [8, 16, 32, 64, 128][k % 5]
        png(img, size, size * (2 if k % 3 == 0 else 1), modes[k % len(modes)], k)
        out.append((f"retex_{k:03d}", p, img))
    del tsv
    return out


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    results = []
    times = [0.0, 0.0]
    specs = build_cases()
    for f in specs:
        name = "build_" + f.parent.name + "_" + f.stem
        co, ro = OUT / f"{name}.cs.bch", OUT / f"{name}.rs.bch"
        results.append(compare(name, [str(CS), "build", str(f), str(co)], [str(RS), "bch-build", "build", str(f), str(ro)], co, ro, times))
    for name, d in variant_cases(specs, 32) if specs else []:
        f = OUT / f"{name}.json"
        f.write_text(json.dumps(d), encoding="utf-8")
        co, ro = OUT / f"{name}.cs.bch", OUT / f"{name}.rs.bch"
        results.append(compare(name, [str(CS), "build", str(f), str(co)], [str(RS), "bch-build", "build", str(f), str(ro)], co, ro, times))
    for name, motion, d in anim_cases(int(sys.argv[1]) if len(sys.argv) > 1 else 40):
        sp = OUT / f"{name}.json"
        sp.write_text(json.dumps(d), encoding="utf-8")
        co, ro = OUT / f"{name}.cs.bch", OUT / f"{name}.rs.bch"
        results.append(compare(name, [str(CS), "anims", str(motion), str(sp), str(co)],
                               [str(RS), "bch-build", "anims", str(motion), str(sp), str(ro)], co, ro, times))
    for name, bch, img in retex_cases(12):
        co, ro = OUT / f"{name}.cs.bch", OUT / f"{name}.rs.bch"
        results.append(compare(name, [str(CS), "retex", str(bch), str(img), str(co), "RGBA8"],
                               [str(RS), "bch-build", "retex", str(bch), str(img), str(ro), "RGBA8"], co, ro, times))
    from collections import Counter
    summary = Counter(r["status"] for r in results)
    (OUT / "report.json").write_text(json.dumps({"summary": summary, "seconds": times, "results": results}, indent=1), encoding="utf-8")
    print(dict(summary), f"(.NET {times[0]:.1f} s, Rust {times[1]:.1f} s)")
    for r in results:
        if r["status"] != "equal":
            print(" ", r["case"], r["status"], "| cs:", r["cs"][-160:], "| rs:", r["rs"][-160:])
    return 0 if all(r["status"] in ("equal", "both failed") for r in results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
