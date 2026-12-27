//! Readable names for game text: what a modder calls a group of lines ("People: Gemma, Amber,
//! Dunstan", "Shop messages (3D)") and where a line sits in it ("Conversation 16, line 3").
//! Bank keys and raw locations stay available in tooltips.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::data::dialogues::BankMeta;

/// "talk[15]/variant[1]/line[2]" -> "Conversation 16, line 3 (version 2)".
pub fn location_label(loc: &str) -> String {
    let nums: Vec<usize> = loc
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    let n = |i: usize| nums.get(i).map(|v| v + 1).unwrap_or(1);
    if loc.contains("]/call[") {
        // said in passing, without a conversation
        format!("Conversation {}, short line {}", n(0), n(1))
    } else if loc.starts_with("talk[") {
        let variant = nums.get(1).copied().unwrap_or(0);
        let mut out = format!("Conversation {}, line {}", n(0), n(2));
        if variant > 0 {
            out.push_str(&format!(" (version {})", variant + 1));
        }
        out
    } else if loc.starts_with("block[") {
        format!("Message {}, line {}", n(0), n(1))
    } else if loc.starts_with("utterance[") {
        format!("Remark {}, part {}", n(0), n(1))
    } else if loc.starts_with("row[") {
        format!("Entry {}", n(0))
    } else if loc.starts_with("text@") {
        "Loose line".to_string()
    } else if loc.is_empty() {
        String::new()
    } else {
        loc.to_string()
    }
}

/// "speaker" / "text" -> what the row is.
pub fn role_label(role: &str) -> &'static str {
    match role {
        "speaker" => "Name",
        "text" => "Line",
        _ => "Other",
    }
}

fn humanize(stem: &str) -> String {
    let s = stem.trim_end_matches("_ie");
    let (s, tail) = if let Some(b) = s.strip_suffix("_msg") {
        (b, " messages")
    } else if let Some(b) = s.strip_suffix("_text") {
        (b, " text")
    } else {
        (s, "")
    };
    let words = s.replace('_', " ");
    let mut c = words.chars();
    let head = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    format!("{head}{tail}").trim().to_string()
}

/// The kind of group, in words, from the bank key.
pub fn base_name(meta: &BankMeta) -> String {
    let key = meta.key.as_str();
    let last = key.rsplit('/').next().unwrap_or(key);
    if key.starts_with("param/region/") {
        return if last.starts_with("book") { "Books & signs".into() } else { "People".into() };
    }
    if key.starts_with("param/scenario/cs/") {
        return "Cutscene".into();
    }
    if key.starts_with("param/talk_party/") {
        return "Party chat".into();
    }
    if key.starts_with("gamecmn/story_") {
        return "Story summary".into();
    }
    if key.starts_with("script/") {
        return "Script messages".into();
    }
    if let Some(rest) = key.strip_prefix("ui/") {
        let mode = if rest.starts_with("common_2way") {
            " (2-way)"
        } else if rest.contains("_2d") {
            " (2D)"
        } else if rest.contains("_3d") {
            " (3D)"
        } else {
            ""
        };
        return format!("{}{mode}", humanize(last));
    }
    if meta.category.is_empty() {
        humanize(last)
    } else {
        meta.category.clone()
    }
}

/// Bank titles, refined with each bank's main speakers once a background pass has read them.
#[derive(Default)]
pub struct BankNames {
    speakers: Arc<Mutex<HashMap<String, Vec<String>>>>,
    done: Arc<AtomicBool>,
    started: bool,
    built_done: bool,
    titles: Vec<String>,
}

impl BankNames {
    /// Starts the speaker pass once and (re)builds the titles when it finishes.
    pub fn update(&mut self, root: &Path, banks: &[BankMeta], ctx: &eframe::egui::Context) {
        if !self.started {
            self.started = true;
            let list: Vec<(String, std::path::PathBuf)> = banks
                .iter()
                .filter(|b| b.speakers > 0 || b.key.contains("/scenario/cs/") || b.key.starts_with("param/region/"))
                .map(|b| (b.key.clone(), root.join("game_assets/text").join(&b.file)))
                .collect();
            let (out, done, ctx) = (self.speakers.clone(), self.done.clone(), ctx.clone());
            std::thread::spawn(move || {
                for (key, path) in list {
                    let Some(doc) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else {
                        continue;
                    };
                    let mut count: HashMap<String, usize> = HashMap::new();
                    for e in doc["entries"].as_array().into_iter().flatten() {
                        let name = e["speaker"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
                        if !name.is_empty() && !name.contains('{') {
                            *count.entry(name).or_default() += 1;
                        }
                    }
                    let mut top: Vec<(String, usize)> = count.into_iter().collect();
                    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                    let names: Vec<String> = top.into_iter().take(3).map(|(n, _)| n).collect();
                    if !names.is_empty() {
                        out.lock().unwrap_or_else(|e| e.into_inner()).insert(key, names);
                    }
                }
                done.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            });
        }
        let done = self.done.load(Ordering::Relaxed);
        if self.titles.len() != banks.len() || (done && !self.built_done) {
            self.built_done = done;
            self.titles = build_titles(banks, &self.speakers.lock().unwrap_or_else(|e| e.into_inner()));
        }
    }

    pub fn title(&self, bank: usize) -> &str {
        self.titles.get(bank).map(|s| s.as_str()).unwrap_or("Text")
    }
}

fn build_titles(banks: &[BankMeta], speakers: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut titles: Vec<String> = banks
        .iter()
        .map(|meta| {
            let base = base_name(meta);
            let who = speakers.get(&meta.key).or_else(|| {
                // books and signs of a region: name them after the people of the same region
                meta.key.strip_suffix("book_ie").and_then(|dir| speakers.get(&format!("{dir}npc_ie")))
            });
            match who {
                Some(names) if base == "Books & signs" => format!("Books & signs near {}", names.join(", ")),
                Some(names) => format!("{base}: {}", names.join(", ")),
                None => base,
            }
        })
        .collect();
    // the same title twice: number them in file order
    let mut total: HashMap<String, usize> = HashMap::new();
    for t in &titles {
        *total.entry(t.clone()).or_default() += 1;
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for t in titles.iter_mut() {
        if total[t.as_str()] > 1 {
            let n = seen.entry(t.clone()).or_default();
            *n += 1;
            *t = format!("{t} ({n})");
        }
    }
    titles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_read_as_words() {
        assert_eq!(location_label("talk[15]/variant[1]/line[2]"), "Conversation 16, line 3 (version 2)");
        assert_eq!(location_label("talk[0]/variant[0]/line[0]"), "Conversation 1, line 1");
        assert_eq!(location_label("block[3]/line[0]"), "Message 4, line 1");
        assert_eq!(location_label("row[7].0"), "Entry 8");
        assert_eq!(location_label("text@0x1564"), "Loose line");
        assert_eq!(location_label("talk[3]/call[0]"), "Conversation 4, short line 1");
    }

    #[test]
    fn ui_banks_get_a_mode() {
        let meta = BankMeta { key: "ui/common_3d/shop_msg".into(), ..Default::default() };
        assert_eq!(base_name(&meta), "Shop messages (3D)");
        let meta = BankMeta { key: "ui/common_2way/church_text".into(), ..Default::default() };
        assert_eq!(base_name(&meta), "Church text (2-way)");
    }
}
