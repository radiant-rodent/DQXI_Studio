# Changelog

Each version's section becomes the text of its GitHub release and the "what's new" list in the app.

## 0.5.0

### Highlights

- **Combine mods:** keep the items, monsters, chests and levels of both. Studio only asks where they clash.
- **Compare two mods side by side:** pick what you want, down to single lines of code.
- **Code from both mods:** if they use the same space, Studio moves one of them.
- **Import a single `code.ips`** or an `exefs` folder.
- **"My changes"** now says what each changed function does.
- **Play runs as a New 3DS** by default, so the C-stick, ZL and ZR work.

### Fixes

- New levels were missing from shared mods. Share such mods again
- New levels were black in 2D
- Items made from a "+1", "+2" or "+3" item had the wrong name
- Lists now show which items are "+1", "+2" or "+3"
- Play and Export refused some working mods
- Text copied in Studio could not be pasted anywhere else, and the other way round
- You could not select parts of a log

![Combining two mods](docs/images/0.5.0_combine.png)
![Comparing two mods piece by piece](docs/images/0.5.0_piece_by_piece.png)

## 0.4.0

### Highlights

- **Better C in Engine Code:** every function can now be read as C, including your mod's changes. This existed before, but the C was often missing and only showed the unmodded game.
- **Search the whole game's code:** find any text in the C of all functions, after preparing them once.
- **See code changes line by line:** "Show changes" compares functions and scripts before and after your mod. Before, you only saw their names.

### Fixes

- Folder buttons opened your documents instead of the right folder
- About 5,000 of the game's functions were missing from the list in Engine Code
- `.3ds` and CIA export failed with World Tree Translation and with some mods that change the game's code

## 0.3.0

### Highlights

- **Shops page:** what every shop sells, its prices and what the shopkeeper says, sorted by town. Before, shops were only a raw table.
- **Skills page:** change skill boards and spells on the game's own skill screen, including costs, names and descriptions.
- **Your own shopkeepers:** any character can open a shop with their own goods and lines.
- **Play where you are editing:** Play starts the game in the level you have open. You no longer have to load a save and walk there.
- **Combine mods:** two mods that changed the same game file used to overwrite each other. Now you can add someone else's mod to yours, and if both changed the same thing, you pick which one counts. "Share with other modders" makes a small .zip for this.
- **Several projects:** work on different mods side by side without setting up the game again.
- **See my changes:** a list of everything your mod changes, where you can undo single changes.
- **Safer saving:** Ctrl+S now puts your work into the mod on every page. In levels it only saved a draft, so edits could be missing in the game. Unsaved work can be restored after a crash.

Changes you made in older versions are kept. A backup is made on the first start.

### Fixes

- Level and table edits could get lost when switching, saving or restarting
- Recipes and events had no undo
- A level still counted as unsaved after you had undone every change
- Play closed the game at the title screen
- Some levels showed the wrong 3D room, and some models and battle backdrops were drawn in pieces
- Some names were garbled in the Japanese version
- The setup skipped steps after it was stopped halfway

![Skills page](docs/images/0.3.0_skills.png)
![Shops page](docs/images/0.3.0_shops.png)

## 0.2.5

Some models had wrong or missing textures because the setup skipped part of the game's material data, which says how textures are placed on a model. This is fixed. Existing projects are repaired in the background the first time you start this version.

![Before and after: Hoodlum, Mordegon and the Lord of Shadows](docs/images/before_after_0.2.5.png)

## 0.2.4

- Fixed the fish look showing up black and upside down in the costume preview

## 0.2.3

- You can now see and change the costumes characters get from equipment (in Items)
- Make your own outfits: paint a look or change its model in Blender
- The model picker for weapons and shields no longer lags and only lists models that fit
- Speaker names are now edited next to their dialogue line
- Fixed long lists jumping around at the end
- Fixed saved dialogue lines going missing or moving after a restart
- Fixed some text edits only applying in one place

## 0.2.2

- Added an update check for translation patches
- Your edits are kept when a translation updates. If you both changed the same text, yours stays and you get a list
- Much faster setup, imports and updates
- Fixed saved dialogue lines getting lost after a restart
- Fixed music places staying Japanese after switching to a translation

## 0.2.1

- Fixed missing item icons, monster pictures and other 2D pictures. Existing projects get them on the next start (takes a minute or two)
- Fixed missing item names in monster drops and chests, and missing lights and animations in 2D maps
- Fixed the app showing "Original (retail Japanese)" after picking a translation in the setup
- World Tree's location banners now show up in the previews
- Updating now works when the exe is in Program Files

## 0.2.0

- Added a prebuilt exe
- Added an update check
- Added support for the [World Tree Translation patch](https://github.com/World-Tree-Translation/DragonQuestXI3DSTranslation)
- Added an Azahar download to the setup
- Text previews now match the selected translation
- Renamed the old English translation to "AI-assisted English"
- Removed the .NET dependency
- Fixed dialogue search

Shoutout to the World Tree Translation team, who translated the whole game by hand. Check out their patch if you want to play DQXI on the 3DS in English. I'm not affiliated with them, so please report translation bugs on their GitHub and editor bugs here.
