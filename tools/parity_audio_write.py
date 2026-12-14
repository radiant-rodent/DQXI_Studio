#!/usr/bin/env python3
"""RP3g parity: tools/bcstm_encode.py + dspadpcm_encode.py + asset_replace --family audio, Python vs Rust (`dqxi`).

Encoder sweep: every BCSTM in game_data is a template once. The input is the start of that stream's own decoded
WAV (game_assets/audio), so every template's header, block layout and per-channel coefficient table is used:
  * native rate, DSP-ADPCM and PCM16;
  * every 10th stream also a copy declared as 44100 Hz (exercises the resampler), DSP-ADPCM;
  * `--long N`: N streams encoded full length (DSP-ADPCM).
Both sides read the same input files; outputs are compared by sha256 (or the identical error text).
CLI cases: asset_replace inspect / export / replace (both codecs, --stage --preview, resampled, 8-bit, wrong channel
count) and bcstm_encode, comparing stdout, exit codes and written files.

    python tools/parity_audio_write.py sample        # 6 streams + 2 full-length + CLI cases (seconds)
    python tools/parity_audio_write.py full          # every stream (the one full run)
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
import wave
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

RP = ROOT / "build" / "rp" / "audio_write"
INPUTS = RP / "in"
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"
STR = ROOT / "game_data" / "romfs" / "sound" / "str"
WAVS = ROOT / "game_assets" / "audio"
CLIP_SECONDS = 0.25


def sha(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


def source_wav(bcstm: Path) -> Path:
    rel = bcstm.relative_to(ROOT / "game_data")
    return WAVS / rel.with_suffix(".wav")


def write_wav(path: Path, frames: bytes, channels: int, rate: int, width: int = 2) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(channels)
        wf.setsampwidth(width)
        wf.setframerate(rate)
        wf.writeframes(frames)


def make_inputs(i: int, bcstm: Path, long: bool) -> list[tuple[str, str, str]]:
    """Writes the input WAVs for one template; returns (template, wav, codec) jobs."""
    src = source_wav(bcstm)
    if not src.is_file():
        return []
    with wave.open(str(src), "rb") as wf:
        ch, width, rate, n = wf.getnchannels(), wf.getsampwidth(), wf.getframerate(), wf.getnframes()
        frames = wf.readframes(n if long else min(n, int(rate * CLIP_SECONDS)))
    stem = f"{i:05d}_{bcstm.stem}"
    jobs = []
    if long:
        wav = INPUTS / f"{stem}.long.wav"
        write_wav(wav, frames, ch, rate, width)
        return [(str(bcstm), str(wav), "dspadpcm")]
    wav = INPUTS / f"{stem}.wav"
    write_wav(wav, frames, ch, rate, width)
    jobs += [(str(bcstm), str(wav), "dspadpcm"), (str(bcstm), str(wav), "pcm16")]
    if i % 10 == 0:
        wav44 = INPUTS / f"{stem}.44k.wav"
        write_wav(wav44, frames, ch, 44100, width)
        jobs.append((str(bcstm), str(wav44), "dspadpcm"))
    return jobs


def py_job(job: tuple[str, str, str]) -> str:
    from tools.bcstm_encode import build_bcstm, build_bcstm_dsp, wav_to_pcm16

    template, wav, codec = job
    try:
        pcm, rate, channels = wav_to_pcm16(Path(wav))
        t = Path(template).read_bytes()
        out = build_bcstm_dsp(t, pcm, rate, channels) if codec == "dspadpcm" else build_bcstm(t, pcm, rate, channels)
        return sha(out)
    except SystemExit as exc:
        return f"ERR {exc}"
    except Exception as exc:  # noqa: BLE001
        return f"ERR {exc}"


def encoder_sweep(templates: list[Path], long: list[Path], workers: int) -> dict:
    if INPUTS.exists():
        shutil.rmtree(INPUTS)
    INPUTS.mkdir(parents=True)
    jobs: list[tuple[str, str, str]] = []
    for i, t in enumerate(templates):
        jobs += make_inputs(i, t, False)
    for i, t in enumerate(long):
        jobs += make_inputs(100000 + i, t, True)
    t0 = time.time()
    if workers > 1:
        with ProcessPoolExecutor(workers) as ex:
            py = list(ex.map(py_job, jobs, chunksize=8))
    else:
        py = [py_job(j) for j in jobs]
    py_s = time.time() - t0
    lst = RP / "jobs.tsv"
    lst.write_text("\n".join("\t".join(j) for j in jobs) + "\n", encoding="utf-8")
    t0 = time.time()
    r = subprocess.run([str(DQXI), "--root", str(ROOT), "bcstm-encode", "--batch", str(lst)], capture_output=True,
                       text=True, encoding="utf-8")
    rs_s = time.time() - t0
    if r.returncode:
        raise SystemExit(r.stdout + r.stderr)
    rs = r.stdout.splitlines()
    diffs = [{"job": j, "py": a, "rs": b} for j, a, b in zip(jobs, py, rs) if a != b]
    if len(rs) != len(py):
        diffs.append({"lines": [len(py), len(rs)]})
    shutil.rmtree(INPUTS, ignore_errors=True)
    return {"templates": len(templates), "long": len(long), "jobs": len(jobs),
            "errors_both": sum(1 for x in py if x.startswith("ERR")), "differences": len(diffs), "diffs": diffs[:30],
            "python_s": round(py_s, 1), "rust_s": round(rs_s, 1)}


# ------------------------------------------------------------------------------------------------- CLI cases
def content(p: Path) -> dict:
    if not p.exists():
        return {}
    if p.is_file():
        return {p.name: sha(p.read_bytes())}
    return {str(x.relative_to(p)): sha(x.read_bytes()) for x in sorted(p.rglob("*")) if x.is_file()}


def cli_suite() -> dict:
    work = RP / "cli"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    stereo = "romfs/sound/str/BGM_B01.dspadpcm.wav"
    src = WAVS / stereo
    with wave.open(str(src), "rb") as wf:
        ch, rate = wf.getnchannels(), wf.getframerate()
        frames = wf.readframes(int(rate * 2))
    write_wav(work / "same.wav", frames, ch, rate)
    write_wav(work / "fast.wav", frames, ch, 48000)
    import numpy as np
    pcm = np.frombuffer(frames, "<i2")
    write_wav(work / "mono.wav", pcm[::ch].tobytes(), 1, rate)
    write_wav(work / "eight.wav", ((pcm.astype(np.int32) >> 8) + 128).astype(np.uint8).tobytes(), ch, rate, 1)
    mod = work / "mod"
    rel = lambda p: str(p.relative_to(ROOT))  # noqa: E731
    A = ["asset_replace"]
    cases = [
        A + ["inspect", "--family", "audio", "--asset", stereo, "--json"],
        A + ["inspect", "--family", "audio", "--asset", "romfs/sound/str/NOPE.wav", "--json"],
        A + ["export", "--family", "audio", "--asset", stereo, "--out", rel(work / "exp"), "--json"],
        A + ["replace", "--family", "audio", "--asset", stereo, "--file", rel(work / "same.wav"), "--json"],
        A + ["replace", "--family", "audio", "--asset", stereo, "--file", rel(work / "same.wav"), "--codec", "pcm16",
             "--stage", "--mod", str(mod), "--json"],
        A + ["replace", "--family", "audio", "--asset", stereo, "--file", rel(work / "fast.wav"), "--stage", "--preview",
             "--mod", str(mod)],
        A + ["replace", "--family", "audio", "--asset", stereo, "--file", rel(work / "eight.wav"), "--json"],
        A + ["replace", "--family", "audio", "--asset", stereo, "--file", rel(work / "mono.wav"), "--json"],
        A + ["replace", "--family", "audio", "--asset", stereo, "--file", rel(work / "missing.wav"), "--json"],
        ["bcstm_encode", "--template", str(STR / "BGM_B01.dspadpcm.bcstm"), "--wav", str(work / "fast.wav"),
         "--out", str(work / "o" / "x.bcstm")],
    ]
    name = Path(stereo).name
    outputs = [mod, work / "exp", work / "o", ROOT / "build" / "asset_edits" / "audio" / f"{name}.bcstm",
               ROOT / "build" / "asset_edits" / "audio" / f"{name}.preview.wav"]
    results = []
    for case in cases:
        row = {"case": case}
        for side in ("py", "rs"):
            for o in outputs:
                if o.is_dir():
                    shutil.rmtree(o)
                elif o.exists():
                    o.unlink()
            if side == "py":
                cmd = [sys.executable, f"tools/{case[0]}.py", *case[1:]]
            elif case[0] == "asset_replace":
                cmd = [str(DQXI), "--root", str(ROOT), "asset-replace", *case[1:]]
            else:
                cmd = [str(DQXI), "--root", str(ROOT), "bcstm-encode", *case[1:]]
            t0 = time.time()
            r = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
                               env={**os.environ, "PYTHONIOENCODING": "utf-8"})
            row[side] = {"stdout": r.stdout.replace("/", "\\") if case[0] == "bcstm_encode" else r.stdout,
                         # dqxi prints its own timing line on stderr
                         "stderr": "".join(x for x in r.stderr.splitlines(True) if not x.startswith("[dqxi "))
                         if r.returncode == 0 or case[0] == "asset_replace" else "",
                         "code": r.returncode, "seconds": round(time.time() - t0, 2),
                         "files": {str(o.relative_to(ROOT)): content(o) for o in outputs}}
        keys = ("stdout", "stderr", "code", "files")
        row["equal"] = all(row["py"][k] == row["rs"][k] for k in keys)
        results.append(row)
    return {"cases": len(results), "equal": sum(r["equal"] for r in results),
            "different": [r for r in results if not r["equal"]],
            "seconds": [[r["py"]["seconds"], r["rs"]["seconds"]] for r in results]}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("mode", choices=["sample", "full", "cli"])
    ap.add_argument("--workers", type=int, default=8)
    ap.add_argument("--long", type=int, default=None)
    a = ap.parse_args()
    RP.mkdir(parents=True, exist_ok=True)
    allt = sorted(p for p in (ROOT / "game_data").rglob("*.bcstm"))
    report: dict = {}
    if a.mode in ("sample", "full"):
        if a.mode == "full":
            templates, nlong = allt, a.long if a.long is not None else 4
        else:
            templates, nlong = allt[:: max(1, len(allt) // 6)][:6], a.long if a.long is not None else 2
        bgm = [p for p in allt if p.name.startswith("BGM_")]
        long = bgm[:: max(1, len(bgm) // nlong)][:nlong] if nlong else []
        report["encoder"] = e = encoder_sweep(templates, long, a.workers if a.mode == "full" else 2)
        print(f"encoder: {e['jobs']} jobs over {e['templates']} templates (+{e['long']} full length), "
              f"{e['differences']} differences, {e['errors_both']} refused (python {e['python_s']} s, rust {e['rust_s']} s)")
    if a.mode in ("sample", "cli"):
        report["cli"] = c = cli_suite()
        print(f"cli: {c['equal']} / {c['cases']} cases equal; seconds py/rs {c['seconds']}")
    out = RP / f"{a.mode}_report.json"
    out.write_text(json.dumps(report, indent=1, ensure_ascii=False), encoding="utf-8")
    print(f"report: {out}")
    bad = report.get("encoder", {}).get("differences", 0) + len(report.get("cli", {}).get("different", []))
    return 1 if bad else 0


if __name__ == "__main__":
    raise SystemExit(main())
