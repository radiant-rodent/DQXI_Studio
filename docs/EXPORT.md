# Export

Everything you edit ends up in the `mod/` folder. Exporting turns that folder into something a
3DS, a 2DS or the emulator can run. The game in `game_data/` is never changed.

## From the editor

Press **Export** at the top right. That opens *Export & Play* and builds the format chosen under
*Export for 3DS / Sharing*. The editor checks the mod first and stops with a clear message if something would not work on a real console.

| Format | What you get | Use it for |
|---|---|---|
| Luma folder (recommended) | `out/luma/`, only the changed files | A 3DS or 2DS with Luma3DS, and the emulator |
| Rebuilt `.3ds` | `out/3ds/DQXI_modded.3ds`, a full 4 GB cartridge image | Flashcarts and GodMode9 |
| CIA | `out/cia/DQXI_modded.cia` | Installing on a console with custom firmware (FBI) |

The `.3ds` and CIA formats need several GB of free space and take a few minutes. The CIA is
fakesigned, so the console needs signature patches.

## On a 3DS or 2DS (Luma)

1. In the *Settings* tab of *Export & Play*, set the SD card root (the folder with
   `Nintendo 3DS` and `luma` in it).
2. Press **Copy to SD**. This replaces any older copy of the mod on the card.
3. Start the console while holding SELECT, turn on *Enable game patching*, press START.
4. Start Dragon Quest XI from the cartridge.

To remove the mod, delete `luma/titles/0004000000199200/` from the SD card.

## In the emulator

**Play** exports the Luma target and starts Azahar with it.

- **With a level open in the Level Editor** the game starts there: next to the selected object, or where the
  view points. In the 2D view it starts in 2D. Studio presses the buttons up to the level by itself.
- **Without a level**, or with *Title screen* from the arrow next to Play, it starts at the title, with the
  test save behind *Continue*. *Without a level* on the *Export & Play* page chooses another
  save or none. *Only check that the game boots* closes the game again at the title screen and shows a picture; it is off unless you turn it on.

Studio comes with a **test save**: *Hero*, level 6, at Heliodor early in the story. It is loaded unless you choose
another one under *Party and story of*; saves of your own Azahar or Citra are listed there too and only read. To make your own
the default, replace the files in `third_party/emutest/saves/test_save/`. Delete the folder to get the original back.

- The story of the save still counts. A save from the very beginning is pulled into the opening scenes.
- Some levels only exist in 2D or in 3D, and some are only stages for scenes. Studio says so.
- With another emulator open, Studio does not press buttons: choose Continue and the first save.
- The start point only exists in the test copy (`build/start_here`), never in your mod or your export.
- A save you make while testing is kept as `last_session` until the next one.

## What the export checks

- Every changed file must replace a file that exists in the game. Luma cannot add new files;
  the `.3ds` and CIA targets can.
- Every changed archive must still open.
- Changed game code must only use instructions the 3DS CPU has. The emulator runs some code a
  real console cannot, so this check is not optional.
- An empty `mod/` folder exports a cartridge that is identical to the original, byte for byte.

## Command line

`run_export.bat` asks for a target and runs the same export. With `dqxi.exe`:

```powershell
viewer_rs\target\release\dqxi.exe export --target luma
```

```powershell
viewer_rs\target\release\dqxi.exe play --mod out/luma
```

The full technical description of each target, the file layouts and the test results are in
[reference/EXPORT_DETAILS.md](reference/EXPORT_DETAILS.md).
