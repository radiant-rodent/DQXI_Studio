//! Port of `tools/npc_talk.py`: what every NPC says (`game_assets/maps/npc_talks.json`), the area-script
//! events that replace a character's talk, what those events do around a Yes / No question, the story
//! chapters ("scenario flags"), and the `set-cond` / `set-structure` stagers. The Python regexes are matched
//! by hand (`Pat`), with the same leftmost-first results.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::json::{self, Py};
use crate::level_tools::{mkdirs, pstr, py_splitlines, read, read_text_replace, truthy, u32at, write_text, Args, Exit, R};
use crate::pack::ascii_replace;

// ---------------------------------------------------------------------------------------------- a tiny regex

#[derive(Clone, Copy)]
enum T {
    /// literal text
    L(&'static str),
    /// `(\d+)`
    D,
    /// `(\w+)`
    W,
    /// `\w*` (not captured)
    Ws,
    /// `\w+` (not captured)
    Wp,
    /// `([^)]*)`
    NotParen,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// One alternative of a pattern, matched at `at`; captures in order.
fn match_seq(s: &[char], mut at: usize, seq: &[T]) -> Option<(usize, Vec<String>)> {
    let mut caps = vec![];
    for t in seq {
        match *t {
            T::L(lit) => {
                for c in lit.chars() {
                    if s.get(at) != Some(&c) {
                        return None;
                    }
                    at += 1;
                }
            }
            T::D | T::W | T::Ws | T::Wp => {
                let start = at;
                let ok = |c: char| if matches!(t, T::D) { c.is_ascii_digit() } else { is_word(c) };
                while at < s.len() && ok(s[at]) {
                    at += 1;
                }
                if at == start && !matches!(t, T::Ws) {
                    return None;
                }
                if matches!(t, T::D | T::W) {
                    caps.push(s[start..at].iter().collect());
                }
            }
            T::NotParen => {
                let start = at;
                while at < s.len() && s[at] != ')' {
                    at += 1;
                }
                caps.push(s[start..at].iter().collect());
            }
        }
    }
    Some((at, caps))
}

/// `re.search` with alternatives tried in order at each position.
fn search(s: &[char], alts: &[&[T]]) -> Option<Vec<String>> {
    for at in 0..=s.len() {
        for seq in alts {
            if let Some((_, caps)) = match_seq(s, at, seq) {
                return Some(caps);
            }
        }
    }
    None
}

fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

const RG: &[T] = &[T::L("rg_id == "), T::D];
const REGION: &[T] = &[T::L("IsRegion("), T::D, T::L(")")];
const START: &[T] = &[T::L("StartEvent("), T::W, T::L(")")];

/// `^    function (\w+)\(`
fn head(line: &str) -> Option<String> {
    let rest = line.strip_prefix("    function ")?;
    let c = chars(rest);
    let (end, caps) = match_seq(&c, 0, &[T::W])?;
    (c.get(end) == Some(&'(')).then(|| caps.into_iter().next().unwrap())
}

/// `IEChangeBlock\("([^"]*)"\)`
fn change_block(text: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = text[from..].find("IEChangeBlock(\"") {
        let start = from + i + "IEChangeBlock(\"".len();
        if let Some(q) = text[start..].find('"')
            && text[start + q + 1..].starts_with(')') {
                return Some(text[start..start + q].to_string());
            }
        from = from + i + 1;
    }
    None
}

// ---------------------------------------------------------------------------------------------- talk records

fn rel(d: &[u8], o: usize) -> R<Option<usize>> {
    let v = u32at(d, o)?;
    Ok(if v == 0 { None } else { Some(((o as u64 + v as u64) & 0xFFFF_FFFF) as usize) })
}

fn byte(d: &[u8], o: usize) -> R<u8> {
    d.get(o).copied().ok_or_else(|| Exit::Err("index out of range".into()))
}

fn parse_region(root: &Path, region: u32) -> R<Option<Py>> {
    let key = format!("param/region/r{region:03}/npc_ie");
    let bank_json = root.join("game_assets").join("text").join("banks").join(format!("{key}.json"));
    let bxon = root.join("game_data").join("packs").join("param").join("region").join(format!("r{region:03}")).join("npc_ie.bxon");
    if !bank_json.exists() || !bxon.exists() {
        return Ok(None);
    }
    let doc = json::load_file(&bank_json).map_err(Exit::Err)?;
    let mut by_offset: HashMap<(i64, String), Py> = HashMap::new();
    for e in doc.get("entries").and_then(Py::as_list).unwrap_or(&[]) {
        let off = e.get("offset").and_then(Py::as_int).ok_or_else(|| Exit::Err("'offset'".into()))?;
        let role = e.get("role").and_then(Py::as_str).ok_or_else(|| Exit::Err("'role'".into()))?;
        by_offset.insert((off, role.to_string()), e.get("id").cloned().ok_or_else(|| Exit::Err("'id'".into()))?);
    }
    let d = read(&bxon)?;
    let (count, relptr) = (u32at(&d, 0x20)?, u32at(&d, 0x24)?);
    let root_at = 0x24 + relptr as usize;
    let mut characters = Py::dict();
    for i in 0..(count as usize).min(0x1000) {
        let entry = root_at + 24 * i;
        if entry + 16 > d.len() {
            break;
        }
        let talks_n = u32at(&d, entry + 8)?;
        let talks_at = rel(&d, entry + 12)?;
        let Some(talks_at) = talks_at.filter(|_| talks_n != 0) else { continue };
        let mut talks = vec![];
        for t in 0..(talks_n as usize).min(0x1000) {
            let tk = talks_at + 16 * t;
            let variants_n = u32at(&d, tk)?;
            let variants_at = rel(&d, tk + 4)?;
            let (cond, redir) = (u32at(&d, tk + 8)?, u32at(&d, tk + 12)?);
            let mut variants = vec![];
            let mut labels = vec![];
            if let Some(variants_at) = variants_at.filter(|_| variants_n != 0) {
                for v in 0..(variants_n as usize).min(0x1000) {
                    let vr = variants_at + 12 * v;
                    let lines_n = u32at(&d, vr)?;
                    let lines_at = rel(&d, vr + 4)?;
                    let label_at = rel(&d, vr + 8)?;
                    let mut label = Py::Null;
                    if let Some(la) = label_at.filter(|&la| la < d.len()) {
                        let end = d[la..].iter().position(|&b| b == 0).map(|e| la + e).unwrap_or(la);
                        let s = String::from_utf8_lossy(&d[la..end]).into_owned();
                        if !s.is_empty() {
                            label = Py::Str(s);
                        }
                    }
                    labels.push(label);
                    let mut lines = vec![];
                    if let Some(lines_at) = lines_at.filter(|_| lines_n != 0) {
                        for k in 0..(lines_n as usize).min(0x10000) {
                            let rec = lines_at + 28 * k;
                            let sp = rel(&d, rec + 0x10)?;
                            let tx = rel(&d, rec + 0x14)?;
                            let look = |o: Option<usize>, role: &str| {
                                o.and_then(|o| by_offset.get(&(o as i64, role.to_string())).cloned()).unwrap_or(Py::Null)
                            };
                            let mut line = Py::dict();
                            line.set("s", look(sp, "speaker")).set("e", look(tx, "text")).set("k", byte(&d, rec + 0x0A)?);
                            let menu = byte(&d, rec + 0x08)?;
                            if menu != 0 {
                                line.set("m", menu);
                            }
                            lines.push(line);
                        }
                    }
                    variants.push(Py::List(lines));
                }
            }
            let mut talk = Py::dict();
            talk.set("t", t).set("group", cond & 0xFF).set("min", (cond >> 8) & 0xFF).set("time", (cond >> 16) & 0xFF).set("first", (cond >> 24) & 0xFF);
            talk.set("variants", Py::List(variants)).set("labels", Py::List(labels));
            if redir & 0xFF != 0xFF {
                let mut r = Py::dict();
                r.set("group", redir & 0xFF).set("index", (redir >> 8) & 0xFF).set("mask", (redir >> 16) & 0xFF);
                talk.set("redirect", r);
            }
            talks.push(talk);
        }
        let mut c = Py::dict();
        c.set("talks", Py::List(talks));
        characters.set(&i.to_string(), c);
    }
    let mut out = Py::dict();
    out.set("bank", key.as_str()).set("characters", characters);
    Ok(Some(out))
}

// ---------------------------------------------------------------------------------------------- scripts

fn script_path(root: &Path, area: &str) -> PathBuf {
    root.join("game_assets").join("scripts").join("packs").join("script").join(area).join("script.decompiled.nut")
}

fn script_lines(path: &Path) -> R<Vec<String>> {
    Ok(py_splitlines(&read_text_replace(path)?).into_iter().map(str::to_string).collect())
}

fn script_events(lines: &[String]) -> Vec<Py> {
    let Some(start) = lines.iter().position(|l| l.contains("function TrgRCommand")) else { return vec![] };
    let mut out = vec![];
    let mut i = start + 1;
    while i < lines.len() && !lines[i].starts_with("    function ") {
        let li = chars(&lines[i]);
        if let Some(m) = search(&li, &[RG]) {
            let rg: i64 = m[0].parse().unwrap_or(0);
            let region = search(&li, &[REGION]).map(|r| Py::Int(r[0].parse().unwrap_or(0))).unwrap_or(Py::Null);
            for j in i + 1..(i + 14).min(lines.len()) {
                let lj = chars(&lines[j]);
                if search(&lj, &[RG]).is_some() {
                    break;
                }
                if let Some(s) = search(&lj, &[START]) {
                    let mut e = Py::dict();
                    e.set("rg_id", rg).set("region", region.clone()).set("event", s[0].as_str());
                    out.push(e);
                    break;
                }
            }
        }
        i += 1;
    }
    out
}

/// `PLUMBING.match(stmt)`: message plumbing that `_describe` leaves out.
fn plumbing(s: &str) -> bool {
    let c = chars(s);
    let word_end = |at: usize| c.get(at).is_none_or(|&ch| !is_word(ch));
    for lit in ["IEChangeBlock", "MessageLoop", "MessageEnd", "Message", "IEMessageSetup", "WaitMessage", "WaitAllFade", "WaitFrame", "}", "{"] {
        if s.starts_with(lit) {
            return true;
        }
    }
    if let Some(rest) = s.strip_prefix("TalkAnim")
        && rest.chars().next().is_some_and(is_word) {
            return true;
        }
    if let Some((end, _)) = match_seq(&c, 0, &[T::L("local "), T::Wp, T::L(" = ")]) {
        for name in ["GetActorID", "GetTargetActorID", "GetActorRegionCharacterID", "MessageLoop"] {
            if let Some((e2, _)) = match_seq(&c, end, &[T::L(name)])
                && word_end(e2) {
                    return true;
                }
        }
    }
    for w in ["return", "else"] {
        if s.starts_with(w) && word_end(w.chars().count()) {
            return true;
        }
    }
    false
}

pub(crate) fn describe(stmt: &str) -> Option<String> {
    let stmt = stmt.trim().trim_end_matches(';');
    if stmt.is_empty() || plumbing(stmt) {
        return None;
    }
    let c = chars(stmt);
    let actions: [(&[&[T]], &str); 14] = [
        (&[&[T::L("SetGlobalGameFlag("), T::D, T::L(", "), T::D, T::L(")")]], "set game flag {0} to {1}"),
        (&[&[T::L("SetQuestFlag("), T::D, T::L(", "), T::D, T::L(")")]], "set quest {0} to stage {1}"),
        (&[&[T::L("QuestCompletedMessage("), T::D, T::L(")")]], "complete quest {0}"),
        (&[&[T::L("QuestAcceptMessage("), T::D, T::L(")")]], "accept quest {0}"),
        (&[&[T::L("SetLevelGroupEnable("), T::D, T::L(", true)")]], "show level group {0}"),
        (&[&[T::L("SetLevelGroupEnable("), T::D, T::L(", false)")]], "hide level group {0}"),
        (&[&[T::L("StartFadeOut"), T::Ws, T::L("(")]], "fade the screen out"),
        (&[&[T::L("StartFadeIn"), T::Ws, T::L("(")]], "fade the screen in"),
        (
            &[&[T::L("AutoAddItemInParty("), T::NotParen, T::L(")")], &[T::L("AddItem"), T::Ws, T::L("("), T::NotParen, T::L(")")]],
            "give item ({0})",
        ),
        (&[&[T::L("AddGold("), T::NotParen, T::L(")")]], "give gold ({0})"),
        (&[&[T::L("SubGold("), T::NotParen, T::L(")")]], "take gold ({0})"),
        (&[&[T::L("StartEvent("), T::W, T::L(")")]], "start event {0}"),
        (&[&[T::L("ChangeMap"), T::Ws, T::L("("), T::NotParen, T::L(")")]], "go to another map ({0})"),
        (&[&[T::L("PlaySE"), T::Ws, T::L("("), T::NotParen, T::L(")")]], "play sound {0}"),
    ];
    for (pat, text) in actions {
        if let Some(g) = search(&c, pat) {
            let mut t = text.to_string();
            for (k, v) in g.iter().enumerate() {
                t = t.replace(&format!("{{{k}}}"), v);
            }
            return Some(t);
        }
    }
    Some(stmt.to_string())
}

fn event_info(lines: &[String], names: &[String]) -> Py {
    let mut out = Py::dict();
    if names.is_empty() {
        return out;
    }
    let mut i = 0;
    while i < lines.len() {
        let Some(name) = head(&lines[i]).filter(|n| names.contains(n)) else {
            i += 1;
            continue;
        };
        let start = i;
        i += 1;
        let mut body = vec![];
        while i < lines.len() && head(&lines[i]).is_none() && lines[i].trim_end() != "}" {
            body.push(&lines[i]);
            i += 1;
        }
        let (mut asks, mut yes, mut no, mut always, mut blocks) = (false, vec![], vec![], vec![], vec![]);
        let mut branch: Option<&str> = None;
        let mut depth = 0usize;
        for raw in body {
            let indent = raw.chars().count() - raw.trim_start().chars().count();
            let text = raw.trim();
            let block = change_block(text);
            if let Some(b) = &block
                && !blocks.contains(b) {
                    blocks.push(b.clone());
                }
            if branch.is_none() && text.starts_with("if (result == 0) {") {
                asks = true;
                branch = Some("yes");
                depth = indent;
                continue;
            }
            if branch.is_some() && indent == depth && text.starts_with("} else") {
                branch = Some("no");
                continue;
            }
            if branch.is_some() && indent == depth && text == "}" {
                branch = None;
                continue;
            }
            let target: &mut Vec<String> = match branch {
                Some("yes") => &mut yes,
                Some(_) => &mut no,
                None => &mut always,
            };
            if let Some(b) = block {
                target.push(format!("say block {b}"));
                continue;
            }
            if let Some(said) = describe(text)
                && target.last() != Some(&said) {
                    target.push(said);
                }
        }
        let mut info = Py::dict();
        info.set("line", start + 1).set("asks", asks).set("yes", yes).set("no", no).set("always", always).set("blocks", blocks);
        out.set(&name, info);
    }
    out
}

// ---------------------------------------------------------------------------------------------- scenarios

const CHAPTER_EN: [&str; 54] = [
    "The Hero Sets Out", "Meeting the Mysterious Young Man", "Setting Out with Erik (Camus)", "The Hero's Homecoming",
    "Meeting Veronica and Serena", "Meeting Sylvando", "Escape from the Port Town", "The Masked Tournament of Octagonia (Grotta)",
    "The Truth of 16 Years Ago", "The Riddle of the Ancient Mural", "The Royal Medal Girls' Academy", "The Mermaid and the Promise",
    "The Kingdom Locked in Ice", "To the Tree of Life (Yggdrasil)", "The Hero at the Bottom of the Sea", "The Last Bastion",
    "Angri-La (Drustan's Homeland)", "Sylvando's Parade", "The Ruined Ocean", "The Giant Star over the Desert", "The Dream of Grief",
    "Octagonia, Paradise on Earth", "The Fate of the Fire Dragon", "Erik Loses His Memory", "A New Journey",
    "The Power to Drive Away the Dark", "The Final Battle with Mordegon (Urnoga)", "A World at Peace", "Third act (after turning back time)",
    "The Crossroads of Fate", "The Last Battle", "Rebuilding Cobblestone (Ishi)", "Jade (Martina) and the King of Heliodor",
    "Rescuing Derk", "Reviving Harima", "The Top-Class Horse Race", "The Defence of Gondolia", "Arachtagon Returns",
    "Irwin and Eleanor Again", "Hendrik and Sylvando's Training", "Kainui in Danger", "The Village Made to Dance",
    "Slaying the Dark Dragon", "The Soul of the Dark Dragon", "Reviving Munbaba", "Reviving Mia (Maya)", "The Rusty Staff",
    "The Training Ground Challenge", "The Demon of the Sea", "The Sword of Kings", "The Legendary Forge Again",
    "Drustan's Hidden Labyrinth", "Ending", "Events in Tickington (Yocchi Village)",
];

/// Python `str.isspace()`.
fn py_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

/// `_plain`: tagged text -> what the player reads, on one line.
fn plain(text: &str) -> String {
    // \{ruby:([^|}]*)\|[^}]*\}  ->  \1
    let mut s = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("{ruby:") {
        let after = &rest[i + 6..];
        let stop = after.find(['|', '}']);
        match stop {
            Some(j) if after.as_bytes()[j] == b'|' => match after[j + 1..].find('}') {
                Some(k) => {
                    s += &rest[..i];
                    s += &after[..j];
                    rest = &after[j + 1 + k + 1..];
                    continue;
                }
                None => {}
            },
            _ => {}
        }
        s += &rest[..i + 1];
        rest = &rest[i + 1..];
    }
    s += rest;
    let s = s.replace("{PLAYER}", "\u{4e3b}\u{4eba}\u{516c}");
    // \{[^}]*\}  ->  ""
    let mut t = String::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find('{') {
        match rest[i + 1..].find('}') {
            Some(j) => {
                t += &rest[..i];
                rest = &rest[i + 1 + j + 1..];
            }
            None => {
                t += &rest[..i + 1];
                rest = &rest[i + 1..];
            }
        }
    }
    t += rest;
    // \s*\n\s*  ->  " "  (a whitespace run holding a line break)
    let c = chars(&t);
    let mut u = String::new();
    let mut i = 0;
    while i < c.len() {
        if py_space(c[i]) {
            let mut j = i;
            while j < c.len() && py_space(c[j]) {
                j += 1;
            }
            if c[i..j].contains(&'\n') {
                u.push(' ');
            } else {
                u.extend(&c[i..j]);
            }
            i = j;
        } else {
            u.push(c[i]);
            i += 1;
        }
    }
    u.trim_matches(py_space).to_string()
}

/// `re.sub("\x01([^\x02]*)\x02[^\x03]*\x03", r"\1", title)`
fn strip_ruby_codes(title: &str) -> String {
    let c = chars(title);
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\x01'
            && let Some(j) = (i + 1..c.len()).find(|&j| c[j] == '\x02')
                && let Some(k) = (j + 1..c.len()).find(|&k| c[k] == '\x03') {
                    out.extend(&c[i + 1..j]);
                    i = k + 1;
                    continue;
                }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// Directory entries sorted like `sorted(Path.iterdir())` on Windows (case-insensitive).
fn sorted_dirs(dir: &Path) -> R<Vec<(String, PathBuf)>> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .map_err(|e| Exit::Err(crate::level_tools::os_error(&e, dir)))?
        .filter_map(|e| e.ok())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    v.sort_by_key(|(n, _)| n.to_lowercase());
    Ok(v)
}

fn scenarios(root: &Path, scripts: &[(String, Vec<String>)]) -> R<Py> {
    let raw = read(&root.join("game_data").join("packs").join("syscmn").join("scenario_id_list.bxon"))?;
    let (count, base) = (u32at(&raw, 0x20)? as usize, 0x24 + u32at(&raw, 0x24)? as usize);
    // where the scripts set each stage: (group, value) -> {area, function, line}, first one kept
    let mut set_at: Vec<((i64, i64), Py)> = vec![];
    for (area, lines) in scripts {
        if area == "common" {
            continue;
        }
        let mut func = String::new();
        for (n, line) in lines.iter().enumerate() {
            if let Some(h) = head(line) {
                func = h;
            }
            let c = chars(line);
            let mut at = 0;
            while at <= c.len() {
                match match_seq(&c, at, &[T::L("SetScenarioFlag("), T::D, T::L(", "), T::D, T::L(")")]) {
                    Some((end, g)) => {
                        let key = (g[0].parse().unwrap_or(0), g[1].parse().unwrap_or(0));
                        if !set_at.iter().any(|(k, _)| *k == key) {
                            let mut w = Py::dict();
                            w.set("area", area.as_str()).set("function", func.as_str()).set("line", n + 1);
                            set_at.push((key, w));
                        }
                        at = end.max(at + 1);
                    }
                    None => at += 1,
                }
            }
        }
    }
    let banks = root.join("game_assets").join("text").join("banks").join("gamecmn");
    let tables = root.join("game_data").join("packs").join("gamecmn");
    let mut out = vec![];
    for i in 0..count {
        let row = base + 12 * i;
        let a = row + u32at(&raw, row)? as usize;
        let b = row + 4 + u32at(&raw, row + 4)? as usize;
        let ae = raw.get(a..).and_then(|s| s.iter().position(|&x| x == 0)).ok_or_else(|| Exit::Err("subsection not found".into()))?;
        let ident = ascii_replace(&raw[a..a + ae]);
        let mut end = b;
        while raw.get(end..end + 2) != Some(&[0, 0][..]) {
            if end >= raw.len() {
                return Err(Exit::Err("unterminated title".into()));
            }
            end += 2;
        }
        let units: Vec<u16> = raw[b..end].chunks(2).map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
        let title: String = char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect();
        let title = strip_ruby_codes(&title);
        let mut stages = Py::dict();
        let short = ident.replace('_', "");
        let bank = banks.join(format!("story_{short}.json"));
        let table = tables.join(format!("story_{short}.bxon"));
        if !ident.is_empty() && bank.exists() && table.exists() {
            let t = read(&table)?;
            let (rows, tbase) = (u32at(&t, 0x20)? as usize, 0x24 + u32at(&t, 0x24)? as usize);
            let mut last: HashMap<usize, String> = HashMap::new();
            let doc = json::load_file(&bank).map_err(Exit::Err)?;
            for e in doc.get("entries").and_then(Py::as_list).unwrap_or(&[]) {
                let loc = e.get("location").and_then(Py::as_str).unwrap_or("");
                let lc = chars(loc);
                if let Some((_, g)) = match_seq(&lc, 0, &[T::L("row["), T::D, T::L("]")]) {
                    match e.get("text").filter(|v| truthy(v)) {
                        Some(Py::Str(text)) => {
                            last.insert(g[0].parse().unwrap_or(0), text.clone());
                        }
                        Some(_) => return Err(Exit::Err("expected string or bytes-like object".into())),
                        None => {}
                    }
                }
            }
            for r in 0..rows {
                let stage = *t.get(tbase + 12 * r + 8).ok_or_else(|| Exit::Err("index out of range".into()))?;
                if let Some(text) = last.get(&r) {
                    let mut s = Py::dict();
                    s.set("text", plain(text));
                    stages.set(&stage.to_string(), s);
                }
            }
        }
        for ((g, v), w) in &set_at {
            if *g == i as i64 {
                let k = v.to_string();
                if stages.get(&k).is_none() {
                    stages.set(&k, Py::dict());
                }
                stages.get_mut(&k).unwrap().set("set_by", w.clone());
            }
        }
        let mut e = Py::dict();
        e.set("id", ident.as_str()).set("title", title).set("title_en", CHAPTER_EN.get(i).copied().unwrap_or("")).set("stages", stages);
        out.push(e);
    }
    Ok(Py::List(out))
}

// ---------------------------------------------------------------------------------------------- stagers

fn save_mod(root: &Path, key: &str) -> R<String> {
    let mut text_json = root.join("build").join("text_edits").join(format!("{key}.json"));
    if !text_json.exists() {
        text_json = root.join("game_assets").join("text").join("banks").join(format!("{key}.json"));
    }
    match crate::text::cmd_save_mod(root, key, &text_json, None) {
        Ok(lines) => Ok(lines.iter().map(|l| format!("{l}\n")).collect()),
        Err(e) => Err(Exit::Sys(e)),
    }
}

fn read_json(p: &Path) -> R<Py> {
    let text = String::from_utf8(read(p)?).map_err(|e| Exit::Err(e.to_string()))?;
    json::loads(&text).map_err(Exit::Err)
}

fn set_conditions(root: &Path, region: i64, edits_file: &Path) -> R<String> {
    let key = format!("param/region/r{region:03}/npc_ie");
    let edits = read_json(edits_file)?;
    let dir = root.join("build").join("npc_conditions");
    mkdirs(&dir)?;
    crate::level_tools::write(&dir.join(format!("{}.json", key.replace('/', "_"))), json::dumps_compact(&edits, true).as_bytes())?;
    save_mod(root, &key)
}

fn set_structure(root: &Path, region: i64, edits_file: &Path) -> R<String> {
    let key = format!("param/region/r{region:03}/npc_ie");
    let doc = read_json(edits_file)?;
    let doc = Py::Dict(doc.items().iter().filter(|(_, v)| truthy(v)).cloned().collect());
    let raw = read(&root.join("game_data").join("packs").join("param").join("region").join(format!("r{region:03}")).join("npc_ie.bxon"))?;
    crate::text::apply_structure(raw, &doc).map_err(Exit::Err)?; // refuse a bad model before anything is staged
    let dir = root.join("build").join("npc_structure");
    mkdirs(&dir)?;
    crate::level_tools::write(&dir.join(format!("{}.json", key.replace('/', "_"))), json::dumps_compact(&doc, false).as_bytes())?;
    save_mod(root, &key)
}

// ---------------------------------------------------------------------------------------------- main

pub fn cmd(root: &Path, args: &[String]) -> R<String> {
    if matches!(args.first().map(String::as_str), Some("set-structure" | "set-cond")) {
        let a = Args::parse(args, &[("--region", 1), ("--json", 1)], &[])?;
        let region = a.int("--region")?.ok_or_else(|| Exit::Usage("the following arguments are required: --region, --json".into()))?;
        let file = a.path(root, "--json").ok_or_else(|| Exit::Usage("the following arguments are required: --json".into()))?;
        return if args[0] == "set-structure" { set_structure(root, region, &file) } else { set_conditions(root, region, &file) };
    }
    let mut regions = Py::dict();
    let mut chars_n = 0;
    for r in 1..26 {
        if let Some(got) = parse_region(root, r)? {
            chars_n += got.get("characters").map(|c| c.items().len()).unwrap_or(0);
            regions.set(&r.to_string(), got);
        }
    }
    let base = root.join("game_assets").join("scripts").join("packs").join("script");
    let dirs = sorted_dirs(&base)?;
    // every area script, read once (scenarios walks them in the same sorted order)
    let scripts: Vec<(String, Vec<String>)> = crate::extract::par_in_order(&dirs, |(name, _)| {
        let p = script_path(root, name);
        (name.clone(), if p.exists() { script_lines(&p).unwrap_or_default() } else { vec![] })
    });
    let mut areas = Py::dict();
    let mut events = Py::dict();
    let mut hooks = 0;
    for (name, lines) in &scripts {
        let ev = script_events(lines);
        if ev.is_empty() {
            continue;
        }
        let mut names: Vec<String> = vec![];
        for e in &ev {
            if let Some(n) = e.get("event").and_then(Py::as_str)
                && !names.iter().any(|x| x == n) {
                    names.push(n.to_string());
                }
        }
        hooks += ev.len();
        areas.set(name, Py::List(ev));
        let info = event_info(lines, &names);
        if !info.items().is_empty() {
            events.set(name, info);
        }
    }
    let with_flag: Vec<(String, Vec<String>)> = scripts.into_iter().filter(|(n, l)| !l.is_empty() || script_path(root, n).is_file()).collect();
    let mut doc = Py::dict();
    doc.set("regions", regions.clone()).set("area_events", areas).set("event_info", events).set("scenarios", scenarios(root, &with_flag)?);
    let out = root.join("game_assets").join("maps").join("npc_talks.json");
    mkdirs(out.parent().unwrap())?;
    write_text(&out, &json::dumps_tight(&doc, true))?;
    Ok(format!("{} regions, {chars_n} characters with talk, {hooks} area event hooks -> {}\n", regions.items().len(), pstr(&out)))
}
