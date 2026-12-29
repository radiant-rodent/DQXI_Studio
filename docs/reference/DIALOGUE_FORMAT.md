# NPC dialogue: how the game picks what a character says

Decoded from `Text_ResolveMessageEntry` (0x15698C, `decomp/readable/functions`), `IEMessageSetup` /
`IEMessageSetupEx` and the area scripts. Exported by `python tools/npc_talk.py` to
`game_assets/maps/npc_talks.json`; shown in the Level Editor's **Dialogue** group (actor Inspector).

## Who talks

`RCommand_talk` (script/common) calls `IEMessageSetup(GetActorRegionCharacterID(target))`; the region
character id is the actor's **entity id** (= row of the region `npc_list`, the same id that picks its model).
Books use `ActorGetRegionBookID` and `book_ie` instead. The text lives in `param/region/r<region+1>/npc_ie.bxon`
(`CharacterIEData`, text bank key `param/region/rNNN/npc_ie`).

## Layout of `npc_ie`

```
root[]  24-byte rows, one per region character id   (+8 talks_n, +12 -> talks)
  talk  16 bytes   = one conditional conversation
    +0  variants_n, +4 -> variants
    +8  u32  byte0 flag group, byte1 minimum value of that group, byte2 time-of-day mask
             (1 morning, 2 day, 4 evening, 8 night; 15 = any), byte3 first-time page
    +12 u32  byte0 redirect group (0xFF = none), byte1 redirect index, byte2 redirect mask
  variant 12 bytes  lines_n, -> 28-byte line records (speaker string +0x10, text string +0x14), +8 offset
```

Selection (mode 0): every talk is tested against the current story flag of its group (the byte-0 group is read
with `func_0066B17C`; group 0 means "always") being at least the minimum, and the time-of-day mask against
the current time zone; the last talk that matches wins. A talk with no variants and a redirect uses the text of
the talk with that group / minimum. `IEMessageSetupEx(rc, 0, serifu_flag, time_flag, exec_count)` is the quest
form used by `SetupQuestMessage` (serifu_flag 3..14 by quest stage).
Variants inside a talk are played one after another on repeat conversations (`GetEventExecCount`).

**Not proven in the emulator**: the exact tie-breaking of the selection and the meaning of the first-time byte
(read from the decompilation only). The text edit itself uses the proven text-bank path (docs/reference/EDITING.md).

## Events

An area script can take over a character: `TrgRCommand(10)` compares `rg_id` (= region character id) and calls
`StartEvent(IE_...)`. Those events show up in the Dialogue group as "Triggers an event" with an **Open script**
button. Events usually still call `IEMessageSetup(rc_id)` and then `IEChangeBlock("...")` to choose a text block,
so editing the character's conversations changes those too.

## Emulator attempts (not proven yet)

A test bank with every `npc_ie` text of region 21 (Heliodor) replaced by `ZZ` was staged and the Player save started
(`talk_test.py` pattern: `build_mod_members`, B presses to skip the welcome, then A). Findings:

* The **church priest does not use `npc_ie`**: pressing A in front of him shows the church bank's lines
  (`Church messages`), unchanged by the edit. Church, shop and inn staff are separate banks.
* Walking left in the nave towards Actor 006 (entity id 182, region 21) and pressing A did not open a dialogue
  in two attempts (position/facing not right). A reliable test needs a street NPC with a known spot in the open
  Heliodor street (`b002_001a`) and a path to it.

### PROVEN: an edited npc_ie line shows in the game

Test event (`script/b002`, love-letter branch, body replaced by `WaitFrame(200); IEMessageSetup(182); MessageLoop(-1);
MessageEnd(); return;`) with every text of `param/region/r021/npc_ie` replaced by `ZZ`: the message window showed
`Z`, `ZZ` (typed out) at frames 3184-3258 of the probe log (`out/emu/probe/tev_99549`). So `IEMessageSetup(character id)`
reads exactly the bank the editor's Dialogue group edits, and a bank rebuilt by `text_tool.rebuild_bank` loads.
Re-run with `StartFadeInDefault(); WaitAllFade();` before the message (`out/emu/probe/tev_99704`): ZZ again at frame 3473 and the scene is visible
(an event that returns without the fade-in leaves the screen black; that was the first test script, not the edit). Not yet proven: that pressing A on the NPC in the street picks the same talk.

## Blocks and Yes / No questions (decoded 2026-11-15, from the data and the scripts)

* A variant's `+8` points at a UTF-8 **block label** (`【はいの場合】`, `【いいえの場合】`, `【エマと結婚している場合】` ...), or is 0. The script
  switches to a labelled block by name: `IEChangeBlock("【はいの場合】")`. Unlabelled variants are the ones played in turn.
* Line record byte `+0x0A` says what follows the line: 0 end of the block, 1 next line, **3 a Yes / No question**
  (365 lines; the scripts have 323 `local result = MessageLoop(...); if (result == 0) {yes} else {no}` branches).
  2 / 8 / 9 / 128 are not decoded. Byte `+0x09` is 0xFF or a small number (unknown).
* The Yes / No window is the layout `win_yesno_3d` / `win_yesno_2d` (answers and cursor are in the layout).
* What an answer does beyond showing a block is code of the event (`tools/npc_talk.py event_info`).

## What the condition group is: the story chapter (decoded 2026-11-15)

The "flag group" of a talk record is a **scenario flag id**: the number scripts pass to `SetScenarioFlag(id, stage)` /
`GetScenarioFlag(id)`, and the row of `syscmn/scenario_id_list` (54 chapters: script area such as `a_010` + a title,
e.g. 0 = 勇者の旅立ち, 16 = 勇者ゆかりの郷ドゥルダ, 52 = エンディング; rows 31..51 are the post-game episodes). The minimum
is a **stage** of that chapter; area scripts set the stages mostly in `OnCutSceneEnd`. `gamecmn/story_<id>`
(the menu's "story so far") has one row per stage with the summary text, so every (chapter, stage) has the game's own
description. 0 = the chapter has begun, 34 = it is over, an unset flag reads 0xFF and matches nothing. Row 28 has no
name: `ScenarioToCPart` sets it, so "28 >= 0" means the third act. `tools/npc_talk.py scenarios()` exports all of
this into `npc_talks.json` (`scenarios`); the Inspector shows the names, a chapter / stage picker and the summary.

## Fixes and findings 2026-11-21

* **Text pointers are signed.** About half of all npc_ie line records point *backwards* (`0xFFFCB008`); `tools/npc_talk.py`
  read them unsigned, so 14,790 of 26,999 lines had no text in the editor (priests, shopkeepers ...). Fixed: 1,083 lines
  without text remain, and they are command steps with no text pointer.
* **The English patch pads strings with up to 7 `@`** after the terminator; `tools/bxon.py` accepted 2, so 2,160 strings
  of 325 banks (church_msg, shop_msg, npc_ie, cutscene text, skill names ...) were invisible in the Dialogues section.
  `text_tool.py` also kept a string hidden as "replaced by the patch" when another field still used it. Text banks:
  53,901 -> 56,061 strings; `text_tool.py verify`: all 792 banks still rebuild byte-identically.
* **Line byte +0x08 = service menu step** (no text): 7 shop, 8 church, 9 inn, 10 bank, 13 casino prize counter (read from
  which characters carry it; others 1, 21..27 not named). Exported as `m`. The old guess that `npc_list` row bytes 4..7 are
  shop / inn / bank flags was wrong (byte 4 is set on priests) and is removed. Byte 1 is the shop (`SHOPS.md`).
* **Church text** = `ui/common_*/church_msg`: 67 rows (steps) x 8 columns (priest styles; column 5 = Tickington's Tockle
  church). Row word +0x20: low byte 1 = Yes / No question, byte 2 = 1 = narration. Menu labels: `church_text` (Confession,
  Divination, Resurrection, Purification, Benediction, Rectification, Enable 3D, Switch to 2D, Save Code, Absolution, Quit,
  Draconian Quest). Which column a priest uses is not decoded (native code); the editor has a picker. The grouping of rows
  into submenus is read from the wording.
* Editor: a church step opens a **Church menu** section (menu options, every submenu step, the game talk window with the
  Yes / No window); the Dialogues section previews talk-type banks in the game talk window (old glyph box under
  "Glyph widths and line checks").
