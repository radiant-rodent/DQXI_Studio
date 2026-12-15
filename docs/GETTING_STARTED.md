# Getting started

This page takes you from a fresh clone to an open editor. It takes about 15 minutes, most of it
waiting.

## What you need

- Windows 10 or 11.
- [Rust](https://rustup.rs). The installer asks for the Visual Studio C++ build tools if they are
  missing; say yes.
- A decrypted dump of your own *Dragon Quest XI* cartridge (Japanese 3DS release, `CTR-P-BTZJ`).
  GodMode9 can make one: *Dump cart* to a `.3ds` file. The project ships no game files.
- About 25 GB of free disk space for the unpacked and converted game data.
- Optional: [Azahar](https://github.com/azahar-emu/azahar/releases) to play your mod on the PC,
  and a 3DS or 2DS with Luma3DS to play it on hardware.

Python, Ghidra and an ARM toolchain are not needed for modding. They are only used to redo the
decompilation (see `RESTORE.md` in the repository root).

## 1. Start the editor

Double-click `run_editor.bat`.

The first time, it compiles DQXI Studio. That needs an internet connection to fetch the Rust
packages and takes a few minutes. Later starts open the editor directly.

## 2. Follow the setup wizard

On a fresh clone the editor opens the setup wizard:

1. **Welcome.** Shows the free disk space.
2. **Toolkit (optional).** The companion translation toolkit. It brings the English translation
   patch; skip it if you only want the Japanese game.
3. **Your game dump.** Pick your `.3ds` file and press *Check and use this file*. The wizard
   checks that it is the right game and revision.
4. **Build the game data.** Press *Start the build*. This unpacks the cartridge and converts
   models, textures, maps, tables, text and scripts into `game_data/` and `game_assets/`. It takes
   5 to 15 minutes and needs no input. You can close the window at any time; the next start
   continues where it stopped.
5. **Emulator (optional).** Point it at your Azahar folder (the one with `azahar.exe`) so
   *Export & Play* can start your mod. *Download Azahar* opens the release page.
6. **Ready.** Opens the editor.

You can reopen the wizard later from *Help > Setup wizard*.

## 3. The English translation (optional)

With the toolkit installed, open the *Game* menu at the right of the menu bar and press *Import*
next to *English translation*. This takes about two minutes. Afterwards the same menu switches
between the Japanese and the English game; the editor shows a progress window and reloads by
itself. See [Game versions](GAME_VERSIONS.md).

## 4. Next

- [Your first mod](FIRST_MOD.md): change an item and a line of dialogue, then play it.
- [DQXI Studio](EDITOR.md): what each part of the editor does.

## Troubleshooting

| Problem | Fix |
|---|---|
| `run_editor.bat` says Rust was not found | Install Rust from [rustup.rs](https://rustup.rs), then open a new terminal or double-click the file again. |
| The build fails with `link.exe not found` | The Visual Studio C++ build tools are missing. Run the Rust installer again or install *Desktop development with C++* from the Visual Studio Installer. |
| The wizard rejects the dump | It must be the decrypted Japanese cartridge `CTR-P-BTZJ`. Encrypted dumps, CIA files and other regions do not work. |
| A build step fails | Open *Details (tool output)* on the build page. *Rebuild everything* starts over; a single step can be rerun from the command line with `dqxi setup run --only <step>`. |
| The editor opens but lists no maps | The data build did not finish. Reopen the wizard and run the remaining steps. |

## Command line

Everything the wizard does is also available from `dqxi.exe` (in `viewer_rs\target\release\`):

```powershell
viewer_rs\target\release\dqxi.exe setup check
```

```powershell
viewer_rs\target\release\dqxi.exe setup set-rom D:\dumps\DQXI.3ds
```

```powershell
viewer_rs\target\release\dqxi.exe setup run
```

`dqxi --help` lists the other commands.
