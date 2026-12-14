//! Texture library index (`game_textures/<pack>/timg/<name>.png`).

use std::collections::HashMap;
use std::path::PathBuf;
use rayon::prelude::*;

use super::{rel_string, walk_ext_sized};
use crate::utils::Dirs;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Texture {
    pub name: String,
    pub path: PathBuf,
    pub pack: String,
    /// "Group / Kind", e.g. "Battle / Monster pictures" - what the browser filters by.
    pub category: String,
    pub rel: String,
    pub size: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub format: String,
    pub bflim_size: Option<u64>,
    pub alignment: Option<i64>,
    pub flags: Option<i64>,
}

impl Texture {
    pub fn dims(&self) -> String {
        match (self.width, self.height) {
            (Some(w), Some(h)) => format!("{w}x{h}"),
            _ => "-".into(),
        }
    }
}

#[derive(Clone, Default)]
pub struct TextureIndex {
    pub items: Vec<Texture>,
    pub ready: bool,
    pub total_bytes: u64,
    packs: Vec<(String, usize)>,
    categories: Vec<(String, usize)>,
    by_stem: HashMap<String, usize>,
    by_rel: HashMap<String, usize>,
}

impl TextureIndex {
    pub fn ensure(&mut self, dirs: &Dirs) {
        if self.ready {
            return;
        }
        #[derive(Default, serde::Deserialize)]
        struct TexMeta {
            width: Option<u32>,
            height: Option<u32>,
            format_name: Option<String>,
            bflim_size: Option<u64>,
            alignment: Option<i64>,
            flags: Option<i64>,
        }
        let pngs = walk_ext_sized(&dirs.textures, &["png"]);
        let mut items: Vec<Texture> = pngs
            .into_par_iter()
            .map(|(png, size)| {
                let pack = png
                    .strip_prefix(&dirs.textures)
                    .ok()
                    .and_then(pack_of_rel)
                    .unwrap_or_default();
                let name = png
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let meta_path = png.with_file_name(format!("{name}.meta.json"));
                let meta: TexMeta = std::fs::File::open(&meta_path)
                    .ok()
                    .and_then(|mut f| {
                        use std::io::Read;
                        let mut buf = [0u8; 1024];
                        let n = f.read(&mut buf).ok()?;
                        if n < buf.len() {
                            serde_json::from_slice(&buf[..n]).ok()
                        } else {
                            let mut rest = Vec::from(&buf[..n]);
                            f.read_to_end(&mut rest).ok()?;
                            serde_json::from_slice(&rest).ok()
                        }
                    })
                    .unwrap_or_default();
                let rel = rel_string(&png, &dirs.textures);
                let category = classify(&rel, &pack);
                Texture {
                    name,
                    rel,
                    size,
                    width: meta.width,
                    height: meta.height,
                    format: meta.format_name.unwrap_or_else(|| "-".to_string()),
                    bflim_size: meta.bflim_size,
                    alignment: meta.alignment,
                    flags: meta.flags,
                    category,
                    pack,
                    path: png,
                }
            })
            .collect();
        items.sort_by_cached_key(|t| (t.pack.to_lowercase(), t.name.to_lowercase(), t.path.clone()));
        *self = Self::from_items(items);
    }

    pub fn from_items(items: Vec<Texture>) -> Self {
        let total_bytes = items.iter().map(|t| t.size).sum();
        let mut pack_map: HashMap<String, usize> = HashMap::new();
        let mut by_stem: HashMap<String, usize> = HashMap::with_capacity(items.len());
        let mut by_rel: HashMap<String, usize> = HashMap::with_capacity(items.len());
        let mut cats: HashMap<String, usize> = HashMap::new();
        for (i, t) in items.iter().enumerate() {
            *pack_map.entry(t.pack.clone()).or_insert(0) += 1;
            by_stem.entry(t.name.to_lowercase()).or_insert(i);
            by_rel.insert(t.rel.to_lowercase(), i);
            *cats.entry(t.category.clone()).or_insert(0) += 1;
        }
        let mut packs: Vec<(String, usize)> = pack_map.into_iter().collect();
        packs.sort_by_cached_key(|(name, _)| name.to_lowercase());
        let mut categories: Vec<(String, usize)> = cats.into_iter().collect();
        categories.sort_by_cached_key(|(name, _)| name.to_lowercase());
        Self {
            items,
            ready: true,
            total_bytes,
            packs,
            categories,
            by_stem,
            by_rel,
        }
    }

    /// `("Group / Kind", count)` sorted by name, so a group's kinds sit together.
    pub fn categories(&self) -> &[(String, usize)] {
        &self.categories
    }

    pub fn packs(&self) -> &[(String, usize)] {
        &self.packs
    }

    /// Indices matching the query/pack filter (query matches name or pack).
    pub fn search(&self, query: &str, pack: Option<&str>, limit: Option<usize>) -> Vec<usize> {
        self.search_in(query, pack, None, limit)
    }

    /// Like `search`, also limited to one category (`"Group / Kind"`) or a whole group (`"Group"`).
    pub fn search_in(&self, query: &str, pack: Option<&str>, category: Option<&str>, limit: Option<usize>) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        let mut out = Vec::new();
        for (i, t) in self.items.iter().enumerate() {
            if let Some(cat) = category {
                let whole = t.category == cat;
                let in_group = t.category.split(" / ").next() == Some(cat);
                if !whole && !in_group {
                    continue;
                }
            }
            if let Some(pack) = pack
                && t.pack != pack {
                    continue;
                }
            if !q.is_empty() && !t.name.to_lowercase().contains(&q) && !t.pack.to_lowercase().contains(&q) {
                continue;
            }
            out.push(i);
            if let Some(limit) = limit
                && out.len() >= limit {
                    break;
                }
        }
        out
    }

    /// Resolve a BFLIM reference such as `background_2d.bflim`.
    pub fn resolve(&self, name: &str) -> Option<&Texture> {
        let stem = std::path::Path::new(name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if let Some(i) = self.by_stem.get(&stem) {
            return self.items.get(*i);
        }
        if let Some((head, _)) = stem.rsplit_once('_')
            && let Some(i) = self.by_stem.get(head) {
                return self.items.get(*i);
            }
        None
    }

    /// Resolve a BFLIM reference inside a specific archive directory first (e.g. `arcs/ui/battle_3d/battle_3d`),
    /// falling back to global stem lookup only when the archive does not contain it.
    pub fn resolve_in_arc(&self, arc_rel: &str, name: &str) -> Option<&Texture> {
        let stem = std::path::Path::new(name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let arc = arc_rel.trim().trim_end_matches('/').to_lowercase();
        if !arc.is_empty() && !stem.is_empty() {
            let candidate = format!("{arc}/timg/{stem}.png");
            if let Some(i) = self.by_rel.get(&candidate) {
                return self.items.get(*i);
            }
            if let Some((head, _)) = stem.rsplit_once('_') {
                let candidate_head = format!("{arc}/timg/{head}.png");
                if let Some(i) = self.by_rel.get(&candidate_head) {
                    return self.items.get(*i);
                }
            }
        }
        self.resolve(name)
    }
}

/// Sorts a texture into "Group / Kind" from where it was extracted. The folder names are the
/// game's own (`2d_battle_enemies`, `arcs/ui/poker_3d`, ...); this turns them into something a
/// person looks for: Battle, World (2D), Interface, Minigames, Items, Cutscenes, Effects.
pub fn classify(rel: &str, pack: &str) -> String {
    let parts: Vec<&str> = rel.split('/').collect();
    let top = parts.first().copied().unwrap_or("");
    // arcs/ui/<pack>/... and ui/<pack>/... both name the UI pack in the same slot
    let ui_pack = match top {
        "arcs" => parts.get(2).copied().unwrap_or(pack),
        "ui" => parts.get(1).copied().unwrap_or(pack),
        _ => "",
    };
    let pair = |g: &str, k: &str| format!("{g} / {k}");
    match top {
        "2d_battle_backgrounds" => pair("Battle", "Backgrounds"),
        "2d_battle_common" => pair("Battle", "Common patterns"),
        "2d_battle_effects" => pair("Battle", "Spell and hit effects"),
        "2d_battle_enemies" => pair("Battle", "Monster pictures"),
        "2d_battle_enemy_anims" => pair("Battle", "Monster animation sheets"),
        "2d_maps" => pair("World (2D)", "Map images"),
        "2d_sprites" => pair("World (2D)", "Character and object sprites"),
        "2d_tilesets" => pair("World (2D)", "Tilesets"),
        "2d_weather" => pair("Effects", "Weather"),
        "2d_effects" | "2d_common" => pair("Effects", "Field effects"),
        "misc_bch" => pair("Cutscenes", "Cutscene stills"),
        "arcs" | "ui" => match ui_pack {
            "map" => pair("Interface", "Town and world maps"),
            "title" | "logo_3d" | "logo_2d" => pair("Interface", "Title and logos"),
            "battle_2d" | "battle_3d" => pair("Battle", "Battle screen"),
            "common_2d" | "common_2way" | "common_3d" | "compactcommon" => pair("Interface", "Common menus and icons"),
            "panel_3d" => pair("Interface", "Skill panels"),
            "equip_3d" | "record_3d" | "stpass_3d" | "stamp_3d" | "present_3d" | "memories_3d" | "memories_2d" => {
                pair("Interface", "Menus and records")
            }
            "credit" | "credit_3d" => pair("Interface", "Credits"),
            "tutorial" => pair("Interface", "Tutorials"),
            "story" => pair("Interface", "Story chapter art"),
            "location" => pair("Interface", "Location banners"),
            "item" => pair("Items", "Item icons"),
            "image_cs" => pair("Cutscenes", "Cutscene images"),
            "smith_3d" => pair("Minigames", "Forging"),
            "poker_3d" | "casino_slot_3d" | "roulette_3d" | "horseRace_3d" => pair("Minigames", "Casino"),
            "dive_dugeon_2way" | "dive_dugeon_btl_2way" | "dive" => pair("Minigames", "Dive dungeon"),
            "training" => pair("Minigames", "Training"),
            _ => pair("Interface", "Other screens"),
        },
        _ => pair("Other", "Uncategorised"),
    }
}

/// Pack a texture belongs to, from its path under the textures folder: the first folder below
/// the grouping folders (`arcs/ui/map/b001_101a_2d/...` -> `b001_101a_2d`,
/// `arcs/ui/battle_2d/...` -> `battle_2d`). Area names like `b001_101a_2d` are what the Maps
/// panel matches, so taking the top folder (`arcs`) left every map with no textures.
fn pack_of_rel(rel: &std::path::Path) -> Option<String> {
    let dirs: Vec<String> = rel
        .parent()?
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let skip = dirs
        .iter()
        .take(dirs.len().saturating_sub(1))
        .take_while(|d| matches!(d.to_lowercase().as_str(), "arcs" | "ui" | "map" | "maps" | "by_category"))
        .count();
    dirs.get(skip).cloned()
}

#[cfg(test)]
mod tests {
    use super::pack_of_rel;
    use std::path::Path;

    #[test]
    fn textures_sort_into_readable_categories() {
        use super::classify;
        assert_eq!(classify("2d_battle_enemies/enemy_l.png", "2d_battle_enemies"), "Battle / Monster pictures");
        assert_eq!(classify("arcs/ui/poker_3d/poker_3d/timg/a.png", "poker_3d"), "Minigames / Casino");
        assert_eq!(classify("ui/item/i_use_001.png", "item"), "Items / Item icons");
        assert_eq!(classify("arcs/ui/map/b001_101a_2d/x/timg/a.png", "b001_101a_2d"), "Interface / Town and world maps");
    }

    #[test]
    fn pack_is_the_folder_below_the_grouping_folders() {
        let p = |s: &str| pack_of_rel(Path::new(s)).unwrap_or_default();
        assert_eq!(p("arcs/ui/map/b001_101a_2d/b001_101a/timg/b001_101a.png"), "b001_101a_2d");
        assert_eq!(p("arcs/ui/battle_2d/battle_2d/timg/bg.png"), "battle_2d");
        assert_eq!(p("Shared_UI_Icons/icon.png"), "Shared_UI_Icons");
        assert_eq!(p("loose.png"), "");
    }

    /// Every exported map texture folder must end up attached to an area in the Maps panel.
    #[test]
    fn map_textures_attach_to_their_area() {
        let dirs = crate::utils::Dirs::detect();
        if !dirs.textures.join("arcs/ui/map").is_dir() {
            return; // no exported assets in this checkout
        }
        let mut index = super::TextureIndex::default();
        index.ensure(&dirs);
        let areas: std::collections::HashSet<String> =
            index.packs().iter().filter_map(|(p, _)| crate::data::areas::area_of(p)).collect();
        assert!(areas.contains("b001_101a"), "b001_101a has no texture pack");
        assert!(areas.len() > 100, "only {} areas have textures", areas.len());
    }

    #[test]
    fn resolve_in_arc_prefers_matching_archive_over_colliding_stem() {
        let dirs = crate::utils::Dirs::detect();
        if !dirs.textures.join("arcs/ui/battle_3d/battle_3d/timg/background_battle_left_3d.png").is_file() {
            return;
        }
        let mut index = super::TextureIndex::default();
        index.ensure(&dirs);
        let tex = index
            .resolve_in_arc("arcs/ui/battle_3d/battle_3d", "background_battle_left_3d.bflim")
            .expect("battle_3d texture");
        assert!(
            tex.rel.replace('\\', "/").starts_with("arcs/ui/battle_3d/battle_3d/timg/"),
            "expected battle_3d texture, got {}",
            tex.rel
        );
    }
}
