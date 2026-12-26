# DQXI Studio

DQXI Studio is the editor in `viewer_rs/`. Start `DQXI-Studio.exe` (or `run_editor.bat` in a clone).

## Layout

The left sidebar groups the editor into workspaces. Each workspace has one or more sections.

| Workspace | Sections | What you do there |
|---|---|---|
| Home | Overview, Search | Recent work, and a search over maps, models, items, text and scripts |
| World | Level Editor | Maps in 3D and 2D: actors, exits, chests, collision, events, lighting |
| Assets | Models, Textures, Layouts, Audio | Look at and replace game assets |
| Data | Items, Monsters, Quests, Recipes, Titles, Tables | Game tables with readable names |
| Scripting | Dialogues, Scripts, Engine Code | Text, the game's Squirrel scripts, the decompiled executable |
| Play | Export & Play | Check, export and playtest the mod |

| Keys | Action |
|---|---|
| `Ctrl+P` | Open any level, model, texture, sound, table or script |
| `Ctrl+Shift+P` | Command palette |
| `Ctrl+S` / `Ctrl+Shift+S` | Save / Save all |
| `Ctrl+Z` / `Ctrl+Y` | Undo / Redo |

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

`Ctrl+S` saves the level into `mod/`.

## Data

Every table opens with readable names instead of raw ids. **Save to mod** writes the changes to
`mod/`.

- **Items.** Prices, stats, effects, models and descriptions. New items can be added.
- **Monsters.** Stats, drops, skills and battle AI, with a 3D preview of the model and its
  animations.
- **Quests, Recipes, Titles.** Quest rewards and conditions, crafting recipes, accolades.
- **Tables.** Any other game table in a spreadsheet view.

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
- **Engine Code.** The decompiled C for every function of the executable, with names and
  comments. On the English patch, the functions it changes are marked.

## Game versions

The *Game* menu at the right of the menu bar switches between the retail Japanese game and the
English translations, if you set one up. See [Game versions](GAME_VERSIONS.md).

## Export & Play

See [Export](EXPORT.md).

## More detail

The file formats and research notes behind each part are in [reference/](reference/).
