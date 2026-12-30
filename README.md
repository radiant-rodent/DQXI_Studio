# DQXI Studio

Mod **Dragon Quest XI (3DS)**: edit items, dialogue, levels, monsters and more, test in an emulator, then play it on a real 3DS.

[![Watch the DQXI Studio trailer](https://img.youtube.com/vi/9QU90wqHYDM/maxresdefault.jpg)](https://www.youtube.com/watch?v=9QU90wqHYDM)

![DQXI Studio level editor](docs/images/editor.png)

> You need your own legally dumped copy of the game. No game data is included here.

---

## What you can do

### Levels
- Place NPCs, monsters, chests and exits
- NPC walk paths and poses, previewed live
- Collision, lighting and materials
- New maps, or edit a room in Blender and bring it back
- 2D maps with animated tiles, effects and custom tile sheets

### Story and dialogue
- Cutscenes, triggers and flag checks without writing code
- NPCs and exits that only appear at certain story points
- Edit any line with a live preview of the in-game talk window
- New conversations with answer choices, plus shop, inn and church NPCs

### Game data
- Items, monsters (stats, drops, skills, AI) and loot
- Shops: goods for each act of the story, prices, and what the shopkeeper says
- Skill boards, skills and spells, edited on the game's own skill screen
- Quests, crafting recipes and accolades
- Level music, battle stages and encounters
- Add new items, monsters, chests and maps

### Assets and code
- Textures, models, animations, audio and UI layouts
- Import your own `.glb` monsters and NPCs
- Edit and recompile the game's scripts
- Readable C for the whole executable, plus native patches checked for real 3DS hardware

### Testing
- One-click playtest in the emulator, Japanese or English
- Play starts the game in the level you have open

### Your mods
- Several projects side by side
- Add other people's mods, and share yours as a small `.zip`
- A list of everything your mod changes, with undo

---

## See it in action

| | |
|---|---|
| ![NPC walk paths](docs/images/gifs/walk.gif) | ![Dialogue with Yes / No answers](docs/images/gifs/dialogue.gif) |
| NPC walk paths | Dialogue with Yes / No answers |
| ![Day and night](docs/images/gifs/daynight.gif) | ![Monsters](docs/images/gifs/monster.gif) |
| Day and night | Monsters and their attacks |
| ![2D tile editing](docs/images/gifs/tiles2d.gif) | ![Adding a talk event](docs/images/gifs/event.gif) |
| 2D tile editing | Adding a talk event |
| ![Previewing items in 3D](docs/images/gifs/items.gif) | ![Editing collision](docs/images/gifs/collision.gif) |
| Previewing items in 3D | Editing collision |
| ![Map picture from collision](docs/images/gifs/map.gif) | ![Editing UVs](docs/images/gifs/uv.gif) |
| Generating the map picture | Editing UVs |

---

## Screenshots

| | |
|---|---|
| ![Custom room](docs/images/readme/custom_room.png) | ![Shop price edit](docs/images/readme/shop_price.png) |
| A custom room running in the game | An edited item price in a shop |
| ![Script edit](docs/images/readme/script_edit.png) | ![New monster](docs/images/readme/monster_room.png) |
| A recompiled script changing a line | A monster placed in a new room |

---

## Getting started

**You need:** Windows 10 or 11, about 25 GB of free space, and a decrypted `.3ds` dump of your cartridge. Nothing else has to be installed.

1. Download **`DQXI-Studio.exe`** from the [latest release](https://github.com/radiant-rodent/DQXI_Studio/releases/latest) and start it.
2. Choose a folder for your project. The setup wizard asks for your game dump and unpacks it (5 to 15 minutes).
3. Pick the language: the Japanese game, or one of the English fan translations below.
4. The editor opens. Pick a map and start editing.

Windows may say it does not know the program yet, because it is not signed: *More info > Run anyway*.
New versions are offered in the app when it starts.

Rather build it yourself? Clone the repository, install [Rust](https://rustup.rs) and double-click `run_editor.bat`.

You can reopen the wizard any time under **Help > Setup wizard**.

New here? Try **[Your first mod](docs/FIRST_MOD.md)**. Step-by-step install help is in
[Getting started](docs/GETTING_STARTED.md).

---

## English translations

The game was only released in Japanese. DQXI Studio can edit it with either of two separate English fan translations, and shows which is which:

| Translation | Made by | How |
|---|---|---|
| [World Tree Translation](https://github.com/World-Tree-Translation/DragonQuestXI3DSTranslation) | colobonema, dqxdude, monkhey, Omar and Merryu | **Translated by people**, no AI |
| [AI-assisted English](https://github.com/radiant-rodent/dq-xi-3ds-translation-tool) | radiant-rodent, the author of DQXI Studio | **Mostly AI-assisted** |

DQXI Studio is not affiliated with the World Tree Translation team. Their patch is not included here: the editor downloads it from their own page when you choose it. If you share a mod built on it, please credit them.

---

## Play your mod

| Target | Use it for |
|---|---|
| **Emulator** | Quick testing from the **Export & Play** panel |
| **Luma3DS folder** | Copy to your SD card and play on a modded 3DS |
| **`.3ds` / `.cia`** | A full rebuilt game image |

Exports are checked for real-hardware limits (Old 3DS memory, ARMv6K instructions), so a mod that passes should also run on a 2DS. See [Export](docs/EXPORT.md).

---

## Docs

- [Getting started](docs/GETTING_STARTED.md)
- [Your first mod](docs/FIRST_MOD.md)
- [Editor guide](docs/EDITOR.md)
- [Export](docs/EXPORT.md)
- [Game versions](docs/GAME_VERSIONS.md)
- [File formats and research notes](docs/README.md#reference)

---

## Project layout

```
viewer_rs/     DQXI Studio and the dqxi command-line tool (Rust)
docs/          guides and reference
decomp/        function names and summaries for the decompiled C
symbols.json   names and types for the game executable
tools/         the older Python tools, kept for the decompilation work
```

Created on your PC, not part of the repository:

```
game_data/     the unpacked cartridge
game_assets/   editable versions of every asset
asm/           full disassembly, rebuilds the original code byte for byte
mod/           your changes, mirroring the game's file paths
out/           exported builds
```

---

## Status

Working and tested in an emulator. Not yet tested on physical hardware.

- Function names in the decompiled C are partly guesses (the ones starting with `maybe_` especially).
- Many table fields still have no known meaning.

The [function map](https://radiant-rodent.github.io/DQXI_Studio/) shows every native function
of the game with its name and description, and lets you search them.

---

## Legal

This is a fan reverse-engineering project, not affiliated with Square Enix. Dragon Quest is a trademark of Square Enix. Bring your own game.

The readable C is made on your computer by the decompiler core of [Ghidra](https://github.com/NationalSecurityAgency/ghidra), which is built into DQXI Studio
under the [Apache License 2.0](viewer_rs/crates/dqxi_decomp/ghidra/LICENSE). It contains [zlib](https://zlib.net) by Jean-loup Gailly and Mark Adler.
