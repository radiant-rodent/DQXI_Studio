# 2D maps: animated tiles, light effects, character depth

Findings of 2026-12-04 (Cobblestone church b011_105a, GPU capture `tools/emu/depth2d_probe.py` +
`tools/emu/pica_vertices.py`, emulator proof `tools/emu/effect2d_probe.py`). Code: `tools/map2d.py`
(`chip_anims`, `add_anims`, `grow_section`, `effect_record`, `parse_bspa`, `sprite_anims`, `effect_donors`),
`tools/effect2d.py`, Level Editor `viewer_rs/src/ui/panels/editor2d/anim2d.rs`.

## Animated tiles (.chp AnimRGBA / AnimData)

* ChipInfos byte 4 (JSON `chips[i][3]`) = animation, 1-based index into **AnimRGBA** (top-level section, 8-byte
  records: u16 loop length in frames, u16 first AnimData index, u16 frame count, u16 0).
* **AnimData** (8-byte records): u16 x, u16 y (px of the 8x8 frame tile in the rgba sheet), u8 0, u8 duration
  (frames), u16 0. The durations add up to the loop length. Only overlay (8 px) chips animate.
* Church braziers: chips 121/122/125/126/161/162, animations 1..6, 4 x 9 or 3 x 12 frames.
* 400 of 485 maps have the two sections; the other 85 have none (`add_anims` refuses them).
* **Proven** (`effect2d_probe`): a new AnimRGBA/AnimData record appended with `add_anims` (the sections grow,
  everything behind them moves) on a new chip painted on four overlay cells. The cells switched between the two
  frame tiles in game.

## Character depth (which chips cover characters)

* GPU rule: chip depth = top + 12 + 8 x attribute (ChipInfos byte 3); characters sit at about 12 + 8 x
  **CharacterDepth** (top-level section, one u8 per walkable floor: church 11, b002_101a 10, towns 20..53).
* Over all maps the chip attributes form clusters with a gap, and CharacterDepth + 3 always lies in the gap.
  Ground (including raised ground in towns) is below it, objects and roofs above.
* The editor draws a chip over characters when attribute >= CharacterDepth[0] + 3. Before, it used a fixed 14,
  which drew 66 maps' raised ground (for example Heliodor b011_001a, attributes 14..23) over the characters.
* Maps with two or three values have upper floors. Characters on them use the later value; the editor uses the first.

### Object sprites (gimmicks) against characters (emulator check, 2026-12-05)

* A desk (b001_101a gimmick +0x160, sprite g0502a, 48x32, pivot 24,16) imported one cell below the Cobblestone priest
  (b011_105a, desk at (35,24), priest at (35,23)) by `tools/emu/map2d_probe edit`: the game drew the desk with its
  bottom edge on y*8+8 (the same anchor as characters and effects) and **behind** both the priest and the hero, although
  its bottom row is lower than their feet. So object sprites are not row-sorted with characters; they go under them.
* The editor now draws gimmick sprites before all characters (camp props stay row-sorted). Only this one desk was
  checked; tall objects (wardrobes, bookshelves g0500 64x96) are assumed to follow the same rule.

## Light effects (level2d +0x178, 20 bytes)

* u8 0xFF, u8 variant (sheet letter a + n), u16 sprite id (gamecmn/res_model2d name), u16 x, u16 y (8 px cells),
  u16 0x4004, u16 draw level (1..2 in the church, meaning unknown), u16 time (high byte 1 = day, 2 = night,
  3 = always), u16 0x4040, u32 id.
* 10,768 records over the game, 55 sheet kinds g0800..g0861: rays, window glows, lamp light, mist, smoke, bats,
  clouds ... (readable names in `map2d.EFFECT_NAMES`, guessed from the pictures).
* Daytime capture: the game drew exactly the 0x01xx records (rays g0850, glows g0801e); the 0x02xx ones (g0800
  lamp light, g0801a) are night.
* Placement: the first visible frame's bottom centre sits on (x*8+8, y*8+8) and every frame's pivot is drawn at
  that point plus the offset keys. Rays come out at y*8-72, glows at y*8-24, as on the GPU.

### The sprite animation (.bspa, BXON "SpriteAnimationBin", in every 2d/model pack as `<stem>.bspa`)

Arrays are (u32 count, u32 offset from the field + 4). Root +0x2C: animations (28 bytes: +0 layers, +8 loop length).
Layer, 68 bytes:

| Offset | Keys | Meaning |
| --- | --- | --- |
| +0x00 | 24 bytes: u32 t, u16 x, y, w, h, pivot x, pivot y, u16 0, u16 1, "@@@" | frames; w = 0 means hidden |
| +0x08 | 12 bytes: u32 t, f32 x, f32 y | offset, linear |
| +0x10 | 12 bytes | scale x, y, linear |
| +0x18 | 8 bytes: u32 t, u8 1, u8 order | draw order |
| +0x20 | 12 bytes: u32 t, u8 blend (2 = additive, 1 = alpha-blended), "@@@", f32 | alpha, always linear |
| +0x38 | u16 | 0xFFFF on the first layer, 0 on the others: a parent link, **not** the blend mode |

Times are frames; 60 per second is assumed and not measured.

### Blend mode (GPU-measured)

* The u8 after each alpha key's time is the layer's blend mode: **2 = additive** (SRC_ALPHA, ONE), **1 =
  alpha-blended** (SRC_ALPHA, 1 - SRC_ALPHA). Measured with `tools/emu/fxblend_probe.py` (effect kinds copied into
  the Cobblestone church, draws decoded with `pica_vertices`): g0850 0/1, g0849 0/1, g0843, g0844, g0835 mist, g0801,
  and g0820 window light, where layers 0-4 are alpha-blended and 5-9 additive.
* Alpha interpolates linearly in both modes: the captured vertex alphas 0.275 / 0.175 / 0.475 lie between keys.
* A few layers mix bytes (g0801, g0804, g0805); the extra keys have alpha 0 or share a time, so the exporter takes
  the byte of the first key with alpha > 0.
* Layers with no alpha keys (bats, leaves, eyes, some beams) are drawn alpha-blended unless the picture is opaque on
  black, which is then treated as additive (not measured).
* The earlier rule "first layer additive" was wrong for g0820 and darkened the Heliodor church priest (b002_101a).

### Night

* Night maps use their own rgb / rgba sheets. In b002_101a the night sheets darken floors and walls to about 0.45
  of daytime but keep the stained-glass tiles at full colour, so the windows glow at night by design.
* Not checked on the GPU: an enter event running SetFieldTimeZone(1) or (2) did not switch the church to night
  (probably applied on the next map load). Whether the game adds a global night tint is open.

## Custom effect sheets (tools/effect2d.py)

* The game opens `2d/model/<stem><letter>.pack` with members `<stem><letter>.bch` (texture of the same name) and
  `<stem>.bspa`.
* A new letter is a new sheet, no table growth: copy a retail pack, rename the .bch member and texture, re-encode
  the PNG into the same size and format, optionally retime (`--speed`) or dim (`--alpha`) the .bspa.
* Member hashes: 64-bit FNV-1 (as in LEVEL_FORMAT.md). Header +0x14 = CRC-32 of the pack from +0x18. The builder
  rebuilds retail packs byte for byte.
* **Proven** (`effect2d_probe`, Azahar LayeredFS adds the new file): sheet g0850c (rays recoloured blue, speed 2) on a
  duplicated +0x178 record in the aisle, time 3, drawn and animated in game. A real 3DS with Luma is not checked
  (`export_mod --target luma` needs `--allow-new-files`).

## Level Editor

* **Preview**
  * Animated chips are left out of the composed map and drawn each frame from the rgba sheet: under or over the
    characters by the depth rule.
  * Effects are drawn with their .bspa layers (additive = premultiplied tint with alpha 0) over everything, filtered
    by the time of day. Effects not shown at that time get a small sun or moon marker.
  * View > Animate turns playback off; View and Layers have a "Light & effects" toggle.
  * UVs are inset by half a screen pixel because MSAA shaded edge pixels outside the quad and showed a column of the
    next frame (the flashing line by the braziers).
* **Add > Light & effects:** one entry per kind, imported from `donors2d.json` "effects" (173 sheet + time
  combinations, each import-checked).
* **Inspector (effect):** kind, sheet, Day / Night / Always, draw level; "Your own picture" makes a new sheet
  (`effect2d new`). Save to mod stages the sheets the level uses (`asset_replace` `effect_sheets`).
* **Inspector (Tiles tool) > Animated tile:** gives the brush tile one of the map's animations or a new one (the brush
  tile and the next N sheet tiles to its right, D frames each). The brush becomes a chip carrying that animation.
  Save writes `new_anims` and `new_chips`.
