# Field encounters: which monsters a level spawns

Traced through the game code on 2026-11-22. The decoded data matches in every 3D level, but **no emulator test has been run yet**. Tools:
`tools/map_tool.py` (record kinds), `tools/encounters.py` (`game_assets/maps/encounters.json`), Level Editor module
`viewer_rs/src/ui/panels/encounters_ui.rs`.

## Code chain

| Address | What it does |
|---|---|
| 0x6DA334 | Data-manager loader: opens `encount_table.bxon` and stores its handle at data manager **+0x314**. |
| 0x2D71AC | `find_encounter(dm, id)`: binary search over the 96-byte rows by the **u32 at row +0x5C**. |
| 0x19C7A0 | Builds one encounter set: `set+4 = find(idA)`, `set+8 = find(idB)`. |
| 0x4FBE14 / 0x4FBE94 | Build a zone's sets from a record `{u32 A, u32 B, u8 mask, ...}` (mask stored at set +0xC). |
| 0x62FA90 | For a spawn entry, loops over its 3 sets, keeps the first whose mask shares a bit with the spawn context byte, and returns a row via 0x62AA7C. |
| 0x62AA7C | `return flag == 1 ? set->B : set->A`. The flag is set at 0x1D196C to `0x2F265C(0x640C64(...)) == 2`, i.e. **time-of-day phase 3 (night)**: B is the night group. Code-traced, not emulator-tested. |
| 0x62D814 | Picks a roaming monster from a row: a weighted random choice over 6 slots of 10 bytes, with weight at +8. A slot counts only if its monster != 0xFFFF, 0 < +2 <= +3, and one of +4..+7 is non-zero. |
| 0x1D1FC4 | Roaming-monster spawner: picks a spawn entry (0x62DA68), gets the row (0x62FA90), picks a slot (0x62D814), then spawns the actor (0x1D52B0 -> 0x17A8AC). `0x17A8AC` stores the encounter row pointer at actor `+0x2B0` and the chosen slot pointer at `+0x2AC`. |
| 0x39D1BC / 0x39CD34 | **3D battle formation builder**: sets Group 1 to the touched roaming slot's monster (`rand(min..=max)`), checks Rarefied (`0x2EC0BC`), Metal party (`0x2EC344`, `fieldcmn/metal_party_param.bxon`), and Special party (`0x2EBF4C`, `fieldcmn/sp_party_param.bxon`). Otherwise rolls total enemy groups `1..=4` by weight (`0x5F9650`) over the slot's 4 bytes `+4..+7` (forced to 1 if `line->f_5a != 0`). `0x39CD34` fills Groups 2..N first with up to 3 nearby roaming monsters on the field (`|ΔY| <= 3.0`, horizontal `ΔX² + ΔZ² <= 25.0`, i.e. 5 m, closest-first, pulling each one's own `+0x2AC` slot), then `0x39D074` rolls any remaining groups with replacement by weight (`0x5F9650`) from the 5 backup companion slots at `row +0x3C..+0x59`. |
| 0x39CBBC / 0x39C954 | **2D battle formation builder**: sets Group 1 and checks Rarefied / Metal / Special party the same way, rolls total groups `1..=4` over `+4..+7`, and fills Groups 2..N directly from the 5 backup companion slots at `row +0x3C..+0x59`. |
| 0x2EC260 / 0x6543CC | Post-processing: `0x2EC260` applies quest monster conversions (`0x63FB18`) across the 4 groups, and `0x6543CC` (`Battle_ClampEnemyGroupCounts`) clamps each group's size to 4, 2, or 1 based on the monster's `enemy_base` category (`+0x9E`: 0/1 -> 4, 2 -> 2, 3/4 -> 1). |

## encount_table row (96 bytes, `gamecmn/encount_table.bxon`, 3,545 rows from +0x2C)

* `+0x00..+0x3B`: six main/roaming slots of 10 bytes: `u16` monster (an `enemy_base` row, `0xFFFF` = empty), `u8` min and `u8` max (Group 1 battle count `rand(min..=max)`), four `u8` weights (`+4..+7`) for rolling total enemy groups in battle (`1`, `2`, `3`, or `4` groups), `u8` field spawn weight (`+8`), and a `0x40` filler byte (`+9`).
* `+0x3C..+0x59`: five 6-byte **backup companion slots**: `u16` monster (`0xFFFF` = empty), `u8` min and `u8` max (group count `rand(min..=max)`, defaults to 1 if `min > max`), `u8` weighted pick weight (`+4`), and a `0x40` filler byte (`+5`). Used by `0x39D074` (3D) and `0x39C954` (2D) when a battle rolls 2–4 groups and fewer than `N - 1` nearby roaming monsters join.
* `+0x5C`: **u32 encounter id**. Rows are sorted by it. The ids are decimal-structured: 10..85, then 20000100 .. 53099150.
  Earlier searches compared only the low u16, which is why they never found the link.

The schema in `tools/table_schemas.json` now uses this layout. The old one had eleven slots with wrong offsets after slot 6.

## Level records that name encounter groups (`level3d.bxon`, layer container of 1,092 bytes)

All three record kinds start with three lists `(u32 count, u32 self-relative pointer)` at +0x00 / +0x08 / +0x10. Each list holds
12-byte entries `{u32 encounter A, u32 encounter B, u32 word}`, where the low byte of the word is the condition mask (1, 2 or 7).
The ids in list 1 / 2 / 3 start with x0 / x1 / x2 (30..., 31..., 32...), so the lists are read as the **three story phases**. That reading is unproven.
0xFFFFFFFF means "no group". All 2,609 records in the 3D levels pass the check that every id is a real row.

| Container field | Size | Editor kind | Position | Size | Key |
|---|---|---|---|---|---|
| +0x00 | 88 B | Monster zone | +0x18 (centre) | +0x24 | +0x54 |
| +0x08 | 136 B | Monster spawn point | +0x30 | none | +0x84 |
| +0x18 | 60 B | Encounter area | +0x18 (centre) | +0x24 | +0x38 |

* **Monster zone**: a box. Its floats at +0x30..+0x44 (1, 2, 20, 15, 2, 10 in `d001_001a`) are spawn parameters that are not decoded yet.
  The spawn code reads this record's +0x30, +0x48, +0x4A, +0x4B and +0x54 (the key), which matches the 88-byte layout.
* **Monster spawn point**: a point, with more floats after the position (counts and radii, not decoded). Many have A = none
  and only B set, which fits a group that appears only in one context, possibly night.
* **Encounter area**: a large box (300 to 400 units, often covering the whole level). Most of its ids are 5xxxxxxx. Its role is not
  traced; it may be random battles in the 2D mode.
* The key's top byte is the level group id, as with actors (`SetLevelGroupEnable`).

The 104-byte `+0x218` records that the editor shows as "Symbols" do **not** reference encount_table. The old guess that they
are the roaming monsters is unproven and probably wrong.

## Editing

In the Level Editor, the Inspector of a monster zone, spawn point or encounter area has a **Monsters** section with tabs Act 1 / 2 / 3
(the three lists, inferred). It shows a Day card (A) and a Night card (B) per entry, and "Variant n" when a part has several entries
selected by condition bits. Each card lists the group's main roaming slots with a 2D sprite preview (clicking opens a Monster Info modal
with stats, drops, resistances, skills, and a link to the Monsters editor), searchable monster picker, min–max count, spawn chance, and
an editable **1–4 battle group count** popover (replacing the old "state n" label), plus a collapsible **Backup companions (0–5)** section
for the `+0x3C..+0x59` slots.
"Use another group" swaps the group, "same as day" reuses the day group at night, "Only here" copies a shared group into
one of the 117 free groups (no game file references them) so the edit affects only this spot, and "+ Add monsters here" fills an empty slot.

Group edits are shared across levels. They are saved immediately to `editor_projects/encounter_tables.json` (both legacy main-slot arrays
and `{slots, companions}` objects are supported), and Save to mod writes them into `gamecmn/encount_table.bxon`
(`tools/encounters.py apply_overrides`, staged by `tools/asset_replace.py` on top of any Tables-panel save of the same table).

Level groups: in `f004_001a` the zones and spawn points sit in two layer containers with level groups 5 and 6, which the area
script does not toggle. Which layer is live when is open, and it may explain zones that look unreachable. Box size may be a
full or a half extent (the viewport draws it as full).

## Open

* Emulator proof: set a zone's groups in a reachable dungeon to a distinctive group and check which monster appears.
* The meaning of the record-level mask bits, and whether box size = full or half extent.
* The spawn-parameter floats, and what the encounter areas drive.

## Roaming symbols: movement, walk paths and despawning (code-traced 2026-11-23; the path fix is emulator-tested)

Traced because a generated dungeon's symbols stood still and vanished after a few seconds, replaced by new ones.

**Symbol states** (registered in the symbol actor's init, 0x177A40..0x17A5AC; names from the binary): 0 idle, 1 `appear`,
2 `disappear`, 3 move (`moveWa`nder by default, `moveSt`ay when spawn-record `+0x70` bit 0, `movePa`th when the record has a walk
path), 4 `notice`, 8 `lost`, 9 `backWa`lk / `backSt` (go back to the spawn point).

**Spawn point record (136 B) fields now read in code:**

| Offset | Meaning | Code |
|---|---|---|
| +0x18 / +0x1C | walk path list: `u32 count` (0 or 1), self-relative `i32` pointer to a path header | 0x62B71C / 0x62B7F8 / 0x62B830 / 0x62B8A4 |
| path header | `u32 point count`, `i32` pointer (relative to header +4) to 12-byte points (x, y, z), `u8 mode` at +8 (0 = follow the path, attaches `movePa`), `u8` at +9 (1 = stop after the last point, else wrap around), then `00 40` and a float -0.1 in every retail path | |
| +0x30 | position | |
| +0x48 | wander radius: spawn scatter `rand(min, +0x48)` around the point (0x1D2F64) and the random wander target `rand(1.0, +0x48)` (0x17A360 -> 0x1D233C); also the "still near home" test after `lost` uses `+0x48 - 1.0` | 0x1D2F64, 0x17A4BC, 0x1776B8 |
| +0x4C | activation distance: the point only spawns while the hero is within it (20 / 25 / 40 in retail) | 0x62D49C |
| +0x50 | copied to the symbol (spawn descriptor +0x50) | 0x1D462C |
| +0x54 | extra leash: a moving symbol whose next step leaves `+0x48 + +0x54 (+ margin)` of its spawn point is turned back | 0x62DBF0 via 0x5E7E58 |
| +0x70 | u16 flags copied to the symbol (+0x2AA): bit 0 = stay instead of wander, bit 1 = after `lost` outside home just idle instead of walking back. Path spawns all use 0x8 | 0x17A8AC, 0x1776CC |
| +0x7B, +0x7E, +0x7F, +0x80, +0x84 | spawn flags / group / key (+0x84) | 0x1D462C |

**Stuck timer -> disappear:** every move state (wander, path) runs 0x177784: while the symbol tries to move but its position
changes by less than 0.1, a timer runs; at 5.0 s the symbol goes to state 2 (`disappear`), and the spawner fills the free slot with
a new symbol. The wander target picker (0x1D233C) does **not** test collision (0x62D6D8 only tests other spawn areas, 0x62DCB4 the
spacing to other symbols), so a target behind a wall makes the symbol walk into the wall until the timer fires.

**Walk paths ignore the leash:** the leash test (0x5E7E58) and the "back home" logic only run while the symbol has no path index
(`actor +0x2A4 < 0`). 38 retail spawn points have a path (d010_001a, d010_002a, d016_*, d021_*): 2 points (back and forth over
5-10 units) or 4 points (a loop), all with mode 0, flag byte 0, record +0x70 = 0x8, +0x48 4-10, +0x54 2-10.

**Why those symbols vanished:** the dungeon generator had set +0x48, +0x54 and +0x60 of every spawn point to 1.0 (to stop
them scattering into the rock). That makes the wander target always exactly 1 unit from the spawn point, the leash 2 units, and
the "near home" test radius 0, so a symbol barely moves, is turned back almost at once, and with any blocked step the 5 s stuck
timer sends it to `disappear`. Retail narrow dungeons solve this with walk paths along the corridor. Fix: give each spawn point a
2-point path along its corridor (import the spawn points from `d010_001a`, which carry a 2-point path, and overwrite the points in
place: no new bytes), set +0x70 = 0x8 and use retail radii (+0x48 about 3, +0x54 about 5) or rely on the path.

**Done (2026-11-23):** the generator imports its spawn points from `d010_001a` 0x26F0 and writes a fixed spawn position (the
spot) and a 2-point path a few units either way along the corridor. The first emulator run was misread (the symbols were
respawning); the remaining cause was the monster's field model (a field model without a working walk clip stands still).
After that fix (emulator carr1) a symbol patrols its path.

**Editor:** `tools/map_tool.py` exports the path as f32 props `walk N x/y/z`, the fixed position as `spawn at x/y/z`, the mode
byte as `walk mode`, and a never-written `anchor x/y/z` (the position at export). The Level editor hides these from Properties,
draws each path in the spawn markers' colour (bright, numbered, with direction arrows when its spawn is selected; dim otherwise)
with a dashed tie from the spawn marker through the fixed spawn ring to point 1, and shows a compact "Walk path" grid in the
Inspector. Moving a spawn point moves its path (shift by position - anchor). The wander ring is only drawn for points without a path.

Spawn point key: the low u16 of spawn record +0x84 must be unique per spawn point in a level. Copies of one donor record
that kept the same key left symbols bound to no record or path; they spawned and despawned in a loop (2026-11-23, fixed by
giving copy k the key base + 0x10 * k).

## Monsters with 1 or 2 HP freeze fights

A monster starts a fight with `HP * random(80..100) / 100`, rounded down, at least 1 (0x001CA91C; the HP is u16 +230 of
`gamecmn/enemy_battle`). When the hero strikes it on the map first, it takes a small hit as the fight opens. With 1 HP that hit
kills it, but nothing plays its defeat: it stays standing, cannot be chosen, and after the others are defeated the fight
never ends. Seen in the emulator with the unchanged game and only the HP edited: the unit's HP (+0x34) is 0 while it stands.

| HP in the table | starts with | after the opening hit |
|---|---|---|
| 1 | 1 | dead: freeze |
| 2 | 1 (20 of 21 times) | dead: freeze |
| 3 | 2 or 3 | 1 or more, no freeze in 4 fights |
| 12 | 9 to 12 | loses 1 or 2 |
| 1000 | 800 to 1000 | loses 8 to 13 |

The game's lowest is 4. The Monsters page warns below 3.
