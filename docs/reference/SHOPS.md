# Shops

The Shops page (Data > Shops) edits two tables: `fieldcmn/shop` (what is sold) and the prices in `syscmn/item`.

## `fieldcmn/shop`: 179 rows of 52 bytes

| Offset | Type | Meaning |
|---|---|---|
| 0 | u8 | Kind, row of `ui/common_*/shop_type`: 0 item, 1 weapon, 2 armour, 3 general store, 4 travelling merchant (same text as 3), 5 ore |
| 1 | u8 | Lines, column 0-6 of `ui/common_*/shop_msg`; from 7 on own sets, see below |
| 2 | u16 x 24 | Goods in menu order, 65535 = free. No retail row has a gap |
| 50 | u8 | Row that takes over from act 2 on, 255 = none |
| 51 | u8 | Row that takes over in act 3, 255 = none |

- The game takes the row a character names and follows its two links once (`Ui_ShopWindow_Ctor`, 0x1C1274). Links of any
  other row are ignored: the empty row 30 names Nautica's weapon shop (82) and that means nothing.
- Act 2 is byte 0x27508 of the game's work area, act 3 needs 0x27509 and 0x275A4.
- 11 rows are empty and opened by nobody. The page uses them when a shop gets its own goods for an act.

## Who opens a shop

Byte 1 of a character's row in `param/region/rNNN/npc_list` (255 = none). It is set on 70 of the 71 characters with a shop
step in their talk (line byte +8 = 7) and on nobody else. The small number in that talk step is not the shop.

### Own shopkeepers

A character of the level gets a free row of its area's `npc_list` (model 65535, no talk; every area has at least 5): bytes
10-25 copied from the character it looks like, byte 1 = shop, bytes 0-9 otherwise 255. Its talk is an optional line and a
shop step (line byte +8 = 7). Its own goods use one of the spare shop rows, of which 8 are free. The level then names the
new character. `editor_projects/shopkeepers.json` remembers which character was made for which level.

## Own shop lines

`shop_msg` is 40 lines x 7 sets. Its only reader (0x1C0F28) shows nothing for a set above 6. `shop_talk.rs` puts own sets
behind the game's data, linked from the free word at 0x28, and rewrites the reader in its place (0x1C0F54) to look there
from set 7 on. The game's own table stays as it is. At most 64 own sets. This changes `code.bin`; without own sets the
original code comes back.

## Prices

`syscmn/item` +24 buy, +28 sell (u32). There is one price per item, so a change counts in every shop. The page keeps the
sell price at half where it was half before.

## Seen in the emulator

Made in Studio and played in `b002_116a`: an own shopkeeper with own goods and own lines, in 3D and in 2D; the untouched
weapon shop next door still says its own lines. Not tried on a real 3DS.

In Heliodor's item shop (`b002_116a`, row 2): an added item with a price of 1 G in act 1, own goods in a spare row with
the act 2 byte set, and the original act 3 goods with the act 3 bytes set. The bytes were set in memory, not by playing on.

    dqxi --root R tool tools.emu here --level b002_116a --at 0.3,0.1,-2.46 --facing -1.57 --mod <export> --shot out.png --then "flag=27508:1;A;A;A;A"
