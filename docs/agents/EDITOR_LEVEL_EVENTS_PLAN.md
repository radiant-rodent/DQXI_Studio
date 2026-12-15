# Level map, music, battle stage, cutscenes, triggers and conditions in the editor (2026-11-26)

Seven editor features, each a flow in DQXI Studio (`viewer_rs`) with a built-in tool behind it, like `dqxi tool level_settings`
and `tools/event_actions.py`.

Ground rules are the ones in `docs/agents/EDITOR_HANDOFF_2026-11-23.md`: one fast measured emulator proof per flow, never touch the
user's `mod/` or AzaharPlus folder in tests (`build/test_mod`), readable names first and ids in tooltips only.

## Overview

| # | Feature | Data |
|---|---|---|
| EV1 | Map name | `ui/common_{2d,2way,3d}.pack` `ui_map_param.bxon` |
| EV2 | Change the map picture | `ui/map/<level>.arc`: `timg/<level>*.bflim` + `blyt/<level>.bflyt` |
| EV3 | One-click map from level data | collision `_chit.rcb` floors + exits |
| EV4 | Level music, battle stage, battle music | `level_BGM_*`; `field_material` row via rcb attribute; `scenario_battle` +0x26 / +0x33 |
| EV5 | Cutscenes (SE, effects, camera) | area script `.nut` |
| EV6 | Triggers / events without code | `TrgRCommand` (talk), `TrgMapJumpEvent` (step-on exit), `OnBattleEnd` |
| EV7 | Conditional properties | global game flag + `ActorSetVisible/Collide/WarpToMapJumpLocatorID` |

EV5–EV7 share one backend (the "event builder", below).

## Status

| Item | Tool / UI | Emulator |
|---|---|---|
| EV1 map name | Level card heading | the append write of a longer name is not run in the emulator yet |
| EV2 map picture | `tools/level_map_image.py` get / set / reset; Level card "Map" (thumbnail, Use a picture, Retail map, Show on the floor) | **proven** via EV3 (same write path) |
| EV3 one-click map | `level_map_image.py generate`: floors from `_chit` (height tones), wall footprints as ink, exits as plain green bars like retail (8 x 3 px, along the trigger box's longer side, upright for side-wall doors, turned by the box yaw), **never chests**; "Draw from the level" | **proven**: Heliodor (`b002_001a`) generated map shows on the bottom screen, the game's shop / church icons sit on the right buildings (`out/emu/probe/ev_church3_*`) |
| EV4 battle stage | `tools/level_music.py set-stage`: copies the level's ground rows into field_material rows no retail collision uses, sets the stage, rewrites the triangle attributes (generated `_chit`; fields without `_yhit` handled); Level card "Battles" | **proven**: Heliodor field `f001_003a` set to the Sniflheim stage (`t010_001a`): a random Cruelcumber was fought in snow (`out/emu/probe/fs_changed_*`) |
| EV4 boss battle stage + music | `level_music.py scenario-get/-set` (+0x26, +0x33); the event editor's battle step | stage **proven**: scenario row 304 set to `t010_001a`, started by a talk event in the church -> Slime fought in snow (`out/emu/probe/bs_boss_*`); music byte not measured |
| EV4 BGM names | `bgm-list`: sound_bgm row -> bcsar sound id -> stream file (`BGM_B03` = id 48), named by the places that play it | n/a |
| EV4 level music | `level_music.py music-get/-set`; Level card "Music" (day / night, story entries, "also plays in"). Map -> `level_map` +5 area -> `level_BGM_group_ref[map]` = list -> `level_BGM_param[area][list]` entries (chapter, stage, day, night, 2 flags); first = default | **proven** (church list set to 0x30: resolved BGM byte work+8 -> +0x94 -> +4 = 0x30 in the church, town unchanged). `gameBGM` edits do nothing |
| Event builder | `tools/level_events.py` (JSON -> `LE_*` functions + one call at the start of OnBeginScene / OnBattleEnd / TrgRCommand / TrgMapJumpEvent, all levels of the area merged; area = level_map byte +5) | compiles for b001 b002 b011 d001 d020 f001 |
| EV5 cutscene steps | step editor (say, ask, sound, music, stop music, shake, flash, fades, wait, zoom, screen effect, turn, show / hide, flag, item, battle, warp, if, script line) | "enter" event with screen effect + shake **proven** (church sepia); "enter" events start with a fade-in (without it the screen stays black) |
| EV5 custom cameras | — | not possible yet: `CameraChange("LOCATION@cam01_1")` looks the name up by hash (`Camera_FindMotionByName` compares a u32 at record +0x2C; record +0x10 / +0x1C look like eye / target). No name is stored as text, and crc32 / fnv1(a) / djb2 / sdbm / x31 of the names are not in the level files. Next: the real hash from the `Str_HashName` disassembly, then the record table |
| EV6 triggers | talk, walk into an exit (the exit becomes a trigger), level loads; inspector of a character and of an exit | talk trigger and battle step **proven** (talking to the priest ran the authored steps, `out/emu/probe/ev_church4_*`) |
| Free flags | `tools/free_flags.py` -> `game_assets/maps/free_flags.json` (80 ids up to 656 no script names; flags are a byte array in game work) | n/a |
| EV7 conditions | character "appears only while", exit "works only while" | character rule **proven** (priest hidden); exit rule **proven** (the hero walks into the church door and stays; the same walk left the church without the rule) |

Bug found and fixed on the way: `tools/sarc_tool.build_sarc` packed members on 4-byte boundaries; the console reads a BFLIM
in place, and a texture moved off its 128-byte boundary shows every ETC1 block's halves swapped (layout right, colours
garbage). Members now keep their retail alignment (all 60 sampled retail map arcs rebuild byte-identical). Arcs built with
the old code need to be rebuilt.

## EV2. The map picture

Each level's bottom-screen map is `ui/map/<level>.arc` (SARC) holding a BFLIM picture and a BFLYT layout. The picture is
placed by the layout's `pic1` pane (translate, size, UV), and world to map is `lx = wx * scale`, `ly = -wz * scale` (traced
in `Ui_MapIcon_UpdateActorScreenPosition` 0x291818). `Bounding_00` limits scrolling. `mask_1` is the fog-of-war pane read by
`DungeonMap` 0x452680; renaming it shows the whole map at once. Levels with several floors (`mask_0..4`, `area01..`): only
the first floor is handled.

## EV3. Map from level data

Collision is the source: `_chit.rcb` floor triangles are exactly where the hero can walk (`docs/reference/COLLISION.md`).
`tools/level_map_image.py generate <level>`: load the hero collision (generated if present, else retail), keep floor
triangles, take the scale from the retail map, rasterise floors top-down split into height bands (one tone per band), wall
footprints as ink lines, exits as green bars, parchment from `dungeon_background-0.bflim`, then write through the EV2 path.

## EV4. Music and battle stage

- **Battle stage for random encounters**: hero collision triangles carry an attribute = `gamecmn/field_material` row; the row
  points at a battle background level (e.g. row 689 -> `t031_003a`). A level's battle terrain = the attribute on its `_chit`
  floors + the background that row names. Battle backgrounds are levels (`t0xx_*`).
- **Boss / scripted battles**: `gamecmn/scenario_battle` 64-byte row: `+0x26` battle background level id, `+0x33` BGM id.
- **Field music**: `level_BGM_param` as in the status table. Still unknown: random-encounter battle music.

## Shared backend: the event builder

The area script is shared by every level of the same area (`syscmn/level_map` byte +5), every hook has to check
`GetLevelMapID()`, and users should not need the script API. So:

- **A level event file** `editor_projects/events/<level>.json` (format in the `tools/level_events.py` docstring).
- **Compiler** `tools/level_events.py build <level>`: turns the JSON into Squirrel and puts one call at the start of
  `OnBeginScene`, `OnBattleEnd`, `TrgRCommand` and `TrgMapJumpEvent`, every hook guarded by `GetLevelMapID()`. It merges all
  levels that share the area so two levels never overwrite each other, and compiles with `tools/script_build.py`.
- **Coexistence**: `event_actions.py` and the Scripts editor also write area scripts ("staged last wins"). The builder starts
  from `build/event_edits/<area>.nut` when present.

## EV5. Cutscenes

Step menu, from what retail scripts use (counts across all `.nut`): `CameraChange` 6,212, `PlaySE` 2,087, `ActorMove` 320,
`PlayBGM` 273, `CameraShake` 181, `ScreenEffectChange` 131, `CameraZoom` 55, plus `StartFadeIn/Out`, `WaitFrame`,
`ActorTurnTarget`, `IEMessageSetup` / `MessageLoop` (dialogue), `LoadScenarioBattle`, `LoadField`.

Open: named cameras (`CameraChange("SCENARIO_01@cam01", frames)`, task EV5a), actor moves to a picked point, SE names.

## EV6. Triggers

- **Talk to / examine an actor** (`TrgRCommand` type 10, `GetActorRegionCharacterID`).
- **Step on an area**: an exit record intercepted in `TrgMapJumpEvent` (`CatchEvent()` stops the jump). An invisible trigger
  area is an exit with a locator no other exit uses.
- **Enter the level** (`OnBeginScene`), **battle won / lost** (`OnBattleEnd` + `GetScenarioBattleID`). Open: open a chest.

## EV7. Conditional properties

"Appears only while" compiles to `OnBeginScene` code that hides the actor (warp to a far locator, `ActorSetVisible/Collide/
Shadow false`), so the rule holds every time the level loads. Exits: "works only while" catches the jump in
`TrgMapJumpEvent`. Open (EV7a): switching an exit or monster symbols with `SetLevelGroupEnable` when they sit in their own
level group.

Task files: `orchestration/tasks/EV*.md`.

## UI

- With nothing selected, the inspector shows the **Level card** (`viewer_rs/src/ui/panels/level_card.rs`): the level name as a heading, then the Map, Music, Battles, Events and Details lines. Each line opens in place.
- Level changes are drafts, marked by a dot on the line and on the toolbar. **Save to mod** (`EditorPanel::save_to_mod` → `level_card::flush`) writes them in this order, one tool at a time:
  1. settings
  2. map
  3. music
  4. battle place
  5. scenario rows
  6. events
  7. the level file
- **Discard** goes back to what the mod has.
- **Event editor window** (`level_events::window`):
  - Tabs: Events, Rules, Flags.
  - Templates: Boss fight, Talk to a character, Cutscene when arriving, Trigger area, Empty event.
  - Events are edited as When / Only if / Then. Steps show as sentence cards, added from a grouped step menu.
- **Flags** have names stored in `editor_projects/flags.json`. "New flag" picks an id that no retail script and no level event uses.
- **Events autosave** to `editor_projects/events/<level>.json`. `<level>.built.json` records what is in the mod.
- **Music:** `bgm-list` names each track by the places that play it, with a play button. The battle step sets its battle row's place and music.
- **Viewport badges:** "!" = event, eye = shown only sometimes, padlock = exit works only sometimes.
