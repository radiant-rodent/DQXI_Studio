# DQXI Studio

DQXI Studio is the editor in `viewer_rs/`. Start `DQXI-Studio.exe` (or `run_editor.bat` in a clone).

## Layout

The bar at the top groups the editor into workspaces. Each workspace has one or more sections.

| Workspace | Sections | What you do there |
|---|---|---|
| Home | Overview, Search | Recent work, and a search over maps, models, items, text and scripts |
| World | Level Editor | Maps in 3D and 2D: actors, exits, chests, collision, events, lighting |
| Assets | Models, Textures, Layouts, Audio | Look at and replace game assets |
| Data | Items, Shops, Skills, Monsters, Quests, Recipes, Titles, Tables | Game tables with readable names |
| Scripting | Dialogues, Scripts, Engine Code | Text, the game's Squirrel scripts, the decompiled executable |
| Play | Export & Play | Check, export and playtest the mod |

| Keys | Action |
|---|---|
| `Ctrl+P` | Open any level, model, texture, sound, table or script |
| `Ctrl+Shift+P` | Command palette |
| `Ctrl+S` / `Ctrl+Shift+S` | Save this page / everything into `mod/` |
| `Ctrl+Z` / `Ctrl+Y` | Undo / Redo (levels and their events, Items, Shops, Skills, Monsters, Quests, Titles, Recipes, Tables, Layouts, Game Text) |

*Help > Keyboard shortcuts* lists the rest, and *Help > Tour* walks through the window.

## Level Editor

Pick a map on the left. The viewport shows it with its textures, actors and lights.

- **Camera.** Right drag looks around, `W A S D` flies, middle drag pans, the wheel zooms. `F`
  focuses the selection.
- **Select.** Click the marker at an actor's feet. The inspector on the right shows its position,
  model, dialogue, walk path and the story flags that decide when it appears.
- **Move.** `1 2 3 4` switch between select, move, rotate and scale. Exact values can be typed in
  the inspector.
- **Add.** The *Add* menu places NPCs, monsters, chests, exits and events. New conversations,
  shops, inns and churches start from a template.
- **Events.** Cutscenes and triggers are built from steps with flag checks, without writing
  script code.
- **Collision.** Show, paint and generate walkable areas. The in-game map picture can be made from
  the collision.
- **2D mode.** `F2` switches to the 2D version of a map: a tile editor with layers, animated tiles
  and effects.
- **Time of day.** Preview the map at any hour with the game's lighting.

`Ctrl+S` saves the level into `mod/`. *Save draft* only keeps the edits in `editor_projects/`, so a level that
is not finished stays out of the game. *Play* and *Export* ask first when there are edits the mod does not have.

## Data

Every table opens with readable names instead of raw ids. **Save to mod** writes the changes to
`mod/`.

- **Items.** Prices, stats, effects, models and descriptions. New items can be added.
- **Shops.** What every shop sells in each act, in which order and for how much. Search finds a place or an item. A shop
  can get its own goods for act 2 or 3. An item has one price in all shops ([format](reference/SHOPS.md)).
  "What the shopkeeper says" picks one of the game's seven sets of lines or your own: write new sets, and give each shop
  the one you want.
- **Skills.** The skill panel of every party member, drawn with the game's own tiles, symbols and font. Click a tile for
  its price, MP cost, the weapon it needs, amount, group, symbol and text, drag it onto another one to trade places, or replace
  what it gives. "Opens" says from when the player can learn it: from the start, at a moment of the story, or when one of
  your own events turns a flag on. "Spells by level" has what is learned by levelling up ([format](reference/SKILLS.md)).
- **Own shopkeepers.** Select a character in the Level Editor, open its Shop card and choose "Let it open a shop". It gets
  goods of its own or shares a shop of the game. Save the level afterwards. The 2D version of the level has a button for
  the same shopkeeper.
- **Monsters.** Stats, drops, skills and battle AI, with a 3D preview of the model and its
  animations.
- **Quests, Recipes, Titles.** "+ New" asks for the main things first. Quest rewards and conditions, crafting recipes, accolades.
- **Tables.** Any other game table in a spreadsheet view. Several tables can have unsaved edits at once; saving writes all
  of them.

## Assets

- **Models.** Every model with textures, materials, UVs and animations. *Open in Blender* exports
  it; your own `.glb` models can be imported as monsters and NPCs.
- **Textures.** Browse and replace textures.
- **Layouts.** The 2D UI layouts and their animations.
- **Audio.** Music and sound effects with a waveform player. A track can be replaced with your own
  WAV file.

## Scripting

- **Dialogues.** All text banks, with the in-game text box preview.
- **Scripts.** The decompiled Squirrel scripts. Edit and save; the editor recompiles them.
- **Engine Code.** Every function of the executable as readable C, with names and comments. The C is made on
  your computer when you open a function, from the game as your mod has it now. Ctrl+click a name to go to it,
  Alt+F7 to see who calls it. Functions a translation changes are marked.
  - **Prepare all** (optional) makes the C of the whole game at once. You need it only to search the C of
    all functions and to see where a variable is used. The window says how long it takes on your computer
    and how much space it needs before anything starts; around a minute and 16 MB on a fast one. You can
    go on working, stop it, continue later, and delete the result.
  - **What a mod changes:** "Show changes" compares each changed function before and after, as C or as assembly.

## Game versions

The *Game* menu at the right of the menu bar switches between the retail Japanese game and the
English translations, if you set one up. See [Game versions](GAME_VERSIONS.md).

## Unsaved edits after a crash

Unsaved edits are written to `build/recovery/` every minute and after each save. If Studio did not close normally, the next
start offers to restore them. They come back as unsaved edits; the mod changes only when you save. One copy of what was
restored or thrown away stays in `build/recovery/previous.json.gz`.

## Coming from an older version

The first start after 0.2.5 or older carries your work over:

- The mod and the drafts are copied to `build/mod_backup/<time>/` first.
- `mod/edits/` is written from the mod you have.
- `Ctrl+S` used to save levels only as drafts. Drafts that are not in the mod are listed, with a button to put them in.
- Older versions could drop moved objects from a draft while the mod still had them. Those come back into the draft.

Later starts name drafts that are not in the mod in the status bar.

A level in the mod that was built with another tool or came with another mod is not overwritten by a save. Its Inspector
says so, and has a button to replace it if you want that (a copy is kept in `build/mod_backup/`). Levels that only the
editor has are never counted as missing from the mod.

## Projects

**File > Projects** holds several mods next to each other. A new one starts with the unchanged game or as a copy of the open
one. Opening another project closes Studio, asks about unsaved edits, and starts it again there; the next start opens the same
one. All projects share the extracted game files (they are links, in `projects/<name>/`), so a project needs little space, and
the game version is switched and updated in the main project. The drive has to use NTFS.

## Changes, other mods, sharing

- **File > See my changes** lists what the mod changes by what it is: levels, monsters, items, characters, chests. Open an entry
  to see the old and the new values. **Show changes** opens changed game code and scripts line by line, before and after:
  functions as C or as assembly, scripts as readable source. **Play > Changes** has the same button for every file, and a function
  the mod changes has **My changes** in Scripting > Engine Code. For the game's code it lists each changed function with what it does, how many instructions are different and, for code of the mod's own, what uses it; a click shows the code before and after. Undo takes back a value or the whole entry, and needs everything saved first. New table rows and single code changes can only be removed on their own pages.
- The same list is kept as text in `mod/edits/`, one change per line, for version control. The packs in `mod/romfs/` stay the
  mod that is played and exported. When edit files change outside Studio (a Git pull, by hand) or a pack is gone, Studio
  asks: make the packs from the edit files, or keep the mod and write the edit files again.
- Changes that cannot be named are listed as bytes. Files that cannot be compared are kept whole next to their `.json`; those
  hold game data, so do not publish them carelessly.
- **File > Add someone else's mod** takes a .zip, a `code.ips` or a folder; you can also drop it on the window. A folder can be a
  package from Share, a `mod/` folder, `luma/titles/<id>/`, or an emulator's folder with `exefs/` or `romfs/`. It asks "keep mine" or "use theirs" where
  both change the same thing and lists the rest, which you can untick. The code of a mod is one decision here, because half of it does not work.
- **Keep both** is there for items and monsters: yours stays, and theirs becomes a new one ("Medicinal herb 2"). New items, monsters,
  chests and levels of both mods are kept unless you choose otherwise. Theirs get the next free numbers, and shops, drops, chests,
  exits, quests, recipes and battles of their mod follow. In scripts only level numbers are followed, and only where it is certain
  that a number is a level. Where it is not, the window says so.
- **Keep both** for code: when both mods put code of their own in the same place, theirs moves to a free place and everything that
  leads to it is changed. The room comes from functions the game has twice. Code in the place where Luma writes moves too. When it
  cannot be moved safely, "Choose piece by piece" says why. Test the game afterwards: two mods can still get in each other's way.
  Add an updated version of that mod to a copy of your mod without the old one: Studio does not recognise code it has moved.
- A shared mod with new levels needs their files. Packages made before 0.5.0 do not have them, so they have to be shared again.
- **Choose piece by piece** in that window is for modders. The list on the left has every function and entry, those that both mods
  change first. The table shows your mod, their mod and the result next to each other. The buttons above a block choose all of its
  lines, the circle in front of a line only that one. Lines only one mod changes are kept, lines both change have to be decided.
- In the code you can drag to select text (Shift+click extends, Ctrl+A takes all) and copy it with Ctrl+C. The buttons above the table
  then count for the selected lines. **Edit** or a double click on the result lets you write the instructions yourself, one for
  each line: code cannot move here, so the number of lines stays the same. Functions in Thumb code cannot be edited here.
- Ctrl+Z and Ctrl+Y undo and redo every choice and edit. **Cancel import** leaves your mod as it was.
- The same function is shown in C below the table, to read only: yours next to theirs, or the original next to the result. The edges
  of the window and the line above the C can be dragged.
- Mods often put code of their own where the game had another function. It is called after what uses it then
  (`theirCode_Camera_Update`), and the game's name and description of that function are not shown for it.
  When such code is left out but something still jumps to it, the window says so in red: the game would crash.
- Two mods can also get in each other's way without changing the same line, for example when both use the same free memory.
  Studio cannot see that, so test the game after adding a code mod.
- **File > Share with other modders** writes `build/share/<name>.zip` with the edits instead of the game's packs.
- Files that Undo or Add replace are kept in `build/mod_backup/<time>/`.
- The Level Editor only shows object values from another mod. The window warns when a level has more; saving such a level
  replaces the other mod's version of it.

## Export & Play

**Play** starts the game in the open level, next to the selected object or where the view points. When the level has no
3D room or no spawn point, Play says so and how to add it; it never starts another version than the one in front. The arrow next to it
chooses the title screen instead. See [Export](EXPORT.md#in-the-emulator).

## More detail

The file formats and research notes behind each part are in [reference/](reference/).
