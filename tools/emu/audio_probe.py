#!/usr/bin/env python3
"""Emulator proof that a replaced music stream (RP3g: `dqxi asset-replace --family audio`) is streamed by the game.

The 2D test save starts in the Cobblestone church (b011_105a). Its music depends on the story chapter (level_music
ids 29, 84, 7, 76, 26, 19, 20), so every one of those streams is replaced, in a test mod only, by a quiet 292 Hz
tone whose period is a whole number of DSP-ADPCM frames: after the first periods the encoder output repeats, so every
streamed block carries the same bytes. The probe boots to the field and looks for those bytes in FCRAM: found means
the game read the new stream into its playback buffers (it does not record what you hear).

    python -m tools.emu.audio_probe                    # replace, boot, scan
    python -m tools.emu.audio_probe --python           # the same with the Python asset_replace (reference)

Output: out/emu/probe/<name>/ (report.json, field.png).
"""
from __future__ import annotations

import argparse
import json
import math
import shutil
import struct
import subprocess
import sys
import time
import wave
from pathlib import Path

from tools.emu.level_probe import OUT, run_probe
from tools import local_paths as LP

ROOT = LP.REPO
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"
BGM_IDS = (29, 84, 7, 76, 26, 19, 20)
PERIOD = 14 * 8          # samples: 8 ADPCM frames


def bgm_files() -> list[str]:
    r = subprocess.run([str(DQXI), "--root", str(ROOT), "tool", "tools.level_music", "bgm-list"], capture_output=True,
                       text=True, encoding="utf-8")
    rows = json.loads(r.stdout.splitlines()[0])
    by_id = {row["id"]: row["file"] for row in rows}
    return [by_id[i] for i in BGM_IDS if i in by_id]


def tone_wav(path: Path, channels: int, rate: int, seconds: float) -> None:
    one = [int(6000 * math.sin(2 * math.pi * k / PERIOD)) for k in range(PERIOD)]
    n = int(rate * seconds) // PERIOD * PERIOD
    frames = bytearray()
    for i in range(n):
        frames += struct.pack("<h", one[i % PERIOD]) * channels
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(channels)
        wf.setsampwidth(2)
        wf.setframerate(rate)
        wf.writeframes(bytes(frames))


def replace(asset: str, wav: Path, mod: Path, python: bool) -> dict:
    args = ["replace", "--family", "audio", "--asset", asset, "--file", str(wav), "--stage", "--mod", str(mod), "--json"]
    cmd = ([sys.executable, str(ROOT / "tools" / "asset_replace.py")] if python
           else [str(DQXI), "--root", str(ROOT), "asset-replace"]) + args
    r = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, encoding="utf-8")
    result = json.loads(r.stdout.strip().splitlines()[-1])
    if not result.get("ok"):
        raise SystemExit(f"{asset}: {result}")
    return result


def inspect(asset: str) -> dict:
    r = subprocess.run([str(DQXI), "--root", str(ROOT), "asset-replace", "inspect", "--family", "audio", "--asset", asset,
                        "--json"], capture_output=True, text=True, encoding="utf-8")
    return json.loads(r.stdout.strip().splitlines()[-1])


def marker(bcstm: bytes) -> bytes:
    """48 bytes of channel 0 from the stream's third block (past the encoder's settling)."""
    data_off = struct.unpack_from("<I", bcstm, 0x30)[0]
    info_off = struct.unpack_from("<I", bcstm, 0x18)[0]
    channels = struct.unpack_from("<H", bcstm, info_off + 0x22)[0]
    block = struct.unpack_from("<I", bcstm, info_off + 0x34)[0]
    start = data_off + 0x20 + 2 * channels * ((block + 0x1F) & ~0x1F) + 0x40
    return bcstm[start:start + 48]


def main() -> int:
    from tests.emu import runner as R

    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--python", action="store_true", help="stage with tools/asset_replace.py instead of dqxi")
    ap.add_argument("--save", default="user_citra_2d")
    ap.add_argument("--control", action="store_true", help="replace nothing; look for the retail streams' bytes")
    a = ap.parse_args()
    name = f"audio_{'ctl' if a.control else 'py' if a.python else 'rs'}_{int(time.time()) % 100000}"
    out = OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    markers = []
    for f in bgm_files():
        asset = f"romfs/sound/str/{f}.dspadpcm.wav"
        if a.control:
            markers.append(marker((ROOT / "game_data" / "romfs" / "sound" / "str" / f"{f}.dspadpcm.bcstm").read_bytes()))
            continue
        info = inspect(asset)
        wav = out / f"{f}.tone.wav"
        tone_wav(wav, info["channels"], info["sample_rate"], 20.0)
        res = replace(asset, wav, ws, a.python)
        staged = ROOT / res["staged"]["mod_file"]
        markers.append(marker(staged.read_bytes()))
        print(f"staged {f}: {res['bytes']} bytes")
    R.export(ws, out / "export", "bin")
    # every 32-byte piece of the candidate streams' sample data (the staged copies, or retail for --control)
    pieces: dict[bytes, str] = {}
    for f in bgm_files():
        src = (ROOT / "game_data" / "romfs" / "sound" / "str" / f"{f}.dspadpcm.bcstm") if a.control             else (ws / "romfs" / "sound" / "str" / f"{f}.dspadpcm.bcstm")
        b = src.read_bytes()
        start = struct.unpack_from("<I", b, 0x30)[0] + 0x20
        for o in range(start, len(b) - 32, 32):
            chunk = b[o:o + 32]
            if len(set(chunk)) > 4:          # skip padding / silence
                pieces.setdefault(chunk, f)
    hits: dict = {}

    def hook(run, stage):
        if stage != "act2":
            return
        t0 = time.time()
        for lo, hi in ((0x08000000, 0x10000000), (0x14000000, 0x1C000000), (0x30000000, 0x38000000)):
            for base in range(lo, hi, 0x10000):
                try:
                    data = run.emu.read(base, 0x10000)
                except Exception:          # unmapped region
                    data = None
                if not data:
                    continue
                for o in range(0, len(data) - 31, 32):
                    f = pieces.get(data[o:o + 32])
                    if f:
                        h = hits.setdefault(f, {"count": 0, "first": f"0x{base + o:08X}"})
                        h["count"] += 1
        hits["_scan_seconds"] = round(time.time() - t0, 1)

    actions = [("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 3.0)]
    report = run_probe(name, out / "export" / "luma", attempts=2, save=a.save, actions=actions, hook=hook)
    report["stream_hits"] = hits
    (out / "report.json").write_text(json.dumps(report, indent=1, ensure_ascii=False), encoding="utf-8")
    found = any(k != "_scan_seconds" for k in hits)
    print(json.dumps({"name": name, "stream_hits": hits, "found_in_ram": found, "crash": report.get("crash"), "ok": report.get("ok"),
                      "screenshot": report.get("screenshot")}, indent=1))
    return 0 if found and report.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
