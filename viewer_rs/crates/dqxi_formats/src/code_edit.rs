//! Edit one native function (or translation code cave) as assembly, on the active game version.
//! Port of `tools/code_edit.py` using the pure-Rust `arm_asm` assembler.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::arm_asm;
use crate::check_armv6k;
use crate::game_version as gv;
use crate::tools::ToolOut;

const BASE: u32 = gv::BASE;
const ARM_NOP: [u8; 4] = [0x00, 0xF0, 0x20, 0xE3];
const THUMB_NOP: [u8; 2] = [0xC0, 0x46];

fn mod_code_path(root: &Path) -> PathBuf {
    root.join("mod").join("code").join("code.bin")
}

fn edits_path(root: &Path) -> PathBuf {
    root.join("mod").join("code").join("edits.json")
}

fn version_code(root: &Path) -> Result<Vec<u8>, String> {
    fs::read(gv::code_path(root, None)).map_err(|e| e.to_string())
}

fn current_code(root: &Path) -> Result<Vec<u8>, String> {
    let mc = mod_code_path(root);
    if mc.is_file() {
        fs::read(&mc).map_err(|e| e.to_string())
    } else {
        version_code(root)
    }
}

pub fn catalogue(root: &Path) -> Vec<Map<String, Value>> {
    let funcs = gv::functions(root);
    let ch = gv::code_changes(root, None);
    let mut patched: BTreeMap<u32, &Value> = BTreeMap::new();
    if let Some(arr) = ch.get("functions").and_then(|v| v.as_array()) {
        for f in arr {
            if let Some(a) = f.get("address").and_then(|v| v.as_u64()) {
                patched.insert(a as u32, f);
            }
        }
    }
    let mut out: Vec<Map<String, Value>> = Vec::with_capacity(funcs.len() + 32);
    for f in funcs {
        let mut m = Map::new();
        m.insert("address".into(), Value::from(f.address));
        m.insert("size".into(), Value::from(f.size));
        m.insert("name".into(), Value::String(f.name));
        m.insert("mode".into(), Value::String(f.mode));
        m.insert("file".into(), Value::String(f.file));
        if f.place {
            m.insert("place".into(), Value::Bool(true));
        }
        if let Some(p) = patched.get(&f.address) {
            if let Some(k) = p.get("kind") {
                m.insert("patch_kind".into(), k.clone());
            }
            m.insert("notes".into(), p.get("notes").cloned().unwrap_or_else(|| Value::Array(Vec::new())));
            m.insert("hooks".into(), p.get("hooks").cloned().unwrap_or_else(|| Value::Array(Vec::new())));
        }
        out.push(m);
    }
    if let Some(arr) = ch.get("caves").and_then(|v| v.as_array()) {
        for c in arr {
            let mut m = Map::new();
            m.insert("address".into(), c.get("address").cloned().unwrap_or(Value::from(0)));
            m.insert("size".into(), c.get("size").cloned().unwrap_or(Value::from(0)));
            m.insert("name".into(), c.get("name").cloned().unwrap_or(Value::String(String::new())));
            m.insert("mode".into(), c.get("mode").cloned().unwrap_or_else(|| Value::String("arm".into())));
            m.insert("file".into(), Value::String(String::new()));
            m.insert("patch_kind".into(), Value::String("cave".into()));
            m.insert("notes".into(), c.get("notes").cloned().unwrap_or_else(|| Value::Array(Vec::new())));
            m.insert("called_from".into(), c.get("called_from").cloned().unwrap_or_else(|| Value::Array(Vec::new())));
            out.push(m);
        }
    }
    out.sort_by_key(|m| m.get("address").and_then(|v| v.as_u64()).unwrap_or(0));
    out
}

pub fn find(root: &Path, addr: u32) -> Result<Map<String, Value>, String> {
    let funcs = catalogue(root);
    let starts: Vec<u32> = funcs.iter().map(|f| f["address"].as_u64().unwrap_or(0) as u32).collect();
    let i = starts.partition_point(|&s| s <= addr);
    if i > 0 {
        let top = i - 1;
        let low = top.saturating_sub(3);
        for j in (low..=top).rev() {
            let f = &funcs[j];
            let faddr = f["address"].as_u64().unwrap_or(0) as u32;
            let fsize = (f["size"].as_u64().unwrap_or(0) as u32).max(4);
            if addr >= faddr && addr < faddr.saturating_add(fsize) {
                return Ok(f.clone());
            }
        }
    }
    Err(format!("no function or code cave at 0x{addr:08X}"))
}

pub fn listing(root: &Path, code: &[u8], f: &Map<String, Value>) -> Result<String, String> {
    let name = f["name"].as_str().unwrap_or("");
    let addr = f["address"].as_u64().unwrap_or(0) as u32;
    let size = f["size"].as_u64().unwrap_or(0) as usize;
    let mode = f["mode"].as_str().unwrap_or("arm");
    let mut head = vec![format!(
        "; {name}  0x{addr:08X}  {size} bytes  {mode}  (game version: {})",
        gv::active(root)
    )];
    if let Some(notes) = f.get("notes").and_then(|v| v.as_array()) {
        for n in notes.iter().take(6) {
            if let Some(s) = n.as_str() {
                head.push(format!("; {s}"));
            }
        }
    }
    let body = gv::disasm_range(code, addr, size.max(4), mode)?;
    head.extend(body);
    Ok(head.join("\n") + "\n")
}

/// Strip leading `ADDRESS  BYTES  ` prefix (same regex as `^\s*(?:0x)?[0-9A-Fa-f]{8}\s+[0-9A-Fa-f]{4,8}\s+`).
fn strip_listing_prefix(s: &str) -> &str {
    let t = s.trim_start();
    let rest = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    if rest.len() < 8 || !rest[..8].bytes().all(|b| b.is_ascii_hexdigit()) {
        return s;
    }
    let after_addr = &rest[8..];
    let after_ws1 = after_addr.trim_start();
    if after_ws1.len() == after_addr.len() {
        return s;
    }
    let hex_len = after_ws1.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
    if !(4..=8).contains(&hex_len) {
        return s;
    }
    let after_bytes = &after_ws1[hex_len..];
    let after_ws2 = after_bytes.trim_start();
    if after_ws2.len() == after_bytes.len() {
        return s;
    }
    after_ws2
}

fn parse_directive_int(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        if !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return u64::from_str_radix(h, 16).ok();
        }
        return None;
    }
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse::<u64>().ok();
    }
    None
}

pub fn assemble(text: &str, addr: u32, mode: &str) -> Result<Vec<u8>, String> {
    let thumb = mode == "thumb";
    let mut out = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let no = idx + 1;
        let no_comment = raw.split([';', '@']).next().unwrap_or("");
        let line = strip_listing_prefix(no_comment).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix(".word")
            && rest.starts_with(char::is_whitespace)
                && let Some(v) = parse_directive_int(rest) {
                    out.extend_from_slice(&(v as u32).to_le_bytes());
                    continue;
                }
        if let Some(rest) = line.strip_prefix(".short").or_else(|| line.strip_prefix(".hword"))
            && rest.starts_with(char::is_whitespace)
                && let Some(v) = parse_directive_int(rest) {
                    out.extend_from_slice(&(v as u16).to_le_bytes());
                    continue;
                }
        let pc = addr.wrapping_add(out.len() as u32);
        match arm_asm::assemble(line, pc, thumb) {
            Ok(bytes) => {
                if bytes.is_empty() {
                    return Err(format!("line {no}: '{line}' produced no code"));
                }
                out.extend_from_slice(&bytes);
            }
            Err(arm_asm::AsmError::Empty) => {
                return Err(format!("line {no}: '{line}' produced no code"));
            }
            Err(e) => {
                return Err(format!("line {no}: cannot assemble '{line}': {}", e.keystone_text()));
            }
        }
    }
    Ok(out)
}

fn read_edits(root: &Path) -> Map<String, Value> {
    match gv::read_json(&edits_path(root)) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

fn save(root: &Path, code: &[u8], mut edits: Map<String, Value>) -> Result<(), String> {
    let base = version_code(root)?;
    let mc = mod_code_path(root);
    let ep = edits_path(root);
    if let Some(p) = mc.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    if code == base.as_slice() {
        if mc.is_file() {
            fs::remove_file(&mc).map_err(|e| e.to_string())?;
        }
        if ep.is_file() {
            fs::remove_file(&ep).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    fs::write(&mc, code).map_err(|e| e.to_string())?;
    edits.insert("base_version".into(), Value::String(gv::active(root)));
    edits.insert("base_sha256".into(), Value::String(gv::sha(&base)));
    gv::write_json_indent1(&ep, &Value::Object(edits))
}

fn check_base(root: &Path) -> Result<(), String> {
    let e = read_edits(root);
    if mod_code_path(root).is_file()
        && let Some(saved_sha) = e.get("base_sha256").and_then(|v| v.as_str()) {
            let cur_sha = gv::sha(&version_code(root)?);
            if saved_sha != cur_sha {
                let bv = e.get("base_version").and_then(|v| v.as_str()).unwrap_or("None");
                return Err(format!(
                    "mod/code/code.bin was edited on version '{bv}', which no longer matches the active version's code (patch re-imported?). Revert or redo the edits."
                ));
            }
        }
    Ok(())
}

pub fn apply(root: &Path, addr: u32, text: &str, fill: &str, force: bool) -> Result<(String, u32, usize, usize), String> {
    check_base(root)?;
    let f = find(root, addr)?;
    let faddr = f["address"].as_u64().unwrap_or(0) as u32;
    let fname = f["name"].as_str().unwrap_or("").to_string();
    let fmode = f["mode"].as_str().unwrap_or("arm").to_string();
    if addr != faddr {
        return Err(format!("0x{addr:08X} is inside {fname}; give its start 0x{faddr:08X}"));
    }
    let size = (f["size"].as_u64().unwrap_or(0) as usize).max(4);
    let mut new_bytes = assemble(text, faddr, &fmode)?;
    if new_bytes.len() > size {
        return Err(format!(
            "{} bytes do not fit in {fname} ({size} bytes); branch to free space instead (see versions/<name>/code_changes.json caves)",
            new_bytes.len()
        ));
    }
    let mut code = current_code(root)?;
    let off = (faddr - BASE) as usize;
    if fill == "nop" && new_bytes.len() < size {
        let step = if fmode == "thumb" { 2 } else { 4 };
        let count = (size - new_bytes.len()) / step;
        for _ in 0..count {
            if step == 2 {
                new_bytes.extend_from_slice(&THUMB_NOP);
            } else {
                new_bytes.extend_from_slice(&ARM_NOP);
            }
        }
    }
    code[off..off + new_bytes.len()].copy_from_slice(&new_bytes);
    let base = version_code(root)?;
    let chk = check_armv6k::check_code(&base, &code, false)?;
    let bad: Vec<String> = chk
        .hits
        .iter()
        .filter(|h| !h.data)
        .map(|h| format!("0x{:08X} {:08X} {}", h.address, h.word, h.name))
        .collect();
    if !bad.is_empty() && !force {
        let shown: Vec<&str> = bad.iter().take(20).map(String::as_str).collect();
        return Err(format!(
            "instructions a real Old 3DS cannot run (ARMv6K/VFPv2 only):\n  {}",
            shown.join("\n  ")
        ));
    }
    let mut edits = read_edits(root);
    let fn_map = edits
        .entry("functions")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .unwrap();
    let key = format!("{faddr:08X}");
    if code[off..off + size] == base[off..off + size] {
        fn_map.remove(&key);
    } else {
        fn_map.insert(key, json!({"name": fname, "size": size, "bytes": new_bytes.len()}));
    }
    save(root, &code, edits)?;
    Ok((fname, faddr, new_bytes.len(), size))
}

pub fn revert(root: &Path, addr: u32) -> Result<String, String> {
    let f = find(root, addr)?;
    let faddr = f["address"].as_u64().unwrap_or(0) as u32;
    let fname = f["name"].as_str().unwrap_or("").to_string();
    let size = (f["size"].as_u64().unwrap_or(0) as usize).max(4);
    let off = (faddr - BASE) as usize;
    let mut code = current_code(root)?;
    let base = version_code(root)?;
    code[off..off + size].copy_from_slice(&base[off..off + size]);
    let mut edits = read_edits(root);
    if let Some(fn_map) = edits.get_mut("functions").and_then(|v| v.as_object_mut()) {
        fn_map.remove(&format!("{faddr:08X}"));
    }
    save(root, &code, edits)?;
    Ok(fname)
}

pub fn changed_list(root: &Path) -> Result<Vec<(String, String, usize)>, String> {
    let mc = mod_code_path(root);
    if !mc.is_file() {
        return Ok(Vec::new());
    }
    let base = version_code(root)?;
    let mod_bytes = fs::read(&mc).map_err(|e| e.to_string())?;
    let funcs = catalogue(root);
    let starts: Vec<u32> = funcs.iter().map(|f| f["address"].as_u64().unwrap_or(0) as u32).collect();
    let mut order: Vec<u32> = Vec::new();
    let mut seen: BTreeMap<u32, (String, usize)> = BTreeMap::new();
    for (s, e) in gv::runs(&base, &mod_bytes, 4) {
        let a = BASE + s as u32;
        let i = starts.partition_point(|&st| st <= a);
        let f = if i > 0 {
            let cand = &funcs[i - 1];
            let faddr = cand["address"].as_u64().unwrap_or(0) as u32;
            let fsize = (cand["size"].as_u64().unwrap_or(0) as u32).max(4);
            if a >= faddr && a < faddr.saturating_add(fsize) { Some((faddr, cand["name"].as_str().unwrap_or(""))) } else { None }
        } else {
            None
        };
        let (key, name) = match f {
            Some((ka, kn)) => (ka, kn.to_string()),
            None => (a, "(no function)".to_string()),
        };
        seen.entry(key).or_insert_with(|| {
            order.push(key);
            (name, 0)
        });
        seen.get_mut(&key).unwrap().1 += e - s;
    }
    Ok(order
        .into_iter()
        .map(|k| {
            let (name, bytes) = seen.remove(&k).unwrap();
            (format!("0x{k:08X}"), name, bytes)
        })
        .collect())
}

fn parse_hex_addr(s: &str) -> Result<u32, String> {
    let clean = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    u32::from_str_radix(clean, 16).map_err(|_| format!("invalid hex address: {s}"))
}

pub fn run_cli(root: &Path, args: &[String], stdin: Option<&str>) -> ToolOut {
    let Some(cmd) = args.first().map(String::as_str) else {
        return ToolOut {
            stdout: String::new(),
            stderr: "usage: code_edit.py\ncode_edit.py: error: the following arguments are required: cmd\n".into(),
            code: 2,
        };
    };
    let rest = &args[1..];
    let res: Result<String, String> = (|| match cmd {
        "show" => {
            let mut addr_s = None;
            let mut src = "mod";
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--from" => {
                        i += 1;
                        src = rest.get(i).map(String::as_str).ok_or("missing --from value")?;
                    }
                    s if !s.starts_with('-') && addr_s.is_none() => addr_s = Some(s),
                    other => return Err(format!("unrecognized argument: {other}")),
                }
                i += 1;
            }
            let addr = parse_hex_addr(addr_s.ok_or("missing address")?)?;
            let f = find(root, addr)?;
            let code = match src {
                "mod" => current_code(root)?,
                "version" => version_code(root)?,
                "original" => fs::read(gv::retail_code_path(root)).map_err(|e| e.to_string())?,
                other => return Err(format!("invalid --from choice: {other}")),
            };
            listing(root, &code, &f)
        }
        "apply" => {
            let mut addr_s = None;
            let mut asm_path: Option<&str> = None;
            let mut fill = "keep";
            let mut force = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--asm" => {
                        i += 1;
                        asm_path = rest.get(i).map(String::as_str);
                    }
                    "--fill" => {
                        i += 1;
                        fill = rest.get(i).map(String::as_str).ok_or("missing --fill value")?;
                    }
                    "--force" => force = true,
                    s if !s.starts_with('-') && addr_s.is_none() => addr_s = Some(s),
                    other => return Err(format!("unrecognized argument: {other}")),
                }
                i += 1;
            }
            let addr = parse_hex_addr(addr_s.ok_or("missing address")?)?;
            let asm_arg = asm_path.ok_or("missing --asm")?;
            let text = if asm_arg == "-" {
                stdin.unwrap_or("").to_string()
            } else {
                let p = Path::new(asm_arg);
                let p = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
                fs::read_to_string(&p).map_err(|e| e.to_string())?
            };
            let (fname, faddr, bytes, size) = apply(root, addr, &text, fill, force)?;
            Ok(format!("assembled {bytes} of {size} bytes into {fname} (0x{faddr:08X}) -> mod/code/code.bin\n"))
        }
        "revert" => {
            let addr_s = rest.iter().find(|a| !a.starts_with('-')).ok_or("missing address")?;
            let addr = parse_hex_addr(addr_s)?;
            let fname = revert(root, addr)?;
            Ok(format!("{fname}: back to the {} version's bytes\n", gv::active(root)))
        }
        "list" => {
            let mut out = String::new();
            for (addr, name, bytes) in changed_list(root)? {
                out.push_str(&format!("{addr}  {bytes:>5} B  {name}\n"));
            }
            Ok(out)
        }
        "info" => {
            let mut addr_s = None;
            let mut as_json = false;
            for a in rest {
                if a == "--json" {
                    as_json = true;
                } else if !a.starts_with('-') && addr_s.is_none() {
                    addr_s = Some(a.as_str());
                }
            }
            let addr = parse_hex_addr(addr_s.ok_or("missing address")?)?;
            let f = find(root, addr)?;
            if as_json {
                Ok(format!("{}\n", gv::to_json_indent1(&Value::Object(f))))
            } else {
                Ok(format!(
                    "{} 0x{:08X} {} B {}\n",
                    f["name"].as_str().unwrap_or(""),
                    f["address"].as_u64().unwrap_or(0),
                    f["size"].as_u64().unwrap_or(0),
                    f["mode"].as_str().unwrap_or("arm")
                ))
            }
        }
        other => Err(format!("unknown subcommand '{other}'")),
    })();
    match res {
        Ok(stdout) => ToolOut { stdout, stderr: String::new(), code: 0 },
        Err(msg) => ToolOut { stdout: String::new(), stderr: format!("error: {msg}\n"), code: 1 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assemble_listing_and_directives() {
        let src = "; header comment\n\
                   00724A00  04e02de5  push {lr}\n\
                   00724A04  0000a0e3  mov r0, #0 ; return 0\n\
                   00724A08  04f09de4  pop {pc}\n\
                   .word 0x12345678\n";
        let bytes = assemble(src, 0x0072_4A00, "arm").unwrap();
        assert_eq!(bytes.len(), 16);
        assert_eq!(&bytes[0..4], &[0x04, 0xE0, 0x2D, 0xE5]);
        assert_eq!(&bytes[4..8], &[0x00, 0x00, 0xA0, 0xE3]);
        assert_eq!(&bytes[8..12], &[0x04, 0xF0, 0x9D, 0xE4]);
        assert_eq!(&bytes[12..16], &[0x78, 0x56, 0x34, 0x12]);
    }
}
