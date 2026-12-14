#!/usr/bin/env python3
"""Build ``game_assets/layouts/layout_catalog.json``: categories, readable names,
cross-references, and code usages for every extracted BFLYT layout and BFLAN animation.

Inputs (read-only):
- ``game_assets/layouts/**/*.bflyt.json`` & ``*.bflan.json``
- ``game_assets/maps/area_names.json`` & ``level_labels.json``
- ``symbols.json``

Run:
    python tools/build_layout_catalog.py
"""
from __future__ import annotations

import json
import re
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LAYOUTS_DIR = ROOT / "game_assets" / "layouts"
MAPS_DIR = ROOT / "game_assets" / "maps"
SYMBOLS_PATH = ROOT / "symbols.json"
OUT_PATH = LAYOUTS_DIR / "layout_catalog.json"

# ---------------------------------------------------------------------------
# Categories: 7 Groups / 28 Subcategories
# ---------------------------------------------------------------------------
PACK_CATEGORY: dict[str, tuple[str, str]] = {
    "battle_3d": ("Battle", "3D Battle"),
    "battle_2d": ("Battle", "2D Battle"),
    "dive_dugeon_btl_2way": ("Battle", "Tickington Battle"),
    "common_3d": ("Menus & HUD", "3D Menus & HUD"),
    "common_2d": ("Menus & HUD", "2D Menus & HUD"),
    "common_2way": ("Menus & HUD", "Shared (2D & 3D)"),
    "compactcommon": ("Menus & HUD", "Compact & Tutorials"),
    "equip_3d": ("Menus & HUD", "Equipment"),
    "panel_3d": ("Menus & HUD", "Skill Panels"),
    "record_3d": ("Records & Story", "Battle Records"),
    "stamp_3d": ("Records & Story", "Mini Medal Album"),
    "memories_3d": ("Records & Story", "Memories (3D)"),
    "memories_2d": ("Records & Story", "Memories (2D)"),
    "present_3d": ("Records & Story", "Gifts & DLC"),
    "title": ("Title & Cinematics", "Title & Save/Load"),
    "logo_3d": ("Title & Cinematics", "Logos (3D & 2D)"),
    "logo_2d": ("Title & Cinematics", "Logos (3D & 2D)"),
    "cutscene_3d": ("Title & Cinematics", "Cutscenes"),
    "credit_3d": ("Title & Cinematics", "Credits"),
    "smith_3d": ("Minigames", "Fun-Size Forge"),
    "casino_slot_3d": ("Minigames", "Casino Slots"),
    "poker_3d": ("Minigames", "Casino Poker"),
    "roulette_3d": ("Minigames", "Casino Roulette"),
    "horseRace_3d": ("Minigames", "Horse Racing"),
    "dive_dugeon_2way": ("Tickington", "Altar & Echoes"),
    "stpass_3d": ("Tickington", "StreetPass & Tockles"),
}


def classify(rel_parts: tuple[str, ...], stem: str) -> tuple[str, str, str]:
    """Returns (pack_name, group, 'Group / Subcategory')."""
    if len(rel_parts) >= 4 and rel_parts[0] == "arcs" and rel_parts[1] == "ui":
        ui_pack = rel_parts[2]
        if ui_pack == "map":
            map_folder = rel_parts[3]
            if stem.startswith("icon_"):
                return map_folder, "Maps", "Maps / Map Marker Icons"
            if map_folder.startswith("world_map"):
                return map_folder, "Maps", "Maps / World Maps"
            if map_folder.endswith("_2d"):
                return map_folder, "Maps", "Maps / Area Maps (2D)"
            return map_folder, "Maps", "Maps / Area Maps (3D)"
        group, sub = PACK_CATEGORY.get(ui_pack, ("Menus & HUD", ui_pack))
        return ui_pack, group, f"{group} / {sub}"
    top = rel_parts[0] if rel_parts else "other"
    return top, "Menus & HUD", "Menus & HUD / Other"


# ---------------------------------------------------------------------------
# Automatic Human-Readable Naming
# ---------------------------------------------------------------------------
MAP_ICON_NAMES: dict[str, str] = {
    "icon_abarrier": "Barrier Marker",
    "icon_acamp": "Campsite Marker",
    "icon_acastle": "Castle Marker",
    "icon_acave": "Cave Marker",
    "icon_adive": "Tockle / Pastword Marker",
    "icon_ahut": "Shelter Marker",
    "icon_anpc_action": "NPC Action Marker",
    "icon_anpc_next": "Story Destination Marker",
    "icon_anpc_quest": "Quest Giver Marker",
    "icon_aship": "Ship Marker",
    "icon_aship2": "Ship Marker (Small)",
    "icon_atemple": "Temple Marker",
    "icon_atower": "Tower Marker",
    "icon_avillage": "Village Marker",
    "icon_bbank": "Bank Marker",
    "icon_bboat": "Boat Marker",
    "icon_bchurch": "Church Marker",
    "icon_binn": "Inn Marker",
    "icon_bitem": "Item Shop Marker",
    "icon_bivyA": "Sparkly Spot / Campfire A Marker",
    "icon_bivyB": "Sparkly Spot / Campfire B Marker",
    "icon_bkeshin": "Weathercow / Spirit Marker",
    "icon_bnpc": "NPC Marker",
    "icon_bprotection": "Armour Shop Marker",
    "icon_bpub": "Tavern Marker",
    "icon_bweapon": "Weapon Shop Marker",
    "icon_city": "City / Town Marker",
    "icon_gim_book_blue": "Blue Tome Gimmick Marker",
    "icon_gim_book_red": "Red Tome Gimmick Marker",
    "icon_gim_book_yellow": "Yellow Tome Gimmick Marker",
    "icon_gim_floor": "Floor Switch Marker",
    "icon_gim_warp": "Teleportal Marker",
    "icon_rider": "Mount Marker",
    "icon_stairs": "Stairs Marker",
    "icon_wbase": "World Map Marker Base (2D)",
    "icon_wbase2": "World Map Marker Base (3D)",
    "icon_wsea": "Sea Route Marker",
    "icon_wsky": "Sky Route / Cetacea Marker",
}

EXACT_STEM_NAMES: dict[str, str] = {
    "bank_2d_up": "Bank Screen (2D, Top)",
    "bank_3d_up": "Bank Screen (3D, Top)",
    "battle_2d_lw": "Battle Command Screen (2D, Bottom)",
    "battle_2d_up": "Battle Field HUD (2D, Top)",
    "battle_3d_lw": "Battle Command Screen (3D, Bottom)",
    "battle_3d_up": "Battle Field HUD (3D, Top)",
    "battle_3d_up_hud": "Battle Party & Enemy HUD (3D, Top)",
    "battle_up_3d_pop": "Battle Floating Popups Container (3D)",
    "callvip_2d_up": "VIP Tockle Call Screen (2D, Top)",
    "callvip_3d_up": "VIP Tockle Call Screen (3D, Top)",
    "capture_spirit_2d_up": "Tockle Recruitment Screen (2D, Top)",
    "capture_spirit_3d_up": "Tockle Recruitment Screen (3D, Top)",
    "casino_coin_shop_2d_up": "Casino Token Counter Screen (2D, Top)",
    "casino_coin_shop_3d_up": "Casino Token Counter Screen (3D, Top)",
    "casino_prize_2d_up": "Casino Prize Exchange Screen (2D, Top)",
    "casino_prize_3d_up": "Casino Prize Exchange Screen (3D, Top)",
    "compactcommon_3d_lw": "Compact Common Screen (3D, Bottom)",
    "compactcommon_3d_up": "Compact Common Screen (3D, Top)",
    "credit_3d_lw": "Staff Credits Screen (3D, Bottom)",
    "credit_3d_up": "Staff Credits Screen (3D, Top)",
    "dive_dngn_btl_3d_up": "Tickington Dungeon Battle HUD (Top)",
    "dive_dngn_btlhud_3d_up": "Tickington Battle Status HUD (Top)",
    "dive_dngn_btlmsg_3d_up": "Tickington Battle Message Banner (Top)",
    "dive_dngn_caption_3d_up": "Tickington Dungeon Caption (Top)",
    "dive_dngn_damage_3d_up": "Tickington Damage Display (Top)",
    "dive_dngn_logo_3d_up": "Tickington Pastworld Title Logo (Top)",
    "dive_dngn_main_3d_up": "Tickington Dungeon Exploration HUD (Top)",
    "dive_dngn_sklgauge_3d_up": "Tickington Skill Gauge (Top)",
    "dive_sortie_3d_up": "Tickington Tockle Squad Sortie (Top)",
    "equip_change_back_3d": "Equipment Change Background",
    "equip_change_front_3d": "Equipment Change Foreground",
    "hud_balloon_3d": "NPC Speech Bubble HUD",
    "hud_emotion_3d": "Emote Icon Bubble HUD",
    "hud_emotion_chara_3d": "Character Emote Bubble HUD",
    "item_details_3d": "Item Details Window",
    "kyoukai_2d_up": "Church Menu Screen (2D, Top)",
    "kyoukai_3d_up": "Church Menu Screen (3D, Top)",
    "location_2d_up": "Location Banner Screen (2D, Top)",
    "location_3d_up": "Location Banner Screen (3D, Top)",
    "logoBG_3d_up": "Title Logo Backdrop (3D, Top)",
    "logo_3d_up": "Title Logo Overlay (3D, Top)",
    "maincamp_2d_up": "Campsite Menu Screen (2D, Top)",
    "maincamp_3d_up": "Campsite Menu Screen (3D, Top)",
    "mainequip_2d_up": "Equipment Menu Screen (2D, Top)",
    "mainequip_3d_up": "Equipment Menu Screen (3D, Top)",
    "mainitem_2d_up": "Items Menu Screen (2D, Top)",
    "mainitem_3d_up": "Items Menu Screen (3D, Top)",
    "mainmenu_2d_lw": "Main Field Menu (2D, Bottom)",
    "mainmenu_2d_up": "Main Field Menu (2D, Top)",
    "mainmenu_3d_lw": "Main Field Menu (3D, Bottom)",
    "mainmenu_3d_up": "Main Field Menu (3D, Top)",
    "mainspell_2d_up": "Spells & Healing Menu Screen (2D, Top)",
    "mainspell_3d_up": "Spells & Healing Menu Screen (3D, Top)",
    "mainstatus_2d_lw": "Party Attributes Screen (2D, Bottom)",
    "mainstatus_2d_up": "Party Attributes Screen (2D, Top)",
    "mainstatus_3d_lw": "Party Attributes Screen (3D, Bottom)",
    "mainstatus_3d_up": "Party Attributes Screen (3D, Top)",
    "mainstrategy_2d_up": "Misc / Tactics Menu Screen (2D, Top)",
    "mainstrategy_3d_up": "Misc / Tactics Menu Screen (3D, Top)",
    "pop": "Floating Battle Popup Container",
    "pop_critical_num": "Critical Hit Damage Digits",
    "pop_damage": "HP Damage Popup",
    "pop_damage2": "Multi-Hit HP Damage Popup",
    "pop_damage_num": "HP Damage Digits",
    "pop_heal": "HP Recovery Popup",
    "pop_heal_num": "HP Recovery Digits",
    "pop_miss": "Miss / Evade Popup",
    "pop_mpdamage": "MP Damage Popup",
    "pop_mpdamage_num": "MP Damage Digits",
    "pop_mpheal": "MP Recovery Popup",
    "pop_mpheal_num": "MP Recovery Digits",
    "pre_dive_2d_up": "Altar of Echoes Entry Screen (2D, Top)",
    "pre_dive_3d_up": "Altar of Echoes Entry Screen (3D, Top)",
    "result_lvup": "Level Up Banner",
    "roulette_tip_win_rate_anim": "Roulette Payout Rate Tip",
    "shop_2d_up": "Shop Screen (2D, Top)",
    "shop_3d_up": "Shop Screen (3D, Top)",
    "smith_back": "Fun-Size Forge Backdrop",
    "smith_front": "Fun-Size Forge Foreground",
    "stpass_navi_2d_up": "StreetPass Guide Screen (2D, Top)",
    "stpass_navi_3d_up": "StreetPass Guide Screen (3D, Top)",
    "stpass_senreki_2d_lw": "StreetPass Records Screen (2D, Bottom)",
    "stpass_senreki_3d_lw": "StreetPass Records Screen (3D, Bottom)",
    "sysmessage_2d_up": "System Message Screen (2D, Top)",
    "sysmessage_3d_up": "System Message Screen (3D, Top)",
    "talk_2d_up": "Dialogue Overlay Screen (2D, Top)",
    "talk_3d_up": "Dialogue Overlay Screen (3D, Top)",
    "target": "Battle Target Reticle",
    "target_plural_3d": "Multi-Target Selector (3D)",
    "target_single_3d": "Single-Target Selector (3D)",
    "tutorial_2d_up": "Tutorial Screen (2D, Top)",
    "tutorial_3d_up": "Tutorial Screen (3D, Top)",
    "uma_2d_up": "Horse Racing Menu Screen (2D, Top)",
    "uma_3d_up": "Horse Racing Menu Screen (3D, Top)",
    "vehicle_2d_up": "Mount / Ship HUD Screen (2D, Top)",
    "vehicle_3d_up": "Mount / Ship HUD Screen (3D, Top)",
    "win_active_lw_3d": "Active Turn Border Glow (Bottom)",
    "win_active_up_3d": "Active Turn Border Glow (Top)",
    "win_fade_3d": "Screen Fade Overlay",
    "win_gold_2d": "Gold Counter Window (2D)",
    "win_gold_3d": "Gold Counter Window (3D)",
    "win_hp_2d": "HP Gauge Window (2D)",
    "win_hp_3d": "HP Gauge Window (3D)",
    "win_hpmp_2d": "HP & MP Gauge Window (2D)",
    "win_hpmp_3d": "HP & MP Gauge Window (3D)",
    "win_mp_2d": "MP Gauge Window (2D)",
    "win_mp_3d": "MP Gauge Window (3D)",
    "win_icon_check": "Checkmark Icon",
    "win_icon_check_2d": "Checkmark Icon (2D)",
    "win_loading_3d": "Loading Screen Overlay",
    "win_movie_txt_3d": "Cutscene Subtitles Window",
    "win_skip_3d": "Cutscene Skip Prompt",
    "win_talk_2d": "Dialogue Window (2D)",
    "win_talk_3d": "Dialogue Window (3D)",
    "win_talk_base_2d": "Dialogue Speaker Nameplate Frame (2D)",
    "win_talk_base_3d": "Dialogue Speaker Nameplate Frame (3D)",
    "win_talk_base_lw_2d": "Bottom-Screen Dialogue Nameplate Frame (2D)",
    "win_talk_fukubiki_2d": "Tombola Dialogue Window (2D)",
    "win_talk_fukubiki_3d": "Tombola Dialogue Window (3D)",
    "win_talk_lw_2d": "Bottom-Screen Dialogue Window (2D)",
    "win_yesno_2d": "Yes / No Prompt Window (2D)",
    "win_yesno_3d": "Yes / No Prompt Window (3D)",
    "win_yesno_lw_2d": "Bottom-Screen Yes / No Prompt (2D)",
}

WORD_MAP: dict[str, str] = {
    # Japanese DQXI domain terms
    "dougu": "Items",
    "fukuro": "Item Bag",
    "jumon": "Spells",
    "tokugi": "Abilities",
    "renkei": "Pep Powers",
    "sakusen": "Tactics & Misc",
    "tsuyosa": "Attributes",
    "sougae": "Equipment",
    "irekae": "Line-Up",
    "settei": "Settings",
    "kyoukai": "Church",
    "yadoya": "Inn",
    "bukiya": "Shop",
    "boushi": "Tockle Hat",
    "kaji": "Forge",
    "kaji2": "Forging",
    "senreki": "Battle Records",
    "stpass": "StreetPass",
    "dive": "Tickington",
    "dngn": "Dungeon",
    "uma": "Horse Racing",
    "racing": "Horse Racing",
    "houjyu": "Orbs",
    "soul": "Serpent's Soul",
    "hope": "Drustan's Wishes",
    "bind": "Draconian Quest",
    "fukubiki": "Tombola",
    "callvip": "VIP Tockle Call",
    "stamp": "Mini Medal Stamp",
    "stampLL": "Stamp (XL)",
    "stampL": "Stamp (L)",
    "stampM": "Stamp (M)",
    "stampS": "Stamp (S)",
    "training": "Wheel of Harma",
    "memories": "Memories",
    "past": "Altar of Echoes",
    "present": "Gifts & DLC",
    "load": "Save & Load",
    "talk": "Dialogue",
    "yesno": "Yes / No",
    "hpmp": "HP / MP",
    "gold": "Gold",
    "fade": "Fade",
    "skip": "Skip",
    "location": "Location Banner",
    "balloon": "Speech Bubble",
    "emotion": "Emote",
    "movie": "Cutscene",
    "slot": "Slots",
    "poker": "Poker",
    "roulette": "Roulette",
    "casino": "Casino",
    "credit": "Credits",
    "title": "Title",
    "logo": "Logo",
    "logoBG": "Logo Backdrop",
    "skill": "Skill Panel",
    "hibi": "Cracks",
    "atari": "Hit Glow",
    "panel": "Skill Panel",
    "equip": "Equipment",
    "bank": "Bank",
    "camp": "Campsite",
    "tutorial": "Tutorial",
    "sysmessage": "System Message",
    "dungeon": "Dungeon",
    "common": "Common",
    "map": "Map",
    "monster": "Monsters",
    "quest": "Quests",
    "recipe": "Recipes",
    "buki": "Weapons",
    "bougu": "Armour",
    "accessory": "Accessories",
    "history": "Story Log",
    "record": "Play Stats",
    "itemget": "Item Reward",
    "coinget": "Token Payout",
    "jackpot": "Jackpot",
    "belt": "Slot Reel",
    "freespin": "Free Spins",
    "metalchange": "Metal Mode",
    "slimeknight": "Slime Knight",
    "slime": "Slime",
    "angel": "Angel",
    "king": "King Slime",
    "tower": "Tower",
    "bar": "BAR",
    "box": "Chest",
    "seven": "777",
    "queen": "Queen",
    "rot": "Spin",
    "lamp": "Lamp",
    "bet": "Bet",
    "plate": "Plate",
    "display": "Display",
    "side": "Side",
    "num": "Counter",
    "numA": "Counter A",
    "numB": "Counter B",
    "card": "Cards",
    "key": "Key",
    "cursor": "Cursor",
    "caption": "Caption",
    "command": "Command",
    "enemy": "Enemy",
    "party": "Party",
    "result": "Results",
    "state": "Status Effects",
    "target": "Target",
    "message": "Message",
    "message2": "Message (Alt)",
    "mode": "Mode",
    "mode2": "Mode (Alt)",
    "operation": "Controls",
    "operation2": "Controls (Alt)",
    "how": "Controls Hint",
    "guide": "Guide",
    "sort": "Sort",
    "sort2": "Sort (Alt)",
    "sort3": "Sort (Type 3)",
    "lineup": "Lineup",
    "have": "Owned",
    "hand": "Inventory Hand",
    "details": "Details",
    "detail": "Details",
    "param": "Stats",
    "profile": "Profile",
    "config": "Config",
    "place": "Destination",
    "scenario": "Chapter",
    "story": "Story",
    "save": "Save Slot",
    "save2": "Save Slot 2",
    "caution": "Warning",
    "chara": "Character",
    "default": "Default",
    "mask": "Mask",
    "keyboard": "Keyboard",
    "name": "Name Entry",
    "c": "Complete",
    "complete": "Complete",
    "prize": "Prizes",
    "coin": "Tokens",
    "calllist": "Call List",
    "capture": "Capture",
    "continue": "Continue",
    "dragonquest": "DQ Title",
    "peaple": "Visitor List",
    "region": "Region",
    "rank": "Rank",
    "sex": "Gender",
    "sortie": "Sortie",
    "start": "Start",
    "stock": "Stock",
    "type": "Type",
    "warning": "Warning",
    "age": "Age",
    "album": "Album",
    "birthday": "Birthday",
    "gauge": "Gauge",
    "critical": "Critical",
    "power": "Power",
    "overlap": "Overlay",
    "material": "Materials",
    "pop": "Popup",
    "pop2": "Popup (Alt)",
    "lock": "Locked",
    "line": "Line",
    "change": "Swap",
    "get": "Acquire",
    "point": "Points",
    "reset": "Rectify / Reset",
    "status": "Status",
    "arrow": "Arrow",
    "hud": "HUD",
    "scroll": "Scroll",
    "time": "Time of Day",
    "check": "Check",
    "color": "Colour",
    "com": "Command",
    "move": "Move",
    "hp": "HP",
    "hp2": "HP (Alt)",
    "text": "Text",
    "txt": "Text",
    "tex": "Texture",
    "txtB": "Text B",
    "txtC2": "Text C2",
    "txtE2": "Text E2",
    "lineA": "Divider Line A",
    "lineB": "Divider Line B",
    "pict": "Picture",
    "copyright": "Copyright",
    "effect": "Effect",
    "bg": "Background",
    "frame": "Frame",
    "main": "Main",
    "select": "Select",
    "list": "List",
    "icon": "Icon",
    "btl": "Battle",
    "btlhud": "Battle HUD",
    "btlmsg": "Battle Message",
    "sklgauge": "Skill Gauge",
    "hero": "Luminary",
    "camu": "Erik",
    "velonica": "Veronica",
    "sena": "Serena",
    "sena2": "Serena (Act 2)",
    "sylvia": "Sylvando",
    "rou": "Rab",
    "martina": "Jade",
    "graig": "Hendrik",
    "n": "Normal",
    "m": "Metal",
    "l": "Large",
    "s": "Small",
    "s2": "Small (Alt)",
    "top": "Top",
    "bottom": "Bottom",
    "center": "Center",
}

ANIM_SUFFIX_WORDS: dict[str, str] = {
    "in": "Enter",
    "out": "Exit",
    "open": "Open",
    "close": "Close",
    "loop": "Loop",
    "wait": "Idle",
    "select": "Selected",
    "unselect": "Deselected",
    "disabled": "Disabled",
    "enable": "Enabled",
    "decide": "Confirm",
    "cancel": "Cancel",
    "on": "On",
    "off": "Off",
    "start": "Start",
    "end": "End",
    "stop": "Stop",
    "cursor": "Cursor",
    "flash": "Flash",
    "hit": "Hit",
    "miss": "Miss",
    "critical": "Critical",
    "damage": "Damage",
    "heal": "Heal",
    "poor": "Low / Weak",
    "good": "Good",
    "great": "Great",
    "perfect": "Perfect",
    "up": "Up",
    "down": "Down",
    "left": "Left",
    "right": "Right",
    "next": "Next",
    "prev": "Previous",
    "page": "Page",
    "push": "Press",
    "rot": "Spin",
    "change": "Change",
    "clear": "Clear",
    "get": "Acquire",
    "lose": "Lose",
    "win": "Win",
    "bonus": "Bonus",
    "fever": "Fever",
    "jackpot": "Jackpot",
    "reach": "Near Miss",
    "active": "Active",
    "inactive": "Inactive",
    "show": "Show",
    "hide": "Hide",
    "fadein": "Fade In",
    "fadeout": "Fade Out",
}

PREFIX_KIND: dict[str, str] = {
    "win": "Window",
    "menu": "Menu",
}


def humanize_token(tok: str) -> str:
    if tok in WORD_MAP:
        return WORD_MAP[tok]
    # Split trailing digits/type suffix like select2, stock1, quest2, dive2, typeB
    m = re.match(r"^([a-zA-Z]+?)(\d+)$", tok)
    if m and m.group(1) in WORD_MAP:
        return f"{WORD_MAP[m.group(1)]} {m.group(2)}"
    m2 = re.match(r"^type([A-Z])$", tok)
    if m2:
        return f"Layout {m2.group(1)}"
    m3 = re.match(r"^bg(\d+)$", tok)
    if m3:
        return f"Background {m3.group(1)}"
    m4 = re.match(r"^plate(\d+)$", tok)
    if m4:
        return f"Stamp Card Page {m4.group(1)}"
    m5 = re.match(r"^region(\d+)$", tok)
    if m5:
        return f"Region {m5.group(1)}"
    m6 = re.match(r"^birthday(\d+)$", tok)
    if m6:
        return f"Birthday {m6.group(1)}"
    m7 = re.match(r"^jackpot(\d+)$", tok)
    if m7:
        return f"Jackpot Stage {m7.group(1)}"
    m8 = re.match(r"^bet(\d+)$", tok)
    if m8:
        return f"Bet {m8.group(1)}"
    m9 = re.match(r"^skill(\d+)$", tok)
    if m9:
        return f"Skill {m9.group(1)}"
    m10 = re.match(r"^tutorial(\d+)$", tok)
    if m10:
        return f"Tutorial {m10.group(1)}"
    return tok.replace("_", " ").title()


def name_non_map_layout(stem: str) -> tuple[str, str, str]:
    """Returns (display_name, screen, mode) for a non-map BFLYT stem."""
    if stem in EXACT_STEM_NAMES:
        mode = "2d" if "_2d" in stem else ("3d" if "_3d" in stem else "shared")
        screen = "top" if stem.endswith("_up") or "_up_" in stem else (
            "bottom" if stem.endswith("_lw") or "_lw_" in stem else "part"
        )
        return EXACT_STEM_NAMES[stem], screen, mode

    tokens = stem.split("_")
    mode = "shared"
    if "2d" in tokens:
        mode = "2d"
    elif "3d" in tokens:
        mode = "3d"

    screen = "part"
    if "up" in tokens:
        screen = "top"
    elif "lw" in tokens:
        screen = "bottom"

    # Special pattern: common_<2d|3d>_<up|lw>_<topic>
    if len(tokens) >= 3 and tokens[0] == "common" and tokens[1] in ("2d", "3d") and tokens[2] in ("up", "lw"):
        rest = [humanize_token(t) for t in tokens[3:]]
        topic = " ".join(rest) if rest else "Common Base"
        scr_txt = "Top" if tokens[2] == "up" else "Bottom"
        return f"{topic} Screen ({tokens[1].upper()}, {scr_txt})", screen, mode

    # Remove trailing mode token if present
    work = list(tokens)
    if work and work[-1] in ("2d", "3d"):
        work.pop()

    # Prefix kind (win_ / menu_)
    kind_suffix = ""
    if work and work[0] in PREFIX_KIND:
        kind_suffix = PREFIX_KIND[work.pop(0)]

    # Strip redundant screen marker inside tokens if already recorded
    clean_parts: list[str] = []
    for t in work:
        if t in ("up", "lw") and screen != "part":
            continue
        clean_parts.append(humanize_token(t))

    title = " ".join(clean_parts).strip() or stem
    if kind_suffix and kind_suffix.lower() not in title.lower():
        title = f"{title} {kind_suffix}"

    tags: list[str] = []
    if mode != "shared":
        tags.append(mode.upper())
    if screen == "top":
        tags.append("Top")
    elif screen == "bottom":
        tags.append("Bottom")
    if tags:
        title = f"{title} ({', '.join(tags)})"
    return title, screen, mode


def lookup_area_title(area_code: str, level_labels: dict, area_names: dict) -> str:
    low = area_code.lower()
    group = low.split("_")[0]
    if group == "w001":
        sub = low.split("_")[1] if "_" in low else ""
        return f"Erdrea Overworld (2D) · {sub}" if sub else "Erdrea Overworld (2D)"
    if group == "w002":
        sub = low.split("_")[1] if "_" in low else ""
        return f"Erdrea Overworld (3D) · {sub}" if sub else "Erdrea Overworld (3D)"
    lbl = level_labels.get(low)
    if lbl and lbl.get("title"):
        return lbl["title"]
    if low in area_names:
        return area_names[low]
    base_name = area_names.get(group, area_code)
    m = re.match(r"^[a-z]\d+_(\d+)([a-z]?)$", low)
    if m:
        sub = int(m.group(1))
        var = m.group(2)
        if low.startswith("b") and 100 <= sub < 200:
            return f"{base_name} · interior {sub - 100}{var}"
        if low.startswith("b") and sub < 100:
            return f"{base_name} · outdoors {sub}{var}"
        return f"{base_name} · area {m.group(1)}{var}"
    return base_name


def short_area_title(title: str) -> str:
    for sep in (" · door from ", " · variant "):
        if sep in title:
            title = title.split(sep, 1)[0]
    return title


def name_map_layout(pack_name: str, stem: str, level_labels: dict, area_names: dict) -> tuple[str, str, str, str | None]:
    """Returns (display_name, screen, mode, area_code)."""
    mode = "2d" if pack_name.endswith("_2d") else ("3d" if pack_name.endswith("_3d") else "shared")
    base_pack = re.sub(r"_(2d|3d)$", "", pack_name)

    if base_pack == "world_map_a":
        area_title = "Erdrea World Map (Normal)"
        area_code = None
    elif base_pack == "world_map_b":
        area_title = "Erdrea World Map (Act 3 / Dark)"
        area_code = None
    else:
        area_code = base_pack
        area_title = lookup_area_title(area_code, level_labels, area_names)

    concise = short_area_title(area_title)
    if stem in MAP_ICON_NAMES:
        return f"{MAP_ICON_NAMES[stem]} · {concise}", "part", mode, area_code
    if stem == "nomap":
        return f"No Map Placeholder · {concise}", "bottom", mode, area_code
    if stem == pack_name or stem == base_pack:
        return f"{area_title} ({mode.upper()} Map)", "bottom", mode, area_code

    # Floor / sub-variant map such as b003_001a_02
    m = re.match(r"^([a-z]\d+_\d+[a-z]?)_(\d+)$", stem)
    if m:
        sub_title = lookup_area_title(m.group(1), level_labels, area_names)
        return f"{sub_title} · Layer {int(m.group(2))} ({mode.upper()} Map)", "bottom", mode, m.group(1)

    # Fallback: specific room code inside another pack
    if re.match(r"^[a-z]\d+_\d+[a-z]?$", stem):
        sub_title = lookup_area_title(stem, level_labels, area_names)
        return f"{sub_title} ({mode.upper()} Map)", "bottom", mode, stem

    return f"{stem} · {area_title}", "bottom", mode, area_code


def humanize_anim_suffix(suffix: str) -> str:
    m = re.match(r"^name(\d+)$", suffix)
    if m:
        return f"Nameplate Width ({m.group(1)} chars)"
    m2 = re.match(r"^state(\d+)$", suffix)
    if m2:
        return f"State {m2.group(1)}"
    toks = suffix.split("_")
    out = []
    for t in toks:
        if t in ANIM_SUFFIX_WORDS:
            out.append(ANIM_SUFFIX_WORDS[t])
        elif t in WORD_MAP:
            out.append(WORD_MAP[t])
        elif re.match(r"^[a-zA-Z]+\d+$", t):
            out.append(humanize_token(t))
        else:
            out.append(t.capitalize())
    return " ".join(out)


def extract_bflyt_meta(doc: dict) -> tuple[float, float, int, list[str], list[str]]:
    lyt = doc.get("layout", {})
    w = float(lyt.get("width", 400.0))
    h = float(lyt.get("height", 240.0))
    panes = doc.get("panes", [])

    parts: list[str] = []
    for s in doc.get("raw_sections", []):
        if s.get("magic") == "prt1":
            b = bytes.fromhex(s.get("payload_hex", ""))
            part = b[0x58:].split(b"\0", 1)[0].decode("ascii", "replace")
            if part and part not in parts:
                parts.append(part)

    texts: list[str] = []
    for pane in panes:
        if pane.get("type") == "txt1":
            t = (pane.get("text") or "").strip().replace("\r", " ").replace("\n", " ")
            if t and not re.fullmatch(r"[X0-9/:.\-+\s]+", t) and t not in texts:
                texts.append(t[:48])
                if len(texts) >= 3:
                    break
    return w, h, len(panes), parts, texts


def build_symbol_lookup() -> tuple[dict[str, list[dict]], dict[str, list[dict]]]:
    """Pre-indexes symbols.json by exact layout token occurrences."""
    if not SYMBOLS_PATH.is_file():
        return {}, {}
    syms = json.loads(SYMBOLS_PATH.read_text(encoding="utf-8")).get("symbols", [])
    by_token: dict[str, list[dict]] = defaultdict(list)
    token_re = re.compile(r"[a-zA-Z0-9_]{4,}")
    for sym in syms:
        if sym.get("type") != "function":
            continue
        name = sym.get("name", "")
        summary = str(sym.get("summary") or sym.get("description") or "").strip()
        evidence = str(sym.get("evidence") or "")
        blob = f"{name} {summary} {evidence}"
        seen = set()
        for tok in token_re.findall(blob):
            low = tok.lower()
            if low.endswith(".bflyt"):
                low = low[:-6]
            if low in seen:
                continue
            seen.add(low)
            if any(k in low for k in ("_2d", "_3d", "_up", "_lw", "win_", "menu_", "pop_", "battle_", "dive_", "smith_", "poker_", "roulette_", "slot_")):
                if len(by_token[low]) < 8:
                    by_token[low].append({
                        "func": name,
                        "summary": summary[:140] + ("…" if len(summary) > 140 else ""),
                    })
    return by_token, {}


def main() -> int:
    area_names = json.loads((MAPS_DIR / "area_names.json").read_text(encoding="utf-8")) if (MAPS_DIR / "area_names.json").is_file() else {}
    level_labels = json.loads((MAPS_DIR / "level_labels.json").read_text(encoding="utf-8")).get("levels", {}) if (MAPS_DIR / "level_labels.json").is_file() else {}
    sym_tokens, _ = build_symbol_lookup()

    all_files = sorted(LAYOUTS_DIR.rglob("*.json"))
    bflyt_files: list[Path] = []
    bflan_files: list[Path] = []
    for p in all_files:
        if p.name == "layout_catalog.json":
            continue
        if p.name.endswith(".bflyt.json") or p.name.endswith(".layout.json"):
            bflyt_files.append(p)
        elif p.name.endswith(".bflan.json") or p.name.endswith(".anim.json"):
            bflan_files.append(p)

    # Index BFLYT by arc dir & stem for part resolution and BFLAN pairing
    bflyts_by_arc: dict[str, dict[str, str]] = defaultdict(dict)
    bflyts_by_stem: dict[str, list[str]] = defaultdict(list)
    raw_entries: dict[str, dict] = {}
    parts_raw: dict[str, list[str]] = {}

    for p in bflyt_files:
        rel = p.relative_to(LAYOUTS_DIR).as_posix()
        rel_parts = Path(rel).parts
        stem = p.name.removesuffix(".bflyt.json").removesuffix(".layout.json")
        arc_dir = p.parent.parent.relative_to(LAYOUTS_DIR).as_posix()
        pack_name, group, category = classify(rel_parts, stem)

        doc = json.loads(p.read_text(encoding="utf-8"))
        w, h, pane_cnt, prt_names, sample_text = extract_bflyt_meta(doc)

        if group == "Maps":
            display_name, screen, mode, area_code = name_map_layout(pack_name, stem, level_labels, area_names)
        else:
            display_name, screen, mode = name_non_map_layout(stem)
            area_code = None

        ui_pack = rel_parts[2] if len(rel_parts) >= 3 and rel_parts[0] == "arcs" and rel_parts[1] == "ui" else pack_name
        if ui_pack == "map":
            pack_file = f"romfs/ui/map/{pack_name}.pack"
            arc_member = f"{pack_name}.arc"
        elif len(rel_parts) >= 3 and rel_parts[0] == "arcs" and rel_parts[1] == "ui":
            pack_file = f"romfs/ui/{ui_pack}.pack"
            arc_member = f"{ui_pack}.arc"
        else:
            pack_file = ""
            arc_member = ""

        # Code references
        base_stem = re.sub(r"_(2d|3d)$", "", stem)
        code_refs = list(sym_tokens.get(stem.lower(), []))
        if not code_refs and base_stem != stem and len(base_stem) >= 6:
            code_refs = list(sym_tokens.get(base_stem.lower(), []))
        code_refs = code_refs[:6]

        raw_entries[rel] = {
            "kind": "layout",
            "pack": pack_name,
            "arc_dir": arc_dir,
            "ui_group": ui_pack,
            "group": group,
            "category": category,
            "display_name": display_name,
            "stem": stem,
            "screen": screen,
            "mode": mode,
            "area": area_code,
            "pack_file": pack_file,
            "arc_member": arc_member,
            "width": w,
            "height": h,
            "pane_count": pane_cnt,
            "uses_parts": [],
            "used_by": [],
            "animations": [],
            "also_in": [],
            "code_refs": code_refs,
            "sample_text": sample_text,
        }
        parts_raw[rel] = prt_names
        bflyts_by_arc[arc_dir][stem] = rel
        bflyts_by_stem[stem].append(rel)

    # Resolve part dependencies (local arc first, then common_2d/3d/2way, then any)
    def resolve_part(from_arc: str, part_stem: str) -> str | None:
        if part_stem in bflyts_by_arc.get(from_arc, {}):
            return bflyts_by_arc[from_arc][part_stem]
        for fallback_arc in ("arcs/ui/common_3d/common_3d", "arcs/ui/common_2d/common_2d", "arcs/ui/common_2way/common_2way"):
            if part_stem in bflyts_by_arc.get(fallback_arc, {}):
                return bflyts_by_arc[fallback_arc][part_stem]
        cands = bflyts_by_stem.get(part_stem, [])
        return cands[0] if cands else None

    for rel, prt_names in parts_raw.items():
        arc_dir = raw_entries[rel]["arc_dir"]
        for pname in prt_names:
            target_rel = resolve_part(arc_dir, pname)
            if target_rel:
                raw_entries[rel]["uses_parts"].append(target_rel)
                raw_entries[target_rel]["used_by"].append(rel)

    # Populate also_in (skip map icons to avoid 358-element lists on every icon)
    for rel, entry in raw_entries.items():
        if entry["category"] == "Maps / Map Marker Icons":
            continue
        siblings = [r for r in bflyts_by_stem.get(entry["stem"], []) if r != rel]
        entry["also_in"] = siblings[:16]

    # Pair all BFLAN animations with their target BFLYT in the same archive
    for p in bflan_files:
        rel = p.relative_to(LAYOUTS_DIR).as_posix()
        rel_parts = Path(rel).parts
        stem = p.name.removesuffix(".bflan.json").removesuffix(".anim.json")
        arc_dir = p.parent.parent.relative_to(LAYOUTS_DIR).as_posix()
        pack_name, group, category = classify(rel_parts, stem)

        arc_lyts = bflyts_by_arc.get(arc_dir, {})
        matches = [c for c in arc_lyts if stem == c or stem.startswith(c + "_")]
        target_stem = max(matches, key=len) if matches else None
        target_rel = arc_lyts.get(target_stem) if target_stem else None

        if target_rel:
            parent_entry = raw_entries[target_rel]
            parent_entry["animations"].append(rel)
            suffix = stem[len(target_stem):].lstrip("_")
            anim_label = humanize_anim_suffix(suffix) if suffix else "Base Animation"
            display_name = f"{parent_entry['display_name']} — Anim: {anim_label}"
            mode = parent_entry["mode"]
            area_code = parent_entry["area"]
            pack_file = parent_entry["pack_file"]
            arc_member = parent_entry["arc_member"]
            w = parent_entry["width"]
            h = parent_entry["height"]
        else:
            display_name = f"{stem} (Animation)"
            mode = "2d" if "_2d" in stem else ("3d" if "_3d" in stem else "shared")
            area_code = None
            pack_file = ""
            arc_member = ""
            w, h = 400.0, 240.0

        raw_entries[rel] = {
            "kind": "anim",
            "pack": pack_name,
            "arc_dir": arc_dir,
            "ui_group": rel_parts[2] if len(rel_parts) >= 3 and rel_parts[0] == "arcs" and rel_parts[1] == "ui" else pack_name,
            "group": group,
            "category": category,
            "display_name": display_name,
            "stem": stem,
            "screen": "anim",
            "mode": mode,
            "area": area_code,
            "pack_file": pack_file,
            "arc_member": arc_member,
            "width": w,
            "height": h,
            "pane_count": 0,
            "uses_parts": [],
            "used_by": [],
            "animations": [],
            "target_layout": target_rel,
            "also_in": [],
            "code_refs": [],
            "sample_text": [],
        }

    # Sort deterministically
    for entry in raw_entries.values():
        entry["used_by"].sort()
        entry["animations"].sort()

    catalog = {
        "format": "dqxi-layout-catalog-v1",
        "count": len(raw_entries),
        "entries": dict(sorted(raw_entries.items())),
    }
    OUT_PATH.write_text(json.dumps(catalog, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
    size_kb = OUT_PATH.stat().st_size / 1024.0
    print(f"Wrote {len(raw_entries)} entries to {OUT_PATH} ({size_kb:.1f} KB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
