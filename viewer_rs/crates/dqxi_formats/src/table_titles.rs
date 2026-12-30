//! Readable titles for every parameter table: `game_assets/tables/table_titles.json`, the port of
//! `tools/table_titles.py` (byte-identical output). Each table gets a `title`, a `group` and the game's own `kind`
//! (the type name in the JSON header); tables with a hand-written schema keep the schema's title.

use crate::paths::Shown;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::extract::write_text;
use crate::json::{dumps_utf8_with_indent, load_file, Py};

fn lookup<'a>(table: &'a [(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// `re.sub(r"(?<=[a-z])(?=[A-Z])", " ", stem).replace("_", " ").strip()`, first letter upper-cased.
pub fn humanize(stem: &str) -> String {
    let mut text = String::new();
    let mut prev: Option<char> = None;
    for c in stem.chars() {
        if prev.is_some_and(|p| p.is_ascii_lowercase()) && c.is_ascii_uppercase() {
            text.push(' ');
        }
        text.push(if c == '_' { ' ' } else { c });
        prev = Some(c);
    }
    let text = text.trim();
    let mut cs = text.chars();
    match cs.next() {
        Some(f) => f.to_uppercase().collect::<String>() + cs.as_str(),
        None => stem.to_string(),
    }
}

/// The `"type"` of a table JSON from its first 400 characters (text mode: newlines translated, bad bytes dropped).
fn type_of(path: &Path) -> String {
    let Ok(mut f) = fs::File::open(path) else { return String::new() };
    let mut buf = vec![0u8; 4096];
    let mut n = 0;
    while n < buf.len() {
        match std::io::Read::read(&mut f, &mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return String::new(),
        }
    }
    let text = String::from_utf8_lossy(&buf[..n]).replace('\u{FFFD}', "").replace("\r\n", "\n").replace('\r', "\n");
    let head: String = text.chars().take(400).collect();
    let mut rest = head.as_str();
    while let Some(at) = rest.find("\"type\":") {
        let after = rest[at + 7..].trim_start_matches(char::is_whitespace);
        if let Some(body) = after.strip_prefix('"') {
            if let Some(end) = body.find('"') {
                return body[..end].to_string();
            }
        }
        rest = &rest[at + 1..];
    }
    String::new()
}

/// `sorted(dir.rglob("*.json"))` as path part lists (Windows path order: parts compared case-insensitively).
fn files_rel(dir: &Path, prefix: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    let mut entries: Vec<(String, bool)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.file_type().is_ok_and(|t| t.is_dir())))
        .collect();
    entries.sort_by_key(|(n, _)| n.to_lowercase());
    for (name, is_dir) in entries {
        prefix.push(name.clone());
        if is_dir {
            files_rel(&dir.join(&name), prefix, out);
        } else if name.to_lowercase().ends_with(".json") {
            out.push(prefix.clone());
        }
        prefix.pop();
    }
}

/// `re.fullmatch(r"m\d{3}[a-z]?", p)`.
fn is_monster_code(p: &str) -> bool {
    let b = p.as_bytes();
    (4..=5).contains(&b.len()) && b[0] == b'm' && b[1..4].iter().all(u8::is_ascii_digit) && (b.len() == 4 || b[4].is_ascii_lowercase())
}

/// Python `x or default` for a JSON value.
fn present(v: Option<&Py>) -> Option<&Py> {
    v.filter(|v| match v {
        Py::Null | Py::Bool(false) => false,
        Py::Dict(d) => !d.is_empty(),
        Py::List(l) => !l.is_empty(),
        Py::Str(s) => !s.is_empty(),
        Py::Int(i) => *i != 0,
        Py::Float(f) => *f != 0.0,
        Py::Bool(true) => true,
    })
}

pub fn build(root: &Path) -> Result<String, String> {
    let load = |p: &Path| load_file(p).unwrap_or(Py::dict());
    let schemas_doc = load(&root.join("tools").join("table_schemas.json"));
    let empty = Py::dict();
    let schemas = schemas_doc.get("tables").unwrap_or(&empty);
    let maps = root.join("game_assets").join("maps");
    let labels_doc = load(&maps.join("level_labels.json"));
    let labels = labels_doc.get("levels").unwrap_or(&empty);
    let areas = load(&maps.join("area_names.json"));
    let monsters = load(&root.join("tools").join("monster_names.json"));
    let text = |v: Option<&Py>| present(v).and_then(Py::as_str).map(str::to_string);

    let place = |code: &str| -> String {
        if let Some(p) = text(present(labels.get(code)).and_then(|i| i.get("place"))) {
            return format!("{p} ({code})");
        }
        let g: String = code.chars().take(4).collect();
        match areas.get(&g) {
            Some(a) => format!("{} ({code})", a.as_str().unwrap_or("")),
            None => code.to_string(),
        }
    };
    let monster = |code: &str| -> String {
        let name = present(monsters.get(code))
            .and_then(Py::as_list)
            .and_then(|l| l.first())
            .and_then(Py::as_str)
            .map(|s| s.replace('_', " "))
            .unwrap_or_default();
        if name.is_empty() { code.to_string() } else { format!("{name} ({code})") }
    };

    let packs = root.join("game_assets").join("tables").join("packs");
    let mut files = Vec::new();
    files_rel(&packs, &mut Vec::new(), &mut files);
    let kinds = crate::extract::par_in_order(&files, |parts| type_of(&packs.join(parts.join("/"))));
    let mut out: Vec<(String, Py)> = Vec::new();
    let mut groups: HashMap<String, usize> = HashMap::new();
    for (parts_full, kind) in files.into_iter().zip(kinds) {
        let rel = parts_full.join("/");
        let parts: Vec<&str> = rel[..rel.len() - 5].split('/').collect();
        let n = parts.len();
        let stem = parts[n - 1];
        let top = parts[0];
        let mut title: Option<String> = None;
        let mut group: Option<String> = None;
        if let Some(schema) = present(schemas.get(&rel)) {
            title = text(schema.get("title"));
            group = text(schema.get("category"));
        } else if ["syscmn", "gamecmn", "fieldcmn", "battlecmn", "divecmn"].contains(&top) && n == 2 {
            if let Some(&(_, t, g)) = NAMES.iter().find(|(k, _, _)| *k == stem) {
                title = Some(t.into());
                group = Some(g.into());
            } else if let Some(who) = stem.strip_prefix("player_param_") {
                let key = who.strip_prefix("sp_").unwrap_or(who);
                let name = lookup(CHARS, key).unwrap_or(who);
                title = Some(format!("{name} - {}stats and growth", if stem.contains("sp_") { "special " } else { "" }));
                group = Some("Characters".into());
            } else if let Some(who) = stem.strip_prefix("scenario_param_") {
                title = Some(format!("{} - story parameters", lookup(CHARS, who).unwrap_or(who)));
                group = Some("Characters".into());
            } else if let Some(who) = stem.strip_prefix("another_name_") {
                title = Some(format!("{} - alternate names", lookup(CHARS, who).unwrap_or(who)));
                group = Some("Characters".into());
            } else if let Some(ch) = stem.strip_prefix("story_") {
                title = Some(format!("Story text - chapter {ch}"));
                group = Some("Text".into());
            }
        } else if top == "level2d" && n == 3 {
            let kind = match stem {
                "level2d" => "2D layout",
                "leveldmap" => "dungeon map",
                s => s,
            };
            title = Some(format!("{} - {kind}", place(parts[1])));
            group = Some("Levels".into());
        } else if top == "level3d" && n == 3 {
            title = Some(format!("{} - 3D objects", place(parts[1])));
            group = Some("Levels".into());
        } else if top == "3d" && n == 4 && parts[1] == "motion" {
            title = Some(format!("Motions {} - {}", parts[2], lookup(MOTION_LEAF, stem).unwrap_or(stem)));
            group = Some("Animation".into());
        } else if top == "3d" && n == 4 && parts[1] == "model" {
            title = Some(format!("Model {} - {stem} set", parts[2]));
            group = Some("Models".into());
        } else if top == "2d" {
            if let Some(mon) = parts.iter().find(|p| is_monster_code(p)) {
                title = Some(format!("Monster {} - animation {stem}", monster(mon)));
                group = Some("Monsters".into());
            }
        } else if top == "param" && n >= 4 && parts[1] == "region" {
            title = Some(format!("Region {} - {}", parts[2], lookup(REGION_LEAF, stem).map(str::to_string).unwrap_or_else(|| humanize(stem))));
            group = Some("Regions".into());
        } else if top == "param" && n >= 4 && parts[1] == "scenario" {
            title = Some(format!("Cutscene text - {}", parts[3]));
            group = Some("Text".into());
        } else if top == "param" && n >= 4 && parts[1] == "talk_party" {
            let who = parts[2].strip_prefix("talk_party_").unwrap_or(parts[2]);
            title = Some(format!("Party chat {who} - {}", if stem == "talk_content" { "contents" } else { "lines" }));
            group = Some("Characters".into());
        } else if top == "script" {
            title = Some(format!("Event script data - {}", parts[1]));
            group = Some("Scripts".into());
        } else if top == "ui" {
            title = Some(match lookup(MSG, stem) {
                Some(m) => m.to_string(),
                None => format!("{} ({})", humanize(stem), parts[1]),
            });
            group = Some("Interface".into());
        }
        let title = match title.filter(|t| !t.is_empty()) {
            Some(t) => t,
            None => {
                let dir = if n > 1 { format!(" ({})", parts[..n - 1].join("/")) } else { String::new() };
                humanize(stem) + &dir
            }
        };
        let group = group.filter(|g| !g.is_empty()).unwrap_or_else(|| humanize(top));
        *groups.entry(group.clone()).or_default() += 1;
        let mut e = Py::dict();
        e.set("title", title).set("group", group).set("kind", kind);
        out.push((rel, e));
    }
    let n = out.len();
    let mut doc = Py::dict();
    doc.set("format", 1).set("tables", Py::Dict(out));
    let path = root.join("game_assets").join("tables").join("table_titles.json");
    write_text(&path, &dumps_utf8_with_indent(&doc, 1)).map_err(|e| format!("{}: {e}", path.shown()))?;
    let mut g: Vec<(String, usize)> = groups.into_iter().collect();
    g.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(format!(
        "game_assets/tables/table_titles.json: {n} tables; {}",
        g.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn humanize_stems() {
        assert_eq!(humanize("enemy_ecoAct"), "Enemy eco Act");
        assert_eq!(humanize("gameBGM"), "Game BGM");
        assert_eq!(humanize("_x_"), "X");
        assert!(is_monster_code("m043") && is_monster_code("m043a") && !is_monster_code("m04") && !is_monster_code("m0431"));
    }
}

// ------------------------------------------------------------------- name tables (from tools/table_titles.py)

const CHARS: &[(&str, &str)] = &[
    ("hero", "Luminary"),
    ("camu", "Erik"),
    ("sena", "Sylvando"),
    ("martina", "Veronica"),
    ("veronica", "Veronica"),
    ("sylvia", "Serena"),
    ("rou", "Jade"),
    ("graig", "Hendrik"),
    ("ex_sena", "Sylvando (alt)"),
    ("bahatora", "Bahatora"),
    ("cheron", "Cheron"),
    ("dog", "Dog"),
    ("ekkeharuto", "Eckhart"),
    ("ema", "Ema"),
    ("erwin", "Erwin"),
    ("hanfuri", "Humphrey"),
    ("kinai", "In-game NPC"),
    ("kuruchi", "Kuruchi"),
    ("ruki", "Luk"),
    ("ruko", "Lukoo"),
    ("sanpo", "Walk partner"),
    ("teba", "Teba"),
];
const NAMES: &[(&str, &str, &str)] = &[
    ("achievement", "Achievements", "Progress"),
    ("battle_act_text", "Battle action messages", "Battle"),
    ("battle_zoneparam", "Battle zones", "Battle"),
    ("chara_facial_param", "Facial expression parameters", "Characters"),
    ("chara_mouseorder_param", "Mouth / lip-sync order", "Characters"),
    ("chara_skeletal_param", "Character skeleton parameters", "Characters"),
    ("combination_param", "Combination (pep power) attacks", "Battle"),
    ("cs_chapter_player_visual", "Cutscene party appearance per chapter", "Cutscenes"),
    ("cutscene_chapter_param", "Cutscene chapters", "Cutscenes"),
    ("cutscene_param", "Cutscene list", "Cutscenes"),
    ("dive_progression_cap", "Dive (Tockle) progress caps", "Minigames"),
    ("effect2d_playlist", "2D effect playlists", "Effects"),
    ("effect_playlist", "Effect playlists", "Effects"),
    ("encount_table", "Random encounters (monster groups per area)", "Monsters"),
    ("enemy_AI", "Monster AI behaviours", "Monsters"),
    ("enemy_base", "Monsters - base stats", "Monsters"),
    ("enemy_battle", "Monsters - battle data", "Monsters"),
    ("enemy_category", "Monster families", "Monsters"),
    ("enemy_ecoAct", "Monster field behaviour (eco actions)", "Monsters"),
    ("enemy_pop", "Monster spawn points", "Monsters"),
    ("field_material", "Field terrain materials (footsteps, etc.)", "World"),
    ("gameBGM", "Background music list", "Audio"),
    ("irregular_party_param", "Irregular party setups", "Characters"),
    ("item_add_effect_text", "Item bonus-effect descriptions", "Items"),
    ("jackpot_param", "Slot jackpot parameters", "Minigames"),
    ("layer_item", "Dungeon layer items", "Items"),
    ("level_2dmapEffectVisual", "2D map weather/effect visuals", "World"),
    ("level_2druinEffectVisual", "2D ruins effect visuals", "World"),
    ("level_2dtimeVisual", "2D map time-of-day visuals", "World"),
    ("level_3dBGFog", "3D background fog", "World"),
    ("level_3dBGTime", "3D background time-of-day", "World"),
    ("level_3dCharaTime", "3D character lighting by time of day", "World"),
    ("level_BGM_group_ref", "Level music groups", "Audio"),
    ("level_BGM_param", "Level music assignments", "Audio"),
    ("level_mapType", "Level map types", "World"),
    ("level_weatherVisual", "Weather visuals", "World"),
    ("old_password_bonus", "Old password bonuses", "Progress"),
    ("passive_skill", "Passive skills (skill-panel bonuses)", "Skills & spells"),
    ("password_exp_table", "Password experience table", "Progress"),
    ("past_altar_param", "Past - altar parameters", "Progress"),
    ("past_world_param", "Past - world parameters", "Progress"),
    ("picture_card", "Picture cards (Tockle cards)", "Items"),
    ("player_special_learning", "Special skills learned by party members", "Skills & spells"),
    ("player_visual_param", "Party member appearance", "Characters"),
    ("profile_progress_param", "Profile progress", "Progress"),
    ("present", "Presents / rewards", "Items"),
    ("quest_param", "Side quests", "Progress"),
    ("quest_ui_param", "Side quest UI", "Progress"),
    ("recipe", "Crafting recipes", "Items"),
    ("recipebook", "Recipe books", "Items"),
    ("res_model2d", "2D model resources", "Resources"),
    ("res_model3d", "3D model resources", "Resources"),
    ("res_model3d_sub", "3D model sub-resources", "Resources"),
    ("res_motion_equip", "Equipment motion resources", "Resources"),
    ("res_skelton_param", "Skeleton resources", "Resources"),
    ("respawn_point", "Respawn points", "World"),
    ("revival_point_param", "Revival points", "World"),
    ("riremito_point", "Return (Zoom) points", "World"),
    ("rura_point", "Fast-travel (Zoom) points", "World"),
    ("scenario_battle", "Scripted (story) battles", "Battle"),
    ("scenario_guide", "Story guide hints", "Progress"),
    ("scenario_progress_param", "Story progress", "Progress"),
    ("scenario_restore_param", "Story restore points", "Progress"),
    ("script_message", "Script messages", "Text"),
    ("ship_anchorage_point", "Ship anchorage points", "World"),
    ("skill_param", "Skills (skill-panel entries)", "Skills & spells"),
    ("slot_machine", "Slot machine", "Minigames"),
    ("smith_art_param", "Forging (smithing) techniques", "Items"),
    ("smith_player_param", "Forging - player parameters", "Items"),
    ("special_revival_spell", "Special revival spells", "Skills & spells"),
    ("spell", "Spells and abilities", "Skills & spells"),
    ("spirit_except_atk_weapon", "Spirit - non-attack weapons", "Minigames"),
    ("spirit_hp_range", "Spirit - HP ranges", "Minigames"),
    ("spirit_name_table", "Spirit names", "Minigames"),
    ("spirit_pass_count_bns_upg", "Spirit - pass-count bonus upgrades", "Minigames"),
    ("spirit_weapon_coeff", "Spirit - weapon coefficients", "Minigames"),
    ("tutorial", "Tutorials", "Text"),
    ("ui_profile_text", "Profile screen text", "Text"),
    ("ui_text", "Interface text", "Text"),
    ("Player_AI", "Party AI (tactics)", "Battle"),
    ("battleExtraState", "Extra battle states", "Battle"),
    ("battle_2d_bg_param", "2D battle backgrounds", "Battle"),
    ("battle_2d_bossanim_param", "2D battle boss animations", "Battle"),
    ("battle_2d_param", "2D battle parameters", "Battle"),
    ("battle_2ds_appendparam", "2D battle - appended effects", "Battle"),
    ("battle_2ds_appendreaction", "2D battle - appended reactions", "Battle"),
    ("battle_2ds_param", "2D battle sprite parameters", "Battle"),
    ("battle_Message", "Battle messages", "Battle"),
    ("battle_Text", "Battle text", "Battle"),
    ("battle_common", "Battle - common settings", "Battle"),
    ("battle_hitstop_param", "Battle hit-stop timings", "Battle"),
    ("battle_item", "Battle item use", "Battle"),
    ("battle_item_addtional", "Battle item use - extras", "Battle"),
    ("battle_model_load", "Battle model loading", "Battle"),
    ("battle_zone", "Battle zones (areas)", "Battle"),
    ("enemyBattleSound", "Monster battle sounds", "Monsters"),
    ("enemySpecialAttack", "Monster special attacks", "Monsters"),
    ("enemy_action_array", "Monster action lists", "Monsters"),
    ("enemy_battleAction", "Monster battle actions", "Monsters"),
    ("player_battle", "Party battle parameters", "Battle"),
    ("second_check", "Second-check conditions", "Battle"),
    ("supportNPC_AI", "Support NPC AI", "Battle"),
    ("accessory_table_param", "Dive - accessory table", "Minigames"),
    ("item_box_param", "Dive - item boxes", "Minigames"),
    ("item_table_param", "Dive - item table", "Minigames"),
    ("layer_param", "Dive - layer parameters", "Minigames"),
    ("monster_model_param_2d", "Dive - 2D monster models", "Minigames"),
    ("monster_param", "Dive - monsters", "Minigames"),
    ("monster_table", "Dive - monster table", "Minigames"),
    ("area_drop_param", "Area item drops", "World"),
    ("area_drop_table", "Area drop table", "World"),
    ("bank", "Bank (Gold Bank) settings", "Shops & services"),
    ("battle_location_lottery", "Battle location lottery", "Battle"),
    ("blend_spirit_color_percent", "Spirit blend - colour chance", "Minigames"),
    ("blend_spirit_rarity_up_per", "Spirit blend - rarity-up chance", "Minigames"),
    ("casino_prize", "Casino prizes", "Minigames"),
    ("coinshop", "Casino coin shop", "Shops & services"),
    ("dive_layer_map", "Dive - layer map", "Minigames"),
    ("dummy_player_message", "Dummy-player messages", "Minigames"),
    ("dummy_player_name", "Dummy-player names", "Minigames"),
    ("dummy_player_profile", "Dummy-player profiles", "Minigames"),
    ("dummy_spirit_lottery_table", "Dummy spirit lottery", "Minigames"),
    ("enemy_detection", "Monster detection ranges", "Monsters"),
    ("enemy_field", "Field monsters", "Monsters"),
    ("enemy_field_common", "Field monsters - common", "Monsters"),
    ("field_3d_sea_encount", "Sea encounters", "Monsters"),
    ("field_camera_param", "Field camera", "World"),
    ("field_geography2d_param", "2D world geography", "World"),
    ("field_level_param", "Field level parameters", "World"),
    ("field_time_zone", "Time-of-day zones", "World"),
    ("fixed_drop_param", "Fixed drops", "Items"),
    ("fukubiki", "Raffle (fukubiki)", "Minigames"),
    ("glitter_drop_param", "Sparkle spot drops", "Items"),
    ("glitter_material_table", "Sparkle spot materials", "Items"),
    ("horserace_calc_param", "Horse racing - calculations", "Minigames"),
    ("horserace_rank_param", "Horse racing - ranks", "Minigames"),
    ("inn", "Inns", "Shops & services"),
    ("jack_area_convert", "Jack area conversion", "World"),
    ("jack_map_convert", "Jack map conversion", "World"),
    ("location_cs_ui", "Location cutscene banners", "Cutscenes"),
    ("medal_prize", "Mini medal prizes", "Shops & services"),
    ("metal_party_param", "Metal slime party parameters", "Monsters"),
    ("minigame_category_param", "Minigame categories", "Minigames"),
    ("nelsen_boss", "Nelsen's boss list", "Minigames"),
    ("npc_jockey_visual_param", "Jockey appearance", "Minigames"),
    ("quest_enemy_convert", "Quest monster conversion", "Progress"),
    ("res_gimmick3d_bounds", "3D gimmick bounds", "World"),
    ("shop", "Shops (stock lists)", "Shops & services"),
    ("sp_party_param", "Special party parameters", "Characters"),
    ("spirit_exclusion_weapon", "Spirit - excluded weapons", "Minigames"),
    ("spirit_generator_table", "Spirit generator", "Minigames"),
    ("spirit_lottery_table", "Spirit lottery", "Minigames"),
    ("spirit_passcount_bonus", "Spirit - pass-count bonus", "Minigames"),
    ("spirit_present_param", "Spirit presents", "Minigames"),
    ("spirit_talk_param", "Spirit talk", "Minigames"),
    ("talk_content", "Party chat contents", "Characters"),
    ("talk_emotion_param", "Chat emotion parameters", "Characters"),
    ("talk_flag_end_convert", "Chat end-flag conversion", "Characters"),
    ("talk_party", "Party chat", "Characters"),
    ("talk_party_2d_overwrite", "Party chat - 2D overrides", "Characters"),
    ("training_trial_param", "Training trials", "Progress"),
    ("vehicle_param", "Vehicles (horse, ship, ...)", "World"),
    ("weather_section_param", "Weather sections", "World"),
    ("world2d_area_name", "2D world area names", "World"),
    ("global_game_flag", "Global game flags", "Progress"),
    ("item", "Items and equipment", "Items"),
    ("item_kana_order", "Item sort order (kana)", "Items"),
    ("level_area", "Level areas (place names)", "World"),
    ("level_map", "Levels (map list)", "World"),
    ("movie_list", "Movies", "Audio"),
    ("ngname", "Banned name list", "Text"),
    ("ngword", "Banned word list", "Text"),
    ("panel", "Skill panels", "Skills & spells"),
    ("panel_line", "Skill-panel lines", "Skills & spells"),
    ("player_initialize", "New-game party setup", "Characters"),
    ("player_rate_param", "Level-up growth rates", "Characters"),
    ("player_spell", "Spells learned per level", "Skills & spells"),
    ("program_param", "Program parameters", "Resources"),
    ("region_param", "Regions", "World"),
    ("save_point", "Save points", "World"),
    ("scenario_id_list", "Story chapter IDs", "Progress"),
    ("scenario_jump", "Story jump points", "Progress"),
    ("sound_arc", "Sound archives", "Audio"),
    ("sound_arc_file", "Sound archive files", "Audio"),
    ("sound_bgm", "Music tracks", "Audio"),
    ("sound_group", "Sound groups", "Audio"),
    ("sound_group_file", "Sound group files", "Audio"),
    ("sound_me", "Jingles (ME)", "Audio"),
    ("sound_se", "Sound effects", "Audio"),
    ("sound_step", "Footstep sounds", "Audio"),
];
const MSG: &[(&str, &str)] = &[
    ("bank_msg", "Bank messages"),
    ("boushi_msg", "Hat shop messages"),
    ("boushi_text", "Hat shop text"),
    ("casino_prize_msg", "Casino prize messages"),
    ("church_msg", "Church messages"),
    ("church_text", "Church text"),
    ("coinshop_msg", "Coin shop messages"),
    ("horserace_recept_msg", "Horse race reception messages"),
    ("horserace_recept_text", "Horse race reception text"),
    ("inn_msg", "Inn messages"),
    ("item_failure_msg", "Item failure messages"),
    ("item_msg", "Item messages"),
    ("jewel_shop_msg", "Jewel shop messages"),
    ("mainmenu_msg", "Main menu messages"),
    ("mainmenu_text", "Main menu text"),
    ("medal_prize_msg", "Mini medal prize messages"),
    ("nelsen_hope_text", "Nelsen hope text"),
    ("past_altar_msg", "Past altar messages"),
    ("post_train_msg", "Post-training messages"),
    ("pre_dive_msg", "Pre-dive messages"),
];
const REGION_LEAF: &[(&str, &str)] = &[
    ("book_ie", "Books"),
    ("npc_ie", "NPC dialogue"),
    ("npc_list", "NPC list"),
];
const MOTION_LEAF: &[(&str, &str)] = &[
    ("battle", "battle motions"),
    ("field", "field motions"),
    ("cs", "cutscene motions"),
    ("cs_ptn", "cutscene patterns"),
    ("fd_move", "field movement"),
    ("fd_ptn", "field patterns"),
    ("cs_move", "cutscene movement"),
    ("battle_hnd", "battle hand motions"),
];
