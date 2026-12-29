# Getting started

This page takes you from the download to an open editor. It takes about 15 minutes, most of it
waiting.

## What you need

- Windows 10 or 11.
- A decrypted dump of your own *Dragon Quest XI* cartridge (Japanese 3DS release, `CTR-P-BTZJ`).
  GodMode9 can make one: *Dump cart* to a `.3ds` file. The project ships no game files.
- About 25 GB of free disk space for the unpacked and converted game data.
- Optional: a 3DS or 2DS with Luma3DS to play your mod on hardware.

No other program has to be installed. Python, Ghidra and an ARM toolchain are not needed for modding. They are only used to redo the
decompilation (see `RESTORE.md` in the repository root).

## 1. Start the editor

Download `DQXI-Studio.exe` from the
[latest release](https://github.com/radiant-rodent/DQXI_Studio/releases/latest) and start it.

The program is not signed, so Windows may show *Windows protected your PC* the first time. Choose
*More info > Run anyway*. Each release page lists the file's SHA-256 if you want to check it.

Choose the folder your project will live in, on a drive with about 25 GB of space. To move to
another folder later, start `DQXI-Studio.exe --choose-folder`.

## 2. Follow the setup wizard

1. **Welcome.** Shows the free disk space.
2. **Your game dump.** Pick your `.3ds` file and press *Check and use this file*. The wizard
   checks that it is the right game and revision.
3. **Build the game data.** Press *Start the build*. This unpacks the cartridge and converts
   models, textures, maps, tables, text and scripts into `game_data/` and `game_assets/`. It takes
   5 to 15 minutes and needs no input. You can close the window at any time; the next start
   continues where it stopped.
4. **Language.** Keep the Japanese game, or download one of the two English fan translations: the
   human-made one by the World Tree Translation team, or the mostly AI-assisted one. The *Game*
   menu at the right of the menu bar switches between them later. See
   [Game versions](GAME_VERSIONS.md).
5. **Emulator (optional).** *Download and set up Azahar* gets the emulator for *Export & Play*.
   You can also point the page at an Azahar folder you already have.
6. **Ready.** Opens the editor.

You can reopen the wizard later from *Help > Setup wizard*.

## 3. Updates

DQXI Studio looks for a new version when it starts and shows what changed. *Update now* downloads
it and restarts; *Later* hides it until *Help > Search for updates*. Your project stays as it is.
The same window has a switch for prereleases, which are otherwise not offered.

## 4. Next

- [Your first mod](FIRST_MOD.md): change an item and a line of dialogue, then play it.
- [DQXI Studio](EDITOR.md): what each part of the editor does.

## Troubleshooting

| Problem | Fix |
|---|---|
| Windows or a virus scanner blocks the exe | Check its SHA-256 against the release page, then allow it. |
| Play asks where your game file is | The `.3ds` was moved or deleted. Choose it again. Keep it on your PC: Play starts the game from it. |
| The wizard rejects the dump | It must be the decrypted Japanese cartridge `CTR-P-BTZJ`. Encrypted dumps, CIA files and other regions do not work. |
| A build step fails | Open *Details (tool output)* on the build page. *Rebuild everything* starts over; a single step can be rerun from the command line with `DQXI-Studio.exe --cli setup run --only <step>`. |
| The editor opens but lists no maps | The data build did not finish. Reopen the wizard and run the remaining steps. |

## Command line

Everything the wizard does is also available from the command line. `DQXI-Studio.exe --cli` takes the
commands other guides write as `dqxi`:

```powershell
.\DQXI-Studio.exe --cli setup check | Out-Host
```

```powershell
.\DQXI-Studio.exe --cli setup set-rom D:\dumps\DQXI.3ds | Out-Host
```

## Building it yourself

1. Install [Rust](https://rustup.rs). The installer asks for the Visual Studio C++ build tools if
   they are missing; say yes.
2. Clone the repository and double-click `run_editor.bat`. The first start compiles the editor and
   `dqxi.exe` (a few minutes); the clone itself is then the project folder.

If the build fails with `link.exe not found`, install *Desktop development with C++* from the Visual
Studio Installer.

`--cli --help` lists the other commands.
