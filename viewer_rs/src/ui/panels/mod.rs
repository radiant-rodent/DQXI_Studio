//! One module per navigable section.

pub mod anim2d;
pub mod asset_chrome;
pub mod audio;
pub mod character_import;
pub mod code;
pub mod code_prepare;
pub mod npc_walk;
pub mod dialogue_names;
pub mod dialogues;
pub mod editor;
pub mod editor2d;
pub mod editor2d_map;
pub mod encounters_ui;
pub mod items;
pub mod items_costume;
pub mod items_info;
pub mod items_pick;
pub mod items_hero;
pub mod items_look;
mod items_outfit;
pub mod loot_ui;
pub mod monster_ai;
pub mod monster_import;
pub mod monsters;
pub mod quests;
pub mod recipes;
pub mod retail_events;
pub mod shop_lines;
pub mod shopkeeper;
pub mod shops;
pub mod skills;
pub mod skills_view;
pub mod titles;
pub mod talk_edit;
pub mod layout_canvas;
pub mod layouts;
pub mod level_kind;
pub mod maps;
pub mod model_anim;
pub mod models;
pub mod overview;
pub mod playtest;
pub mod playtest_tools;
pub mod script_links;
pub mod scripts;
pub mod service_talk;
pub mod search;
pub mod tables;
#[cfg(test)]
mod shared_table_tests;
pub mod textures;

use crate::app::Section;

#[derive(Default)]
pub struct Panels {
    pub overview: overview::OverviewPanel,
    pub search: search::SearchPanel,
    pub textures: textures::TexturesPanel,
    pub models: models::ModelsPanel,
    pub layouts: layouts::LayoutsPanel,
    pub scripts: scripts::ScriptsPanel,
    pub items: items::ItemsPanel,
    pub monsters: monsters::MonstersPanel,
    pub quests: quests::QuestsPanel,
    pub recipes: recipes::RecipesPanel,
    pub titles: titles::TitlesPanel,
    pub shops: shops::ShopsPanel,
    pub skills: skills::SkillsPanel,
    pub tables: tables::TablesPanel,
    pub audio: audio::AudioPanel,
    pub code: code::CodePanel,
    pub dialogues: dialogues::DialoguesPanel,
    pub maps: maps::MapsPanel,
    pub editor: editor::EditorPanel,
    pub playtest: playtest::PlaytestPanel,
}

impl Panels {
    pub fn new() -> Self {
        Self {
            scripts: scripts::ScriptsPanel::new(),
            ..Default::default()
        }
    }
}

impl Panels {
    /// F5: drop filters/caches for the visible section.
    pub fn refresh(&mut self, section: Section) {
        match section {
            Section::Search => self.search.reset(),
            Section::Textures => self.textures.reset(),
            Section::Models => self.models.reset(),
            Section::Layouts => self.layouts.reset(),
            Section::Scripts => self.scripts.reset(),
            Section::Items => self.items.reset(),
            Section::Monsters => self.monsters.reset(),
            Section::Quests => self.quests.reset(),
            Section::Recipes => self.recipes.reset(),
            Section::Titles => self.titles.reset(),
            Section::Shops => self.shops.reset(),
            Section::Skills => self.skills.reset(),
            Section::Tables => self.tables.reset(),
            Section::Audio => self.audio.reset(),
            Section::Code => self.code.reset(),
            Section::Dialogues => self.dialogues.reset(),
            Section::Maps => self.maps.reset(),
            Section::Editor => self.editor.reset(),
            Section::Playtest => self.playtest.reset(),
            Section::Overview => self.overview.reset(),
        }
    }
}
