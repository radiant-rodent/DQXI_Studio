//! What the item table's bytes mean, in words the Items editor can show.
//!
//! The values come from tools/table_schemas.json (`item_kind`, `use_effect`, `use_target`, `equip_slot`)
//! and were read off the retail rows: every label below names the retail items that carry it.

use std::path::Path;

/// `item_kind` (+0x0C): what sort of thing the item is. One value per icon family.
pub const KINDS: &[(u8, &str, &str)] = &[
    (0, "Consumable", "Medicine, seeds, wings: things you use from the bag"),
    (1, "Ore", "Crafting material (Iron ore, Gold bar)"),
    (2, "Wood", "Crafting material"),
    (3, "Cloth", "Crafting material"),
    (4, "Jewel", "Crafting material"),
    (5, "Leather", "Crafting material"),
    (6, "Bone", "Crafting material"),
    (7, "Stone", "Crafting material"),
    (8, "Other material", "Crafting material"),
    (9, "Key item", "Story items; most cannot be sold"),
    (10, "Recipe book", "Teaches forge recipes"),
    (11, "Sword", "One-handed weapon"),
    (12, "Knife", "One-handed weapon"),
    (13, "Axe", "One-handed weapon"),
    (14, "Wand", "One-handed weapon"),
    (15, "Boomerang", "One-handed weapon, hits every enemy"),
    (16, "Greatsword", "Two-handed weapon"),
    (17, "Claws", "Two-handed weapon"),
    (18, "Spear", "Two-handed weapon"),
    (19, "Whip", "Two-handed weapon, hits a group"),
    (20, "Staff", "Two-handed weapon"),
    (21, "Shield", "Worn on the arm"),
    (22, "Large shield", "Worn on the arm"),
    (23, "Hat", "Worn on the head"),
    (24, "Helmet", "Worn on the head"),
    (25, "Clothes", "Worn on the body"),
    (26, "Armour", "Worn on the body"),
    (27, "Robe", "Worn on the body"),
    (28, "Face accessory", "Glasses, masks"),
    (29, "Necklace", "Accessory"),
    (30, "Ring", "Accessory"),
    (31, "Gloves", "Accessory"),
    (32, "Bracer", "Accessory"),
    (33, "Footwear", "Accessory"),
    (34, "Other accessory", "Accessory"),
    (36, "Outfit piece", "Dress-up look (ribbons, cat ears)"),
    (37, "Mini medal", "Collected for the medal school"),
    (38, "Perfectionist's pearl", ""),
    (39, "Casino token", ""),
];

pub fn kind_name(kind: i64) -> String {
    KINDS.iter().find(|k| k.0 as i64 == kind).map(|k| k.1.to_string()).unwrap_or_else(|| format!("Type {kind}"))
}

/// Groups for the type picker, in the order a person thinks of them.
pub const KIND_GROUPS: &[(&str, std::ops::RangeInclusive<u8>)] = &[
    ("Use from the bag", 0..=0),
    ("Weapons", 11..=20),
    ("Armour", 21..=27),
    ("Accessories", 28..=36),
    ("Materials", 1..=8),
    ("Other", 9..=10),
    ("Other", 37..=39),
];

/// The `equip_slot` (+0x29) value the game expects for an item kind. `None`: the kind is not equipment.
pub fn slot_for_kind(kind: u8) -> Option<u8> {
    match kind {
        11..=20 => Some(kind - 11),
        21 => Some(10),
        22 => Some(11),
        23 | 24 => Some(12),
        25..=27 => Some(13),
        28..=34 => Some(14),
        _ => None,
    }
}

pub fn slot_name(slot: i64) -> &'static str {
    match slot {
        0..=4 => "one hand",
        5..=9 => "both hands",
        10 | 11 => "shield arm",
        12 => "head",
        13 => "body",
        14 => "accessory slot",
        _ => "nothing (cannot be equipped)",
    }
}

/// `use_effect` (+0x11): what using the item outside battle does. `amount` says how the amount is read.
#[derive(Clone, Copy, PartialEq)]
pub enum Amount {
    None,
    Heal,
    Stat,
}

pub const USE_EFFECTS: &[(u8, &str, Amount, &str)] = &[
    (0, "Nothing (outside battle)", Amount::None, "Moonwort bulb, Coagulant (they only work in a fight)"),
    (1, "Restore HP", Amount::Heal, "Medicinal herb, Yggdrasil dew"),
    (7, "Restore MP", Amount::Heal, "Magic water, Elfin elixir, Prayer ring"),
    (8, "Cure poison", Amount::None, "Antidotal herb"),
    (2, "Cure poison and restore HP", Amount::Heal, "Strong antidote"),
    (3, "Cure paralysis and restore HP", Amount::Heal, "Softwort, Lunaria"),
    (4, "Cure poison + paralysis and restore HP", Amount::Heal, "Panacea"),
    (5, "Cure every ailment and restore HP", Amount::Heal, "Perfect panacea"),
    (6, "Revive a fallen ally", Amount::None, "Yggdrasil leaf"),
    (12, "Keep weak monsters away", Amount::Stat, "Holy water"),
    (13, "Fly back to where you last prayed", Amount::None, "Chimaera wing, Hermes' hat"),
    (22, "Raise max HP for good", Amount::Stat, "Seed of life"),
    (23, "Raise max MP for good", Amount::Stat, "Seed of magic"),
    (24, "Raise strength for good", Amount::Stat, "Seed of strength"),
    (25, "Raise deftness for good", Amount::Stat, "Seed of deftness"),
    (26, "Raise agility for good", Amount::Stat, "Seed of agility"),
    (27, "Raise defence for good", Amount::Stat, "Seed of defence"),
    (28, "Raise magical might for good", Amount::Stat, "Seed of sorcery"),
    (29, "Raise magical mending for good", Amount::Stat, "Seed of therapeusis"),
    (30, "Raise charm for good", Amount::Stat, "Pretty betsy"),
    (31, "Grant skill points", Amount::Stat, "Seed of skill"),
    (32, "Play Lorelei's harp (sea light pillars)", Amount::None, "Lorelei's harp"),
    (33, "Call Cetacea", Amount::None, "Calamus flute"),
    (34, "Open the medal album", Amount::None, "Album de medailles"),
    (35, "Ring the monster bell (lure monsters)", Amount::None, "Monster bell"),
    (40, "Sea queen's conch", Amount::None, "Sea queen's conch"),
    (41, "Show nearby loot", Amount::None, "Noah's archive"),
    (42, "Glow near an Orb", Amount::None, "Rainbough"),
    (43, "Draw the tombola", Amount::None, "Tombola ticket"),
];

pub fn use_effect(id: i64) -> Option<&'static (u8, &'static str, Amount, &'static str)> {
    USE_EFFECTS.iter().find(|e| e.0 as i64 == id)
}

pub fn use_effect_name(id: i64) -> String {
    use_effect(id).map(|e| e.1.to_string()).unwrap_or_else(|| format!("Unknown effect #{id}"))
}

pub const TARGETS: &[(u8, &str)] = &[(4, "one ally"), (7, "the whole party"), (0, "nobody (the user)")];

pub fn target_name(t: i64) -> String {
    TARGETS.iter().find(|x| x.0 as i64 == t).map(|x| x.1.to_string()).unwrap_or_else(|| format!("target #{t}"))
}

/// One sentence: what using the item does ("Restores 30-40 HP to one ally").
pub fn use_sentence(effect: i64, amount: i64, variance: i64, target: i64) -> String {
    let Some(e) = use_effect(effect) else { return use_effect_name(effect) };
    let who = match target {
        4 => " to one ally",
        7 => " to the whole party",
        _ => "",
    };
    match (e.0, e.2) {
        (0, _) => "Does nothing outside battle".into(),
        (_, Amount::Heal) => {
            let what = if e.0 == 7 { "MP" } else { "HP" };
            let range = if amount >= 999 {
                format!("all {what}")
            } else if variance > 0 {
                format!("{}\u{2013}{} {what}", (amount - variance).max(0), amount + variance)
            } else {
                format!("{amount} {what}")
            };
            if e.0 == 1 || e.0 == 7 {
                format!("Restores {range}{who}")
            } else {
                format!("{}, restores {range}{who}", e.1.split(" and ").next().unwrap_or(e.1))
            }
        }
        (_, Amount::Stat) if (22..=31).contains(&e.0) => format!("{} (+{amount})", e.1),
        _ => format!("{}{who}", e.1),
    }
}

/// Special-effect names straight from the game's own text table (gamecmn/item_add_effect_text):
/// row N names effect id N, the way the equipment screen prints it.
pub fn load_effect_names(root: &Path) -> Vec<String> {
    let path = root.join("game_assets/tables/packs/gamecmn/item_add_effect_text.json");
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    v["root"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|r| r["+0x00"]["$string"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" "))
                .collect()
        })
        .unwrap_or_default()
}

/// Model codes by res_model3d row, which is what item rows store (1070 -> "w0100", as
/// tools.weapon_model reads it). The code is a short string the JSON dump keeps as a hex preview.
pub fn load_model_codes(root: &Path) -> Vec<String> {
    let path = root.join("game_assets/tables/packs/gamecmn/res_model3d.json");
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    v["root"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|r| match (r["+0x00"]["$string"].as_str(), r["+0x00"]["$preview"].as_str()) {
            (Some(s), _) => s.to_string(),
            (None, Some(hex)) => {
                let bytes: Vec<u8> = (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
                String::from_utf8_lossy(bytes.split(|b| *b == 0).next().unwrap_or_default()).into_owned()
            }
            _ => String::new(),
        })
        .collect()
}

pub const VARIANT_LETTERS: [&str; 4] = ["a", "b", "c", "d"];

/// What a battle effect does with its numbers.
#[derive(Clone, Copy, PartialEq)]
pub enum BattleNum {
    /// power = HP / MP / damage, with a random spread
    Amount,
    /// power = success chance in percent
    Chance,
    /// the numbers are not used
    None,
}

/// `battle_effect` (battlecmn/battle_item +0xCE): what using the item in a fight does. Ids shared with the
/// field `use_effect` mean the same thing there (1 HP, 6 revive, 7 MP, 8 cure poison); the others are named
/// after the retail items' own descriptions.
pub const BATTLE_EFFECTS: &[(u8, &str, BattleNum, &str)] = &[
    (1, "Restore HP", BattleNum::Amount, "Medicinal herb, Yggdrasil dew, Sage's stone"),
    (7, "Restore MP", BattleNum::Amount, "Magic water, Elfin elixir"),
    (6, "Revive a fallen ally", BattleNum::Amount, "Yggdrasil leaf"),
    (8, "Cure poison", BattleNum::Chance, "Antidotal herb"),
    (2, "Cure poison and restore HP", BattleNum::Amount, "Strong antidote"),
    (3, "Cure paralysis and restore HP", BattleNum::Amount, "Softwort, Lunaria"),
    (4, "Cure ailments and restore HP", BattleNum::Amount, "Panacea"),
    (5, "Cure every ailment and restore HP", BattleNum::Amount, "Perfect panacea"),
    (9, "Cure paralysis", BattleNum::Chance, "Moonwort bulb"),
    (10, "Cure confusion", BattleNum::Chance, "Angel bell"),
    (11, "Wake up", BattleNum::Chance, "Wakerobin"),
    (15, "Paralyse", BattleNum::Chance, "Coagulant"),
    (16, "Confuse", BattleNum::Chance, "Mystifying mixture"),
    (17, "Put to sleep", BattleNum::Chance, "Sleeping hibiscus"),
    (18, "Charm", BattleNum::Chance, "Love potion"),
    (37, "Lower agility", BattleNum::Chance, "Tangleweb"),
    (38, "Pep up", BattleNum::Chance, "Pep pip, Pep pop"),
    (19, "Explode (damage)", BattleNum::Amount, "Rockbomb shard"),
    (21, "Holy light", BattleNum::None, "Sword of Light"),
    (39, "Cast a spell", BattleNum::Amount, "Battle drum (Oomph), Cautery sword (Sizzle), Wizard's staff (Frizz), Tempest shield (Poof)"),
];

pub fn battle_effect(id: i64) -> Option<&'static (u8, &'static str, BattleNum, &'static str)> {
    BATTLE_EFFECTS.iter().find(|e| e.0 as i64 == id)
}

pub fn battle_effect_name(id: i64) -> String {
    match id {
        255 => "Nothing".into(),
        _ => battle_effect(id).map(|e| e.1.to_string()).unwrap_or_else(|| format!("Effect #{id}")),
    }
}

/// `status` (+0xD0): the ailment an effect cures or causes.
pub const STATUSES: &[(u16, &str)] = &[
    (65535, "none"),
    (6, "poison"),
    (5, "paralysis"),
    (2, "sleep"),
    (8, "confusion"),
    (21, "charm"),
    (41, "agility down"),
    (32, "Sword of Light's light"),
];

pub fn status_name(id: i64) -> String {
    STATUSES.iter().find(|s| s.0 as i64 == id).map(|s| s.1.to_string()).unwrap_or_else(|| format!("status #{id}"))
}

/// The status a battle effect works on, as the retail items pair them.
pub fn status_for_effect(effect: u8) -> u16 {
    match effect {
        8 | 2 | 4 | 5 => 6,
        3 | 9 | 15 => 5,
        11 | 17 => 2,
        10 | 16 => 8,
        18 => 21,
        37 => 41,
        21 => 32,
        _ => 65535,
    }
}

/// Battle text without the game's inline control characters (U+E000.. colour / grammar marks).
pub fn plain_battle_text(s: &str) -> String {
    s.chars().filter(|c| !('\u{e000}'..='\u{e0ff}').contains(c)).collect::<String>().replace('\n', " / ")
}
