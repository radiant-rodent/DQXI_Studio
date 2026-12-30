//! Discovers real existing in-game events for a level from the game's decompiled
//! Squirrel area scripts (`game_assets/scripts/packs/script/<area>/script.decompiled.nut`,
//! `build/script_edits/<area>/edit.nut`), `game_assets/maps/script_links.json`,
//! and `game_assets/maps/npc_talks.json`.

use dqxi_formats::paths::Shown;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Mutex;

use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RetailEventKind {
    Enter,
    Setup,
    Talk,
    Exit,
    Trigger,
    BattleEnd,
    Story,
}

impl RetailEventKind {
    pub fn badge(self) -> &'static str {
        match self {
            RetailEventKind::Enter => "ENTER",
            RetailEventKind::Setup => "SETUP",
            RetailEventKind::Talk => "TALK",
            RetailEventKind::Exit => "EXIT",
            RetailEventKind::Trigger => "AREA",
            RetailEventKind::BattleEnd => "BATTLE",
            RetailEventKind::Story => "EVENT",
        }
    }

    pub fn human_trigger(self) -> &'static str {
        match self {
            RetailEventKind::Enter => "When entering level",
            RetailEventKind::Setup => "When setting up level",
            RetailEventKind::Talk => "When talking / interacting",
            RetailEventKind::Exit => "When walking into an exit",
            RetailEventKind::Trigger => "When entering a trigger volume",
            RetailEventKind::BattleEnd => "After a battle ends",
            RetailEventKind::Story => "Story / NPC script event",
        }
    }
}

#[derive(Clone, Debug)]
pub struct RetailEvent {
    pub area: String,
    pub function: String,
    pub display_name: String,
    pub kind: RetailEventKind,
    pub line: usize,
    /// True if this function explicitly checks this level's map_id, belongs to a speaker in this level,
    /// or is in the level's primary 4-char area script without filtering to a different map_id.
    pub for_this_level: bool,
    pub is_modded: bool,
    pub summary_line: String,
    pub bullets: Vec<String>,
    pub actors: Vec<i64>,
    pub flags: Vec<i64>,
    pub battles: Vec<i64>,
    pub code: String,
}

#[derive(Clone, Debug, Default)]
pub struct LevelRetailEvents {
    pub events: Vec<RetailEvent>,
}

static LINKS_CACHE: crate::data::reload_cell::ReloadCell<Value> = crate::data::reload_cell::ReloadCell::new();
static TALKS_CACHE: crate::data::reload_cell::ReloadCell<Value> = crate::data::reload_cell::ReloadCell::new();
static LEVEL_CACHE: Mutex<Option<(String, LevelRetailEvents)>> = Mutex::new(None);

/// Forgets the open level's retail events (after a game version switch).
pub(crate) fn reset_level_cache() {
    if let Ok(mut g) = LEVEL_CACHE.lock() {
        *g = None;
    }
}

fn script_links(root: &Path) -> &'static Value {
    LINKS_CACHE.get_or_init(|| {
        std::fs::read_to_string(root.join("game_assets/maps/script_links.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or(Value::Null)
    })
}

fn npc_talks(root: &Path) -> &'static Value {
    TALKS_CACHE.get_or_init(|| {
        std::fs::read_to_string(root.join("game_assets/maps/npc_talks.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or(Value::Null)
    })
}

/// Drop the per-level cached scan (e.g. after saving script edits).
pub fn invalidate() {
    if let Ok(mut g) = LEVEL_CACHE.lock() {
        *g = None;
    }
}

/// Load (and cache) all real in-game script events for `level`.
pub fn for_level(root: &Path, level: &str, scene_actors: &[i64]) -> LevelRetailEvents {
    let cache_key = format!("{}|{}|{}", root.shown(), level, scene_actors.len());
    if let Ok(g) = LEVEL_CACHE.lock()
        && let Some((k, cached)) = g.as_ref()
        && *k == cache_key
    {
        return cached.clone();
    }
    let res = scan_level(root, level, scene_actors);
    if let Ok(mut g) = LEVEL_CACHE.lock() {
        *g = Some((cache_key, res.clone()));
    }
    res
}

/// Speaker dialogue block names and first-line previews for a region character `(region_0based, entity_id)`.
pub fn speaker_blocks(root: &Path, region_0based: i32, entity_id: i64) -> Vec<(String, String)> {
    if region_0based < 0 || entity_id <= 0 {
        return Vec::new();
    }
    let talks = npc_talks(root);
    let rkey = (region_0based + 1).to_string();
    let ch = &talks["regions"][&rkey]["characters"][entity_id.to_string()];
    let Some(list) = ch["talks"].as_array() else { return Vec::new() };
    let mut out = Vec::new();
    for (ci, talk) in list.iter().enumerate() {
        let Some(labels) = talk["labels"].as_array() else { continue };
        for lbl in labels.iter().filter_map(|v| v.as_str()) {
            if !lbl.is_empty() && !out.iter().any(|(l, _)| l == lbl) {
                out.push((lbl.to_string(), format!("Conversation #{ci}")));
            }
        }
    }
    out
}

fn scan_level(root: &Path, level: &str, scene_actors: &[i64]) -> LevelRetailEvents {
    let links = script_links(root);
    let talks = npc_talks(root);
    let lv = &links["levels"][level];
    let map_id = lv["map_id"].as_i64();

    let mut scripts: Vec<String> = lv["scripts"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let area_prefix = level.split('_').next().unwrap_or(level).to_string();
    if !area_prefix.is_empty() && !scripts.iter().any(|s| s == &area_prefix) {
        let p = root.join(format!("game_assets/scripts/packs/script/{area_prefix}/script.decompiled.nut"));
        if p.is_file() {
            scripts.insert(0, area_prefix.clone());
        }
    }

    // Track which (area, function) pairs explicitly mention this level's map_id in script_links.json
    let mut mentioned_funcs: HashMap<String, BTreeSet<String>> = HashMap::new();
    if let Some(ms) = lv["mentions"].as_array() {
        for m in ms {
            if let (Some(a), Some(f)) = (m["area"].as_str(), m["function"].as_str()) {
                mentioned_funcs.entry(a.to_string()).or_default().insert(f.to_string());
            }
        }
    }

    let mut events = Vec::new();
    for area in &scripts {
        let mod_edit = root.join(format!("build/script_edits/{area}/edit.nut"));
        let retail_path = root.join(format!("game_assets/scripts/packs/script/{area}/script.decompiled.nut"));
        let (src_path, is_modded) = if mod_edit.is_file() {
            (mod_edit, true)
        } else if retail_path.is_file() {
            (retail_path, false)
        } else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&src_path) else { continue };

        // Map event function -> actor IDs from npc_talks.json
        let mut talk_actors: HashMap<String, Vec<i64>> = HashMap::new();
        if let Some(arr) = talks["area_events"][area].as_array() {
            for e in arr {
                if let (Some(ev), Some(rg)) = (e["event"].as_str(), e["rg_id"].as_i64()) {
                    let list = talk_actors.entry(ev.to_string()).or_default();
                    if !list.contains(&rg) {
                        list.push(rg);
                    }
                }
            }
        }

        let funcs = extract_functions(&text);
        let area_mentions = mentioned_funcs.get(area);
        let is_primary_area = area == &area_prefix || area.starts_with(&area_prefix);

        for (fn_name, start_line, body) in funcs {
            // Skip Squirrel runtime boilerplate & our own LE_* generated hooks
            if matches!(
                fn_name.as_str(),
                "StartEvent" | "StartEventArg" | "StartTableSubEventArg" | "main"
            ) || fn_name.starts_with("LE_")
            {
                continue;
            }
            // Skip completely empty one-liner stubs like `function OnFieldEnd(gamemode) {}`
            if is_trivial_stub(&body) {
                continue;
            }

            let kind = classify_function(&fn_name, talk_actors.contains_key(&fn_name));
            let analyzed = analyze_body(&body);
            let mut actors = analyzed.actors;
            if let Some(ta) = talk_actors.get(&fn_name) {
                for &id in ta {
                    if !actors.contains(&id) {
                        actors.push(id);
                    }
                }
            }
            actors.sort();

            let explicitly_mentions_this_map = area_mentions.is_some_and(|s| s.contains(&fn_name))
                || map_id.is_some_and(|mid| analyzed.map_ids.contains(&mid));
            let filters_only_other_maps = !analyzed.map_ids.is_empty()
                && map_id.is_some_and(|mid| !analyzed.map_ids.contains(&mid));
            let matches_scene_actor = !actors.is_empty() && actors.iter().any(|a| scene_actors.contains(a));

            let for_this_level = explicitly_mentions_this_map
                || matches_scene_actor
                || (is_primary_area && !filters_only_other_maps);

            // Build human-readable bullets
            let mut bullets = Vec::new();
            let ev_info = &talks["event_info"][area][&fn_name];
            if ev_info.is_object() {
                for (lbl, key) in [("If Yes", "yes"), ("If No", "no"), ("Does", "always")] {
                    if let Some(arr) = ev_info[key].as_array() {
                        for step in arr.iter().filter_map(|v| v.as_str()).take(6) {
                            bullets.push(format!("{lbl}: {step}"));
                        }
                    }
                }
            }
            if bullets.is_empty() {
                bullets = analyzed.bullets;
            } else {
                // Append flag/battle highlights if not already obvious
                if !analyzed.battles.is_empty() {
                    bullets.push(format!(
                        "Starts battle {}",
                        analyzed.battles.iter().map(|b| format!("#{b}")).collect::<Vec<_>>().join(", ")
                    ));
                }
            }

            let summary_line = if let Some(first) = bullets.first() {
                first.clone()
            } else {
                kind.human_trigger().to_string()
            };

            let display_name = human_fn_title(&fn_name, kind);
            events.push(RetailEvent {
                area: area.clone(),
                function: fn_name,
                display_name,
                kind,
                line: start_line,
                for_this_level,
                is_modded,
                summary_line,
                bullets,
                actors,
                flags: analyzed.flags,
                battles: analyzed.battles,
                code: body,
            });
        }
    }

    // Sort: this-level events first, then primary area first, then hooks before story funcs, then line order
    events.sort_by(|a, b| {
        b.for_this_level
            .cmp(&a.for_this_level)
            .then_with(|| (a.area != area_prefix).cmp(&(b.area != area_prefix)))
            .then_with(|| a.area.cmp(&b.area))
            .then_with(|| a.line.cmp(&b.line))
    });

    LevelRetailEvents { events }
}

fn classify_function(name: &str, has_talk_actor: bool) -> RetailEventKind {
    match name {
        "OnBeginScene" => RetailEventKind::Enter,
        "OnSetupScene" | "OnPreSetupLevel" | "OnFieldEnd" => RetailEventKind::Setup,
        "TrgRCommand" => RetailEventKind::Talk,
        "TrgMapJumpEvent" => RetailEventKind::Exit,
        "TrgEvent" => RetailEventKind::Trigger,
        "OnBattleEnd" => RetailEventKind::BattleEnd,
        "OnCutSceneEnd" => RetailEventKind::Story,
        _ if has_talk_actor => RetailEventKind::Talk,
        _ => RetailEventKind::Story,
    }
}

fn human_fn_title(name: &str, kind: RetailEventKind) -> String {
    match name {
        "OnPreSetupLevel" => "Pre-setup level (OnPreSetupLevel)".into(),
        "OnSetupScene" => "Scene setup (OnSetupScene)".into(),
        "OnBeginScene" => "On level enter (OnBeginScene)".into(),
        "OnBattleEnd" => "After battle ends (OnBattleEnd)".into(),
        "OnCutSceneEnd" => "After cutscene (OnCutSceneEnd)".into(),
        "TrgRCommand" => "Talk / Interact hook (TrgRCommand)".into(),
        "TrgMapJumpEvent" => "Exit / Warp hook (TrgMapJumpEvent)".into(),
        "TrgEvent" => "Trigger volume hook (TrgEvent)".into(),
        _ => {
            let _ = kind;
            name.to_string()
        }
    }
}

fn is_trivial_stub(body: &str) -> bool {
    let inner = body
        .find('{')
        .and_then(|s| body.rfind('}').map(|e| &body[s + 1..e]))
        .unwrap_or("")
        .trim();
    inner.is_empty()
}

/// Extract top-level `function Name(...) { ... }` blocks with 1-based line numbers.
fn extract_functions(text: &str) -> Vec<(String, usize, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        if let Some(rest) = trimmed.strip_prefix("function ") {
            let name_end = rest.find('(').unwrap_or(rest.len());
            let name = rest[..name_end].trim().trim_matches('\'').to_string();
            if !name.is_empty() {
                let start = i;
                let mut depth: i32 = 0;
                let mut seen_open = false;
                let mut end = i;
                while end < lines.len() {
                    let mut in_str = false;
                    let mut esc = false;
                    for ch in lines[end].chars() {
                        if esc {
                            esc = false;
                            continue;
                        }
                        if ch == '\\' && in_str {
                            esc = true;
                            continue;
                        }
                        if ch == '"' {
                            in_str = !in_str;
                            continue;
                        }
                        if !in_str {
                            if ch == '{' {
                                depth += 1;
                                seen_open = true;
                            } else if ch == '}' {
                                depth -= 1;
                            }
                        }
                    }
                    if seen_open && depth <= 0 {
                        break;
                    }
                    end += 1;
                }
                let stop = end.min(lines.len().saturating_sub(1));
                let body = lines[start..=stop].join("\n");
                out.push((name, start + 1, body));
                i = stop + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

struct BodyAnalysis {
    flags: Vec<i64>,
    actors: Vec<i64>,
    battles: Vec<i64>,
    map_ids: Vec<i64>,
    bullets: Vec<String>,
}

fn find_call_ints(body: &str, prefix: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(hit) = body[pos..].find(prefix) {
        let start = pos + hit + prefix.len();
        let rest = body[start..].trim_start();
        let num_len = rest
            .bytes()
            .enumerate()
            .take_while(|&(idx, b)| b.is_ascii_digit() || (idx == 0 && b == b'-'))
            .count();
        if num_len > 0
            && let Ok(v) = rest[..num_len].parse::<i64>()
            && !out.contains(&v)
        {
            out.push(v);
        }
        pos = start;
    }
    out
}

fn find_eq_ints(body: &str, var: &str) -> Vec<i64> {
    let mut out = Vec::new();
    for pat in [format!("{var} == "), format!("{var}==")] {
        let mut pos = 0;
        while let Some(hit) = body[pos..].find(&pat) {
            let start = pos + hit + pat.len();
            let rest = body[start..].trim_start();
            let num_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
            if num_len > 0
                && let Ok(v) = rest[..num_len].parse::<i64>()
                && !out.contains(&v)
            {
                out.push(v);
            }
            pos = start;
        }
    }
    out
}

fn find_start_events(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    for prefix in ["StartEvent(", "StartEventArg("] {
        let mut pos = 0;
        while let Some(hit) = body[pos..].find(prefix) {
            let start = pos + hit + prefix.len();
            let rest = body[start..].trim_start();
            let end = rest
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
                .unwrap_or(rest.len());
            let name = rest[..end].trim();
            if !name.is_empty() && name != "func" && !out.iter().any(|x| x == name) {
                out.push(name.to_string());
            }
            pos = start;
        }
    }
    out
}

fn analyze_body(body: &str) -> BodyAnalysis {
    let mut flags = find_call_ints(body, "GetGlobalGameFlag(");
    let set_flags = find_call_ints(body, "SetGlobalGameFlag(");
    for &f in &set_flags {
        if !flags.contains(&f) {
            flags.push(f);
        }
    }
    flags.sort();

    let mut actors = find_call_ints(body, "GetActorID(");
    for a in find_call_ints(body, "IEMessageSetup(") {
        if !actors.contains(&a) {
            actors.push(a);
        }
    }
    for a in find_eq_ints(body, "rc_id") {
        if !actors.contains(&a) {
            actors.push(a);
        }
    }
    actors.sort();

    let mut battles = find_call_ints(body, "StartScenarioBattle(");
    for b in find_eq_ints(body, "battle_id") {
        if b < 65535 && !battles.contains(&b) {
            battles.push(b);
        }
    }
    battles.sort();

    let mut map_ids = find_eq_ints(body, "map_id");
    for m in find_eq_ints(body, "GetLevelMapID()") {
        if !map_ids.contains(&m) {
            map_ids.push(m);
        }
    }
    map_ids.sort();

    let groups = find_call_ints(body, "SetLevelGroupEnable(");
    let warps = find_call_ints(body, "LoadField(");
    let sub_events = find_start_events(body);
    let has_dialogue = body.contains("IEMessageSetup(") || body.contains("MessageLoop(");
    let has_hide = body.contains("NPCEnemyDisable(") || body.contains("ActorSetVisible(") || body.contains("ActorWarpToMapJumpLocatorID(");

    let mut bullets = Vec::new();
    if !sub_events.is_empty() {
        bullets.push(format!("Runs {}", sub_events.join(", ")));
    }
    if has_dialogue {
        bullets.push("Shows dialogue".into());
    }
    if !battles.is_empty() {
        bullets.push(format!(
            "Battle {}",
            battles.iter().map(|b| format!("#{b}")).collect::<Vec<_>>().join(", ")
        ));
    }
    if has_hide {
        if actors.is_empty() {
            bullets.push("Shows / hides or disables a character".into());
        } else {
            bullets.push(format!(
                "Shows / hides or disables actor {}",
                actors.iter().map(|a| format!("#{a}")).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    if !groups.is_empty() {
        bullets.push(format!(
            "Toggles level group {}",
            groups.iter().map(|g| g.to_string()).collect::<Vec<_>>().join(", ")
        ));
    }
    if !warps.is_empty() {
        bullets.push(format!(
            "Warps to map {}",
            warps.iter().map(|m| format!("#{m}")).collect::<Vec<_>>().join(", ")
        ));
    }
    if !set_flags.is_empty() {
        bullets.push(format!(
            "Sets flag {}",
            set_flags.iter().take(6).map(|f| format!("#{f}")).collect::<Vec<_>>().join(", ")
        ));
    } else if !flags.is_empty() {
        bullets.push(format!(
            "Checks flag {}",
            flags.iter().take(6).map(|f| format!("#{f}")).collect::<Vec<_>>().join(", ")
        ));
    }

    BodyAnalysis {
        flags,
        actors,
        battles,
        map_ids,
        bullets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_real_ingame_events_for_d001_and_d020() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        if !root.join("game_assets/scripts/packs/script/d001/script.decompiled.nut").is_file() {
            return;
        }
        let d001 = scan_level(root, "d001_001a", &[128, 223]);
        assert!(d001.events.iter().any(|e| e.area == "d001" && e.function == "OnBeginScene"));
        assert!(d001.events.iter().any(|e| e.area == "d001" && e.function == "OnBattleEnd" && e.battles.contains(&263)));
        assert!(d001.events.iter().any(|e| e.area == "d001" && e.function == "TrgRCommand" && e.actors.contains(&223)));

        let d020 = scan_level(root, "d020_003a", &[]);
        assert!(d020.events.iter().any(|e| e.area == "d020" && e.function == "OnSetupScene"));
        assert!(d020.events.iter().any(|e| e.area == "d020" && e.function == "TrgEvent"));
    }
}
