//! UI layout index (`game_assets/layouts/**/*.bflyt.json` + `*.bflan.json`)
//! enriched with human-readable names, categories, part/animation links, and code references
//! from `layout_catalog.json` (with Rust fallbacks when the catalog is absent).

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{rel_string, walk_ext_sized};
use crate::utils::Dirs;

pub const GROUP_ORDER: [&str; 7] = [
    "Battle",
    "Menus & HUD",
    "Records & Story",
    "Title & Cinematics",
    "Minigames",
    "Tickington",
    "Maps",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LayoutCodeRef {
    pub func: String,
    #[serde(default)]
    pub summary: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LayoutInfo {
    pub pack_file: String,
    pub arc_member: String,
    pub width: f32,
    pub height: f32,
    pub pane_count: usize,
    pub used_by: Vec<String>,
    pub uses_parts: Vec<String>,
    pub animations: Vec<String>,
    pub target_layout: Option<String>,
    pub also_in: Vec<String>,
    pub code_refs: Vec<LayoutCodeRef>,
    pub sample_text: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Layout {
    pub pack: String,
    pub rel: String,
    pub arc_dir: String,
    pub group: String,
    /// `"Group / Subcategory"`
    pub category: String,
    pub display_name: String,
    /// Clean stem without `.bflyt.json` / `.bflan.json`
    pub stem: String,
    pub path: PathBuf,
    /// `"layout"` or `"anim"`
    pub kind: String,
    /// `"top"`, `"bottom"`, `"part"`, or `"anim"`
    pub screen: String,
    /// `"3d"`, `"2d"`, or `"shared"`
    pub mode: String,
    pub area: Option<String>,
    pub size: u64,
    pub info: LayoutInfo,
}

#[derive(Deserialize)]
struct CatalogDoc {
    entries: HashMap<String, CatalogEntry>,
}

#[derive(Deserialize)]
struct CatalogEntry {
    #[serde(default)]
    pack: String,
    #[serde(default)]
    arc_dir: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    stem: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    screen: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    area: Option<String>,
    #[serde(default)]
    pack_file: String,
    #[serde(default)]
    arc_member: String,
    #[serde(default)]
    width: f32,
    #[serde(default)]
    height: f32,
    #[serde(default)]
    pane_count: usize,
    #[serde(default)]
    used_by: Vec<String>,
    #[serde(default)]
    uses_parts: Vec<String>,
    #[serde(default)]
    animations: Vec<String>,
    #[serde(default)]
    target_layout: Option<String>,
    #[serde(default)]
    also_in: Vec<String>,
    #[serde(default)]
    code_refs: Vec<LayoutCodeRef>,
    #[serde(default)]
    sample_text: Vec<String>,
}

#[derive(Clone, Default)]
pub struct LayoutIndex {
    pub items: Vec<Layout>,
    pub ready: bool,
    groups: Vec<(String, usize)>,
    categories: Vec<(String, usize)>,
    by_rel: HashMap<String, usize>,
    by_stem: HashMap<String, Vec<usize>>,
    by_arc_stem: HashMap<(String, String), usize>,
}

fn group_rank(group: &str) -> usize {
    GROUP_ORDER.iter().position(|&g| g == group).unwrap_or(GROUP_ORDER.len())
}

fn classify_fallback(rel: &str, stem: &str) -> (String, String, String) {
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() >= 4 && parts[0] == "arcs" && parts[1] == "ui" {
        let ui_pack = parts[2];
        if ui_pack == "map" {
            let folder = parts[3];
            if stem.starts_with("icon_") {
                return (folder.into(), "Maps".into(), "Maps / Map Marker Icons".into());
            }
            if folder.starts_with("world_map") {
                return (folder.into(), "Maps".into(), "Maps / World Maps".into());
            }
            if folder.ends_with("_2d") {
                return (folder.into(), "Maps".into(), "Maps / Area Maps (2D)".into());
            }
            return (folder.into(), "Maps".into(), "Maps / Area Maps (3D)".into());
        }
        let (group, sub) = match ui_pack {
            "battle_3d" => ("Battle", "3D Battle"),
            "battle_2d" => ("Battle", "2D Battle"),
            "dive_dugeon_btl_2way" => ("Battle", "Tickington Battle"),
            "common_3d" => ("Menus & HUD", "3D Menus & HUD"),
            "common_2d" => ("Menus & HUD", "2D Menus & HUD"),
            "common_2way" => ("Menus & HUD", "Shared (2D & 3D)"),
            "compactcommon" => ("Menus & HUD", "Compact & Tutorials"),
            "equip_3d" => ("Menus & HUD", "Equipment"),
            "panel_3d" => ("Menus & HUD", "Skill Panels"),
            "record_3d" => ("Records & Story", "Battle Records"),
            "stamp_3d" => ("Records & Story", "Mini Medal Album"),
            "memories_3d" => ("Records & Story", "Memories (3D)"),
            "memories_2d" => ("Records & Story", "Memories (2D)"),
            "present_3d" => ("Records & Story", "Gifts & DLC"),
            "title" => ("Title & Cinematics", "Title & Save/Load"),
            "logo_3d" | "logo_2d" => ("Title & Cinematics", "Logos (3D & 2D)"),
            "cutscene_3d" => ("Title & Cinematics", "Cutscenes"),
            "credit_3d" => ("Title & Cinematics", "Credits"),
            "smith_3d" => ("Minigames", "Fun-Size Forge"),
            "casino_slot_3d" => ("Minigames", "Casino Slots"),
            "poker_3d" => ("Minigames", "Casino Poker"),
            "roulette_3d" => ("Minigames", "Casino Roulette"),
            "horseRace_3d" => ("Minigames", "Horse Racing"),
            "dive_dugeon_2way" => ("Tickington", "Altar & Echoes"),
            "stpass_3d" => ("Tickington", "StreetPass & Tockles"),
            _ => ("Menus & HUD", ui_pack),
        };
        return (ui_pack.into(), group.into(), format!("{group} / {sub}"));
    }
    let pack = parts.first().copied().unwrap_or("other").to_string();
    (pack, "Menus & HUD".into(), "Menus & HUD / Other".into())
}

fn clean_stem(file_name: &str) -> String {
    file_name
        .strip_suffix(".bflyt.json")
        .or_else(|| file_name.strip_suffix(".layout.json"))
        .or_else(|| file_name.strip_suffix(".bflan.json"))
        .or_else(|| file_name.strip_suffix(".anim.json"))
        .unwrap_or(file_name)
        .to_string()
}

impl LayoutIndex {
    pub fn ensure(&mut self, dirs: &Dirs) {
        if self.ready {
            return;
        }
        let mut catalog: HashMap<String, CatalogEntry> = std::fs::read_to_string(dirs.layouts.join("layout_catalog.json"))
            .ok()
            .and_then(|txt| serde_json::from_str::<CatalogDoc>(&txt).ok())
            .map(|doc| doc.entries)
            .unwrap_or_default();

        let mut items = Vec::new();
        for (path, size) in walk_ext_sized(&dirs.layouts, &["json"]) {
            let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if file_name == "layout_catalog.json" {
                continue;
            }
            let kind = if file_name.ends_with(".bflan.json") || file_name.ends_with(".anim.json") {
                "anim"
            } else if file_name.ends_with(".bflyt.json") || file_name.ends_with(".layout.json") {
                "layout"
            } else {
                continue;
            };
            let rel = rel_string(&path, &dirs.layouts);
            let stem = clean_stem(&file_name);
            let arc_dir = path
                .parent()
                .and_then(|p| p.parent())
                .map(|p| rel_string(p, &dirs.layouts))
                .unwrap_or_default();

            let layout = if let Some(cat) = catalog.remove(&rel) {
                Layout {
                    pack: cat.pack,
                    rel: rel.clone(),
                    arc_dir: if cat.arc_dir.is_empty() { arc_dir } else { cat.arc_dir },
                    group: cat.group,
                    category: cat.category,
                    display_name: if cat.display_name.is_empty() { stem.clone() } else { cat.display_name },
                    stem: if cat.stem.is_empty() { stem } else { cat.stem },
                    size,
                    kind: if cat.kind.is_empty() { kind.into() } else { cat.kind },
                    screen: if cat.screen.is_empty() { "part".into() } else { cat.screen },
                    mode: if cat.mode.is_empty() { "shared".into() } else { cat.mode },
                    area: cat.area,
                    path,
                    info: LayoutInfo {
                        pack_file: cat.pack_file,
                        arc_member: cat.arc_member,
                        width: if cat.width > 0.0 { cat.width } else { 400.0 },
                        height: if cat.height > 0.0 { cat.height } else { 240.0 },
                        pane_count: cat.pane_count,
                        used_by: cat.used_by,
                        uses_parts: cat.uses_parts,
                        animations: cat.animations,
                        target_layout: cat.target_layout,
                        also_in: cat.also_in,
                        code_refs: cat.code_refs,
                        sample_text: cat.sample_text,
                    },
                }
            } else {
                let (pack, group, category) = classify_fallback(&rel, &stem);
                let mode = if stem.contains("_2d") || pack.ends_with("_2d") {
                    "2d"
                } else if stem.contains("_3d") || pack.ends_with("_3d") {
                    "3d"
                } else {
                    "shared"
                };
                let screen = if kind == "anim" {
                    "anim"
                } else if stem.contains("_up") {
                    "top"
                } else if stem.contains("_lw") {
                    "bottom"
                } else {
                    "part"
                };
                Layout {
                    pack,
                    rel: rel.clone(),
                    arc_dir,
                    group,
                    category,
                    display_name: stem.replace('_', " "),
                    stem,
                    size,
                    kind: kind.into(),
                    screen: screen.into(),
                    mode: mode.into(),
                    area: None,
                    path,
                    info: LayoutInfo::default(),
                }
            };
            items.push(layout);
        }

        items.sort_by(|a, b| {
            group_rank(&a.group)
                .cmp(&group_rank(&b.group))
                .then(a.category.cmp(&b.category))
                .then(b.kind.cmp(&a.kind)) // "layout" before "anim"
                .then(a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
                .then(a.rel.cmp(&b.rel))
        });
        *self = Self::from_items(items);
    }

    pub fn from_items(items: Vec<Layout>) -> Self {
        let mut group_counts: HashMap<String, usize> = HashMap::new();
        let mut cat_counts: HashMap<String, usize> = HashMap::new();
        let mut by_rel: HashMap<String, usize> = HashMap::with_capacity(items.len());
        let mut by_stem: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_arc_stem: HashMap<(String, String), usize> = HashMap::new();

        for (i, l) in items.iter().enumerate() {
            *group_counts.entry(l.group.clone()).or_insert(0) += 1;
            *cat_counts.entry(l.category.clone()).or_insert(0) += 1;
            by_rel.insert(l.rel.to_lowercase(), i);
            if l.kind == "layout" {
                by_stem.entry(l.stem.to_lowercase()).or_default().push(i);
                by_arc_stem.insert((l.arc_dir.to_lowercase(), l.stem.to_lowercase()), i);
            }
        }

        let mut groups: Vec<(String, usize)> = group_counts.into_iter().collect();
        groups.sort_by(|a, b| group_rank(&a.0).cmp(&group_rank(&b.0)).then(a.0.cmp(&b.0)));

        let mut categories: Vec<(String, usize)> = cat_counts.into_iter().collect();
        categories.sort_by(|a, b| {
            let ga = a.0.split(" / ").next().unwrap_or("");
            let gb = b.0.split(" / ").next().unwrap_or("");
            group_rank(ga).cmp(&group_rank(gb)).then(a.0.cmp(&b.0))
        });

        Self {
            items,
            ready: true,
            groups,
            categories,
            by_rel,
            by_stem,
            by_arc_stem,
        }
    }

    pub fn groups(&self) -> &[(String, usize)] {
        &self.groups
    }

    pub fn categories(&self) -> &[(String, usize)] {
        &self.categories
    }

    pub fn index_of_rel(&self, rel: &str) -> Option<usize> {
        self.by_rel.get(&rel.replace('\\', "/").to_lowercase()).copied()
    }

    /// Resolves a `prt1` layout reference from `from_arc_dir`, checking the same archive first,
    /// then `common_3d`/`common_2d`/`common_2way`, then any matching layout stem.
    pub fn find_part(&self, from_arc_dir: &str, part_name: &str) -> Option<usize> {
        let stem = part_name.trim().to_lowercase();
        if stem.is_empty() {
            return None;
        }
        let arc_low = from_arc_dir.trim_end_matches('/').to_lowercase();
        if let Some(&idx) = self.by_arc_stem.get(&(arc_low.clone(), stem.clone())) {
            return Some(idx);
        }
        let fallbacks: [&str; 3] = if arc_low.contains("_2d") {
            [
                "arcs/ui/common_2d/common_2d",
                "arcs/ui/common_2way/common_2way",
                "arcs/ui/common_3d/common_3d",
            ]
        } else {
            [
                "arcs/ui/common_3d/common_3d",
                "arcs/ui/common_2way/common_2way",
                "arcs/ui/common_2d/common_2d",
            ]
        };
        for fb in fallbacks {
            if let Some(&idx) = self.by_arc_stem.get(&(fb.to_string(), stem.clone())) {
                return Some(idx);
            }
        }
        self.by_stem.get(&stem).and_then(|v| v.first().copied())
    }

    pub fn search_filtered(
        &self,
        query: &str,
        group: Option<&str>,
        category: Option<&str>,
        kind: Option<&str>,
        mode: Option<&str>,
        screens_only: bool,
    ) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                group.map(|g| l.group == g).unwrap_or(true)
                    && category.map(|c| l.category == c).unwrap_or(true)
                    && kind.map(|k| l.kind == k).unwrap_or(true)
                    && mode.map(|m| l.mode == m).unwrap_or(true)
                    && (!screens_only || l.screen == "top" || l.screen == "bottom")
                    && (q.is_empty()
                        || l.display_name.to_lowercase().contains(&q)
                        || l.stem.to_lowercase().contains(&q)
                        || l.pack.to_lowercase().contains(&q)
                        || l.category.to_lowercase().contains(&q)
                        || l.area.as_ref().is_some_and(|a| a.to_lowercase().contains(&q))
                        || l.info.sample_text.iter().any(|t| t.to_lowercase().contains(&q))
                        || l.info.code_refs.iter().any(|r| r.func.to_lowercase().contains(&q)))
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn search(&self, query: &str, pack: Option<&str>, kind: Option<&str>) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                pack.map(|p| l.pack == p).unwrap_or(true)
                    && kind.map(|k| l.kind == k).unwrap_or(true)
                    && (q.is_empty()
                        || l.display_name.to_lowercase().contains(&q)
                        || l.stem.to_lowercase().contains(&q)
                        || l.pack.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_index_loads_categories_names_and_cross_archive_parts() {
        let dirs = Dirs::detect();
        if !dirs.layouts.join("layout_catalog.json").is_file() {
            return;
        }
        let mut index = LayoutIndex::default();
        index.ensure(&dirs);
        assert!(index.items.len() > 7000);
        assert!(index.groups().len() >= 7);
        assert!(index.items.iter().all(|l| !l.category.is_empty() && !l.display_name.is_empty()));
        assert!(index.items.iter().all(|l| l.pack != "arcs"));

        // Cross-archive part resolution from compactcommon -> common_2d
        let sakusen = index
            .index_of_rel("arcs/ui/compactcommon/compactcommon/blyt/common_2d_up_sakusen.bflyt.json")
            .expect("compactcommon layout");
        let arc_dir = &index.items[sakusen].arc_dir;
        let part_idx = index.find_part(arc_dir, "win_sakusen_main_2d").expect("cross-archive part");
        assert!(index.items[part_idx].arc_dir.contains("common_2d"));
    }
}
