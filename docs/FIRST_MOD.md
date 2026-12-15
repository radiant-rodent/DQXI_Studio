# Your first mod

Change the price of an item and what a villager says, then play the result. You need a finished
setup ([Getting started](GETTING_STARTED.md)).

All edits go into the `mod/` folder. The extracted game in `game_data/` is never changed, so you
can always go back.

## 1. Make the Medicinal herb cheaper

1. Open **Data > Items** from the left sidebar.
2. Type `herb` in the search box and pick *Medicinal herb*.
3. Change the shop price, for example from 8 to 5.
4. Press **Save to mod**.

The item table is written to `mod/romfs/`. The other sections in *Data* (Monsters, Quests,
Recipes, Titles, Tables) work the same way.

## 2. Change what a villager says

1. Open **World > Level Editor**.
2. Pick a map in the list on the left, for example *Cobblestone Outdoors 1*.
3. Click the small marker at an NPC's feet to select them. The panel on the right shows their
   dialogue, with a preview of the in-game text box.
4. Edit a line and press `Ctrl+S`.

Questions with *Yes* and *No* answers show both branches; each one can be edited on its own.

## 3. Play it

1. Open **Play > Export & Play**.
2. Under *Play in Emulator*, press **Play**.

The editor checks the `mod/` folder, exports it and starts Azahar with your changes. With *Smoke
test only* turned on it closes again at the title screen and shows a screenshot; turn it off to
keep playing. This needs the emulator step of the setup wizard.

## 4. Put it on a 3DS or 2DS

You need a console with Luma3DS.

1. In the *Settings* tab of **Export & Play**, set the SD card root (the folder that contains `Nintendo 3DS` and
   `luma`).
2. Press **Copy to SD**.
3. On the console, hold SELECT while it starts and turn on *Enable game patching* in the Luma
   menu.
4. Start the game from the cartridge.

Luma loads only the files you changed. Other export targets (a rebuilt `.3ds`, an installable
`.cia`) are described in [Export](EXPORT.md).

## Undo

- `Ctrl+Z` undoes edits in the open section.
- The *Changes* tab in *Export & Play* lists every changed file. **Revert** puts a file back to
  the original game.
- Deleting the `mod/` folder resets everything.
