# Changelog

Each version's section becomes the text of its GitHub release and the "what's new" list in the app.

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
