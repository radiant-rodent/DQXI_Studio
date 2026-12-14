//! Audio index: WAV streams + extracted BCSAR archives.

use std::path::PathBuf;
use rayon::prelude::*;

use super::{walk_dirs, walk_ext_sized};
use crate::utils::{read_wav_info_with_len, Dirs, WavInfo};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Stream {
    pub name: String,
    /// What a person reads: "Town · Heliodor, Gallopolis" for music (from bgm_names.json), else `name`.
    #[serde(default)]
    pub title: String,
    pub rel: String,
    pub path: PathBuf,
    pub size: u64,
    pub kind: String,
    pub duration: f32,
    pub rate: u32,
    pub channels: u16,
    pub frames: u32,
}

impl Stream {
    pub fn info(&self) -> WavInfo {
        WavInfo {
            channels: self.channels,
            rate: self.rate,
            frames: self.frames,
            width: 16,
            data_offset: 0,
            data_len: 0,
        }
    }

    pub fn duration_text(&self) -> String {
        if self.frames == 0 || self.rate == 0 {
            return "--:--".into();
        }
        let total = self.duration.floor() as u32;
        if total >= 3600 {
            format!("{}:{:02}:{:02}", total / 3600, (total / 60) % 60, total % 60)
        } else {
            format!("{}:{:02}", total / 60, total % 60)
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Archive {
    pub name: String,
    pub sections: Vec<(String, u64)>,
    pub total_bytes: u64,
}

#[derive(Clone, Default)]
pub struct AudioIndex {
    pub streams: Vec<Stream>,
    pub archives: Vec<Archive>,
    pub ready: bool,
}

impl AudioIndex {
    pub fn ensure(&mut self, dirs: &Dirs) {
        if self.ready {
            return;
        }
        let streams_dir = dirs.audio.join("streams");
        let scan_dir = if streams_dir.exists() { streams_dir } else { dirs.audio.clone() };
        let streams: Vec<Stream> = if scan_dir.exists() {
            let wavs = walk_ext_sized(&scan_dir, &["wav"]);
            let mut s: Vec<Stream> = wavs
                .into_par_iter()
                .map(|(wav, size)| {
                    let stem = wav.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let stem = stem.strip_suffix(".dspadpcm").unwrap_or(&stem).to_string();
                    let norm = wav.to_string_lossy().replace('\\', "/");
                    let kind = if norm.contains("/sound/str/BGM_") || norm.contains("/music/") {
                        "OST"
                    } else if norm.contains("/sound/str/ME") || norm.contains("/jingles/") {
                        "Jingle"
                    } else if norm.contains("/streams/") {
                        "Stream"
                    } else {
                        "Voice/SFX"
                    };
                    let info = read_wav_info_with_len(&wav, size).unwrap_or_default();
                    Stream {
                        title: stem.clone(),
                        name: stem,
                        rel: norm,
                        size,
                        path: wav,
                        kind: kind.to_string(),
                        duration: info.duration(),
                        rate: info.rate,
                        channels: info.channels,
                        frames: info.frames,
                    }
                })
                .collect();
            s.sort_by_cached_key(|st| (st.kind.clone(), st.name.to_lowercase(), st.path.clone()));
            s
        } else {
            Vec::new()
        };

        let mut archives = Vec::new();
        let arch_dir = if dirs.audio.join("archives").exists() {
            dirs.audio.join("archives")
        } else {
            dirs.root.join("game_audio/archives")
        };
        if arch_dir.exists() {
            for proj in walk_dirs(&arch_dir) {
                let name = proj.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let mut sections = Vec::new();
                let mut total = 0;
                if let Ok(entries) = std::fs::read_dir(&proj) {
                    for entry in entries.flatten() {
                        let Ok(ft) = entry.file_type() else { continue };
                        let is_symlink = ft.is_symlink();
                        if !(ft.is_file() || (is_symlink && entry.path().is_file())) {
                            continue;
                        }
                        let fname = entry.file_name();
                        if fname == "manifest.json" {
                            continue;
                        }
                        let size = if is_symlink {
                            super::file_size(&entry.path())
                        } else {
                            entry.metadata().map(|m| m.len()).unwrap_or(0)
                        };
                        sections.push((fname.to_string_lossy().into_owned(), size));
                        total += size;
                    }
                }
                sections.sort_by(|a, b| a.0.cmp(&b.0));
                archives.push(Archive {
                    name,
                    sections,
                    total_bytes: total,
                });
            }
            archives.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        }

        self.streams = streams;
        self.archives = archives;
        self.name_music(dirs);
        self.ready = true;
    }

    pub fn from_cached(streams: Vec<Stream>, archives: Vec<Archive>) -> Self {
        Self {
            streams,
            archives,
            ready: true,
        }
    }

    /// Music tracks get the names the level inspector uses ("Town · Heliodor Castle"), from
    /// `game_assets/audio/bgm_names.json` (written by `dqxi tool tools.level_music bgm-list`).
    fn name_music(&mut self, dirs: &Dirs) {
        let path = dirs.root.join("game_assets").join("audio").join("bgm_names.json");
        let names: std::collections::HashMap<String, String> = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok())
            .unwrap_or_default()
            .iter()
            .map(|t| {
                let b = crate::ui::panels::editor::level_events::bgm_entry(t);
                (b.file.to_lowercase(), b.name)
            })
            .collect();
        for s in &mut self.streams {
            // BGM_B01_long is the looped cut of BGM_B01
            let (base, long) = match s.name.strip_suffix("_long") {
                Some(b) => (b, true),
                None => (s.name.as_str(), false),
            };
            s.title = match names.get(&base.to_lowercase()) {
                Some(n) if long => format!("{n} (long)"),
                Some(n) => n.clone(),
                None => s.name.clone(),
            };
        }
    }

    pub fn search_streams(&self, query: &str, kind: Option<&str>) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        self.streams
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                kind.map(|k| s.kind == k).unwrap_or(true)
                    && (q.is_empty() || s.name.to_lowercase().contains(&q) || s.title.to_lowercase().contains(&q) || s.rel.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn kind_count(&self, kind: &str) -> usize {
        self.streams.iter().filter(|s| s.kind == kind).count()
    }
}
