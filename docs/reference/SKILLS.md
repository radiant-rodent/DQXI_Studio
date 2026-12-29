# Skill panels and spells by level

The Skills page (Data > Skills) edits these tables. All rows start at 0x2C, pointers count from themselves and can be
negative (texts and lists can be shared).

## `syscmn/panel`: 438 tiles of 12 bytes

| Offset | Type | Meaning |
|---|---|---|
| 0 | u8 | what it gives: 0 skill, 1 spell, 2 bonus |
| 1, 2 | u8 | skill, spell (255: none) |
| 4 | u16 | bonus: row of `gamecmn/passive_skill` (65535: none) |
| 6 | u8 | price in skill points |
| 7 | u8 | skill points it gives when learned (10 on one tile of each character) |
| 8, 10 | u16 | story flags (65535: none). The tile is open while the first is on and the second is off |

Serena's two boards share tiles 150-173 and 183.

## `ui/panel_3d/panel_<who>`: the board, 28 bytes a tile

`hero, camu` (Erik), `veronica, sena` (Serena), `ex_sena` (Serena later), `sylvia` (Sylvando), `martina` (Jade), `rou`
(Rab), `graig` (Hendrik). The table is one record; the list ends at the first `&&&&`.

`{u32 count, ptr}` text when learned (bonuses only), +8 u16 tile (65535: the start), +12 ptr to the name of its pane in
`menu_skill_panel_<who>_l_3d` (that is the position), +16 u8 secret, +17 u8 order (not decoded), +18 six neighbours,
+24 u8 symbol (row of `panel_icon_conv`).

A secret tile opens with four learned neighbours, any other one with one.

## `syscmn/panel_line`: 45 groups of 32 bytes

Three `{count, ptr}` lists (u8 skills, u8 spells, u16 bonuses), +24 u8 character, +25 u8 name (`ui_text` 131 + n), +26 two
u16 story flags, +30 u8 1: not shown. **A group with a first flag is held back with all its tiles** (the Hero's
Luminary), whatever the tiles say. Erik's story tiles are dark and not counted, the Hero's are not drawn: with flag 401
on, the board grows from 36 to 55 tiles.

### The flags

| Flag | On from | Used by |
|---|---|---|
| 400 | the first chapter | 9 tiles and the Luminary group of the Hero, closed again while 416 is on |
| 401 | the Hero gets his powers back (act 2) | 19 tiles of the Hero |
| 402 | Erik gets his memory back (act 2) | 16 tiles of Erik |
| 403, 404 | Serena changes (act 2) | 21 tiles each of Veronica, Serena |
| 406, 407 | Rab, Jade join again (act 2) | 19, 14 tiles |
| 405, 408 | a later point of act 3 | 9 tiles each of Sylvando, Hendrik |
| 416 | act 2, until the Hero has his powers back | second flag: hides the Luminary group |
| 418 | act 2, until Erik joins again | second flag: hides Erik's whole board |

From the scripts (`common`, `b_080`, `b_090`, `b_110`, `b_120`, `c_020`, `c_com`). Any other flag works too: tiles with the
free flag 653 are hidden and not counted while it is off, and there once it is on (emulator). So an event of the mod can
open tiles: a talk event with "Turn a flag on" in Heliodor, Interior 16 made the Hero's Luminary go from 9 to 10 tiles right
after the talk (emulator, everything made with Studio's own buttons). A secret tile's four neighbours are part of the code, not of a table.

## The rest

- MP: `gamecmn/skill_param` (776 bytes a row) u8 +748, `gamecmn/spell` (256) u8 +238. Names and descriptions:
  `battle_act_text`, by the u16 at +656 / +690 and +160 / +162. Skill rows from 184 on are items and other actions.
- Changing a text (Studio): `battle_act_text` rows are one self-relative pointer; the new text goes to the end of the file with
  `&&&&` in front (without it the change list cannot tell the texts apart) and only that row's pointer moves. Rows are shared:
  a name also counts for other characters, items and monsters with the same row. No line breaks, the game wraps by itself.
  Japanese has readings (`01` base `02` reading `03`), typed as `{ruby:base|reading}`; `{amount}` / `{weapon}` are `04 08` / `04 05`.
  The English version shrinks long descriptions to 55% before they spill over. Seen in the emulator: name and description of Flame Slash.
- What has to be equipped: `skill_param` u8 +660: 0 swords, 1 knives, 2 axes, 3 wands, 4 boomerangs, 5 greatswords, 6 claws,
  7 spears, 8 whips, 9 heavy wands, 10 shields, 255 nothing (the numbers of `passive_skill` +9; the name is `ui_text` 98 + n).
  Without it the skill is grey in battle ("Required equip: Dagger"). It counts for everyone who has the skill.
- `gamecmn/passive_skill` (16): name, description, effect, +9 weapon, +10 s16 amount. `04 08` in a text is the amount,
  `04 05` the weapon. Resistances have a negative amount and the number written into the name.
- `syscmn/player_spell`: per character `{count, ptr}` to pairs (level, spell), sorted by level.

## Seen in the emulator

Price, amount with its text, points it gives, MP, another skill on a tile (name, text, "Learned a new skill"), swapped
tiles, tiles freed from the story. Erik's Cobra Strike on the Hero's tile: grey with a sword; with +660 set to swords he uses
it, with his own sword swing, MP and damage. Spells moved to other levels: from level 6 to 12 the Hero learned Kazing and
Crack (moved to 7) and not Evac (moved from 9 to 50). A tile that is already learned in a save gives its new skill at once.
Only that one foreign skill was tried.

A fight for such tests: `--level d003_001a --at 10.5,0.1,160.4 --facing 0`, then `wait=2;A;RIGHT;A;A;A` (first ability, first
target). Give the monsters at least 3 HP
([why](ENCOUNTERS.md#monsters-with-1-or-2-hp-freeze-fights)).

Skill screen from the test save: `--then "X;RIGHT;DOWN;DOWN;DOWN;A;DOWN;DOWN;DOWN;DOWN;A"` (overview), `;A` (the board).
