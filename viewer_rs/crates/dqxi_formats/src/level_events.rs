//! Level events without writing script: port of `tools/level_events.py` (RP3e).
//!
//! A level's events (`editor_projects/events/<level>.json`: triggers, steps, "visible when" rules, exit rules) are
//! generated as `LE_*` Squirrel functions guarded by `GetLevelMapID()`, spliced into the area script (retail or
//! `build/event_edits/<area>.nut`) with one call at the start of each hooked entry point, and compiled with the
//! in-process `script_build` (the Python tool ran it as a subprocess).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::json::{self, Py};
use crate::level_tools::{self as lt, Exit, R};
use crate::pyrepr::{float_repr, str_repr};

const HOOKS: [&str; 4] = ["OnBeginScene", "OnBattleEnd", "TrgRCommand", "TrgMapJumpEvent"];
const OPS: [&str; 6] = ["==", "!=", ">=", "<=", ">", "<"];

fn hook_sig(h: &str) -> &'static str {
    match h {
        "TrgRCommand" => "(type)",
        "TrgMapJumpEvent" => "(map_id, locator, jump_type, fade_time)",
        _ => "()",
    }
}

fn hook_call(h: &str) -> &'static str {
    match h {
        "OnBeginScene" => "        LE_OnBeginScene();",
        "OnBattleEnd" => "        if (LE_OnBattleEnd()) {\n            return;\n        }",
        "TrgRCommand" => "        if (LE_TrgRCommand(type)) {\n            return;\n        }",
        _ => "        if (LE_TrgMapJumpEvent(map_id, locator)) {\n            return;\n        }",
    }
}

// ---------------------------------------------------------------------------------------------- catalogue

fn field(t: &str, default: Py, label: &str) -> Py {
    Py::List(vec![Py::Str(t.into()), default, Py::Str(label.into())])
}

/// The `steps` output: STEPS, TRIGGERS and OPS as the editor reads them.
pub fn catalogue() -> Py {
    let i = |v: i64| Py::Int(v);
    let f = |v: f64| Py::Float(v);
    let s = |v: &str| Py::Str(v.into());
    type Fields = Vec<(&'static str, Py)>;
    let steps: Vec<(&str, &str, bool, Fields, Option<[&str; 2]>)> = vec![
        ("say", "Show dialogue", false, vec![("actor", field("actor", i(0), "Speaker")), ("block", field("text", s(""), "Block (empty = first)"))], None),
        ("ask", "Ask yes / no", false, vec![("actor", field("actor", i(0), "Speaker"))], Some(["yes", "no"])),
        ("sound", "Play sound effect", false, vec![("se", field("se", i(264), "Sound")), ("stop_after", field("int", i(0), "Stop after frames (0 = once)"))], None),
        ("music", "Play music", false, vec![("bgm", field("bgm", i(7), "Music"))], None),
        ("stop_music", "Stop music", false, vec![("frames", field("int", i(20), "Fade frames"))], None),
        (
            "shake",
            "Shake camera",
            false,
            vec![
                ("power", field("float", f(0.3), "Power (3D)")),
                ("power2d", field("float", f(4.0), "Power (2D, pixels)")),
                ("speed", field("float", f(5.0), "Speed")),
                ("frames", field("int", i(20), "Frames")),
            ],
            None,
        ),
        ("flash", "Flash screen", false, vec![("frames", field("int", i(4), "Frames")), ("color", field("color", i(2), "Color"))], None),
        ("fade_out", "Fade out", false, vec![("frames", field("int", i(15), "Frames")), ("color", field("color", i(1), "Color"))], None),
        ("fade_in", "Fade in", false, vec![("frames", field("int", i(15), "Frames")), ("color", field("color", i(1), "Color"))], None),
        ("wait", "Wait", false, vec![("frames", field("int", i(30), "Frames (30 = 1 s)"))], None),
        ("zoom", "Camera zoom", true, vec![("zoom", field("int", i(28), "Zoom (retail 24-32)")), ("frames", field("int", i(30), "Frames"))], None),
        (
            "screen_effect",
            "Screen effect",
            false,
            vec![("effect", field("int", i(2), "Effect (2 sepia, 0 / 255 off)")), ("frames", field("int", i(0), "Frames"))],
            None,
        ),
        ("turn", "Turn to face", false, vec![("who", field("actor", i(0), "Who")), ("to", field("actor", i(0), "Towards"))], None),
        ("show", "Show character", false, vec![("actor", field("actor", i(0), "Character"))], None),
        ("hide", "Hide character", false, vec![("actor", field("actor", i(0), "Character"))], None),
        ("set_flag", "Set flag", false, vec![("flag", field("flag", i(0), "Flag")), ("value", field("int", i(1), "Value"))], None),
        ("give_item", "Give item", false, vec![("item", field("item", i(1), "Item")), ("count", field("int", i(1), "Count"))], None),
        (
            "battle",
            "Start battle",
            false,
            vec![
                ("scenario", field("int", i(304), "Scenario battle row")),
                ("win_flag", field("flag", i(0), "On a win set flag")),
                ("win_value", field("int", i(1), "to")),
            ],
            None,
        ),
        ("warp", "Go to level", false, vec![("map", field("map", i(0), "Level")), ("locator", field("int", i(0), "Arrival point")), ("color", field("color", i(1), "Fade color"))], None),
        (
            "if",
            "If flag",
            false,
            vec![("flag", field("flag", i(0), "Flag")), ("op", field("op", s("=="), "is")), ("value", field("int", i(0), "Value"))],
            Some(["then", "else"]),
        ),
        ("script", "Script line (expert)", false, vec![("code", field("text", s(""), "Squirrel"))], None),
    ];
    let mut st = Py::dict();
    for (name, label, only3d, fields, branches) in steps {
        let mut d = Py::dict();
        d.set("label", label);
        if only3d {
            d.set("only3d", true);
        }
        d.set("fields", Py::Dict(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect()));
        if let Some(b) = branches {
            d.set("branches", b.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        }
        st.set(name, d);
    }
    let mut tr = Py::dict();
    let mut t = |name: &str, label: &str, fields: Vec<(&str, Py)>| {
        let mut d = Py::dict();
        d.set("label", label).set("fields", Py::Dict(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect()));
        tr.set(name, d);
    };
    t("talk", "Talk to / examine a character", vec![("actor", field("actor", i(0), "Character"))]);
    t("step_on", "Walk into an exit / trigger area", vec![("map", field("map", i(0), "Exit leads to")), ("locator", field("int", i(0), "Locator"))]);
    t("enter", "When the level loads", vec![]);
    let mut out = Py::dict();
    out.set("steps", st).set("triggers", tr).set("ops", OPS.iter().map(|o| o.to_string()).collect::<Vec<_>>());
    out
}

// ---------------------------------------------------------------------------------------------- Python value helpers

fn py_str(v: &Py) -> String {
    match v {
        Py::Str(s) => s.clone(),
        Py::Null => "None".into(),
        Py::Bool(b) => if *b { "True" } else { "False" }.into(),
        Py::Int(i) => i.to_string(),
        Py::Float(f) => float_repr(*f),
        Py::List(l) => format!("[{}]", l.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Py::Dict(d) => format!("{{{}}}", d.iter().map(|(k, v)| format!("{}: {}", str_repr(k), py_repr(v))).collect::<Vec<_>>().join(", ")),
    }
}

fn py_repr(v: &Py) -> String {
    match v {
        Py::Str(s) => str_repr(s),
        other => py_str(other),
    }
}

/// `_int(v, default)`: `int(v)`, the default on TypeError / ValueError.
fn int_or(v: Option<&Py>, default: i64) -> i64 {
    match v {
        Some(Py::Int(i)) => *i,
        Some(Py::Bool(b)) => *b as i64,
        Some(Py::Float(f)) if f.is_finite() => f.trunc() as i64,
        Some(Py::Str(s)) => lt::py_int(s).unwrap_or(default),
        _ => default,
    }
}

fn int0(v: Option<&Py>) -> i64 {
    int_or(v, 0)
}

/// `_num(v, default)`: `repr(f)`, or one decimal for whole numbers.
fn num(v: Option<&Py>, default: f64) -> String {
    let f = match v {
        Some(Py::Int(i)) => *i as f64,
        Some(Py::Bool(b)) => *b as i64 as f64,
        Some(Py::Float(f)) => *f,
        Some(Py::Str(s)) => lt::py_float(s).unwrap_or(default),
        _ => default,
    };
    if f.is_finite() && f.fract() == 0.0 { format!("{f:.1}") } else { float_repr(f) }
}

/// `_str(v)`: a JSON string literal of `str(v or "")`.
fn jstr(v: Option<&Py>) -> String {
    let s = match v {
        Some(x) if lt::truthy(x) => py_str(x),
        _ => String::new(),
    };
    json::dumps_compact(&Py::Str(s), false)
}

fn get<'a>(v: &'a Py, k: &str) -> Option<&'a Py> {
    v.get(k)
}

fn truthy(v: Option<&Py>) -> bool {
    v.is_some_and(lt::truthy)
}

fn items(v: Option<&Py>) -> &[Py] {
    v.and_then(Py::as_list).unwrap_or(&[])
}

/// `(e.get("trigger") or {}).get(k)`
fn trig<'a>(e: &'a Py, k: &str) -> Option<&'a Py> {
    get(e, "trigger").filter(|t| lt::truthy(t)).and_then(|t| t.get(k))
}

fn op_of(v: Option<&Py>) -> &'static str {
    match v.and_then(Py::as_str) {
        Some(o) => OPS.iter().find(|x| **x == o).copied().unwrap_or("=="),
        None => "==",
    }
}

fn cond_expr(conds: Option<&Py>) -> String {
    let parts: Vec<String> = items(conds)
        .iter()
        .map(|c| {
            let op = match get(c, "op") {
                None => "==",
                v => op_of(v),
            };
            format!("GetGlobalGameFlag({}) {op} {}", int0(get(c, "flag")), int0(get(c, "value")))
        })
        .collect();
    if parts.is_empty() { "true".into() } else { parts.join(" && ") }
}

fn actor(a: Option<&Py>) -> String {
    format!("GetActorID({})", int0(a))
}

// ---------------------------------------------------------------------------------------------- codegen

struct Gen {
    /// `_ASK`: one local per question across the whole run
    ask: usize,
    /// unique local for held sound-effect handles (`PlaySE` + `WaitFrame` + `StopSE`)
    se: usize,
}

impl Gen {
    fn steps_code(&mut self, steps: Option<&Py>, ind: &str, battles: &mut Vec<Py>) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        let deeper = format!("{ind}    ");
        for s in items(steps) {
            let d = get(s, "do").and_then(Py::as_str).unwrap_or("");
            let g = |k: &str| get(s, k);
            match d {
                "say" => {
                    out.push(format!("{ind}IEMessageSetup({});", int0(g("actor"))));
                    if truthy(g("block")) {
                        out.push(format!("{ind}IEChangeBlock({});", jstr(g("block"))));
                    }
                    out.push(format!("{ind}MessageLoop(-1);"));
                    out.push(format!("{ind}MessageEnd();"));
                }
                "ask" => {
                    self.ask += 1;
                    let var = format!("answer{}", self.ask);
                    out.extend([
                        format!("{ind}IEMessageSetup({});", int0(g("actor"))),
                        format!("{ind}local {var} = MessageLoop(-1);"),
                        format!("{ind}if ({var} == 0) {{"),
                        format!("{ind}    IEChangeBlock(\"【はいの場合】\");"),
                        format!("{ind}    MessageLoop(-1);"),
                        format!("{ind}    MessageEnd();"),
                    ]);
                    out.extend(self.steps_code(g("yes"), &deeper, battles));
                    out.extend([
                        format!("{ind}}} else {{"),
                        format!("{ind}    IEChangeBlock(\"【いいえの場合】\");"),
                        format!("{ind}    MessageLoop(-1);"),
                        format!("{ind}    MessageEnd();"),
                    ]);
                    out.extend(self.steps_code(g("no"), &deeper, battles));
                    out.push(format!("{ind}}}"));
                }
                "sound" => {
                    let se_id = int_or(g("se"), 264);
                    let stop_after = int0(g("stop_after"));
                    if stop_after > 0 {
                        self.se += 1;
                        let h = format!("se{}", self.se);
                        out.extend([
                            format!("{ind}local {h} = PlaySE({se_id});"),
                            format!("{ind}WaitFrame({stop_after});"),
                            format!("{ind}StopSE({h}, 5);"),
                        ]);
                    } else {
                        out.push(format!("{ind}PlaySE({se_id});"));
                    }
                }
                "music" => out.push(format!("{ind}PlayBGM({}, 0);", int_or(g("bgm"), 7))),
                "stop_music" => out.push(format!("{ind}StopBGM({});", int_or(g("frames"), 20))),
                "shake" => {
                    let (sp, fr) = (num(g("speed"), 5.0), int_or(g("frames"), 20));
                    out.push(format!("{ind}CameraShake({}, {sp}, {fr});", num(g("power"), 0.3)));
                    out.push(format!("{ind}Camera2DShake({}, {sp}, {fr});", num(g("power2d"), 4.0)));
                }
                "flash" => {
                    let f = int_or(g("frames"), 4);
                    let col = int_or(g("color"), 2);
                    out.extend([
                        format!("{ind}StartFadeOut(true, {f}, {col});"),
                        format!("{ind}WaitAllFade();"),
                        format!("{ind}StartFadeIn(true, {}, {col});", f * 2 + 2),
                        format!("{ind}WaitAllFade();"),
                    ]);
                }
                "fade_out" | "fade_in" => {
                    let f = int_or(g("frames"), 15);
                    let col = int_or(g("color"), 1);
                    let w = if d == "fade_out" { "StartFadeOut" } else { "StartFadeIn" };
                    out.extend([format!("{ind}{w}(true, {f}, {col});"), format!("{ind}{w}(false, {f}, {col});"), format!("{ind}WaitAllFade();")]);
                }
                "wait" => out.push(format!("{ind}WaitFrame({});", int_or(g("frames"), 30))),
                "zoom" => out.push(format!("{ind}CameraZoom({}, {});", int_or(g("zoom"), 28), int_or(g("frames"), 30))),
                "screen_effect" => out.push(format!("{ind}ScreenEffectChange({}, {});", int_or(g("effect"), 2), int0(g("frames")))),
                "turn" => {
                    let (w, t) = (actor(g("who")), actor(g("to")));
                    out.push(format!("{ind}ActorTurnTarget({w}, {t});"));
                    out.push(format!("{ind}Actor2DTurnTarget({w}, {t});"));
                }
                "show" | "hide" => {
                    let v = if d == "show" { "true" } else { "false" };
                    let a = actor(g("actor"));
                    out.extend([
                        format!("{ind}ActorSetVisible({a}, {v});"),
                        format!("{ind}ActorSetCollide({a}, {v});"),
                        format!("{ind}Actor2DSetCollide({a}, {v});"),
                        format!("{ind}ActorSetShadow({a}, {v});"),
                    ]);
                }
                "set_flag" => out.push(format!("{ind}SetGlobalGameFlag({}, {});", int0(g("flag")), int_or(g("value"), 1))),
                "give_item" => out.push(format!("{ind}AutoAddItemInParty({}, {});", int_or(g("item"), 1), int_or(g("count"), 1))),
                "battle" => {
                    battles.push(s.clone());
                    out.push(format!("{ind}LoadScenarioBattle({});", int_or(g("scenario"), 304)));
                }
                "warp" => {
                    let col = int_or(g("color"), 1);
                    out.extend([
                        format!("{ind}StartFadeOut(true, 15, {col});"),
                        format!("{ind}StartFadeOut(false, 15, {col});"),
                        format!("{ind}WaitAllFade();"),
                        format!("{ind}LoadField({}, {}, 255);", int0(g("map")), int0(g("locator"))),
                    ]);
                }
                "if" => {
                    let op = op_of(g("op"));
                    out.push(format!("{ind}if (GetGlobalGameFlag({}) {op} {}) {{", int0(g("flag")), int0(g("value"))));
                    out.extend(self.steps_code(g("then"), &deeper, battles));
                    if truthy(g("else")) {
                        out.push(format!("{ind}}} else {{"));
                        out.extend(self.steps_code(g("else"), &deeper, battles));
                    }
                    out.push(format!("{ind}}}"));
                }
                "script" => {
                    let code = match g("code") {
                        Some(c) if lt::truthy(c) => py_str(c),
                        _ => String::new(),
                    };
                    let code = code.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\x1c'..='\x1f'));
                    if !code.is_empty() {
                        let line = if code.ends_with([';', '}', '{']) { code.to_string() } else { format!("{code};") };
                        out.push(format!("{ind}{line}"));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// `generate`: function sources (name -> text, 4-space indented table members) for the levels of one area.
    fn generate(&mut self, levels: &[Py]) -> Vec<(String, String)> {
        let mut fns: Vec<(String, String)> = vec![];
        let (mut talk, mut step, mut battle_end, mut exits): (Vec<String>, Vec<String>, Vec<String>, Vec<String>) = Default::default();
        let mut begin: Vec<(i64, String, String)> = vec![];
        let mut battles_seen: HashSet<i64> = HashSet::new();
        for lv in levels {
            let mid = int0(get(lv, "map_id"));
            let ev = get(lv, "events").cloned().unwrap_or(Py::dict());
            let mut hidden: Vec<(i64, String)> = vec![];
            for c in items(get(&ev, "conditions")) {
                if get(c, "actor").is_some_and(|a| *a != Py::Null) {
                    let a = int0(get(c, "actor"));
                    let v = cond_expr(get(c, "visible_if"));
                    match hidden.iter_mut().find(|(k, _)| *k == a) {
                        Some(slot) => slot.1 = v,
                        None => hidden.push((a, v)),
                    }
                }
            }
            for (k, e) in items(get(&ev, "events")).iter().enumerate() {
                let name = format!("LE_{mid}_{k}");
                let mut battles = vec![];
                let mut body = self.steps_code(get(e, "steps"), "        ", &mut battles);
                if trig(e, "kind").and_then(Py::as_str) == Some("enter") {
                    // started from OnBeginScene while the level is still faded out: fade in first (emulator-proven)
                    let mut pre = vec![
                        "        StartFadeIn(true, 15, 1);".to_string(),
                        "        StartFadeIn(false, 15, 1);".to_string(),
                        "        WaitAllFade();".to_string(),
                    ];
                    pre.append(&mut body);
                    body = pre;
                }
                let mut text = vec![format!("    function {name}() {{")];
                text.extend(body);
                text.push("    }".into());
                set_fn(&mut fns, &name, text.join("\n"));
                for b in &battles {
                    let row = int_or(get(b, "scenario"), 304);
                    if !battles_seen.insert(row) {
                        continue;
                    }
                    battle_end.push(format!("        if (battle_id == {row}) {{"));
                    battle_end.push("            if (GetBattleResult() != 2) {".into());
                    if truthy(get(b, "win_flag")) {
                        battle_end.push(format!("                SetGlobalGameFlag({}, {});", int0(get(b, "win_flag")), int_or(get(b, "win_value"), 1)));
                    }
                    battle_end.extend(
                        [
                            "            } else {",
                            "                local half = IsHalfGoldScenarioBattle(battle_id);",
                            "                DefaultBattleLoseRespawn(half);",
                            "            }",
                            "            return true;",
                            "        }",
                        ]
                        .map(String::from),
                    );
                }
                let kind = trig(e, "kind").and_then(Py::as_str);
                let gate = cond_expr(get(e, "only_if"));
                match kind {
                    Some("talk") => {
                        let a = int0(trig(e, "actor"));
                        let mut actors_list = vec![a];
                        for extra in items(trig(e, "extra_actors")) {
                            let ea = int0(Some(extra));
                            if !actors_list.contains(&ea) {
                                actors_list.push(ea);
                            }
                        }
                        let rc_match = if actors_list.len() == 1 {
                            format!("rc_id == {a}")
                        } else {
                            let parts: Vec<String> = actors_list.iter().map(|id| format!("rc_id == {id}")).collect();
                            format!("({})", parts.join(" || "))
                        };
                        let vis = hidden.iter().find(|(k, _)| *k == a).map(|(_, v)| v.clone()).unwrap_or_else(|| "true".into());
                        talk.extend([
                            format!("            if (map_id == {mid} && {rc_match}) {{"),
                            format!("                if (({vis}) && ({gate})) {{"),
                            format!("                    StartEvent({name});"),
                            "                } else {".into(),
                            "                    CatchEvent();".into(),
                            "                }".into(),
                            "                return true;".into(),
                            "            }".into(),
                        ]);
                    }
                    Some("step_on") => {
                        step.extend([
                            format!("        if (here == {mid} && map_id == {} && locator == {}) {{", int0(trig(e, "map")), int0(trig(e, "locator"))),
                            "            CatchEvent();".into(),
                            format!("            if ({gate}) {{"),
                            format!("                StartEvent({name});"),
                            "            }".into(),
                            "            return true;".into(),
                            "        }".into(),
                        ]);
                    }
                    Some("enter") => begin.push((mid, gate, name.clone())),
                    _ => {}
                }
            }
            // hidden characters that nobody's event handles still must not talk
            let mut handled: HashSet<i64> = HashSet::new();
            for e in items(get(&ev, "events")) {
                if trig(e, "kind").and_then(Py::as_str) == Some("talk") {
                    handled.insert(int0(trig(e, "actor")));
                    for extra in items(trig(e, "extra_actors")) {
                        handled.insert(int0(Some(extra)));
                    }
                }
            }
            for (a, vis) in &hidden {
                if !handled.contains(a) {
                    talk.extend([
                        format!("            if (map_id == {mid} && rc_id == {a} && !({vis})) {{"),
                        "                CatchEvent();".into(),
                        "                return true;".into(),
                        "            }".into(),
                    ]);
                }
            }
            for x in items(get(&ev, "exits")) {
                exits.extend([
                    format!(
                        "        if (here == {mid} && map_id == {} && locator == {} && !({})) {{",
                        int0(get(x, "map")),
                        int0(get(x, "locator")),
                        cond_expr(get(x, "works_if"))
                    ),
                    "            CatchEvent();".into(),
                    "            return true;".into(),
                    "        }".into(),
                ]);
            }
        }
        // OnBeginScene: visibility rules, then the first matching "enter" event
        let mut lines = vec!["    function LE_OnBeginScene() {".to_string(), "        local map_id = GetLevelMapID();".into()];
        for lv in levels {
            let mid = int0(get(lv, "map_id"));
            let ev = get(lv, "events").cloned().unwrap_or(Py::dict());
            let conds: Vec<&Py> = items(get(&ev, "conditions")).iter().filter(|c| get(c, "actor").is_some_and(|a| *a != Py::Null)).collect();
            let enters: Vec<&(i64, String, String)> = begin.iter().filter(|b| b.0 == mid).collect();
            if conds.is_empty() && enters.is_empty() {
                continue;
            }
            lines.push(format!("        if (map_id == {mid}) {{"));
            for c in conds {
                let a = actor(get(c, "actor"));
                let vis_expr = cond_expr(get(c, "visible_if"));
                let lock_facing = truthy(get(c, "lock_facing"));
                let has_vis = !items(get(c, "visible_if")).is_empty();
                if has_vis {
                    lines.extend([
                        format!("            if (!({vis_expr})) {{"),
                        format!("                ActorSetVisible({a}, false);"),
                        format!("                ActorSetCollide({a}, false);"),
                        format!("                Actor2DSetCollide({a}, false);"),
                        format!("                ActorSetShadow({a}, false);"),
                    ]);
                    if get(c, "hide_locator").is_some_and(|h| *h != Py::Null) {
                        lines.push(format!("                ActorWarpToMapJumpLocatorID({a}, {});", int0(get(c, "hide_locator"))));
                    }
                    if lock_facing {
                        lines.extend([
                            "            } else {".into(),
                            format!("                ActorSetCtrlOption({a}, 2, true);"),
                        ]);
                    }
                    lines.push("            }".into());
                } else if lock_facing {
                    lines.push(format!("            ActorSetCtrlOption({a}, 2, true);"));
                }
            }
            for (n, (_, gate, name)) in enters.into_iter().enumerate() {
                lines.push(format!("            {} ({gate}) {{", if n == 0 { "if" } else { "else if" }));
                lines.push(format!("                StartEvent({name});"));
                lines.push("            }".into());
            }
            lines.push("        }".into());
        }
        lines.push("    }".into());
        set_fn(&mut fns, "LE_OnBeginScene", lines.join("\n"));
        let mut t = vec![
            "    function LE_TrgRCommand(type) {".to_string(),
            "        if (type == 10) {".into(),
            "            local map_id = GetLevelMapID();".into(),
            "            local target_id = GetTargetActorID();".into(),
            "            local rc_id = GetActorRegionCharacterID(target_id);".into(),
        ];
        t.extend(talk);
        t.extend(["        }".to_string(), "        return false;".into(), "    }".into()]);
        set_fn(&mut fns, "LE_TrgRCommand", t.join("\n"));
        let mut j = vec!["    function LE_TrgMapJumpEvent(map_id, locator) {".to_string(), "        local here = GetLevelMapID();".into()];
        j.extend(step);
        j.extend(exits);
        j.extend(["        return false;".to_string(), "    }".into()]);
        set_fn(&mut fns, "LE_TrgMapJumpEvent", j.join("\n"));
        let mut b = vec!["    function LE_OnBattleEnd() {".to_string(), "        local battle_id = GetScenarioBattleID();".into()];
        b.extend(battle_end);
        b.extend(["        return false;".to_string(), "    }".into()]);
        set_fn(&mut fns, "LE_OnBattleEnd", b.join("\n"));
        fns
    }
}

fn set_fn(fns: &mut Vec<(String, String)>, name: &str, text: String) {
    match fns.iter_mut().find(|(n, _)| n == name) {
        Some(slot) => slot.1 = text,
        None => fns.push((name.to_string(), text)),
    }
}

// ---------------------------------------------------------------------------------------------- splice

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `re.sub(r"\n    function LE_\w+\([^)]*\) \{\n.*?\n    \}(?=\n)", "", text, flags=re.S)`
fn drop_le_functions(text: &str) -> String {
    const HEAD: &str = "\n    function LE_";
    let mut out = String::new();
    let mut pos = 0;
    let mut from = 0;
    while let Some(rel) = text[from..].find(HEAD) {
        let at = from + rel;
        let m = (|| {
            let rest = &text[at + HEAD.len()..];
            let wlen: usize = rest.chars().take_while(|&c| is_word(c)).map(char::len_utf8).sum();
            if wlen == 0 {
                return None;
            }
            let mut i = at + HEAD.len() + wlen;
            if !text[i..].starts_with('(') {
                return None;
            }
            i += 1 + text[i + 1..].find(')')?;
            if !text[i + 1..].starts_with(" {\n") {
                return None;
            }
            let body = i + 1 + 3;
            let close = text[body..].find("\n    }\n")?;
            Some(body + close + "\n    }".len())
        })();
        match m {
            Some(end) => {
                out.push_str(&text[pos..at]);
                pos = end;
                from = end;
            }
            None => from = at + 1,
        }
    }
    out.push_str(&text[pos..]);
    out
}

/// `re.search(rf"\n    function {hook}\([^)]*\) \{{(\}})?\n", text)` -> (start, end, empty body)
fn find_hook(text: &str, hook: &str) -> Option<(usize, usize, bool)> {
    let head = format!("\n    function {hook}(");
    let mut from = 0;
    while let Some(rel) = text[from..].find(&head) {
        let at = from + rel;
        let open = at + head.len();
        if let Some(c) = text[open..].find(')') {
            let i = open + c + 1;
            if text[i..].starts_with(" {}\n") {
                return Some((at, i + 4, true));
            }
            if text[i..].starts_with(" {\n") {
                return Some((at, i + 3, false));
            }
        }
        from = at + 1;
    }
    None
}

fn insert_before_end(text: &str, area: &str, add: &str) -> R<String> {
    let end = text.rfind("\n};").ok_or_else(|| Exit::Sys(format!("script/{area}: table end not found")))?;
    Ok(format!("{}{add}{}", &text[..end + 1], &text[end + 1..]))
}

/// `splice`: drop an earlier build's functions and hook calls, hook the entry points, add the functions.
pub fn splice(text: &str, area: &str, fns: &[(String, String)]) -> R<String> {
    let mut text = drop_le_functions(text);
    for h in HOOKS {
        text = text.replace(&format!("\n{}", hook_call(h)), "");
    }
    for hook in HOOKS {
        match find_hook(&text, hook) {
            None => {
                // the area has no such entry point: add one that only calls ours
                let add = format!("    function {hook}{} {{\n{}\n    }}\n", hook_sig(hook), hook_call(hook));
                text = insert_before_end(&text, area, &add)?;
            }
            Some((start, end, true)) => {
                let head = text[start..end - 3].trim_end_matches('{').to_string();
                text = format!("{}{head}{{\n{}\n    }}\n{}", &text[..start], hook_call(hook), &text[end..]);
            }
            Some((_, end, false)) => {
                text = format!("{}{}\n{}", &text[..end], hook_call(hook), &text[end..]);
            }
        }
    }
    let mut names: Vec<&(String, String)> = fns.iter().collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    let add = names.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n") + "\n";
    insert_before_end(&text, area, &add)
}

// ---------------------------------------------------------------------------------------------- data

struct Ctx {
    root: PathBuf,
    events: PathBuf,
    area_table: Option<Vec<(i64, String)>>,
    codegen: Gen,
}

fn rows(lm: &[u8]) -> Vec<(i64, String, i64)> {
    let mut out = vec![];
    for i in 0..1454usize {
        let base = lt::LM_BASE + i * lt::LM_ROW;
        if base + lt::LM_ROW > lm.len() {
            break;
        }
        let off = u32::from_le_bytes(lm[base..base + 4].try_into().unwrap());
        let at = ((base as u64 + off as u64) & 0xFFFF_FFFF) as usize;
        let name = if at < lm.len() {
            let raw = &lm[at..(at + 24).min(lm.len())];
            let raw = raw.split(|&b| b == 0).next().unwrap_or(&[]);
            raw.iter().map(|&b| if b < 0x80 { b as char } else { '\u{fffd}' }).collect()
        } else {
            String::new()
        };
        out.push((i as i64, name, lm[base + 5] as i64));
    }
    out
}

/// `^[a-z]\d{3}_\d{3}[a-z]$`
fn level_code(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 9
        && b[0].is_ascii_lowercase()
        && b[1..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'_'
        && b[5..8].iter().all(u8::is_ascii_digit)
        && b[8].is_ascii_lowercase()
}

impl Ctx {
    fn retail_nut(&self) -> PathBuf {
        self.root.join("game_assets").join("scripts").join("packs").join("script")
    }

    fn load(&self, level: &str) -> Py {
        let mut d = std::fs::read_to_string(self.events.join(format!("{level}.json")))
            .ok()
            .and_then(|t| json::loads(&t).ok())
            .filter(|v| matches!(v, Py::Dict(_)))
            .unwrap_or(Py::dict());
        for k in ["events", "conditions", "exits"] {
            if d.get(k).is_none() {
                d.set(k, Py::List(vec![]));
            }
        }
        d
    }

    /// `area_table`: level_map area byte (+5) -> the area script most retail levels of that area have.
    fn area_table(&mut self) -> R<Vec<(i64, String)>> {
        if let Some(t) = &self.area_table {
            return Ok(t.clone());
        }
        let lm = lt::level_map_bytes(&self.root, &self.root.join("build").join("__no_mod__"))?;
        let mut votes: Vec<(i64, Vec<(String, usize)>)> = vec![];
        for (_, name, area) in rows(&lm) {
            if !level_code(&name) {
                continue;
            }
            let prefix = name[..4].to_string();
            let pos = match votes.iter().position(|(a, _)| *a == area) {
                Some(p) => p,
                None => {
                    votes.push((area, vec![]));
                    votes.len() - 1
                }
            };
            let c = &mut votes[pos].1;
            match c.iter_mut().find(|(p, _)| *p == prefix) {
                Some(e) => e.1 += 1,
                None => c.push((prefix, 1)),
            }
        }
        let mut out = vec![];
        for (area, mut c) in votes {
            c.sort_by(|a, b| b.1.cmp(&a.1)); // stable: ties keep first-seen order (Counter.most_common)
            if let Some((prefix, _)) = c.into_iter().find(|(p, _)| self.retail_nut().join(p).join("script.decompiled.nut").is_file()) {
                out.push((area, prefix));
            }
        }
        self.area_table = Some(out.clone());
        Ok(out)
    }

    fn level_info(&mut self, level: &str, m: &Path) -> R<Py> {
        let lm = lt::level_map_bytes(&self.root, m)?;
        let table = self.area_table()?;
        for (i, name, area) in rows(&lm) {
            if name == level {
                let mut d = Py::dict();
                d.set("level", level).set("map_id", i).set("area_byte", area);
                d.set("area", table.iter().find(|(a, _)| *a == area).map(|(_, p)| Py::Str(p.clone())).unwrap_or(Py::Null));
                return Ok(d);
            }
        }
        Err(Exit::Sys(format!("{level} has no row in syscmn/level_map")))
    }

    /// `area_levels`: every level of an area script that has an events file.
    fn area_levels(&mut self, area: &Py, m: &Path) -> R<Vec<Py>> {
        let mut out = vec![];
        if !self.events.is_dir() {
            return Ok(out);
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.events)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json"))).collect())
            .unwrap_or_default();
        files.sort_by_key(|p| p.to_string_lossy().to_lowercase());
        for f in files {
            let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let mut info = match self.level_info(&stem, m) {
                Ok(i) => i,
                Err(Exit::Sys(_)) => continue,
                Err(e) => return Err(e),
            };
            if info.get("area") == Some(area) {
                let ev = self.load(&stem);
                info.set("events", ev);
                out.push(info);
            }
        }
        Ok(out)
    }

    fn base_source(&self, area: &str) -> R<(String, String)> {
        let e = self.root.join("build").join("event_edits").join(format!("{area}.nut"));
        if e.is_file() {
            return Ok((crate::script_build::read_text_universal(&lt::read(&e)?), lt::pstr(&e)));
        }
        let p = self.retail_nut().join(area).join("script.decompiled.nut");
        if !p.is_file() {
            return Err(Exit::Sys(format!("no decompiled script for area {area}")));
        }
        Ok((crate::script_build::read_text_universal(&lt::read(&p)?), lt::pstr(&p)))
    }

    fn build(&mut self, level: &str, m: &Path, stage: bool) -> R<Py> {
        let info = self.level_info(level, m)?;
        let area = match info.get("area") {
            Some(Py::Str(a)) if !a.is_empty() => a.clone(),
            _ => {
                return Err(Exit::Sys(format!(
                    "{level}: no area script found for area byte {}",
                    info.get("area_byte").map(py_str).unwrap_or_default()
                )))
            }
        };
        let mut levels = self.area_levels(&Py::Str(area.clone()), m)?;
        if !levels.iter().any(|lv| lv.get("level").and_then(Py::as_str) == Some(level)) {
            let mut lv = info.clone();
            lv.set("events", self.load(level));
            levels.push(lv);
        }
        let (text, base) = self.base_source(&area)?;
        let fns = self.codegen.generate(&levels);
        let src = splice(&text, &area, &fns)?;
        let outdir = self.root.join("build").join("level_events");
        lt::mkdirs(&outdir)?;
        let out = outdir.join(format!("{area}.nut"));
        lt::write_text(&out, &src)?;
        let mut args = vec![if stage { "pack" } else { "compile" }.to_string(), lt::pstr(&out), "--area".into(), area.clone()];
        if stage {
            args.extend(["--mod".to_string(), lt::pstr(m)]);
        } else {
            args.extend(["-o".to_string(), lt::pstr(&outdir.join(format!("{area}.cnut")))]);
        }
        let r = crate::tools::run(&self.root, "script_build", &args, None);
        if r.code != 0 {
            let all: Vec<char> = (r.stdout + &r.stderr).chars().collect();
            let tail: String = all[all.len().saturating_sub(3000)..].iter().collect();
            return Err(Exit::Sys(format!("script_build failed for {area}:\n{tail}")));
        }
        let mut res = Py::dict();
        res.set("level", level)
            .set("area", area.as_str())
            .set("map_id", info.get("map_id").cloned().unwrap_or(Py::Null))
            .set("levels", levels.iter().map(|lv| lv.get("level").cloned().unwrap_or(Py::Null)).collect::<Vec<Py>>())
            .set("events", levels.iter().map(|lv| lv.get("events").and_then(|e| e.get("events")).and_then(Py::as_list).map_or(0, |l| l.len())).sum::<usize>())
            .set("source", lt::pstr(&out))
            .set("base", base)
            .set("staged", stage);
        Ok(res)
    }
}

/// `python -m tools.level_events <args>`.
pub fn cmd(root: &Path, args: &[String]) -> R<String> {
    let a = lt::Args::parse(args, &[("--mod", 1)], &["--stage"])?;
    let c = a.choice(0, "cmd", &["show", "build", "preview", "steps", "areas"])?;
    if a.pos.len() > 2 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[2..].join(" "))));
    }
    let events = match std::env::var("LEVEL_EVENTS_DIR") {
        Ok(d) if !d.is_empty() => lt::abs(root, &d),
        _ => root.join("editor_projects").join("events"),
    };
    let mut ctx = Ctx { root: root.to_path_buf(), events, area_table: None, codegen: Gen { ask: 0, se: 0 } };
    if c == "steps" {
        return Ok(json::dumps_compact(&catalogue(), false) + "\n");
    }
    if c == "areas" {
        let t = ctx.area_table()?;
        let d = Py::Dict(t.into_iter().map(|(k, v)| (k.to_string(), Py::Str(v))).collect());
        return Ok(json::dumps_compact(&d, true) + "\n");
    }
    let Some(level) = a.pos.get(1).cloned() else { return Err(Exit::Sys("give a level".into())) };
    let m = a.path(root, "--mod").unwrap_or_else(|| root.join("mod"));
    match c.as_str() {
        "show" => {
            let mut info = ctx.level_info(&level, &m)?;
            info.set("events", ctx.load(&level));
            info.set("path", lt::pstr(&ctx.events.join(format!("{level}.json"))));
            Ok(json::dumps_compact(&info, false) + "\n")
        }
        "preview" => {
            let info = ctx.level_info(&level, &m)?;
            let area = info.get("area").cloned().unwrap_or(Py::Null);
            let mut levels: Vec<Py> = ctx.area_levels(&area, &m)?.into_iter().filter(|lv| lv.get("level").and_then(Py::as_str) != Some(level.as_str())).collect();
            let mut lv = info.clone();
            lv.set("events", ctx.load(&level));
            levels.push(lv);
            let fns = ctx.codegen.generate(&levels);
            Ok(fns.into_iter().map(|(_, t)| t).collect::<Vec<_>>().join("\n") + "\n")
        }
        _ => {
            let r = ctx.build(&level, &m, a.flag("--stage"))?;
            Ok(json::dumps_compact(&r, false) + "\n")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splice_hooks_and_replaces_old_functions() {
        let base = "this.t <- {\n    function OnBeginScene() {\n        Foo();\n    }\n    function TrgRCommand(type) {}\n    function LE_9_0() {\n        Old();\n    }\n};\n";
        // generated functions always have a body line (an empty `{\n    }` would not be dropped, as in Python)
        let fns = vec![("LE_OnBeginScene".to_string(), "    function LE_OnBeginScene() {\n        local map_id = GetLevelMapID();\n    }".to_string())];
        let out = splice(base, "x", &fns).unwrap();
        assert!(!out.contains("Old()"));
        assert!(out.contains("    function OnBeginScene() {\n        LE_OnBeginScene();\n        Foo();"));
        assert!(out.contains("    function TrgRCommand(type) {\n        if (LE_TrgRCommand(type)) {"));
        assert!(out.contains("    function OnBattleEnd() {\n        if (LE_OnBattleEnd()) {"));
        // a second splice of the output gives the same text
        assert_eq!(splice(&out, "x", &fns).unwrap(), out);
    }

    #[test]
    fn numbers_print_like_python() {
        assert_eq!(num(Some(&Py::Int(4)), 0.0), "4.0");
        assert_eq!(num(Some(&Py::Float(0.3)), 0.0), "0.3");
        assert_eq!(num(Some(&Py::Str("x".into())), 5.0), "5.0");
        assert_eq!(int_or(Some(&Py::Str(" 12 ".into())), 0), 12);
        assert_eq!(int_or(Some(&Py::Null), 264), 264);
    }

    #[test]
    fn generates_hide_locator_lock_facing_multi_actor_and_stop_se() {
        let doc = json::loads(
            r#"{
                "map_id": 744,
                "events": {
                    "conditions": [{
                        "actor": 87,
                        "visible_if": [{"flag": 653, "op": "!=", "value": 0}],
                        "hide_locator": 29,
                        "lock_facing": true
                    }],
                    "events": [{
                        "name": "Exit Portal",
                        "trigger": {"kind": "talk", "actor": 87, "extra_actors": [88]},
                        "only_if": [],
                        "steps": [
                            {"do": "sound", "se": 277, "stop_after": 35},
                            {"do": "warp", "map": 108, "locator": 23, "color": 2}
                        ]
                    }]
                }
            }"#,
        )
        .unwrap();
        let mut g = Gen { ask: 0, se: 0 };
        let fns = g.generate(&[doc]);
        let all: String = fns.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>().join("\n");
        assert!(all.contains("ActorWarpToMapJumpLocatorID(GetActorID(87), 29);"), "{all}");
        assert!(all.contains("ActorSetCtrlOption(GetActorID(87), 2, true);"), "{all}");
        assert!(all.contains("(rc_id == 87 || rc_id == 88)"), "{all}");
        assert!(all.contains("local se1 = PlaySE(277);\n        WaitFrame(35);\n        StopSE(se1, 5);"), "{all}");
        assert!(all.contains("StartFadeOut(true, 15, 2);"), "{all}");
    }
}
