# Documentation

## Guides

| Page | What it covers |
|---|---|
| [Getting started](GETTING_STARTED.md) | Install, first start, the setup wizard |
| [Your first mod](FIRST_MOD.md) | Change an item and a line of dialogue, then play it |
| [DQXI Studio](EDITOR.md) | What each part of the editor does |
| [Export](EXPORT.md) | Luma folder, `.3ds` and CIA; putting a mod on a console |
| [Game versions](GAME_VERSIONS.md) | The Japanese game, or one of two English translations |

## Reference

How the game's files work, and what was found out about them. For people who want to go beyond
the editor.

| Page | Topic |
|---|---|
| [Project tour](reference/PROJECT_TOUR.md) | Folder layout and where each engine subsystem lives |
| [Editing assets](reference/EDITING.md) | One section per kind of change, with the limits |
| [Assets](reference/ASSETS.md) | Extracted file tree, models, textures, table schemas |
| [Level format](reference/LEVEL_FORMAT.md) | `level3d.bxon`: actors, exits, records |
| [Collision](reference/COLLISION.md) | The collision files |
| [2D maps](reference/MAP2D_EFFECTS.md) | Animated tiles, light effects, draw order |
| [Encounters](reference/ENCOUNTERS.md) | Which monsters a level spawns |
| [Shops](reference/SHOPS.md) | Goods per act, who opens which shop, prices |
| [Skills](reference/SKILLS.md) | Skill panels, groups, MP, bonuses, spells by level |
| [Dialogue](reference/DIALOGUE_FORMAT.md) | How the game picks what an NPC says |
| [Gimmicks](reference/GIMMICK_DECOMP.md) | Chests, search spots, doors |
| [New ids](reference/NEW_IDS.md) | Adding items, monsters, chests and maps |
| [Model import](reference/MODEL_IMPORT.md) | Growing and replacing BCH geometry |
| [Custom room](reference/CUSTOM_ROOM.md) | The custom room demo and what it proved |
| [Scripts](reference/SCRIPTS.md) | Squirrel bytecode, decompiler, compiler |
| [Audio](reference/AUDIO.md) | Soundtrack catalogue and stream replacement |
| [Export details](reference/EXPORT_DETAILS.md) | Every export target in depth, test results, hardware checklist |
| [Native code](reference/CODE.md) | The readable C and how to read a function |
| [Decompiler warnings](reference/DECOMPILER_WARNINGS.md) | What the Ghidra warnings in the C mean |
| [Source replacement](reference/SOURCE_REPLACEMENT.md) | Replacing assembly with bit-identical C |
| [Rebuild](reference/REBUILD.md) | Rebuilding the cartridge image and the RomFS hash tree |

Some reference pages still show the Python commands they were written with. The Python tools
were replaced by `dqxi.exe`; `dqxi tool tools.<name> ...` runs the same command where it was
ported.

## For agents

[agents/](agents/) holds working notes for AI agents: plans, task lists, handovers, the emulator
test harness and the work log. They are kept for history and are not needed to use the editor.
