# New ids without taking over existing ones (2026-11-23)

So far every new level, monster, item and character took over an existing or unused row or file,
because (a) the tables have fixed row counts and (b) LayeredFS was thought unable to add files.
Both limits can be lifted with a small code patch and grown tables. **Proven in the emulator for map ids (levels),
item rows and monster rows** (`tools/table_extend.py`; probes `tools/emu/new_id_probe.py`, `tools/emu/new_row_probe.py`).

## Why it failed before

The game loads each BXON table into memory as a file, so a bigger table fits. Memory is not the problem.
The problem is that `code.bin` hard-codes the retail row count in two kinds of places:

* **Attach checks:** when a table is loaded, its header count (`+0x20`) must equal a constant, or the table is
  silently dropped (for `level_map` that later crashes: `UnmappedAccess Read8 @ 0x1A`, PC 0x640C28).
* **Bound checks:** `id < constant` before a row is read (script natives such as `LoadField`, `TrgMapJump`,
  the row accessors, UI code).

The row accessors also check the loaded table's own count (`table+0x60`). Raising the constants to the new row
count is therefore enough, as long as **every** table with one row per id grows by the same number of rows.

Item growth (`orchestration/done/X6_item_table_growth.md`) failed for the same reason. Items also have a
2,880-bit ownership mask in the save, which is the hard part there.

## Map ids (levels): proven

| | |
|---|---|
| Tables with one row per map (1,454 rows) | `syscmn/level_map`, `fieldcmn/field_level_param`, `fieldcmn/jack_map_convert`, `gamecmn/gameBGM`, `gamecmn/level_BGM_group_ref`, `ui/common_{2d,2way,3d}/ui_map_pack` and `ui_map_param` (11) |
| Code sites (same in retail and English patch) | 27: 8 attach checks (`sub #0x500; subs #0xAE` pairs and one pool word), 19 bound checks (pool words 0x5AE). Two other 0x5AE / 0x5AF loads are unrelated and stay as they are (`NOT_MAP_COUNT`). |
| Files | `level3d/<name>.pack`, `level2d/<name>.pack`, `3d/bg/<name>.pack` under a name the RomFS does not have |

Tool: `python -m tools.table_extend add-map <donor> <new name> <mod dir> --code <code.bin>`:

* appends a copy of the donor's row to all 11 tables; `level_map` gets a new name string;
* writes the three packs under the new name (background pack members renamed with FNV-1 64 hashes);
* patches the 27 code sites to the new count.

Every retail row and every pointer target is checked to be unchanged.

**Emulator proof** (`python -m tools.emu.new_id_probe`, save `user_heliodor`): map id **1454** = `x001_001a`, a clone of
the house `b002_105a` with its model stretched 1.8x in x. The Heliodor church door now leads to map 1454.
Walking out of the church loads the stretched house (`out/emu/probe/new_id_63196/act6.png`), with no crash. The
retail house (map 113) is untouched. **Control** (`--no-code`, the same data without the code patch): the game crashes
while loading the save (`out/emu/probe/new_id_nocode_63260`).

New RomFS paths: Azahar's LayeredFS (`load/mods/<title>/romfs`) **adds** files that the retail RomFS lacks (proven by
this run). The exporter's `luma` target still refuses them. On console use `--target 3ds` / `cia` (rebuilt RomFS) until
Luma's behaviour with new paths is checked.

Not tested yet: saving inside a new map (the save then stores map id 1454, so it needs the mod), the world map / map
menu inside it (its `ui_map` rows are the donor's), more than one new id, and the editor UI (the tool is command-line only).

## Item rows: proven (up to 5 new items)

| | |
|---|---|
| Tables (2,875 rows) | `syscmn/item`, `battlecmn/battle_item`, `syscmn/item_kana_order` (u16 sort list of row indices; the new index is appended) |
| Code sites | 37: 2 attach checks (`item` + `item_kana_order` share pool word 0x120778; `battle_item` is a `sub/subs` pair), 34 bound checks and loops, and the item window's "no item" value (= the count). |
| Save limit | The "owned" mask in the save (party `+0x4B30`) has 2,880 bits, so rows 2875..2879 fit. More items would need the mask moved to a bigger area, and the save has no free room for that yet. |

`python -m tools.table_extend add-item <donor row> "<name>" <mod> --code <code.bin>` copies the donor row, writes a new
UTF-16 name, gives it a fresh `id` (max + 1), adds its row to `item_kana_order` and patches the 37 sites.

**Emulator proof** (`python -m tools.emu.new_row_probe item`): item row 2875 "Proof herb" (a copy of the Medicinal herb).
A chest imported into the Heliodor church gives it (`fixed_drop_param` row 12 -> item 2875), and the game says
"You found Proof herb!" (`out/emu/probe/new_item_63931/act3.png`). There was no crash. **Control** (`--no-code`): the chest does not
open and no message appears (`new_item_nocode_64400`).

## Monster rows: proven

| | |
|---|---|
| Tables (1,043 rows) | `gamecmn/enemy_base`, `gamecmn/enemy_battle`, `fieldcmn/enemy_field`, `battlecmn/enemy_action_array`, `battlecmn/enemy_battleAction` |
| Code sites raised (6 of 22) | attach checks `0x6D9F78` (enemy_base + enemy_battle), `0x6DE750` (enemy_field), `0x6E0B5C` (battleAction + action_array); bounds `0x64F33C` (`Battle_Encounter_BuildConditions`), `0x2AB3C8` / `0x2AB474` (battle model parts) |
| Left at 1,043 | the monster book (`ui/record_3d/enemy_book` attach 0x242BCC and the book UI), the save kill-counter loops, four UI / bitmask loops, and `0x5DD318` (a gimmick id, not the count). |
| Kill counter | `0x612A94` does `count[id]++` with no bound. The `u32[1043]` array at party `+0x3AE4` ends exactly where the item mask begins, so a kill of monster 1043 would flip owned-item bits. A 5-word stub at `0x724360` (free in the retail game, the English patch and the test hook) returns early for id >= 1,043; the one battle caller `0x20B0D8` now calls the stub. |

`python -m tools.table_extend add-monster <donor row> "<name>" <mod> --code <code.bin>` copies the donor row into all five
tables with a new UTF-16 name, raises the 6 sites and installs the guard. New monsters fight, drop and give experience
like their donor, but they have **no monster-book entry and no kill count**. Those live in the save; giving them entries
would mean moving the counter array, which is the "pointer to new memory" route.

**Emulator proof** (`python -m tools.emu.new_row_probe monster --dungeon <mod> --level <level>`: a test dungeon whose
encounters were all set to row 1043 = "Proofling", a copy of monster row 467; walk north after entering): "A group of
Prooflings appears!", the party fights, then "Prooflings are defeated", experience, gold and a level-up
(`out/emu/probe/new_monster_64297`). RAM read before and after (`peeks.json`): the kill total stays 42 and the first item-mask
words are unchanged (`0x1180013, 0x40000`), so the guard worked.
**Control** (`--no-code`): the game crashes as soon as the field loads (`Read16 @ 0x22`, PC 0x62A01C;
`new_monster_nocode_64429`): the grown monster tables were rejected.

## Real 3DS / 2DS: Luma's code patching

On a console with a LayeredFS mod, Luma3DS writes into the game code *after* loading code.bin / code.ips: its RomFS
redirection payload at the end of `.text` (0x72403C-0x72423C incl. reserve), its mod path at the end of `.rodata`
(0x79AA18, 39 bytes), and a branch in fsOpenFileDirectly (0x111AA0) and fsTryOpenFile (0x504DB4). Azahar does none of
this, so a code cave there runs in the emulator and crashes a console (found in the translation project, 2026-10-28).

* `tools/luma_check.py` (port of the translation's `dq11tool/luma.py`): `python -m tools.luma_check [code.bin]`.
  `export_mod --target luma` now refuses a code.bin that fails it. Test: `python -m unittest tests.test_luma_check`.
* The new-id patches pass on the retail and the English base: the count sites are inside `.text`, the kill guard at
  0x724360 is past Luma's area, no hook word changes. `tools/check_armv6k.py`: every changed word is ARMv6K-safe.
* **Emulator proof with Luma's writes simulated** (`new_row_probe monster --luma` / `item --luma`: payload area
  filled with undefined instructions, path written): "Proofling is defeated." (the kill guard ran) with no crash
  (`out/emu/probe/new_monster_luma_65038`, act27; a later battle with two of them wiped the party, an ordinary game
  outcome), kill total still 42; "You found Proof herb!" (`new_item_luma_65131`). The fs hooks themselves cannot be
  simulated in Azahar; the check proves they are unchanged.
* New RomFS paths (new maps): Luma's redirection opens `romfs:/...` on the SD first and falls back to the game, so
  added files should load. That is read from Luma's source and not tested on a console; the `luma` export still refuses them.
* Found by the check: the test-only input hook (`tools/emu/testhook.py`) fell back to 0x724040 on the English
  executable, inside Luma's area. It now searches from 0x724240.

## In DQXI Studio

* **Level Editor > ⋯ > New level from this one…**: a name, how the player gets there, then
  `python -m tools.table_extend editor map <level> <title>`. The level gets the name `<area>_9NNa`, the next map id,
  copies of the donor's extracted files in `game_data/` and `game_assets/maps/` under the new name (so every editor
  tool treats it like any other level), and opens. Exits list new levels first under Destination, by their title.
* **Items / Monsters > + New ...**: always adds a new row with its own id (`table_extend::editor_add_item|monster`) and
  reopens the grown tables; other edits must be saved first (the window has a "Save now" button). Items fall back to one
  of the game's empty rows only when the table is full. The windows do not mention rows or slots.
* **Quests / Accolades > + New ...**: take the first free entry by themselves (quests: 59 and 89 only; accolades: id 0).
  Quest 21 "A Right Riddle" has condition type 255 like the free ones but is real: do not use the type alone as the test.
* `editor_projects/new_ids.json` lists what was added (map id, name, title, donor; item / monster rows).
* Safety: code changes go through `tools/code_edit.py` (`mod/code/edits.json` "new_ids") and are checked with
  `tools/luma_check.py`. `export_mod.stage_member` refuses to replace a grown table with a smaller one (a panel that
  read the table before the growth) and mirrors grown tables to `build/mod_tables/` (+ `index.json` with the mod
  pack's size and mtime), which `viewer_rs/src/data/new_ids.rs::table_path` prefers while it matches the mod pack.
* Exports: `export_mod --allow-new-files` lets the Luma target carry the new level files for Azahar
  (Playtest > Play and `dqxi tool azahar_install` pass it). Proven by `new_id_probe` again (`new_id_66043`: the stretched
  house loads from the exported files). The plain Luma export for a console still refuses them.
* Tested: `table_extend` editor functions on a scratch mod (item rows 2875 and 2876, monster 1043, level `b002_900a` = map 1454;
  code passes luma_check). The Studio windows were checked by screenshot; the Create buttons were not pressed on the real `mod/`.

## Save extension: 1,221 new items (built 2026-11-24, emulator-proven)

`tools/save_ext.py` moves the save's two per-item bit arrays into the unused save block, so item rows up to 4,096 have
their own "obtained" / "forged" bits. The editor installs it by itself when a new item would pass row 2,879
(`table_extend._item_extra`); the user never chooses a location. Items left: 1,221 (`editor status` → `items_left`).

| | |
|---|---|
| New places | "obtained" party +0x4F20 (0x200 B), "forged" +0x5120 (0x200 B); +0x5320..+0x5418 kept for treasure bits. The block +0x4F18..+0x5418 is the unused tail of a 0x640-byte field the save copier copies whole; its first 0x140 bytes are the 40-entry spirit timer list, and every loop over that list stops at 40. |
| Sites moved (25) | found by scanning the executable for `add X, Y, #hi … add X, X, #lo` pairs that form the array address (`SITES`; includes the unchecked "set obtained bit" function 0x612AB8 and the forge writer 0x31400C). Only the immediates change. |
| Old saves | the end of `Ui_DataPanel_CopyFromWork` (0x614910; load and save both pass through it) ORs any bits still in the old arrays into the new ones and clears the old ones |
| New game | the four resets that clear the old arrays also clear the new block (wrappers around their memclr / memcpy calls) |
| Loops kept at 2,880 | 0x629D44, 0x629E58, 0x64CA6C walk the whole mask and fill fixed 2,880-bit arrays (one on the stack); they stay at 2,880 (`CAPPED_SITES`), so new items are not counted in those totals |
| Code | 34 words at 0x7242D8 + 3 at 0x724374 (after Luma's area and the test hook, around the kill guard); passes `luma_check` and the ARMv6K check |

**Emulator proof** (`python -m tools.emu.new_row_probe items_ext`; 10 new rows, the church chest gives row 2884):
* with the extension and Luma's writes simulated (`--luma`): at load the old array is empty and the new one holds the
  save's 37 retail bits (moved); the chest says "You found Proof herb 10!" and bit 2884 is set in the new array; the
  timer list after the old array keeps its ids (`out/emu/probe/new_items_ext_luma_42178`);
* control without the extension (`--no-ext`): bit 2884 lands in the first sparkly-spot timer (id 0x8C becomes 0x9C);
* save and reload (`--save-game`, then `--reload` with the written file as `saves/items_ext_saved`): the game wrote the
  slot with bit 2884 in the new array and the old one empty, and after booting that file bit 2884 is still set.

Not tested: starting a New Game after loading a save (the reset wrappers), the Item List / forge screens with new
items, and categories with many new items (the candidate lists insert into fixed-size lists).

## Chests: new fixed_drop_param rows, 1,984 in all (built 2026-11-24, emulator-proven)

A chest (or pot, barrel, drawer...) gives what its `fieldcmn/fixed_drop_param` row says: u16 item row (0xFFFF = none),
u16 count, u16 gold, u16 casino coins. The row number is also the chest's "opened" bit in the save. `table_extend
add_chest` / `editor chest <item> <count> [--gold N] [--coins N]` appends a row and raises four code bounds
(`CHEST_COUNT_SITES`):

| Site | What |
|---|---|
| 0x6125F0 (lit) | set "opened" bit bound |
| 0x66B3B0 (lit) | test "opened" bit bound |
| 0x63DCE8 (lit) | row accessor `Data_LookupSubRecord` bound |
| 0x6DF44C (subsub) | attach in `Ui_Layout_LoadAndBind_Type4`: the table is **dropped** (pointer stays 0, every chest gives nothing) unless its row count is exactly the expected one |

The retail bit array (party +0x5418) has 800 bits. Past row 799 the save extension installs itself (`_chest_extra`) and
both bit accessors use party +0x5320 (0xF8 bytes = 1,984 bits); old saves' bits are moved at load like the item bits.

**Emulator proof** (`python -m tools.emu.new_row_probe chests_ext`; 40 new rows, the church chest uses row 813):
* `--luma --save-game`: "You found Medicinal herb!", bit 813 set in the new array (19 bits, the save's 18 moved), a
  second open gives nothing, and the written slot (Data1) has bit 813 in the new array (`new_chests_ext_luma_43416`);
* `--reload` with that slot as `saves/chests_ext_saved`: bit 813 is still set after loading;
* control `--no-ext`: bit 813 lands in the byte after the retail array (0x01 becomes 0x21), another save field;
* editor path (30 rows through `editor_add_chest` on a scratch mod, save extension installed by itself at row 800):
  `--mod build/editor_chest_test/mod` gives "Got 129 gold!" from row 803 (`new_chests_ext_luma_43774`).

**In DQXI Studio** (Loot / Contents of a container): the editor first reuses the game's 102 empty rows that no level
uses; when none is left, "Item / Gold / Coins" and "Use dedicated row" create a new row by themselves. A row is also the
container's "opened" bit, so the editor never shares one: `dqxi drop-row-users` lists which levels use each row
(`game_assets/maps/drop_row_users.json`); free rows skip used ones (row 162 is empty but is a real chest in Gallopolis,
b005_101a/b/c), picking contents no longer points the container at another row with the same contents, and a row
another room uses (an imported chest keeps its donor's row) is moved to a row of its own before it is changed. Variants
a/b/c of one room count as one room. Only 2 retail rows are used in two rooms (609, 610: f001_003b and f001_101a). Save to mod keeps the
new rows (`asset_replace._with_new_rows`), and `export_mod` refuses to stage a shorter copy of the table.

## Any number of new things: feasibility (2026-11-24, analysis only)

Goal: the editor adds as many levels / items / monsters / chests as the user wants, and the user never picks a slot.

**What limits a new id** is never the tables (they grow) but state the *save* keeps per id. The save slot is a fixed
51,376-byte RAM image (file offset = party offset + 0x3E00; region map: `..\dqxi-3ds-save-editor`
`Models/SaveFile.cs`). Per id space:

| Id space | Per-id save state | Limit today |
|---|---|---|
| Levels (map ids) | none: the two "visited-map" checks guard a 32-entry list *keyed* by a u16 map id (+0x8AC0), not an array indexed by it | none found (u16 ids; code sites accept up to retail + 4,096) |
| Monsters | kill counter u32[1043] (0x78E4), monster book | none: ids >= 1043 skip the counter (guard stub); no book entry |
| Items | "obtained" bits (0x8930, 2,880 bits), "forged" bits (0x9630, 2,880 bits) | 5 retail, 1,221 with the save extension (built, see above) |
| Chests / fixed pickups | "treasure taken" bits (0x9218, 100 bytes = 800 bits for 774 rows) | 26 retail, 1,210 with the save extension (built, see above) |
| Story flags, quests, accolades | 686 flag bytes, 90 quests, 300 accolade bits | not scanned; new events reuse flags today |

**Room in the save:** 0x8D18-0x9218 (1,280 bytes) and 0xC7B4-0xC8A8 (244 bytes) are zero in all 41 of the save editor's
test saves and in both of the user's slots, and no code reads them (save editor notes). They are inside the RAM block
the game already saves, so data put there persists with no change to the save code.

**Design that needs no slot picking:**
1. *Split accessors*: ids below the retail count keep their retail storage, so old saves and all retail code paths stay as
   they are. A one-time code patch puts a range check in the few helpers that read / set a per-id bit or counter
   (`Item_MarkOwnedVariants`, `Item_CountOwnedTypesFromBitmask`, the treasure-taken test/set, the 0x612A94 kill
   increment, ...), sending ids >= retail to an **extension area** in the unused 1,280 bytes. Moving the whole arrays
   instead is not practical: their offsets are built in dozens of places.
2. The editor (table_extend + `new_ids.json`) assigns the next id and its extension bit / counter itself; the user only
   presses New.
3. Budget of the 1,280 bytes, e.g.: 1,000 items x 2 bits (250 B) + 1,000 chests (125 B) + 200 monster kill counters
   (800 B). Practically unlimited for a mod, but finite.
4. Truly unlimited needs storage outside the slot: an extension file per slot or a longer DataN file, written by hooks
   in the save / load routines. The save archive is 512 KB (exheader) and the game uses about 160 KB, but on a console the
   archive's file count and block layout were fixed when the game formatted it. Azahar (a host folder) cannot show
   this. It needs a hardware test before the editor relies on it.

**Other limits to check before implementing:** heap use of grown master tables (measure with the translation
project's heap probes, `AGENT_GUIDE.md` "Memory"); `sub/subs` count sites must stay encodable for large counts;
fixed_drop_param, npc_list, flags and skills are not scanned yet; the helper list in step 1 must be complete (find every
reader with the decompiler, then emulator-test save / load of an extension id).

## 2D map of a new level (emulator, 2027-01-01)

A copied level has no `2d/bg/<name>.pack`, so it was black in 2D mode. `add_map` now writes the original level's id to
`level_map` +0x0E, and the new level shows its 2D map. Checked with two merged mods (levels 1454 and 1455, chest rows 774 to 776):
the doors, the way back and the chests work in 3D and 2D.

## Forged items (emulator, 2027-01-01)

`item` +0x10 (`upgrade_level`) is a distance: a "+3" takes its name from the row three before it, and getting it marks that row as
owned too. A copy of a "+3" was called "My tonic+3". `add_item` writes 0, and so does "Keep both" unless all lower levels are copied
along. Two merged mods with 7 new items together (past the save's 5) and 3 new monsters: chests, fights and gold are right.

## Repairs of older projects

`viewer_rs/crates/dqxi_formats/src/repair.rs`: `levels_2d` runs when a project opens and after a merge, and fills `level_map` +0x0E of
new levels that are black in 2D. `forged_items` finds new items whose forge level does not fit the rows before them; the editor asks,
and the ones to leave are kept as `forge_kept` in `editor_projects/new_ids.json`. Both put the old `syscmn.pack` into `build/mod_backup`.

## Not covered yet

* New monster *models* still need a free model family (the copy uses the donor's).
* Characters (`npc_list` rows per region) and other id spaces were not scanned.
* Luma on a real console with new RomFS paths (maps only) is unchecked.
