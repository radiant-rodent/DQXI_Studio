//! Add and remove steps in the Yes / No branches of a talk event without hand-editing script.
//! Port of `tools/event_actions.py`.

use crate::paths::Shown;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::npc_talk::describe;
use crate::tools::ToolOut;

fn edits_dir(root: &Path) -> PathBuf {
    root.join("build").join("event_edits")
}

fn source_path(root: &Path, area: &str) -> PathBuf {
    let edited = edits_dir(root).join(format!("{area}.nut"));
    if edited.exists() {
        return edited;
    }
    root.join("game_assets/scripts/packs/script").join(area).join("script.decompiled.nut")
}

fn match_func_head(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("    function ")?;
    let paren = rest.find('(')?;
    let name = &rest[..paren];
    if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Some(name)
    } else {
        None
    }
}

fn is_allowed_step(code: &str) -> bool {
    let Some(no_semi) = code.strip_suffix(';') else { return false };
    let Some(lp) = no_semi.find('(') else { return false };
    let Some(rp) = no_semi.strip_suffix(')') else { return false };
    let name = &no_semi[..lp];
    if !matches!(
        name,
        "SetGlobalGameFlag" | "SetScenarioFlag" | "SetQuestFlag" | "SetLevelGroupEnable" | "AutoAddItemInParty"
    ) {
        return false;
    }
    let args = &rp[lp + 1..];
    let Some((a, b)) = args.split_once(", ") else { return false };
    let a_ok = !a.is_empty() && a.chars().all(|c| c.is_ascii_digit());
    let b_ok = (!b.is_empty() && b.chars().all(|c| c.is_ascii_digit())) || b == "true" || b == "false";
    a_ok && b_ok
}

fn is_dialogue_call(text: &str) -> bool {
    for p in ["IEChangeBlock(", "MessageLoop(", "Message(", "MessageEnd("] {
        if text.starts_with(p) {
            return true;
        }
    }
    if let Some(rest) = text.strip_prefix("WaitMessage")
        && let Some(lp) = rest.find('(') {
            return rest[..lp].chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        }
    false
}

fn extract_ie_change_block(text: &str) -> Option<&str> {
    let idx = text.find("IEChangeBlock(\"")?;
    let rest = &text[idx + "IEChangeBlock(\"".len()..];
    let end = rest.find('"')?;
    if rest[end..].starts_with("\")") { Some(&rest[..end]) } else { None }
}

fn match_cond_line(raw: &str) -> Option<(&str, &str, &str)> {
    let trimmed = raw.trim_start();
    let indent_len = raw.len() - trimmed.len();
    let after_prefix = if let Some(r) = trimmed.strip_prefix('}') {
        let r = r.trim_start();
        let r = r.strip_prefix("else")?;
        if !r.starts_with(char::is_whitespace) {
            return None;
        }
        let r = r.trim_start();
        r.strip_prefix("if")?
    } else {
        trimmed.strip_prefix("if")?
    };
    let after_if = after_prefix.trim_start();
    let lp_rel = after_if.strip_prefix('(')?;
    let prefix_len = raw.len() - lp_rel.len();
    let _ = indent_len;
    let rtrim = raw.trim_end();
    let before_brace = rtrim.strip_suffix('{')?.trim_end();
    let before_paren = before_brace.strip_suffix(')')?;
    let suffix_start = before_paren.len();
    if suffix_start <= prefix_len {
        return None;
    }
    Some((&raw[..prefix_len], &raw[prefix_len..suffix_start], &raw[suffix_start..]))
}

fn match_block_line(raw: &str) -> Option<(&str, &str, &str)> {
    let trimmed = raw.trim_start();
    let rest = trimmed.strip_prefix("IEChangeBlock(\"")?;
    let prefix_len = raw.len() - rest.len();
    let end_q = rest.find('"')?;
    let after = &rest[end_q..];
    if after.trim_end() != "\");" {
        return None;
    }
    Some((&raw[..prefix_len], &rest[..end_q], after))
}

struct BranchLoc {
    yes: Option<(usize, usize)>,
    no: Option<(usize, usize)>,
    indent: usize,
    start: usize,
}

fn locate(lines: &[String], event: &str) -> Result<BranchLoc, String> {
    let start = lines
        .iter()
        .position(|l| match_func_head(l) == Some(event))
        .ok_or_else(|| format!("event {event} is not in this script"))?;
    let mut i = start + 1;
    while i < lines.len() && match_func_head(&lines[i]).is_none() {
        if lines[i].trim() == "if (result == 0) {" {
            let indent = lines[i].len() - lines[i].trim_start().len();
            let yes_first = i + 1;
            let mut j = yes_first;
            while j < lines.len()
                && !(lines[j].len() - lines[j].trim_start().len() == indent && lines[j].trim().starts_with('}'))
            {
                j += 1;
            }
            if j >= lines.len() {
                break;
            }
            if lines[j].trim() == "} else {" {
                let mut k = j + 1;
                while k < lines.len()
                    && !(lines[k].len() - lines[k].trim_start().len() == indent && lines[k].trim() == "}")
                {
                    k += 1;
                }
                return Ok(BranchLoc { yes: Some((yes_first, j)), no: Some((j + 1, k)), indent, start });
            }
            return Ok(BranchLoc { yes: Some((yes_first, j)), no: None, indent, start });
        }
        i += 1;
    }
    Ok(BranchLoc { yes: None, no: None, indent: 0, start })
}

fn function_span(lines: &[String], event: &str) -> Result<(usize, usize), String> {
    let start = lines
        .iter()
        .position(|l| match_func_head(l) == Some(event))
        .ok_or_else(|| format!("event {event} is not in this script"))?;
    let mut end = start + 1;
    while end < lines.len() && match_func_head(&lines[end]).is_none() {
        end += 1;
    }
    Ok((start, end))
}

fn steps(lines: &[String], span: Option<(usize, usize)>, indent: usize) -> Vec<Value> {
    let Some((lo, hi)) = span else { return Vec::new() };
    let mut out = Vec::new();
    for i in lo..hi {
        let raw = &lines[i];
        let text = raw.trim();
        if text.is_empty() {
            continue;
        }
        let direct = raw.len() - raw.trim_start().len() == indent + 4;
        let single = direct
            && text.ends_with(';')
            && !text.starts_with("if ")
            && !text.starts_with("local ")
            && !text.starts_with("return")
            && !text.starts_with('}');
        let block = extract_ie_change_block(text);
        let plain = if let Some(b) = block {
            Some(format!("say block {b}"))
        } else if is_dialogue_call(text) {
            None
        } else {
            describe(text)
        };
        if plain.is_none() && block.is_none() {
            continue;
        }
        let editable = single && !is_dialogue_call(text) && block.is_none();
        out.push(json!({"line": i, "text": text, "plain": plain, "editable": editable}));
    }
    out
}

fn flow_items(lines: &[String], start: usize, end: usize) -> Vec<Value> {
    let mut out = Vec::new();
    for i in (start + 1)..end {
        let raw = &lines[i];
        let indent = raw.len() - raw.trim_start().len();
        if let Some((pre, expr, _)) = match_cond_line(raw) {
            out.push(json!({
                "kind": "cond",
                "line": i,
                "is_else": pre.contains("else"),
                "expr": expr.trim(),
                "indent": indent,
            }));
            continue;
        }
        if let Some((_, label, _)) = match_block_line(raw) {
            out.push(json!({
                "kind": "block",
                "line": i,
                "label": label,
                "indent": indent,
            }));
            continue;
        }
        if raw.trim() == "} else {" {
            out.push(json!({
                "kind": "else",
                "line": i,
                "indent": indent,
            }));
        }
    }
    out
}

pub fn show(root: &Path, area: &str, event: &str) -> Result<Value, String> {
    let path = source_path(root, area);
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.shown()))?;
    let lines: Vec<String> = text.lines().map(String::from).collect();
    let loc = locate(&lines, event)?;
    let (start, end) = function_span(&lines, event)?;
    Ok(json!({
        "area": area,
        "event": event,
        "asks": loc.yes.is_some(),
        "has_no": loc.no.is_some(),
        "yes": steps(&lines, loc.yes, loc.indent),
        "no": steps(&lines, loc.no, loc.indent),
        "flow": flow_items(&lines, start, end),
        "edited": path.parent() == Some(edits_dir(root).as_path()),
        "line": loc.start + 1,
    }))
}

fn compile_check(root: &Path, area: &str, src: &Path, stage: bool, mod_dir: Option<&Path>) -> (bool, String) {
    let mut args = vec![
        if stage { "pack" } else { "compile" }.to_string(),
        src.to_string_lossy().into_owned(),
        "--area".into(),
        area.into(),
        "--tier".into(),
        "source".into(),
        "--json".into(),
    ];
    if stage {
        let m = mod_dir.map(Path::to_path_buf).unwrap_or_else(|| root.join("mod"));
        args.push("--mod".into());
        args.push(m.to_string_lossy().into_owned());
    } else {
        args.push("-o".into());
        args.push(edits_dir(root).join(format!("{area}.cnut")).to_string_lossy().into_owned());
    }
    let o = crate::tools::run(root, "script_build", &args, None);
    let last = o.stdout.lines().rev().find(|l| l.trim().starts_with('{')).unwrap_or("");
    let parsed: Value = serde_json::from_str(last).unwrap_or(Value::Null);
    let ok = o.code == 0 && parsed.get("ok").and_then(|v| v.as_bool()) != Some(false);
    let detail = parsed
        .get("errors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .take(3)
                .map(|e| e.get("message").and_then(|m| m.as_str()).map(String::from).unwrap_or_else(|| e.to_string()))
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_default();
    let err = if !detail.is_empty() {
        detail
    } else if !ok {
        o.stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string()
    } else {
        String::new()
    };
    (ok, err)
}

pub fn edit(root: &Path, area: &str, event: &str, ops: &[Value], stage: bool, mod_dir: Option<&Path>) -> Result<Value, String> {
    let path = source_path(root, area);
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.shown()))?;
    let mut lines: Vec<String> = text.lines().map(String::from).collect();

    for op in ops {
        let kind = op["op"].as_str().unwrap_or("");
        match kind {
            "set_cond" => {
                let idx = op["line"].as_u64().ok_or("missing line")? as usize;
                let expr = op.get("expr").and_then(|v| v.as_str()).unwrap_or("").trim();
                if expr.is_empty() || expr.contains('\n') || expr.contains('\r') {
                    return Err("condition expression cannot be empty or multi-line".into());
                }
                let raw = lines.get(idx).ok_or("line out of range")?.clone();
                let (pre, _, suf) = match_cond_line(&raw).ok_or_else(|| format!("line {} is not an if/else-if condition", idx + 1))?;
                lines[idx] = format!("{pre}{expr}{suf}");
            }
            "set_block" => {
                let idx = op["line"].as_u64().ok_or("missing line")? as usize;
                let label = op.get("label").and_then(|v| v.as_str()).unwrap_or("");
                if label.contains('"') || label.contains('\n') || label.contains('\r') {
                    return Err("block label cannot contain quotes or newlines".into());
                }
                let raw = lines.get(idx).ok_or("line out of range")?.clone();
                let (pre, _, suf) = match_block_line(&raw).ok_or_else(|| format!("line {} is not an IEChangeBlock call", idx + 1))?;
                lines[idx] = format!("{pre}{label}{suf}");
            }
            "add" | "remove" => {
                let branch = op["branch"].as_str().ok_or("missing branch")?;
                let loc = locate(&lines, event)?;
                let span = match branch {
                    "yes" => loc.yes,
                    "no" => loc.no,
                    _ => return Err(format!("unknown branch '{branch}'")),
                }
                .ok_or_else(|| format!("this event has no {branch} branch to edit"))?;
                if kind == "add" {
                    let code = op["code"].as_str().unwrap_or("").trim();
                    if !is_allowed_step(code) {
                        return Err(format!("not a step this tool adds: {code}"));
                    }
                    lines.insert(span.1, format!("{}{code}", " ".repeat(loc.indent + 4)));
                } else {
                    let listed = steps(&lines, Some(span), loc.indent);
                    let idx = op["index"].as_u64().ok_or("missing index")? as usize;
                    let step = listed.get(idx).ok_or("step index out of range")?;
                    if !step["editable"].as_bool().unwrap_or(false) {
                        return Err("that step is part of the dialogue or a nested block; edit it in the script editor".into());
                    }
                    let line_idx = step["line"].as_u64().unwrap() as usize;
                    lines.remove(line_idx);
                }
            }
            other => return Err(format!("unknown operation '{other}'")),
        }
    }

    let edir = edits_dir(root);
    fs::create_dir_all(&edir).map_err(|e| e.to_string())?;
    let out = edir.join(format!("{area}.nut"));
    let previous = fs::read_to_string(&out).ok();
    fs::write(&out, format!("{}\n", lines.join("\n")).as_bytes()).map_err(|e| e.to_string())?;

    let (ok, detail) = compile_check(root, area, &out, stage, mod_dir);
    if !ok {
        match previous {
            None => {
                let _ = fs::remove_file(&out);
            }
            Some(prev) => {
                let _ = fs::write(&out, prev.as_bytes());
            }
        }
        return Err(format!("the script does not build with this change: {detail}"));
    }
    let mut result = show(root, area, event)?;
    if let Some(obj) = result.as_object_mut() {
        obj.insert("staged".into(), Value::Bool(stage));
    }
    Ok(result)
}

pub fn run_cli(root: &Path, args: &[String]) -> ToolOut {
    let Some(cmd) = args.first().map(String::as_str) else {
        return ToolOut { stdout: String::new(), stderr: "usage: event_actions.py {show,edit,reset}\n".into(), code: 2 };
    };
    let rest = &args[1..];
    let res = (|| -> Result<String, String> {
        let mut area: Option<String> = None;
        let mut event: Option<String> = None;
        let mut json_path: Option<PathBuf> = None;
        let mut stage = false;
        let mut mod_dir: Option<PathBuf> = None;
        let mut i = 0;
        while i < rest.len() {
            match rest[i].as_str() {
                "--area" => {
                    i += 1;
                    area = rest.get(i).cloned();
                }
                "--event" => {
                    i += 1;
                    event = rest.get(i).cloned();
                }
                "--json" => {
                    i += 1;
                    json_path = rest.get(i).map(|v| {
                        let p = PathBuf::from(v);
                        if p.is_absolute() { p } else { root.join(p) }
                    });
                }
                "--stage" => stage = true,
                "--mod" => {
                    i += 1;
                    mod_dir = rest.get(i).map(|v| {
                        let p = PathBuf::from(v);
                        if p.is_absolute() { p } else { root.join(p) }
                    });
                }
                other => return Err(format!("unrecognized argument: {other}")),
            }
            i += 1;
        }
        let area = area.ok_or("missing --area")?;
        let val = match cmd {
            "show" => show(root, &area, event.as_deref().ok_or("missing --event")?)?,
            "edit" => {
                let ev = event.as_deref().ok_or("missing --event")?;
                let jp = json_path.ok_or("missing --json")?;
                let ops_val: Value = serde_json::from_str(&fs::read_to_string(&jp).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
                let ops = ops_val.as_array().ok_or("ops JSON must be an array")?;
                edit(root, &area, ev, ops, stage, mod_dir.as_deref())?
            }
            "reset" => {
                let edir = edits_dir(root);
                for ext in ["nut", "cnut"] {
                    let f = edir.join(format!("{area}.{ext}"));
                    if f.exists() {
                        let _ = fs::remove_file(&f);
                    }
                }
                json!({"reset": area})
            }
            other => return Err(format!("unknown subcommand '{other}'")),
        };
        Ok(format!("{}\n", serde_json::to_string(&val).unwrap()))
    })();
    match res {
        Ok(stdout) => ToolOut { stdout, stderr: String::new(), code: 0 },
        Err(msg) => ToolOut { stdout: String::new(), stderr: format!("{msg}\n"), code: 1 },
    }
}
