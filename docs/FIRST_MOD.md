# Your first mod

Change the price of an item and what a shopkeeper says, then play the result. You need a finished
setup ([Getting started](GETTING_STARTED.md)).

What you save goes into your mod. The original game is never changed, so you can always go back.

Names appear in the language of the game version you use. The original version is Japanese: the
herb below is called やくそう there. The menu at the top (*Original (retail Japanese)*) switches to
an English version if you set one up.

## 1. Make the herb cheaper

1. Open **Data** at the top. It starts with **Items**, and the herb is the first one.
2. Scroll down to *Shop Prices* and change *Buy* from 8 to 5.
3. Press **Save to mod** at the top right, or `Ctrl+S`.

The other pages under *Data* (Shops, Skills, Monsters, Quests, Recipes, Titles, Tables) work the
same way.

## 2. Change what a shopkeeper says

1. Open **World** at the top. The list on the left holds all places.
2. Open **Towns & castles**, then *Heliodor* (デルカダール城下町), then *Interior 16*. It is the item shop.
3. Click *Person 006* in the *Scene* list, or the person behind the counter. A window shows what
   they say, the way the game draws it.
4. Change the text and press **Save dialogue to mod**.

Questions with *Yes* and *No* show both answers; each one can be edited on its own.

## 3. Play it

Press **Play** at the top right. The first time, Studio asks for the emulator and sets it up; then
press Play again.

With the shop still open the game starts right there, next to the shopkeeper. Talk to them: they say
your line, and the herb costs 5 G. Without an open level the game starts at the title screen.

## 4. Put it on a 3DS or 2DS

You need a console with Luma3DS.

1. Press **Export** at the top right.
2. In the *Settings* tab, set the SD card (the folder that contains `Nintendo 3DS` and `luma`).
3. Back in *Export & Play*, press **Copy to SD**.
4. On the console, hold SELECT while it starts and turn on *Enable game patching* in the Luma menu.
5. Start the game from the cartridge.

The other formats (a full game image, an installable package) are described in [Export](EXPORT.md).

## Undo

- `Ctrl+Z` undoes edits on the open page.
- The *Changes* tab in *Export & Play* lists everything your mod changes. **Revert** puts a file back
  to the original game.
