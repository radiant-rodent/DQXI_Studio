# Rust port — plan (2026-11-28)

**Goal:** a user needs only `run_editor.bat` and their game dump. Everything the editor and its
first-run setup do runs in Rust: no Python install, no pip, no translation-toolkit clone.
Every step keeps today's output byte for byte (game files) or value for value (PNG/WAV/JSON/glTF),
proven against the Python tools before they are retired.

## Scope

| Group | Python today | Port? |
|---|---|---|
| First-run data build (setup steps) | ~11,400 lines, 25 modules | **yes** — stage 1–2 |
| Editing write-backs the editor calls | ~18,300 more lines, 48 modules (+ `script_build.py` 2,554) | **yes** — stage 3 |
| Export & play | ~1,300 more lines | **yes** — stage 4 |
| `dq11tool` parts used: `ctr/formats` (cartridge/RomFS reader), `darc` (SARC), `bffnt`, `blz` | small | **yes** — stage 0/2 |
| Reverse-engineering pipeline (Ghidra export, naming, typedb, readable C, orchestration) | ~30,000 lines | **no** — developer tooling, not on the user path |
| Emulator probes (`tools/emu/*_probe.py`, toolkit `emutest/`) | ~6,000 + 5,400 lines | **no** — test harness; only *launching* Azahar moves (stage 4) |
| Blender scripts (`bpy`) | — | **no** — they run inside Blender's own Python |

Measured on a fresh clone (2026-11-28, 8 workers): the whole Python data build took 31.6 min, of
which asset conversion 23.6 min (models ≈ 15 min, rest mostly BCSTM → WAV) and the .NET
material maps 5.2 min; every other step < 1 min.

## Architecture

```
viewer_rs/                      (becomes a cargo workspace)
  crates/dqxi_formats/          lib: one module per format, reader AND writer, no UI deps
      ctr (NCSD/NCCH/ExeFS/RomFS+IVFC), blz, pack, sarc, bflim+etc1, bflyt/bflan, bxon(+grow),
      bcstm+dspadpcm, bch (read/write), cnut/sqbin, squirrel (decompile/compile), level3d/level2d,
      bffnt, text banks, cia, ...
  crates/dqxi_cli/              bin `dqxi`: subcommands mirror the Python tools' arguments
      (`dqxi extract-rom`, `dqxi convert --all`, `dqxi table edit ...`, `dqxi export --target luma`)
  src/ (the editor)             calls dqxi_formats directly — no subprocess for ported tools
```

Rules for every stage:

1. **Parity first.** `tools/parity.py <tool>` (dev-only, Python; archived 2026-12-14 once the port was done) runs the Python tool and the Rust
   subcommand on the full game into two folders and compares: game formats byte-identical;
   PNG by decoded RGBA; WAV by samples; JSON parsed-equal; glTF by accessor data + material
   JSON. A task is done only with a full-game parity report of 0 differences (or each
   difference explained and accepted in the report).
2. **Then switch.** The editor calls the library; the setup wizard / CLI call `dqxi` (falling back
   to Python while `dqxi` is not built). The Python tool stays unchanged as the parity reference
   until stage 5, then is deleted (turning it into a wrapper earlier would make re-running the
   parity check impossible).
3. **Emulator proofs stay.** Writers that have an emulator proof today (docs/EDITOR_HANDOFF,
   `tests/emu/`) re-run that proof on the Rust output.
4. **Parallel by default** (rayon); measure and report the time against the Python baseline.
5. Same machine-local config: `local_paths.json` (`DQXI_ROM`) — the Rust side already reads it
   (`utils::local_paths`).

## Stages and tasks (`orchestration/tasks/RP*.md`)

| Stage | Task | What | Depends |
|---|---|---|---|
| 0 | `RP0_foundation` | workspace + `dqxi_formats` + `dqxi` CLI + parity harness; cartridge/RomFS reader, BLZ, PACK/PACA, SARC → `extract-rom`, `extract-game-data`, `extract-arcs` | – |
| 1 | `RP1a_textures` | BFLIM/ETC1 → PNG | RP0 |
| 1 | `RP1b_layouts` | BFLYT/BFLAN → JSON | RP0 |
| 1 | `RP1c_tables` | BXON → JSON (schemas, `bxon_struct`) | RP0 |
| 1 | `RP1d_audio` | BCSTM/DSP-ADPCM → WAV | RP0 |
| 1 | `RP1e_models` | BCH → glTF + textures; material/skin maps natively (drops the .NET step) | RP0, RP1a |
| 1 | `RP1f_cnut` | CNUT disassembly (`sqbin`) | RP0 |
| 1 | `RP1z_convert_switch` | `dqxi convert --all`; setup step `assets` uses it; timing report | RP1a–f |
| 2 | `RP2a_squirrel_decompile` | readable `.nut` | RP1f |
| 2 | `RP2b_maps` | `map_tool export`, `map2d` read | RP1c |
| 2 | `RP2c_catalogs` | model/area names, face expressions, audio catalogue, BFFNT font sheets | RP1a, RP1d, RP1e |
| 2 | `RP2d_arm_disasm` | `asm/` for the Code view (must still reassemble bit-exact with `tools.build`) | RP0 |
| 2 | `RP2z_setup_native` | `dqxi setup` runs every step; wizard drops the Python + toolkit pages | RP1z, RP2a–d |
| 3 | `RP3a_tables_write` | table edit/extend/grow, save_ext, drop rows, item catalogue, slot info | RP1c |
| 3 | `RP3b_text` | text banks, PACK regrow, glyph check | RP0, RP2c |
| 3 | `RP3c_layout_texture_write` | layout panes, texture import (ETC1 encode), item icons | RP1a, RP1b |
| 3 | `RP3d_levels` | level records/settings/music/map image/encounters/collision/new map/NPC IE/2D maps (custom room moved to RP3f) | RP2b, RP3a |
| 3 | `RP3e_scripts` | Squirrel compiler (`script_build`) + assembler + level events | RP2a |
| 3 | `RP3f_models` | BCH writer/patch, model/character/monster/weapon import, level model, sprite mesh, asset replace, custom room demo | RP1e |
| 3 | `RP3g_audio_write` | BCSTM + DSP-ADPCM encode, audio replace | RP1d |
| 3 | `RP3h_code` | code edits (ARM assembler instead of keystone), ARMv6K check, game versions | RP2d |
| 4 | `RP4a_export` | RomFS build + IVFC hashes, patch game, `.3ds`, CIA, Luma folder, `code.ips`, Luma check | RP0 |
| 4 | `RP4b_play` | playtest build, Azahar install/launch from Rust | RP4a |
| 5 | `RP5_retire` | remove Python from the user path, wizard/docs/README, delete wrappers | all |

Done by Claude in the main session at the user's request (2026-11-28); the RP task files are the checklist and
are held in `orchestration/claims/` so the dispatcher never starts them.
`viewer_rs` is shared with the held editor lanes (ED_*/CL*): RP tasks add the workspace crates
and change call sites panel by panel; coordinate through `orchestration/claims/` before touching
a panel someone else holds.

## Progress (full-game parity, reports in `orchestration/done/RP*.md`)

| Task | Files equal | Python → Rust |
|---|---|---|
| RP0 extract (rom, game data, arcs) | 67,126 / 67,126 | 57 s → 56 s (packs phase is NTFS / Windows Defender-bound on unsigned exe; see note) |
| RP1a textures | 6,975 / 6,975 | 18.8 s → 2.8 s |
| RP1b layouts | 7,235 / 7,235 | 6.6 s → 4.0 s |
| RP1c tables | 5,932 / 5,932 | 37.0 s → 6.4 s |
| RP1d audio | 5,896 / 5,896 | 830.5 s → 13.1 s |
| RP1f scripts | 772 / 772 | 7.4 s → 2.8 s |
| RP1e models (exporter) | 51,034 / 51,034 | 359 s → 88 s (was 144 s; AVX/FMA/SSE4.1 rasterizer, zero-syscall size sort, `Filter::Sub` PNG) |
| RP1e material/skin maps (replaces .NET SpicaRef) | 10,542 + 3,505 / all | ~2+ min → 2.4 s (was 19 s; single `read_scene` + parallel JSON serialization + `Compression::fast`) |
| RP1z setup uses `dqxi convert --all` and `dqxi model-maps` | — | — |
| RP2a squirrel decompile | 1,540 / 1,540 | 7.9 s → 4.4 s |
| RP2b maps export | 5,981 / 5,981 | 44.7 s → 35.1 s |
| RP2c names, audio catalogue, fonts | 16 / 16 | 35.5 s → 2.4 s |
| RP2c face expressions (replaces .NET `matanims`) | 1 / 1 (byte-identical) | 45 s → 7 s |
| RP2d ARM disassembly (`asm/`, capstone crate) | 35 / 35 | 8.5 s → 0.6 s |
| RP2z `dqxi setup` + wizard without Python (clean room, no Python on PATH) | all 13 steps | 31.6 min → 4.6 min |
| RP3a save-mod (every table pack, same size + grown) | 7,952 / 7,952 | in-process in the editor |
| RP3a BLZ compress (retail `.code` reproduced), item catalog, drop rows, slot info | all equal | 11 s → 2.4 s |
| RP3a table_extend chain + editor flows, save_ext, bxon_grow, table values | 11 + 51 files, 56 growths, 385,217 values | 10.2 s → 6.2 s (chain) |
| RP3b text export (792 banks + index, csv, INDEX.md) | 795 / 795 | 29.5 s → 3.1 s |
| RP3b text verify, every bank edited + imported, save-mod with structure edits | 56,061 strings, 792 / 792, pack equal | 55.1 s → 6.0 s (verify) |
| RP3c texture encode incl. ETC1 sample (all formats, retail + noise) | 5,668 / 5,668 | 337.8 s → 3.8 s |
| RP3c layout edits + rebuild, add-pane, asset_replace texture/layout | 7,232 / 7,232, 110, 45 cases | in-process in the editor |
| RP3d part 1: level_records on every level (2,392) | 4,806 / 4,806 op lists | 163.7 s → 11.5 s |
| RP3d part 1: Level Editor Save to mod (map family) | 82 / 82 projects | in-process in the editor |
| RP3d part 2: level tools read sweep (every level, every map picture, 11 drawn) | 4,707 / 4,707 calls | 42.9 s → 22.3 s |
| RP3d part 2: all 7 level tools with writes (sandbox), Pillow steps, BCH clip names | 102 / 102, 3,500 / 3,500, 213 / 213 | in-process in the editor |
| RP3e script_build sweep: listing, from-scratch and reuse builds, edited / broken / listing-edit inputs (769 scripts) | 15,380 / 15,380 values | 52.9 s (8 proc) → 8.3 s |
| RP3e `script_build verify` | same counts (769 / 769 / 0 / 769 / 769) | 166.1 s → 3.5 s |
| RP3e CLI compile / pack / verify, index, level_events show / preview / build / stage | 13 / 13, equal, 20 / 20 | index 1.8 s → 0.5 s; editor in-process |
| RP3f part 1: SPICA `H3D.Open` + `H3D.Save` (every BCH in the game) | 10,542 / 10,542 byte-identical | 45.4 s (.NET, parallel) → 9.6 s |
| RP3f part 2: BchBuild `build` / `anims` / `retex` (`dqxi bch-build`): every spec on disk + variants, generated clips, retex | 349 / 349 byte-identical | 104.9 s → 7.5 s |
| RP3f part 3a: BchBuild `info` / `clips` / `clipdump` text (every BCH); ImageSharp Lanczos3 resize (220 cases) | 10,542 / 10,542; 220 / 220 | 237 s (.NET, 8 proc) → 9 s |
| RP3f part 3a: item_icon, weapon_model, level_model (editor buttons in-process) | 26 / 26 commands | 17.1 s → 3.4 s |
| RP3f part 3b: monster_import, character_import (glTF + numpy / OpenBLAS maths, 33,000 op cases) | 19 / 19, 7 / 7 | 29.6 s → 3.2 s |
| RP3f part 3b: model_import + bch_writer, model_patch, bch_texture_patch (9 PICA formats), asset_replace model families, custom room | 12 + 9 + 17 + 17 + 7 commands; emulator: Rust-built demo room renders | 230 s → 26 s; editor in-process |
| RP3g BCSTM / DSP-ADPCM encode: every stream as template (both codecs, resampled, 4 full-length tracks) | 12,346 / 12,346 | 129.1 s (8 proc) → 4.2 s |
| RP3g asset_replace audio + bcstm-encode CLI; emulator: Rust-encoded stream in the game's playback buffer | 10 / 10; proven | editor in-process |
| RP3h ARM/Thumb assembler (pure Rust, replaces keystone): full game corpus (524,720) + 200,000 fuzz lines | 519,258 + 180,002 equal, 0 differ (deliberate `!3ds` refusals only) | 0.3 s / 0.4 s (Rust) |
| RP3h `check_armv6k`, `code_edit`, `game_version` (status/use/import) | 10 / 10, 135 / 135, 8 / 8, 1 / 1 | 4.95 s → 0.47 s; 48.12 s → 14.66 s; 19.89 s → 1.58 s (import); editor + playtest in-process |
| RP4a `luma_check`, `export_mod` (Luma LayeredFS + `code.ips`/`code.bin`, grown+added `romfs.bin` + IVFC, 4 GiB `.3ds`, 2.68 GB `.cia`); emulator boot | 5 / 5, 8 / 8, 2 / 2 byte-identical; Azahar boot PASS (title screen) | 1.76 s → 0.40 s; 18.09 s → 2.75 s (luma); 55.97 s → 35.48 s (3ds+cia+romfs); editor in-process |
| RP4b `playtest_build`, `azahar_install`, native Azahar launch (`dqxi play`, Playtest panel) | 5 / 5, 5 / 5 byte-identical; no-Python (`PATH=""`) export + Azahar launch PASS | 1.78 s → 1.17 s; 0.74 s → 0.09 s; 0.06 s launch; editor in-process |
| RP5 retire Python from user path (`run_export.bat`, `build_viewer_rs.bat`, `README.md`, `GETTING_STARTED.md`, `EXPORT.md`) | End-to-end no-Python (`PATH=""`) setup check + table + text + level + export + Azahar launch PASS | 0.61 s total |
| RP5b editor paths RP5 missed (2026-11-30): title-screen smoke boot + Azahar RPC + input movie + stop + emulator setup (`dqxi_formats::emu`, `dqxi setup emulator`), PACK check, deep asset checks (`verify`), `preview_cache`, face-expression bake, rigged `.glb` export + face composite (`glb_export`), editor data `donors` / `donors2d` / `script_links` (`dqxi editor-data`, new setup step); the editor no longer starts `python` anywhere | movie bytes = az.Movie; title reached (retail); 379 / 379 previews, 3 / 3 WAVs; 4 / 4 face bakes; 2 / 2 `.glb` byte-identical; verify reports equal; 3 / 3 editor-data files byte-identical | boot 49.5 s → 10 s real (A skips the intro); previews 44 s → 14 s; model textures 42 s → 7.5 s |
| RP5c editor data generators (2026-11-30): `free_flags`, `npc_usage`, `encounters`, `entity_table`, `level_labels` (`dqxi map-index`, `map_index`), `map2d.py export` / `only2d` / `refresh-objects` (`dqxi map2d`, `map2d_export`), `table_titles` (`dqxi table-titles`), `build_layout_catalog` (`dqxi layout-catalog`), `anim_compat` (`dqxi anim-compat`, SpicaRef stays); six new setup steps; editor hints name `dqxi` commands | 5 / 5 map indexes, 1,071 / 1,071 `scene2d.json`, `sprites2d` / `only2d` / every `chipmap.json` / `indices.bin` byte-identical, 3,192 / 3,192 map and tile images pixel-identical; `table_titles.json`, `layout_catalog.json` and `compat.json` (`write`) byte-identical | map indexes 36 s → 7 s; 2D export 108 s → 11 s; titles + catalog 42 s → 2.4 s; compat write 188 s → 2.3 s |

Float parity notes (models): numpy matmul, `dot` and `linalg.norm` on this machine's OpenBLAS are fused
multiply-add chains (`fma(a2,b2, fma(a1,b1, a0*b0))`); `x ** y` is the C runtime `pow` (not `x*x` / `sqrt`);
float32 `mean(axis=0)` adds rows in order; `sum(axis=1)` of three values is `(a0 + a1) + a2`.
Python `repr` / .NET float text: shortest digits rounded half-to-even, unless that string no longer reads back as
the same value (powers of two), then the shortest round-trip string.

## Open questions (decide during the stage, record the answer here)

- **ARM assembler** for `RP3h`: **decided 2026-11-29: pure Rust (`dqxi_formats::arm_asm`)**, replacing keystone 0.9.2.
  Byte-identical on all 524,720 game listing lines and 200,000 generated fuzz lines (0 differences; NEON, VFPv3-D32, and
  Thumb-2 wide encodings are deliberately refused as not runnable on the 3DS ARM11). No new C dependencies.
- **ARM disassembler** for `RP2d`: **decided 2026-11-28: `capstone` crate** (same capstone 5 C core as the
  Python binding; byte-identical output, so it reassembles bit-exact).
- **Emulator harness:** **decided 2026-11-29:** launching Azahar with the project profile (`dqxi_formats::azahar::launch_project_azahar`,
  `dqxi play`, Playtest panel interactive Play) and installing into user Azahar/Citra profiles (`azahar_install`) moved to Rust (`RP4b`);
  scripted probes (`tools/emu/*_probe.py`) remain developer-only Python; the title-screen smoke test moved to Rust in RP5b (`dqxi_formats::emu::boot`). Confirmed nothing on the normal
  user edit → export → play path needs Python.
- **Editor data generators (ported 2026-11-30, RP5c):** everything the editor reads is now built by `dqxi setup`
  steps (`map_index`, `map2d`, `editor_data`, `titles`, `layouts`, `anim_compat`). `anim_compat` still needs the .NET
  SpicaRef (`skeletons` and `compat` commands do the posing); the step is optional like `spica`.
