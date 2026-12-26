//! Monster battle AI, decoded from the game's own enemy AI routine.
//!
//! Sources (ARM addresses in the retail code.bin):
//! * `0x002031A4` (named `Menu_UpdateSelectionPage` in decomp/, it is really the enemy action picker)
//! * `0x00202C50` (named `Menu_SelectRecipeRow`: picks the phase at the start of every decision)
//! * `0x002053CC` (named `Menu_TestEntryCondition`: the per-phase condition test)
//!
//! How a monster decides one action:
//! 1. While it has status #8 it uses override block 46, while it has status #10 override block 45.
//! 2. Otherwise phases 0..44 are tested top to bottom and the first whose condition holds wins
//!    (none holds: phase 0). If the phase the monster is already in has the *same* condition pair as
//!    the winner it stays where it is, so a run of phases sharing one condition is a group that switch
//!    skills move around in.
//! 3. A slot is rolled with the phase's AI mode and the slot's pool skill is looked up. A skill with a
//!    phase target (`enemySpecialAttack +0x15E`) does not act: the monster jumps to that phase (0x29 =
//!    a random phase whose condition holds) and rolls again, at most `row +0x25F` times per action.
//!
//! Rows of `battlecmn/enemy_battleAction.bxon` are 640 bytes: 47 blocks of 11 bytes (phase 0..44 and
//! the two override blocks), then 45 `(condition type, parameter)` pairs at +0x205, then row rules.

use std::path::Path;

use crate::data::tables::decode_string;

pub const PHASES: usize = 45;
pub const BLOCKS: usize = 47;
pub const STRIDE: usize = 11;
pub const COND_OFF: usize = 0x205;
/// Override block used while the monster has status #10 (and for some refused actions).
pub const OVERRIDE_A: usize = 45;
/// Override block used while the monster has status #8.
pub const OVERRIDE_B: usize = 46;
/// Phase target meaning "a random phase whose condition holds".
pub const RANDOM_PHASE: u8 = 0x29;
/// `battle_Text` message 0x16, "<user> attacks!"
const MSG_ATTACKS: &str = "\u{2039}user\u{203a} attacks!";

#[derive(Clone, Default)]
pub struct SkillInfo {
    /// What the editor calls the skill.
    pub label: String,
    /// `label` is the game's own name (skill name or spell name).
    pub named: bool,
    /// `+0x147`: the spell this skill casts.
    pub spell: Option<u8>,
    /// `+0x15E`: a phase switch instead of an action.
    pub switch_to: Option<u8>,
    /// `+0x12A`: battle message shown when it starts.
    pub msg: String,
    /// `+0x12C`: follow-up message.
    pub msg2: String,
}

impl SkillInfo {
    /// What the skill does, in plain words, for hover text.
    pub fn tooltip(&self, id: u16) -> String {
        let readable = |m: &str| m.replace("\u{2039}user\u{203a}", "The monster").replace("\u{2039}target\u{203a}", "the target").replace("\u{2039}skill\u{203a}", "it");
        let generic = |m: &str| m.is_empty() || m.contains("casts \u{2039}skill\u{203a}") || m == MSG_ATTACKS;
        let mut lines: Vec<String> = Vec::new();
        if let Some(t) = self.switch_to {
            lines.push(if t == RANDOM_PHASE {
                "Doesn't act. Moves the monster to a random phase whose condition holds, then picks again from there.".into()
            } else {
                format!("Doesn't act. Moves the monster to Phase {}, then picks again from there.", t + 1)
            });
        } else if self.msg == MSG_ATTACKS && !self.named {
            lines.push("A normal attack with a different animation.".into());
        } else if self.spell.is_some() && !self.named {
            lines.push("Casts a spell the editor can't name yet.".into());
        }
        if !generic(&self.msg) {
            lines.push(format!("In battle: \u{201c}{}\u{201d}", readable(&self.msg)));
        }
        if !generic(&self.msg2) && self.msg2 != self.msg {
            lines.push(format!("Then: \u{201c}{}\u{201d}", readable(&self.msg2)));
        }
        if lines.is_empty() {
            lines.push(self.label.clone());
        }
        lines.push(format!("(skill #{id}{})", self.spell.map(|s| format!(", spell #{s}")).unwrap_or_default()));
        lines.join("\n")
    }
}

/// Battle text with its control codes replaced by readable placeholders.
pub fn clean_battle_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\u{4}' => out.push_str(match it.next() {
                Some('\u{2}') => "\u{2039}user\u{203a}",
                Some('\u{3}') => "\u{2039}target\u{203a}",
                Some('\u{5}') => "\u{2039}skill\u{203a}",
                _ => "\u{2039}\u{2026}\u{203a}",
            }),
            '\n' | '\r' => out.push(' '),
            c if c.is_control() => {}
            c if ('\u{E000}'..='\u{F8FF}').contains(&c) => {}
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn load_json_strings(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    val.get("root")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|e| e.get("+0x00").and_then(|o| o.get("$string")).and_then(|s| s.as_str()).unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The raw text of a BXON string (control codes kept), `@`/NUL padding removed.
fn raw_bxon_text(buf: &[u8], ptr_pos: usize) -> String {
    let Some(rel) = buf.get(ptr_pos..ptr_pos + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize) else {
        return String::new();
    };
    if rel == 0 {
        return String::new();
    }
    let Some(start) = ptr_pos.checked_add(rel).filter(|&s| s < buf.len()) else {
        return String::new();
    };
    let tail = &buf[start..];
    let end = tail.windows(4).position(|w| w == b"&&&&").unwrap_or(tail.len());
    let mut body = &tail[..end];
    while body.last() == Some(&b'@') {
        body = &body[..body.len() - 1];
    }
    if body.is_empty() {
        return String::new();
    }
    if !body.contains(&0) {
        return decode_string(body);
    }
    let units: Vec<u16> = body.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
    String::from_utf16_lossy(&units)
}

/// About 125 skill names in the table are written in capitals ("CHOMP ON A SHELL") while the
/// rest use title case ("Double Hip Press"). Shown the same way: "Chomp on a Shell". Only names
/// with no lowercase letter at all are changed; the game data is not.
pub fn tidy_caps(name: &str) -> String {
    let letters = name.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 2 || name.chars().any(|c| c.is_lowercase()) {
        return name.to_string();
    }
    const SMALL: &[&str] = &["a", "an", "the", "of", "on", "in", "to", "and", "or", "for", "at", "by"];
    let mut out = String::with_capacity(name.len());
    let mut first_word = true;
    for (wi, word) in name.split(' ').enumerate() {
        if wi > 0 {
            out.push(' ');
        }
        // hyphenated parts are words of their own: "DORA-IN-GREY'S" -> "Dora-in-Grey's"
        for (pi, part) in word.split('-').enumerate() {
            if pi > 0 {
                out.push('-');
            }
            let lower = part.to_lowercase();
            let bare: String = lower.chars().filter(|c| c.is_alphabetic()).collect();
            if !first_word && SMALL.contains(&bare.as_str()) {
                out.push_str(&lower);
            } else {
                // capitalise the first letter, also after an opening bracket: "(TWICE)" -> "(Twice)"
                let mut done = false;
                for c in lower.chars() {
                    if !done && c.is_alphabetic() {
                        out.extend(c.to_uppercase());
                        done = true;
                    } else {
                        out.push(c);
                    }
                }
            }
            if !part.is_empty() {
                first_word = false;
            }
        }
    }
    out
}

fn strip_user(s: &str) -> &str {
    s.strip_prefix("\u{2039}user\u{203a} ").unwrap_or(s)
}

/// One entry per `battlecmn/enemySpecialAttack.bxon` row.
pub fn load_skill_infos(root: &Path) -> Vec<SkillInfo> {
    let act = load_json_strings(&root.join("game_assets/tables/packs/gamecmn/battle_act_text.json"));
    let texts: Vec<String> = load_json_strings(&root.join("game_assets/tables/packs/battlecmn/battle_Text.json"))
        .iter()
        .map(|s| clean_battle_text(s))
        .collect();
    let Ok(buf) = std::fs::read(root.join("game_data/packs/battlecmn/enemySpecialAttack.bxon")) else {
        return Vec::new();
    };
    if buf.len() < 0x2C || &buf[..4] != b"BXON" {
        return Vec::new();
    }
    let count = u32::from_le_bytes([buf[0x20], buf[0x21], buf[0x22], buf[0x23]]) as usize;
    let rel = u32::from_le_bytes([buf[0x24], buf[0x25], buf[0x26], buf[0x27]]) as usize;
    let rows_start = 0x24usize.saturating_add(rel);
    const ROW: usize = 412;
    let text = |id: u16| texts.get(id as usize).cloned().unwrap_or_default();
    let mut out = Vec::with_capacity(count);
    for r in 0..count {
        let base = rows_start + r * ROW;
        if base + ROW > buf.len() {
            break;
        }
        let u16_at = |o: usize| u16::from_le_bytes([buf[base + o], buf[base + o + 1]]);
        let spell = Some(buf[base + 0x147]).filter(|&s| s != 0xFF);
        let switch_to = Some(buf[base + 0x15E]).filter(|&s| s != 0xFF);
        let msg = text(u16_at(0x12A));
        let msg2 = text(u16_at(0x12C));
        let name = clean_battle_text(&raw_bxon_text(&buf, base + 0x84));
        let name = strip_user(&name).trim().to_string();
        let spell_name = spell
            .filter(|&s| s < 90)
            .and_then(|s| act.get(332 + s as usize))
            .map(|s| clean_battle_text(s))
            .filter(|s| !s.is_empty());
        let (label, named) = if r == 0 {
            ("Attack".to_string(), true)
        } else if !name.is_empty() {
            // a few names start lowercase ("calls for backup!"): start them like the rest
            let tidy = tidy_caps(&name);
            let mut c = tidy.chars();
            let first_up = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
            (first_up, true)
        } else if let Some(sn) = spell_name {
            (sn, true)
        } else if let Some(t) = switch_to {
            (if t == RANDOM_PHASE { "Switch to random phase".into() } else { format!("Switch to Phase {}", t + 1) }, false)
        } else if let Some(sp) = spell {
            (format!("Spell #{sp}"), false)
        } else if msg == MSG_ATTACKS {
            ("Attack (variant)".to_string(), false)
        } else if !msg.is_empty() {
            (format!("\u{201c}{}\u{201d}", strip_user(&msg)), false)
        } else {
            (format!("Skill #{r} (silent)"), false)
        };
        out.push(SkillInfo { label, named, spell, switch_to, msg, msg2 });
    }
    out
}

/// A phase condition in words.
pub struct Cond {
    pub short: String,
    pub tip: String,
    /// meaning proven from the game code (not only the raw check).
    pub clear: bool,
}

pub fn describe_cond(t: u8, p: u8) -> Cond {
    let c = |short: String, tip: &str, clear: bool| Cond { short, tip: tip.to_string(), clear };
    let parts = |hp: Option<u8>, a: bool, b: bool, extra: &str| {
        let mut s = String::new();
        if let Some(p) = hp {
            s.push_str(&format!("HP \u{2264} {p}% \u{b7} "));
        }
        s.push_str(&format!("part A {} \u{b7} part B {}", if a { "set" } else { "clear" }, if b { "set" } else { "clear" }));
        s.push_str(extra);
        s
    };
    let part_tip = "Checks the monster's states 0xDD (part A) and 0xDE (part B). Only Calasmos and The End of Time use these; they track its two arm parts.";
    match t {
        0 => Cond { short: "Always".into(), tip: "No condition: always true. Phases below this one are never chosen by condition, only by switch skills.".into(), clear: true },
        1 => c(format!("HP \u{2265} {p}%"), "True while the monster's HP is at least this share of its max HP.", true),
        2 => c(format!("HP < {p}%"), "True once the monster's HP drops below this share of its max HP.", true),
        3 => c("Own flag E74\u{b7}3".into(), "Battle unit flag +0xE74 bit 3. Seen on octopots, tentacles, mermen and squid kids; meaning not decoded.", false),
        4 => c("Has state 0xB9".into(), "The monster has internal battle state 0xB9 (not decoded).", false),
        5 => c("8 \u{d7} monster #425 on field".into(), "True when exactly 8 units of enemy #425 are on the field.", true),
        6 => c("Unit list B has an active unit".into(), "Some unit in battle list +0x427C is alive and active (list not identified).", false),
        7 => c("Unit list B: state 0x75".into(), "Some active unit in battle list +0x427C has state 0x75 (not decoded).", false),
        8 => c(
            "Not alone (allies alive)".into(),
            "Battle-unit check (vtable +0x1C). Inferred from data: the fallback phases after it hold Flee, \u{201c}calls for backup\u{201d}, RAGE and DESPERATE ATTACK, so it is true while other monsters still fight alongside.",
            false,
        ),
        9 => c("Form 0".into(), "Unit byte +0xF22 == 0: the boss's current form/stance (Lord of Shadows, Mordragon).", true),
        10 => c("Form 1".into(), "Unit byte +0xF22 == 1: the boss's current form/stance.", true),
        11 => c("Form 2".into(), "Unit byte +0xF22 == 2: the boss's current form/stance.", true),
        12 => c("Only 1 party member active".into(), "True when exactly one party member is still active.", true),
        13 => c("Unit pair 18F/1A5 present, none has 0x9C".into(), "Two specific units (0x18F, 0x1A5) are present and no unit has state 0x9C.", false),
        14 => c("Some unit has state 0x9C".into(), "Some unit in the party list has state 0x9C (not decoded).", false),
        15 => c(parts(Some(p), false, false, ""), part_tip, false),
        16 => c(parts(Some(p), false, true, ""), part_tip, false),
        17 => c(parts(Some(p), true, false, ""), part_tip, false),
        18 => c(parts(Some(p), true, true, ""), part_tip, false),
        19 => c(parts(None, false, false, " \u{b7} state 0xDC"), part_tip, false),
        20 => c(parts(None, false, true, " \u{b7} state 0xDC"), part_tip, false),
        21 => c(parts(None, true, false, " \u{b7} state 0xDC"), part_tip, false),
        22 => c(parts(None, true, true, " \u{b7} state 0xDC"), part_tip, false),
        23 => c("State 0xDC, no other unit can act".into(), "Has state 0xDC and no unit in the party list is alive, active and free to act.", false),
        24 => c(format!("Counter \u{2265} {p}"), "Unit value read through vtable +0x98 (next to HP/max HP, likely MP or a turn counter) is at least the parameter.", false),
        25 => c(format!("Counter < {p}"), "Unit value read through vtable +0x98 (likely MP or a turn counter) is below the parameter.", false),
        26 => c("Party has #409 and #408".into(), "Both party actors 0x199 and 0x198 are present (Rab / Jade fights).", false),
        27 => c("Any unit has state 0x6B".into(), "Some unit on the field has state 0x6B (not decoded).", false),
        28 => c("Has status 0x9B".into(), "The monster has status 0x9B (not decoded).", false),
        29 => c("Any unit has status #6".into(), "Some unit on the field has status #6.", false),
        30 => c("Has the other status".into(), "The monster has status #10 (not identified yet; the same status that switches it to the Other status block).", false),
        31 => c("A party member has state 0x10F".into(), "Some party member has state 0x10F (not decoded).", false),
        32 => c("No unit in party list active".into(), "No unit in the party list is alive and active.", false),
        33 => c("Only 2 party members active".into(), "True when exactly two party members are still active.", true),
        34 => c("A monster of class 1 present".into(), "Some monster on the field has enemy record byte +0x0B == 1.", false),
        _ => c(format!("Unknown #{t}"), "The game has no case for this type: it is never true.", true),
    }
}

/// How often each of the 6 slots is used under an AI mode (fractions summing to 1).
pub fn slot_shares(mode: u8, weights: Option<&[u32; 6]>) -> [f32; 6] {
    match mode {
        0..=6 => {
            let w = weights.copied().unwrap_or([1; 6]);
            let sum: u32 = w.iter().sum();
            if sum == 0 {
                return [1.0 / 6.0; 6];
            }
            w.map(|x| x as f32 / sum as f32)
        }
        7 | 8 => [1.0 / 6.0; 6],
        9 => [0.5, 0.1, 0.1, 0.1, 0.1, 0.1],
        _ => [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    }
}

pub fn mode_words(mode: u8) -> &'static str {
    match mode {
        0..=6 => "random, weighted",
        7 => "slots 1-6 in order",
        8 => "in pairs 1-2, 3-4, 5-6",
        9 => "slot 1, then a random 2\u{2013}6, alternating",
        _ => "always slot 1",
    }
}

pub fn cond_pair(row: &[u8], phase: usize) -> (u8, u8) {
    let o = COND_OFF + phase * 2;
    if phase >= PHASES || o + 1 >= row.len() {
        return (0, 0);
    }
    (row[o], row[o + 1])
}

/// One pool index a phase can use, with its share of picks.
#[derive(Clone)]
pub struct Use {
    pub pool_idx: usize,
    pub skill: Option<u16>,
    pub share: f32,
}

pub fn phase_uses(row: &[u8], phase: usize, pool: &[u16], weights: &[[u32; 6]]) -> Vec<Use> {
    let b = phase * STRIDE;
    if b + STRIDE > row.len() {
        return Vec::new();
    }
    let mode = row[b + 6];
    let shares = slot_shares(mode, weights.get(mode as usize));
    let mut out: Vec<Use> = Vec::new();
    for s in 0..6 {
        let idx = row[b + s] as usize;
        if shares[s] <= 0.0 {
            continue;
        }
        let skill = pool.get(idx).copied();
        if let Some(u) = out.iter_mut().find(|u| u.pool_idx == idx || (skill.is_some() && u.skill == skill)) {
            u.share += shares[s];
        } else {
            out.push(Use { pool_idx: idx, skill, share: shares[s] });
        }
    }
    out.sort_by(|a, b| b.share.partial_cmp(&a.share).unwrap_or(std::cmp::Ordering::Equal));
    out
}

#[derive(Clone)]
pub struct Edge {
    pub from: usize,
    pub share: f32,
    /// switching keeps the new phase after this action (same condition pair as the source)
    pub sticky: bool,
    pub random: bool,
}

#[derive(Clone, PartialEq)]
pub enum Entry {
    /// first phase with "Always": used when no condition above holds
    Default,
    /// n-th condition checked
    Priority(usize),
    /// same condition as an earlier phase: only reached by switch skills
    Group(usize),
    /// below the "Always" phase: only reached by switch skills
    SwitchOnly,
    /// nothing leads here
    Unreachable,
    Override,
}

pub struct FlowPhase {
    pub phase: usize,
    pub cond: (u8, u8),
    pub entry: Entry,
    pub incoming: Vec<Edge>,
    pub uses: Vec<Use>,
}

pub struct RowRules {
    pub max_hops: u8,
    pub reset_on_switch: bool,
    pub reset_on_cond: bool,
}

pub fn row_rules(row: &[u8]) -> RowRules {
    RowRules {
        max_hops: row.get(0x25F).copied().unwrap_or(1),
        reset_on_switch: row.get(0x263).is_some_and(|&b| b != 0),
        reset_on_cond: row.get(0x264).is_some_and(|&b| b != 0),
    }
}

/// The flow graph for the listed phases (0..44 and the override blocks).
pub fn analyze(row: &[u8], phases: &[usize], pool: &[u16], skills: &[SkillInfo], weights: &[[u32; 6]]) -> Vec<FlowPhase> {
    let first_always = (0..PHASES).find(|&p| cond_pair(row, p).0 == 0).unwrap_or(0);
    let uses: Vec<(usize, Vec<Use>)> = phases.iter().map(|&p| (p, phase_uses(row, p, pool, weights))).collect();
    let mut edges: Vec<(usize, Edge)> = Vec::new();
    for (p, us) in &uses {
        for u in us {
            let Some(sk) = u.skill else { continue };
            let Some(t) = skills.get(sk as usize).and_then(|s| s.switch_to) else { continue };
            if t == RANDOM_PHASE {
                for &q in phases.iter().filter(|&&q| q < PHASES) {
                    edges.push((q, Edge { from: *p, share: u.share, sticky: false, random: true }));
                }
            } else {
                let to = t as usize;
                let sticky = cond_pair(row, to) == cond_pair(row, *p) && *p < PHASES;
                edges.push((to, Edge { from: *p, share: u.share, sticky, random: false }));
            }
        }
    }
    let mut rank = 0;
    uses.into_iter()
        .map(|(p, us)| {
            let incoming: Vec<Edge> = edges.iter().filter(|(t, _)| *t == p).map(|(_, e)| e.clone()).collect();
            let cond = cond_pair(row, p);
            let entry = if p >= PHASES {
                Entry::Override
            } else {
                let leader = (0..=p).find(|&q| cond_pair(row, q) == cond).unwrap_or(p);
                let by_switch = |e: Entry| if incoming.is_empty() { Entry::Unreachable } else { e };
                if p > first_always {
                    by_switch(Entry::SwitchOnly)
                } else if leader != p {
                    by_switch(Entry::Group(leader))
                } else if p == first_always {
                    Entry::Default
                } else {
                    rank += 1;
                    Entry::Priority(rank)
                }
            };
            FlowPhase { phase: p, cond, entry, incoming, uses: us }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battle_text_placeholders() {
        assert_eq!(clean_battle_text("\u{e001}\u{4}\u{2} attacks!"), MSG_ATTACKS);
        assert_eq!(clean_battle_text("Miss! \u{e001}\u{4}\u{3} takes\nno damage!"), "Miss! \u{2039}target\u{203a} takes no damage!");
    }

    #[test]
    fn capital_skill_names_get_title_case() {
        assert_eq!(tidy_caps("CHOMP ON A SHELL"), "Chomp on a Shell");
        assert_eq!(tidy_caps("CLAW HAMMER (TWICE)"), "Claw Hammer (Twice)");
        assert_eq!(tidy_caps("DORA-IN-GREY'S KEY"), "Dora-in-Grey's Key");
        assert_eq!(tidy_caps("HIPS DON'T LIE"), "Hips Don't Lie");
        assert_eq!(tidy_caps("ROCK THE BOAT"), "Rock the Boat");
        assert_eq!(tidy_caps("Double Hip Press"), "Double Hip Press");
        assert_eq!(tidy_caps("A"), "A");
    }

    #[test]
    fn showman_flow_from_retail_data() {
        let dirs = crate::utils::Dirs::detect();
        let Ok(buf) = std::fs::read(crate::data::new_ids::table_path(&dirs.root, "battlecmn/enemy_battleAction")) else { return };
        let skills = load_skill_infos(&dirs.root);
        let cnt = u32::from_le_bytes([buf[0x20], buf[0x21], buf[0x22], buf[0x23]]) as usize;
        let rel = u32::from_le_bytes([buf[0x24], buf[0x25], buf[0x26], buf[0x27]]) as usize;
        assert!(cnt > 702);
        let row = &buf[0x24 + rel + 702 * 640..0x24 + rel + 703 * 640];
        // Malicious Abominable Showman: P0 "not alone", P1 always; skill 25 switches to P1.
        assert_eq!(cond_pair(row, 0), (8, 0));
        assert_eq!(skills[25].switch_to, Some(1));
        if dqxi_formats::game_version::active(&dirs.root) == "wtt" {
            return; // the skill names below are the other translation's
        }
        assert_eq!(skills[25].label, "Switch to Phase 2"); // shown from 1: data phase 1 = Phase 2
        assert_eq!(skills[738].label, "Double Hip Press");
        assert_eq!(skills[181].label, "Do Nothing");
        assert_eq!(skills[481].label, "Attack (variant)");
        let pool = [481u16, 184, 181, 738, 25, 187];
        let flow = analyze(row, &[0, 1], &pool, &skills, &[]);
        assert!(flow[0].entry == Entry::Priority(1));
        assert!(flow[1].entry == Entry::Default);
        assert_eq!(flow[1].incoming.len(), 1);
        assert!(!flow[1].incoming[0].sticky);
    }
}
