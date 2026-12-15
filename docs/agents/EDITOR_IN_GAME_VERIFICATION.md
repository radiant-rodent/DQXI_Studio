# DQXI Studio — in-game verification of the editor functions (2026-12-14)

Question answered here: **do the functions in the editor actually work in the game?** Every user-facing action of
DQXI Studio (`viewer_rs`, 18 sections + the Level Editor 3D / 2D + Export & Play) that changes game data was
inventoried, mapped to its backend, and checked against in-game evidence (Azahar Plus, Old-3DS profile, game saves
in `third_party/emutest/saves/`). Functions that had no emulator proof were probed today; the editor's *current*
(Rust, in-process) save path was checked against the Python reference tools.

Evidence lives under `out/emu/probe/<name>/` (probe reports, screenshots, `events.jsonl`) and
`out/emu/x3/<case>/` (the proof suite); paths below are relative to those folders.

Legend: **PROVEN** = observed in Azahar; **PROVEN (today)** = new probe in this pass; **TOOL PROVEN, EDITOR DROPS
IT** = the tool/format works in game, but the editor's current save path does not write it; **BROKEN** = fails in
the editor; **NOT VERIFIED** = no in-game evidence yet; **UI-ONLY** = no game artifact.

---

## 0. Follow-up pass (same day): open issues fixed and re-tested in game

All fixes are in Rust (Studio's in-process code); Python is used only as the parity reference and in test scripts.
New probe runner: `python -m tools.emu.rust_save_probe <box|vertex|light|material|daycycle|anim2d|effect|grids|collgen> [control]`; layout probes: `python -m tools.emu.editor_gaps_probe layout <move|pane|frame>`.
It saves with the same function Studio's Save to mod calls (`dqxi asset-replace replace --family map ... --stage`)
in a sandbox root (`build/emu_test/rust_root`), exports, and boots headless.

| Issue (§2 / §5) | Fix | In-game result (`out/emu/probe/`) |
|---|---|---|
| `replace_map` dropped `collision_meshes` | `lw::add_mesh` per mesh (attribute and `files` respected); header AABB grows | **PROVEN**: an added box stops the hero next to the altar (`rs_box_73665/act1.png`); without the box (control) the same walk goes past it to the right (`rs_box_ctl_73767/act1.png`) |
| … dropped `vertex_deltas` | `level_write::apply_vertex_deltas` + shape bounds recompute | **PROVEN**: vertex edits alone stretch the candle stand right of the altar (shape 16) to the box's footprint → the hero stops at the altar exactly like `rs_box` (`rs_vertex_75875/act1.png`; control `rs_box_ctl_73767`) |
| … dropped `lights` | new `level_extras::patch_lights` → `{bg}.patched.bch`, staged `3d/bg/<bg>.pack` | **PROVEN**: 3 lights set to red → the church is red (mean RGB 138/18/17, `rs_light_73361/field.png`) vs. control 107/94/83 (`rs_light_ctl_73461`) |
| … dropped `materials` | `level_extras::patch_materials` (tint/brightness/blend/alpha/UV) | **PROVEN**: 31 materials tinted green → green church (45/94/44, `rs_material_73561/field.png`) |
| … ignored `day_cycle.json` | `level_extras::apply_day_cycle` → `level_3dBGTime` / `level_3dCharaTime` in `gamecmn.pack` | **PROVEN**: all 28 entries green → Heliodor town is green after leaving the church (`rs_day_73870/act3.png`); control has normal colours (`rs_day_ctl_73983`) |
| … dropped `level2d.grid_edits` / `new_grids` | full port of `map2d.apply_dmap` | parity-checked (byte-equal); **loads in game**: a grid edit + a new 2×2 grid rebuild the whole grid table, the church loads and the hero walks, no crash (`rs_grids_76082`). What a new ladder/stairs grid *does* (traversal) is still not demonstrated |
| Animated chip on a base layer (crashed the game in `rs_anim2d_74096`) | `level_write::apply_chp` (and Python `map2d.apply_chp`) refuse a tile edit that puts an animated chip on a base layer; the 2D editor already only paints overlay brushes on overlay layers, so this guards hand-edited / moved data | refusal message checked; `parity_levels.py replace --limit 12`: 0 differences |
| … dropped `level2d.new_anims` | `level_write::add_anims` + `apply_chp(tiles, new_chips, new_anims)` | **PROVEN**: new 2-frame animation on a new overlay chip, drawn from two new rgba sheet tiles; the same pixel shows frame B in shots 0–4 and frame A in shot 5 (`rs_anim2d_74544/act*.png`). The first run (`rs_anim2d_74096`) crashed because the *probe* used frames outside the 512×16 rgba sheet and painted the base layer (retail maps never put animated chips on base layers: 0 of ~110k uses in 178 maps). The Rust `.chp` was byte-equal to Python both times |
| … dropped `level2d.sheet_tiles` | `level_extras::apply_sheet_tiles` → `sheets2d` | **PROVEN** in the same `rs_anim2d_74544` run (new rgba tiles drawn) |
| … dropped `level2d.effect_sheets` | staged through the Rust `effect2d` registry → `effects2d` | **PROVEN**: Rust "Make sheet from picture" makes a magenta copy of the light-ray sheet (g0850c), a copied ray record uses it → pink rays in the aisle (53–64 pink px in the ray area, 0 in runs without it; `rs_effect_75977/act*.png`) |
| "Make sheet from picture" **BROKEN** (`effect2d` not ported) | `effect2d` ported (`level_extras::run_cli`: new / stage / list), added to `tools.rs::PORTED` | Rust `new` output (pack, bch, bspa, sprites2d entry, preview) byte-equal to Python's |
| Save All / unsaved count omit Quests, Recipes, Titles | `ui/shell.rs` `save_all` / `unsaved` include them | UI code path |
| Lighting "Use 24h / Use Fixed" spawned `python` | in-process `tools::run_args("level_settings", ["set", …, "--mod", <workspace>])` | same tool as the proven Level details save |
| Export & Play needed `build/DQXI.3ds` | `paths::boot_rom`: `build/DQXI.3ds`, else `DQXI_ROM`, `local_paths.json` `rom`, `original/`, the 3DS_Translate toolkit | used by `emu.rs` and `playtest.rs` |
| `level_music` catalog `bgm_names.json` only written by Python | Rust `bgm-list` writes it too | `parity_level_tools.py sample --only level_music`: 20 / 36 equal (was 0 / 36); the staged `gamecmn.pack` is equal in every command; the rest differ only in the `build/mod_tables` side cache (Rust also caches `field_material`) and in `get z006_002a`, where Rust resolves the shared background `b011_001a` and the stale Python errors on a missing `_chit.rcb` |
| Collision ▸ From OBJ (Rust `collision_gen` ≠ Python) | not a bug: the Rust port is *newer* (keeps the dominant floor attribute, `--attribute`, `--append`); the Python reference is stale | **PROVEN**: church collision regenerated from its own OBJ by the Rust tool (49 floor tris, 64 walls, attribute 688) → the hero walks across the church and out of the exit, no fall-through (`rs_collgen_74201/act0-2.png`) |
| `level_map_image`, `character_import` Rust ≠ Python | likewise intentional Rust changes (extra bounds/area fields; `template_mesh` fix with its own regression test) — Python is the stale side | not re-probed |
| `parity_model_tools.py` crash on cp1252 | stdout reconfigured to UTF-8 | — |
| Parity never covered the newer keys | `parity_levels.py::synthetic_project` now emits `vertex_deltas`, `collision_meshes`, `lights`, `materials` (+UV), `grid_edits`, `new_grids`, `new_anims`, `sheet_tiles`, and a `day_cycle.json` | `parity_levels.py replace --limit 40`: 42 projects × (inspect, export, replace), **0 differences** |
| Pane text logger on `en` | `textlog.apply` chains `logwrap` into the English patch's own `pane_fix` (its `bl GFIX` at 0x72443C → logger in the free `.rodata` page tail at 0x79AC40, clear of Luma's path); `memfix.reserve_tail` is now applied (it was never called); stale `build/emu_test/code_hook_*.bin` caches are rebuilt when their content differs; the recorder no longer insists on writing the linear heap (Azahar's RPC writes do not stick there; the game-side logger writes the ring) | **WORKS**: `text` case logs 1,270 pane records, including the edited line in `txt1` (`out/emu/x3/text/run/events.jsonl`); the layout probe logs the copied pane's text |
| Proof suite broken under `en` (§5) | `tests/emu/fixtures.py` builds the test code from the active version (with the text logger, see above); the `text` cases check recap line 20 or 22; the shop checks accept the English "What do you need?" | `table`, `text`, `text_grow`, `script_src`, `script_asm` all **PASS** under `en` (`out/emu/x3/summary.json`) |
| Layouts: added pane not drawn | investigated (see below); the save now warns and the Duplicate button says so | **Game limitation, not an editor bug.** The copy is built: the new text logger shows the game setting the copy's initial text (`gap_layout_pane_76711/events.jsonl`, 2 window instances). But nothing draws it: a text copy on a visible line (`gap_layout_pane_76711`), a copied window frame 120 px above the real one (`gap_layout_frame_76823`), and the same frame listed in all of its source's groups (`gap_layout_frame_76922`) all leave the screen unchanged (pixel diff = only the priest's idle animation). Retail `txt2` / `txt_kanban*` keep their placeholder text and are never drawn either. The talk window draws only the panes its code looks up by name (`Ui_TalkWindow_Init` 0x4CF62C, `Ui_MessageWindow_InitFieldPanes` 0x2E0FA8). An added pane needs new game code; editing existing panes works (`gap_layout_move_69811`) |

---

## 1. Headless emulator (done in this pass)

The harness used to start Azahar with `SW_SHOWNOACTIVATE`, so every run popped a window over the desktop.
Both harnesses now start Azahar on a separate, invisible Windows desktop (`winsta0\DQXI_Emu_<pid>`): Windows renders
the window there normally (same GPU, RPC, input movies, screenshots and speed — measured ~9× real time), but it is
not on the user's desktop, taskbar or Alt-Tab.

| What | Where |
|---|---|
| Python harness (`tools.emu boot|ctl`, `tests/emu/*`, every `tools/emu/*_probe.py`) | `tools/emu/headless.py`; `extras.load()` sets `az.subprocess = headless.proxy()` — the read-only harness in `3DS_Translate` is not edited |
| Rust harness (`dqxi_formats::emu::Process::spawn`: Studio Export & Play smoke test, `dqxi tool tools.emu boot`) | `viewer_rs/crates/dqxi_formats/src/emu.rs` (`hidden_desktop()`); `Cargo.toml` adds `Win32_System_StationsAndDesktops`, `Win32_Graphics_Gdi`; rebuilt `viewer_rs.exe` / `dqxi.exe` |
| Opt out (see the window, e.g. `boot --keep-open`) | `DQXI_EMU_VISIBLE=1` (or `DQXI_EMU_HEADLESS=0`) |
| Docs | `docs/agents/TESTING_EMULATOR.md` § "Headless by default" |

Verified: retail boot reaches the title in 9.8 s real (`third_party/emutest/runs/boot/headless-check.png`); every
probe below ran headless; `cargo test --release -p dqxi_formats hidden_desktop` passes (spawns a child process on the
hidden desktop). The interactive Play button (smoke test off) still opens a normal visible window on purpose.

---

## 2. Bugs found: the editor's current Save to mod ignores several Level Editor features (all fixed — see §0)

DQXI Studio does not call the Python tools any more: `ui/asset_jobs.rs` runs
`dqxi_formats::asset_replace::run` in-process for `--family map`, so the Level Editor's **Save to mod** goes through
the Rust `replace_map` (`viewer_rs/crates/dqxi_formats/src/asset_replace.rs`). It reads only a subset of what
`write_project` (`viewer_rs/src/ui/panels/editor.rs`) writes into `editor_projects/<level>.json`.

Repro: `viewer_rs/target/release/dqxi.exe --root . asset-replace replace --family map --asset b011_105a --file
<project.json> --stage --mod <scratch> --json` (the same code path and function the editor's AssetJob calls) on a
project that uses every key, vs `python -m tools.asset_replace replace --family map ...` on the same JSON.

Likely cause: the Python tools gained the newer features (`bch_light_patch.py`, `bch_mat_patch.py` and `rcb_tool.py`
were last changed 2026-12-13, `asset_replace.py` 2026-12-14; the editor panels `light_edit.rs` / `mat_edit.rs` /
`collision_edit.rs` were reworked with the UI pass) while the Rust port of `asset_replace --family map` was not
extended, and the parity generator only covers the older subset.

| Editor feature (where) | Project key written | Rust `replace_map` | Python tool | Status |
|---|---|---|---|---|
| Lighting: lights / BCH light edits (`light_edit.rs`) | `lights` | ignored | `bch_light_patch`, staged `3d/bg/<bg>.pack` | **EDITOR DROPS IT** (Python tool writes it; the edit itself is not yet emulator-proven) |
| Materials & UVs: blend / alpha / UV edits (`mat_edit.rs`) | `materials` | ignored | `bch_mat_patch`, staged `3d/bg/<bg>.pack` | **EDITOR DROPS IT** (Python tool writes it; not yet emulator-proven) |
| Collision "+ Box / + Floor / + Wall / + Ramp", duplicated added shape, added mesh (`collision_edit.rs`) | `collision_meshes` (`collision_boxes` is always `[]`) | ignored (`level_write::add_mesh` exists but is not called) | `rcb_tool.add_mesh`, staged `3d/bg/<bg>.pack` | **TOOL PROVEN (`ch_addbox_60404`), EDITOR DROPS IT** |
| Collision vertex edits: drag vertex / + Vertex / Delete vertex / Reset vertices (`collision_edit.rs`) | `collision[].vertex_deltas` | ignored (only `delta` / `drop` are read) | `rcb_tool.apply_vertex_deltas` | **EDITOR DROPS IT** (not emulator-tested) |
| Day cycle 24h colours (`light_edit.rs`) | `editor_projects/day_cycle.json` | never read | patches `level_3dBGTime` / `level_3dCharaTime` in `gamecmn.pack` | **EDITOR DROPS IT** (not emulator-tested) |
| 2D traversals: ladder / rope / stairs / drop ledge, "Connect to floors", "Elevation" (`editor2d.rs`) | `level2d.grid_edits`, `level2d.new_grids` | ignored (`apply_dmap` gets only `cells`) | `map2d.apply_dmap(cells, grid_edits, new_grids)` | **EDITOR DROPS IT** (not emulator-tested) |
| 2D "Animated tile ▸ Make" (`editor2d.rs`) | `level2d.new_anims` | ignored (`apply_chp` gets only `tiles`, `new_chips`) | `map2d.add_anims` (proven in game: `fx2d_edit_2589`) | **TOOL PROVEN, EDITOR DROPS IT** |
| 2D Tiles ▸ "Add tiles" (PNG / tiles of another map) (`tiles_ui.rs`) | `level2d.sheet_tiles` | ignored | `map2d.apply_sheet_tiles` (proven in game today: `gap_sheet_67726`) | **TOOL PROVEN, EDITOR DROPS IT** |
| 2D custom effect sheet (`editor2d.rs`) | `level2d.effect_sheets` | ignored | `effect2d.stage` (proven in game: `fx2d_edit_2589`) | **TOOL PROVEN, EDITOR DROPS IT** |
| 2D Light & effect ▸ "Make sheet from picture" (`editor2d.rs:~4806`) | — | `tools::run_args(root, "effect2d", ...)` → `effect2d` is not in `tools.rs::PORTED` → error `No module named tools.effect2d (not ported to Rust)` | `effect2d.py new` works | **BROKEN** |

Proof of the drop (this pass):
* Rust run on a project with all those keys: `{"ok": true, ...}` with only `"staged": level3d/b011_105a.pack` plus the
  two global files (`loot_tables`, `encounter_tables` read from `editor_projects/`); there is no `collision`,
  `lights`, `materials`, `collision2d`, `tiles2d` or `sheets2d` entry. `build/emu_test/ws_rust_keys/romfs/` holds
  only `level3d/b011_105a.pack`, `fieldcmn.pack`, `gamecmn.pack`.
* Python run on the same project: stages `2d/bg/b011_105a.pack`, `3d/bg/b011_105a.pack`, `level2d/b011_105a.pack`
  in addition (`build/emu_test/ws_rust_keys_py/romfs/`) and reports 1 shape edit + 1 added mesh, 1 light + 1
  material, 1 grid edit + 1 new grid, 1 added sheet tile.
* The `tools/parity_*.py` checks quoted below compared Rust with the old Python tools; they were archived on 2026-12-14 after the port, so the results are a record, not a runnable step.
* Why parity did not catch it: `tools/parity_levels.py::synthetic_project` never generates `lights`, `materials`,
  `collision_meshes`, `vertex_deltas`, `grid_edits`, `new_grids`, `new_anims`, `sheet_tiles`, `effect_sheets` or
  `day_cycle` — the Rust port was only checked for the subset it implements.
* The UI still promises the opposite: `light_edit.rs` header says "exports via tools/bch_light_patch.py on Save to
  mod", and line 1421 says day-cycle edits "save to gamecmn/level_3dBGTime & level_3dCharaTime on Save to mod";
  `tools/asset_replace.py`'s docstring says the Rust panels call the Python tool. Only the 2D tile warnings in
  `asset_replace.rs` mention that sheet tiles / new anims are not written.

Other wiring issues found while inventorying:
* **Save All / unsaved count omit Quests, Recipes, Titles** — `ViewerApp::save_all` and `unsaved()`
  (`ui/shell.rs`) cover Editor, Items, Monsters, Tables, Dialogues, Layouts, Scripts only. Their own Save / Ctrl+S
  works; Ctrl+Shift+S and the quit prompt do not see them.
* **Lighting ▸ "Use 24h" / "Use Fixed"** (`light_edit.rs:1152`) spawned `python tools/level_settings.py set <level>
  --map-type <t>` directly (no `--mod`, default `mod/`, no ToolJob gate) instead of the in-process `tools.level_settings`.
* **Export & Play requires `build/DQXI.3ds`** (`playtest.rs:1323`). It is missing on this machine (the Python tools
  resolve the ROM to `..\3DS_Translate\DQXI.3ds` through `local_paths`), so Studio Play stops with
  "Play stopped: …build\DQXI.3ds is missing". Put/copy the ROM at `build/DQXI.3ds` or teach `playtest.rs` the
  same lookup as `local_paths`.
* **The Rust ports are behind the Python reference today** (the Python tools were changed again on 2026-12-13/14:
  `rcb_tool.py`, `bch_light_patch.py`, `bch_mat_patch.py`, `asset_replace.py`, `level_music.py`, …; the Rust ports
  were not updated with them). Developer parity checks run in this pass:
  * `python tools/parity_levels.py replace --limit 3` → 5 projects, **2 differences**: synthetic `b001_101a`
    (Rust `add_box` vs Python "added mesh(es)": different `b001_101a_chit.patched.rcb`, `_yhit.patched.rcb` and
    staged `3d/bg/b001_101a.pack`; the warning text differs too) and synthetic `d015_012a` (2D collision result
    JSON/warnings: Python reports `grid_edits`/`new_grids` counts and the new-tile warning, Rust does not). The two
    real projects (`b001_101a`, `b001_102c`) were equal.
  * `python tools/parity_level_tools.py sample` → `0 / 102 commands equal` (the same script reported 102 / 102 when
    RP3d finished). Isolated by tool:
    - `--only collision_gen` → 0 / 12 equal: the generated `_chit.generated.rcb` bytes differ from Python (first
      difference at byte 26314 of a 26932-byte file) and Rust stdout has extra fields. **The editor's Collision ▸
      From OBJ uses this Rust port**, so it no longer produces what the proven Python tool produces.
    - `--only level_map_image` → 1 / 19 equal: Rust stdout carries extra fields; generated arc/pack files differ for
      at least one case (Python 150.4 s vs Rust 6.2 s). **The editor's "Draw from the level" save uses this port.**
    - `--only level_music` → staged packs equal; only the `game_assets/audio/bgm_names.json` catalog is written by
      Python only, and `scenario-set` prints an extra `monsters` field in Rust. (36 commands, 0 / 36 "equal" because
      the differing catalog file is compared for every later command.)
  * `python tools/parity_model_tools.py` → differences in `character_import` (`"template_mesh": 0` in Python vs `1`
    in Rust and different `_h`/`_l.bch`), then the script crashes printing the diff on a cp1252 console.
  * `python tools/parity_layout_texture.py replace` (45 cases) and `add-pane` (3 layouts): **0 differences** — the
    Layout/Texture asset families are in sync.
  The `replace_map` drop above is independent of these and is proven directly.

---

## 3. New in-game probes run in this pass

All were headless, `ok: true`, `crash: null`; each is reproducible with
`python -m tools.emu.editor_gaps_probe <sheet_tile|dialog_cond|layout|kinds>`.

| Function under test | Probe | Result | Evidence (`out/emu/probe/`) |
|---|---|---|---|
| 2D "Add tiles" → PNG tiles into free sheet slots (`map2d.apply_sheet_tiles`) + new chip showing them | `sheet_tile` | **PROVEN (today)**: 16×16 magenta/cyan checker tile drawn into slot (2,6) of `b011_105a_rgb_{daytime,evening,night}`, new chip on two aisle cells; field screenshot shows the checker (47 magenta + 47 cyan px on top screen; the player/priest cover the rest) | `gap_sheet_67726/field.png` |
| Dialogue Inspector "Appears when" / `npc_talk set-cond` → `text_tool.patch_conditions` | `dialog_cond control` vs `cond` | **PROVEN (today)**: char 182 restructured to talk 0 (any time) "COND-A" and talk 1 (night only) "COND-B". Control: live UI heap has COND-A at the first message (COND-B absent). After `patch_conditions` swaps the time masks (0x0F0000 ↔ 0x080000): COND-B present, COND-A absent; screenshots show the line | `gap_dcond2_control_69414/field.png`, `gap_dcond2_cond_69524/field.png` |
| Layouts panel: pane translate edit + Save to mod (Rust `asset_replace --family layout` on `ui/common_3d` `win_talk_3d`) | `layout move` | **PROVEN (today)**: `win` pane translated +110 px; the talk window sits shifted right (clipped at the screen edge) in the church message | `gap_layout_move_69811/field.png` |
| Layouts panel: added pane (`layout_tool add-pane`, text "PANETEST 123", layout grows 5736→6092 B) | `layout pane` | **NOT VISIBLE IN GAME (today)**: Rust rebuild + stage + boot succeed, no crash, the 20-pane layout is in the pack (`build/asset_edits/layouts/win_talk_3d.bflyt` re-parses with `txt_probe` = "PANETEST 123"), but the text is not drawn in the talk window — unchanged message screenshot. Static unreferenced panes are apparently not shown in this animated window (or need a tag/animation reference) | `gap_layout_pane_70177/field.png` |
| Add menu donors never run before: Door, Double door, Gate, Trigger, Symbol (104-byte), Monster spawn point, Tockle spot (Heliodor church, `add_probe --kinds`) | `kinds` | **Door / Double door / Gate: PROVEN visible** (ornate door / double doors / blue gate appear, `ok`, no crash). **Trigger, Symbol: load cleanly, no visible effect** (invisible volume / data-only record). **Monster spawn point: loads cleanly, no monster visible** (spawn data only; needs symbols/encounters). **Tockle spot: green Tockle spirit visible** in front of the hero; six A presses gave no dialogue/text (talking to an added Tockle not demonstrated) | `add_yes_68030`, `add_yes_68143`, `add_yes_68255` (doors); `add_yes_68367` (trigger); `add_yes_68478` (symbol); `add_yes_68590` (spawn); `add_yes_68703` (Tockle) |

Note: the pane text logger (`tools/emu/textlog.py`) cannot be installed on the `en` game version that is active on
this machine (`ValueError: code cave at 0x724c00 is not free`), so `events.jsonl` is empty in today's probes; the
checks above read the live UI heap (`0x33000000..0x34000000`) and screenshots instead.

---

## 4. Full matrix — every editor function and its in-game status

### Shell / global
| Action | Backend | Status / evidence |
|---|---|---|
| Save (Ctrl+S) per section | drafts (`editor_projects/…`) or section saves | see each section |
| Save All (Ctrl+Shift+S), Quit prompt ▸ Save all and quit | `save_all()` | Levels, Items, Monsters, Tables, Dialogues, Layouts, Scripts only; now includes Quests, Recipes, Titles (§0) |
| Export / Play buttons | Playtest jobs | see Export & Play |
| Game version switch / import | `tools.game_version` (Rust) | NOT VERIFIED in game this pass |

### Assets — Textures, Models, Layouts, Audio
| Action | Backend | Status / evidence |
|---|---|---|
| Textures: Export / Replace + preview / Replace + save to mod | Rust `asset_replace` `texture`, `layout` | NOT VERIFIED in game this pass (encoder + `parity_layout_texture.py` are the tool evidence; the sheet-tile probe changed a 2D BCH texture in game today) |
| Models: Export, Replace geometry (positions / indices), Replace model texture, Import OBJ → BCH | Rust `asset_replace` `model` / `model-texture`, `model_import` | Geometry/texture swap + OBJ import **PROVEN** via the tools (`take_46228`, `take_46420`, `take_94529`, `take_94634`, `take_94819`, `take_95017` checker texture; `docs/reference/MODEL_IMPORT.md`); panel path = Rust port, parity-checked by `parity_model_tools.py` (differences noted in §2) |
| Models: expression picker, rigged → Blender | `faces::bake`, `glb_export` | UI / export only |
| Layouts: pane transform / rotate / scale / size / text, duplicate/delete pane, Revert | JSON draft → Rust `asset_replace layout` | **PROVEN (today)**: translate edit shows in game (`gap_layout_move_69811`) |
| Layouts: Save & Stage to Mod, Export Binary & JSON, Preview / Stage Replace | same | same path as above |
| Layouts: add pane (`add-pane`) | `layout_tool.add_pane` + layout rebuild | loads but **not drawn: game limitation** (the window draws only panes its code looks up by name; `gap_layout_pane_76711`, `gap_layout_frame_76823/76922`); the save and the Duplicate button now say so (§0) |
| Audio: Replace + preview / Replace + save to mod | Rust `asset_replace audio` | **PROVEN**: replaced stream's bytes found at the playback buffer (`audio_rs_51800` Python path, `audio_rs_52339` Rust path); audio itself is not recorded by the harness |

### Scripting — Scripts, Engine Code, Dialogues
| Action | Backend | Status / evidence |
|---|---|---|
| Scripts: Save to mod (source tier) | `script_build` (Rust) | **PROVEN**: `docs/images/emu/script_source_book.png` (book message instead of the church menu; refreshed today, `out/emu/x3/script_src/run/talk.png`, PASS), `out/emu/x3/script_load/run/scene_event.png` (new function from `OnBeginScene` opens the shop) |
| Scripts: Save to mod (assembly tier), Check | `script_build` | **PROVEN**: `docs/images/emu/script_asm_shop.png` / `docs/reference/EXPORT_DETAILS.md` §8 (talking to the priest opens the shop); Check is compile-only |
| Engine Code: Assemble & save to mod, Revert | `tools.code_edit` (Rust) | Mechanism **PROVEN** (`native` case: patched code.bin loads, hook words in RAM, live input works); an assembly edit made in the Code page itself was not driven end-to-end in game this pass; `parity_code.py` exists |
| Dialogues: Save / Save dialogue to mod (same-size and grown text) | `text::cmd_save_mod` (Rust) / text tool | **PROVEN**: `docs/images/emu/text_recap_prompt.png` (recap line “X3 TEXT EDIT OK” on screen), `out/emu/x3/text_grow/run/recap.png` (grown bank, marker in live UI heap), `out/emu/x3/item_new/run/shop_list.png` (new item name in shop) |
| NPC dialogue structure: add/duplicate/delete conversations, blocks, lines, Yes/No question | `npc_talk set-structure` → `npc_ie_edit` | **PROVEN**: `add_yes_41605`, `add_yes_65548…67484`, `add_no_65466/66305` (question, Yes block, No block) |
| "Edit what the answers do" (event steps in Yes/No branches) | `event_actions edit` | **PROVEN**: `add_probe --step` (`GetItemNumInParty` before/after) |
| Dialogue Inspector "Appears when" → Save conditions to mod | `npc_talk set-cond` → pending `build/npc_conditions` → text save-mod | **PROVEN (today)**: `gap_dcond2_control_69414` vs `gap_dcond2_cond_69524` (condition words 0x0F0000 / 0x080000, swapped → other line plays). Rust text save-mod applies pending structure + condition edits identically to Python: `python tools/parity_text.py save-mod` → 1/1 files, 0 differences |
| Talk window preview, service text, dialogue database | UI / viewer | UI-ONLY |
| Pressing A on a street NPC to pick the talk (selection rule) | game runtime | NOT VERIFIED (docs/reference/DIALOGUE_FORMAT.md; custom-room A-on-NPC proven `cr_23952`) |

### Data — Tables, Items, Monsters, Quests, Recipes, Titles
| Action | Backend | Status / evidence |
|---|---|---|
| Tables: cell edits, raw typed columns, save to mod, Revert, Add entry (copy row) | Rust `modfs::save_mod` / table writer | **PROVEN** via the same table data path: `out/emu/x3/table` (herb price 1234567G in the shop), `item_new`; Rust table save-mod matches Python (`python tools/parity_savemod.py --limit 6` → 58 stagings, 0 differences, today) |
| Items: field edits + Save (item / item_battle tables) | same | **PROVEN** as table edits (the shop reads the edited table row in `table` and `item_new`) |
| Items: + Item ▸ Create item (new row via `table_extend::editor_add_item`) | `table_extend` | **PROVEN** via the tool: `new_item_63931`, `new_item_luma_65131` (“Proof herb!”); `parity_table_extend_editor.py` |
| Items: placeholder-row mode (claim row) + Save | table write | **PROVEN**: `out/emu/x3/item_new` |
| Items: Import PNG as new icon / Restore retail picture | `item_icon` | NOT VERIFIED in game this pass (`parity_model_tools.py --only item_icon`) |
| Items: weapon "Build and use this model" | `weapon_model` | Tool **PARTLY PROVEN** in battle (a custom w0131a sword, earlier pass); not re-run today |
| Monsters: stat / AI / skill-pool / family-size edits + Save | Rust table writes | NOT VERIFIED in game this pass (same table path as Tables/Items; `parity_table_values.py`) |
| Monsters: + Monster new row / placeholder row, Delete Monster | `table_extend::editor_add_monster` | New row **PROVEN**: `new_monster_64297`, `new_monster_luma_65038` (battle, EXP, level-up); placeholder row / delete not in-game tested |
| Monsters: Import model / model & animations, Add field animation map | `monster_import`, `field_anim_map` | NOT VERIFIED in game this pass (`parity_model_tools.py` diff noted; field `field.bxon` approach proven in an earlier custom-dungeon test) |
| Quests: Save (quest_param, quest_ui_param, npc_list), Create Quest, giver assign | Rust table writes | NOT VERIFIED in game this pass |
| Recipes: Save (recipe, recipebook), + Recipe / + Book / ingredients | Rust table writes | NOT VERIFIED in game this pass |
| Titles: Save (achievement, character titles), + Accolade | Rust table writes | NOT VERIFIED in game this pass |

### Export & Play
| Action | Backend | Status / evidence |
|---|---|---|
| Export Luma LayeredFS | `export_mod` (Rust) | **PROVEN** (every probe + `out/emu/x3/empty`) |
| Export rebuilt `.3ds` | `export_mod` | **PROVEN** (`out/emu/x3/empty_3ds`: 4 GiB image boots to title); CIA target documented in `docs/reference/EXPORT_DETAILS.md` (not rebuilt here) |
| Play (smoke test on) | `emu::boot` (Rust) | Same logic as `python -m tools.emu boot` (PROVEN, headless now); ROM lookup fixed (§0) |
| Play (smoke test off) | `launch_project_azahar` | visible window on purpose; not run |
| Run checks, Changes revert, Revert/Save, Copy to SD | workspace / file ops | UI / file operations only |
| Own emulator: Install / Install test build / Remove | `azahar_install` | NOT RUN (would write the user's AzaharPlus profile) |
| Test Shortcuts: Build test / Play test build | `playtest_build`, `emu::boot` | NOT VERIFIED in game this pass |

### Level Editor — 3D scene, collision, lighting, materials, events
| Action | Backend / project key | Status / evidence |
|---|---|---|
| Move / rotate / scale actors & objects, entity id, class, pose, destroy gimmicks, exits destination, walk paths | `edits` (floats + typed), `ops` (`npc_path`), collision `delta`/`drop` | **PROVEN** for the mechanisms: actor facing/move/entity (`actors_turn_b011`, `actors_moveandmodel_b011`, `savepath_b011_108`), exits (`exitswap_b002_256`, `house_60550`), collision move/drop (`ch_movewall_59663`, `ch_drop7_60210`); the Rust `replace_map` handles `edits`, `ops`, collision `delta`/`drop` (not `vertex_deltas`) |
| Duplicate (Ctrl+D) / Delete (Del) / Restore / multi-select move / Delete all | `ops` duplicate/delete | **PROVEN**: `dup_own_plain_b011` (second priest), `del_45244`, `mask_45164` (lone record); 68/120-byte placements and moving between containers NOT VERIFIED; "Duplicate keeps 0x200 actors visible (0x300)" not tested as a whole today |
| Add menu: Character, Treasure chest, Pot, Barrel, Sparkly spot, Tockle spot, Bookshelf, Dresser, Drawer, Sign | `ops import` | **PROVEN** for chest (`--open-chest`), pot, NPC, sparkly spot (3D), Tockle spot visible (`add_yes_68703`); the remaining prop donors (Barrel, Bookshelf, Dresser, Drawer, Sign) share the same import path, not individually shot |
| Add menu: Door, Double door, Gate | `ops import` | **PROVEN (today)**: visible (`add_yes_68030`, `add_yes_68143`, `add_yes_68255`) |
| Add menu: Trigger, Symbol, Monster spawn point | `ops import` | Load cleanly today (`add_yes_68367/68478/68590`), **no visible effect** — data-only records |
| Gimmick Loot / Contents (fixed_drop_param, glitter_drop_param, new chest row) | `editor_projects/loot_tables.json`, `editor_add_chest` | **PROVEN** (`docs/reference/GIMMICK_DECOMP.md`, `new_chests_ext_luma_43416/43774`, `new_row_probe`); Rust `replace_map` applies these two tables |
| Encounters (slots, + Add monster, Make unique) | `editor_projects/encounter_tables.json` → `encount_table.bxon` | Rust `replace_map` applies it; **NOT VERIFIED** in game (its own warning says "not emulator-tested") |
| Collision ▸ Shapes: move / delete / restore shape | collision `delta` / `drop` | **PROVEN** (`ch_movewall_*`, `ch_drop7_60210`, `ch_drop3_60259`) |
| Collision ▸ Shapes: + Box / + Floor / + Wall / + Ramp, duplicate added shape | `collision_meshes` | **PROVEN through the editor's Rust save** (`rs_box_73665`) |
| Collision ▸ Shapes: drag vertex / + Vertex / Delete vertex / Reset vertices | `vertex_deltas` | **PROVEN through the editor's Rust save** (`rs_vertex_75875`) |
| Collision ▸ From OBJ (Generate / Append / Reset, stage) | `tools.collision_gen` (Rust) | Python tool: hero kept inside the generated room: `docs/reference/COLLISION.md` (`cc_cmp2.png`); **Rust port PROVEN** (`rs_collgen_74201`; differs from the stale Python on purpose, §0) |
| Collision ▸ Check ▸ Run walkability check | in-process flood fill | UI-ONLY |
| 3D Map: Import OBJ (Replace / Append), Reset to retail, Textures ▸ Replace PNG | `tools.level_model`, `asset_replace model-texture` | **PROVEN** via the tools (`docs/reference/MODEL_IMPORT.md`: `take_94529…95017`); Rust ports parity-checked (`parity_model_tools.py`) |
| Lighting: light edits, Reset, day cycle | `lights`, `day_cycle.json` | **PROVEN through the editor's Rust save** (lights `rs_light_73361`, day cycle `rs_day_73870`) |
| Lighting: "Use 24h" / "Use Fixed" | in-process `tools.level_settings set --map-type` | fixed (§0) |
| Materials & UVs | `materials` | **PROVEN through the editor's Rust save** (`rs_material_73561`) |
| Level details: name, type, character region, script & music area | `tools.level_settings set` (Rust) | Same-length map name **PROVEN** (earlier pass); appended longer name NOT RUN |
| Details: "Make 3D background unique" | `tools.level_settings isolate-bg` | NOT VERIFIED in game |
| Map picture: Draw from level / Use picture / Reset / framing | `tools.level_map_image` → `ui/map/<level>.arc` | **PROVEN** via the Python tool (`ev_church3_96930`, `bg2d_map_2953`); **Rust port used by the editor differs from Python today** (extra fields, generated arc/pack differences, §2) — not in-game checked |
| Music: day/night/story entries | `tools.level_music music-set` | **PROVEN** (`docs/agents/EDITOR_LEVEL_EVENTS_PLAN.md` §Status: 0x30 resolved in the church, town unchanged) |
| Battle place (random encounters), boss battle rows (stage/bgm/monsters) | `level_music set-stage` / `scenario-set` | **PROVEN** (`fs_changed_98397`, `bs_boss_98275`); scenario BGM byte not measured |
| Events window: templates, create boss fight, duplicate/delete events, triggers, steps (cutscene, SE, shake, flash, battle, warp, if, ...), rules ("appears only while", "works only while"), flags | `level_events build` (Rust) | **PROVEN**: `ev_church_96520`, `ev_church3_96930`, `ev_church4_97013`, `ev2d_enter_1474`, `ev2d_talk_1596`, `ev2d_talk_rs_49873` (Rust builder), `bs_boss_98275`, exit/character rules (`docs/agents/EDITOR_LEVEL_EVENTS_PLAN.md`); custom cameras not possible |
| Level ▸ New level from this one | `table_extend::editor_add_map` | Tool equivalent **PROVEN** (`new_id_63196`, `new_id_66043`: new map id 1454 loads); saving/world map inside a new map NOT TESTED; `parity_table_extend_editor.py` |
| Level ▸ Clone level into slot (+ optional .bch, demo room) | `tools.new_map`, `custom_room` | Clone **PROVEN** (`take_45539`: church exit loads the cloned house), demo room proven via `custom_room` probes (`cr_23952`, `cr_24056`); the Studio "Build demo room into mod/" button itself not clicked |
| Save draft / Export BXON / Undo / History / revert | drafts / in-memory | UI-ONLY |

### Level Editor — 2D mode
| Action | Backend / project key | Status / evidence |
|---|---|---|
| Move / duplicate / delete 2D objects, entity picker, exit destination, loot for 2D gimmicks | `level2d.edits` / `ops` | **PROVEN**: `m2d_move_priest`, `m2d_dup_delete`, `m2d_lone_delete`; 2D sparkly-spot record (`+0x168`) NOT TESTED (no 2D save outdoors) |
| 2D Add menu (objects / Light & effects) | `import` ops | Effects/sheet records proven via tools (`depth2d_*`, `fxblend_*`, `m2d_desk_pivot`); 2D gimmick import not in-game tested |
| Tiles: brush / rectangle / fill / eraser / pick / select-move, rotate/mirror/flip, new chips | `level2d.tiles`, `new_chips` | **PROVEN**: `e2d_edit_41502` etc. (new chip + existing chip drawn, walk test) |
| Tiles: "Add tiles" (PNG / tiles of another map) | `level2d.sheet_tiles` | **PROVEN** (`gap_sheet_67726`; Rust save `rs_anim2d_74544`) |
| Tiles: Animated tile ▸ Make / No animation | `level2d.new_anims` | **PROVEN through the editor's Rust save** (`rs_anim2d_74544`) |
| Collision: paint Blocked/Walkable/flags | `level2d.cells` | **PROVEN**: blocked row stops the hero (`edit2d_probe edit`) |
| Collision: traversal tools (ladder/rope/stairs/drop ledge), Connect to floors, Elevation | `level2d.grid_edits`, `new_grids` | fixed (§0); the rebuilt grid table loads and the hero walks (`rs_grids_76082`); what a new traversal grid does is not demonstrated; flags 2..128 / zone byte not decoded |
| Light & effects: effect inspector (kind/sheet/time/level), custom sheet | `level2d.effect_sheets` | **PROVEN through the editor's Rust save**, incl. "Make sheet from picture" (`rs_effect_75977`) |

---

## 5. Core proof suite re-run (today): blocked by the active `en` game version (fixed — see §0)

The project is currently switched to the English game version (`python -m tools.game_version status` → `en`; every
screenshot today shows English text). The core proof suite (`tests/emu/run_cases.py` + `drive.py` + `fixtures.py`)
was written when `original` (retail JP) was active and does not follow the version switch:

* `fixtures.test_code()` always patches `original/exefs/code.decompressed.bin` (retail JP code) with the input hook +
  text logger, while the data staged by the tools is the active `en` data. English data on the retail executable
  breaks text layout (the comment in `tests/emu/runner.py::build_test_code` says exactly this). Result today:
  `text` ended with `unmapped Read32 @ 0x000000C0 at PC 0x0055E790` (heap allocator loop) and FAIL; `table` got
  `price_live` (the edited price 1234567 was live in the UI heap) but also recorded `unmapped Read32 … PC 0x0055E968`
  and no shop list, FAIL; `script_src` PASSED (screenshot diff check, no text log needed); the run was stopped during
  `script_asm` to free the emulator.
* `tools/emu/textlog.py` cannot be installed on the `en` executable at all: `ValueError: code cave at 0x724c00 is not
  free` (the translation patch occupies the cave). `R.build_test_code(textlog=True)` swallows that error and runs
  without a text logger — true for all probes since the switch to `en` (0-byte `events.jsonl`), which is why today's
  checks use live-UI-heap scans and screenshots.
* `tests/emu/runner.py::build_test_code` already picks the active version's code; `fixtures.test_code()` does not.

So the proof-suite cases are documented as passing on `original` (`docs/reference/EXPORT_DETAILS.md` §8, `out/emu/x3/<case>` from
2026-10-26) and were not re-validated under `en` in this pass. Either switch to `original` for a suite run
(`python -m tools.game_version use original`, ~40 s, then `use en` back) or teach `fixtures.test_code()` the same
active-version lookup and use RAM scans where the text log used to be. `script_src` passed today under `en`.

Side effect of the stopped run: `out/emu/x3/{text,table,script_asm}/run/` now holds partial attempts from today
(earlier Oct 26 evidence was overwritten); the four `docs/images/emu` screenshots the run had rewritten for
`text`/`table` were restored from the backup copy, `docs/images/emu/script_source_*.png` are today's passing `en`
screenshots. The Oct 26 results remain described in `docs/reference/EXPORT_DETAILS.md` §8.

---

## 6. Not verified in game in this pass (honest list)

* Quests, Recipes, Titles save paths (no emulator probe exists yet; the save code is the Rust table writer).
* Monster stat/AI/skill edits; monster model import and character import (parity differences noted in §2).
* Item icon import, weapon model rebuild from OBJ/sprite.
* Texture panel replace, model geometry/texture replace through the panel's Rust path (tools are proven; panel is parity-checked).
* Encounters editor (`encounter_tables.json`); longer appended map name (EV1); `isolate-bg`; scenario BGM byte.
* New-level creation and 2D/3D Add flows from the editor UI (tools/CLI proofs exist).
* Import via clone/add of Barrel, Bookshelf, Dresser, Drawer, Sign; 68/120-byte placement duplicates.
* Install into AzaharPlus, Test Shortcuts build, Copy to SD.
* What a new 2D traversal grid (ladder / rope / stairs / drop ledge) does in game; the rebuilt table only loads cleanly so far.
* Everything UI-only (previews, undo/redo, docks, palettes, search, etc.) — covered by `cargo test` / real-app
  clicks, not by Azahar.

## 7. Tools / setup that would make further verification easier

* **Done here:** headless emulator (invisible desktop) for both harnesses; single command per gap probe
  (`python -m tools.emu.editor_gaps_probe …`).
* **Configurable RPC port** in Azahar (currently hard-coded 45987 → one instance at a time). With a port flag,
  several emulator instances with separate data roots could run probes in parallel.
* **Emulator save states** (not just game saves) for test scenes would skip the ~15–60 s title/load per probe; the
  docs reject them today because they carry the old code/heap — a test-only "hot start" would still pay off for the
  dozens of probes per pass.
* **Audio capture**: `output_type=1` means no audio; verifying music/SFX needs an audio dump or a RAM BGM-id read.
* **Driving the egui app itself** (button clicks) is the weak spot: `tools/studio_shot.ps1` uses screen coordinates +
  SendKeys. An in-app test mode (env-selected section/page/selection + scripted action, like `DQXI_START_SECTION`
  but for actions) or an accessibility/UI-automation MCP would let a pass click the real Save/Apply buttons and
  compare `mod/` before/after instead of trusting the code audit.
* **Keep the Rust ports honest**: make `parity_levels.py::synthetic_project` emit every key that `write_project`
  writes (`lights`, `materials`, `collision_meshes`, `vertex_deltas`, `level2d.{grid_edits,new_grids,new_anims,
  sheet_tiles,effect_sheets}`, `day_cycle.json`) and add the parity scripts to `run_all`/CI, so a Rust port can no
  longer silently drop what the editor writes. (Optionally make `asset_replace --family map` refuse/fall back to
  Python when a project uses a key it does not implement, instead of reporting `ok: true`.)
* **Done (§0):** proof suite under a switched game version, and the pane-text logger on the `en` executable.
* Existing helpers worth reusing: `tools/emu/level_probe.py` (`build_mod_members`, `run_probe`, `_skip_to_title`,
  `_load_field_fast`), `tests/emu/runner.py` (`R.Run`, `build_test_code`), `tools/emu/stage_probe.py` (`fast_run`,
  `screen_state`), `pica_vertices.py`, `curve_count_probe.py`, and the new `tools/emu/editor_gaps_probe.py`.
