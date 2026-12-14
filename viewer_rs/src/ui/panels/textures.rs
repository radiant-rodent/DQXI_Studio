//! Texture library browser with framed thumbnail cards, category chip filters,
//! zoomable backdrop-aware preview, and BFLIM export/replace workflow.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::ui::panels::asset_chrome;
use crate::ui::{ImageBg, ImagePaneState};
use crate::utils::{human_count, human_size};

const LIST_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("texture_filters", "Textures", crate::ui::icons::Icon::Tree);
const SIDE_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::right("texture_preview", "Preview", crate::ui::icons::Icon::Eye);

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Name,
    Size,
    Pixels,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SourceFilter {
    #[default]
    All,
    Bflim,
    Raw,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum RightTab {
    #[default]
    Inspector,
    Replace,
}

const GROUP_ORDER: &[&str] = &[
    "Interface",
    "Battle",
    "World (2D)",
    "Items",
    "Minigames",
    "Cutscenes",
    "Effects",
    "Other",
];

fn group_color(group: &str) -> Color32 {
    match group {
        "Interface" => Color32::from_rgb(108, 178, 245),
        "Battle" => Color32::from_rgb(232, 106, 91),
        "World (2D)" => Color32::from_rgb(94, 201, 138),
        "Items" => Color32::from_rgb(232, 184, 75),
        "Minigames" => Color32::from_rgb(196, 134, 240),
        "Cutscenes" => Color32::from_rgb(238, 152, 92),
        "Effects" => Color32::from_rgb(95, 208, 214),
        _ => theme::TEXT_DIM,
    }
}

fn flags_hint(flags: i64) -> &'static str {
    match flags {
        0 => "0 (normal)",
        4 => "4 (ROTATE_90)",
        8 => "8 (TRANSPOSE)",
        _ => "custom orientation",
    }
}

pub struct TexturesPanel {
    pub query: String,
    pub pack: Option<String>,
    /// "Group / Kind" or just "Group" (see `data::textures::classify`).
    pub category: Option<String>,
    sort: SortKey,
    sort_desc: bool,
    source_filter: SourceFilter,
    pub thumb_size: f32,
    bg: ImageBg,
    list: Vec<usize>,
    pub selected: Option<usize>,
    dirty: bool,
    request: Option<(String, Option<String>)>,
    pending_select_query: Option<String>,
    scroll_to_selected: bool,
    right_tab: RightTab,
    pane: ImagePaneState,
    /// Export/Replace workflow state (PNG -> BFLIM -> SARC -> PACK).
    tools: crate::ui::asset_jobs::AssetTools,
    /// Decoded preview of the *encoded* BFLIM (what the 3DS will show).
    preview: Option<egui::TextureHandle>,
    preview_tag: String,
}

impl Default for TexturesPanel {
    fn default() -> Self {
        Self {
            query: String::new(),
            pack: None,
            category: None,
            sort: SortKey::Name,
            sort_desc: false,
            source_filter: SourceFilter::All,
            thumb_size: 148.0,
            bg: ImageBg::Checker,
            list: Vec::new(),
            selected: None,
            dirty: true,
            request: None,
            pending_select_query: None,
            scroll_to_selected: false,
            right_tab: RightTab::Inspector,
            pane: ImagePaneState::default(),
            tools: Default::default(),
            preview: None,
            preview_tag: String::new(),
        }
    }
}

impl TexturesPanel {
    pub fn request(&mut self, query: &str, pack: Option<&str>) {
        self.request = Some((query.to_string(), pack.map(|p| p.to_string())));
        self.dirty = true;
    }

    pub fn reset(&mut self) {
        self.query.clear();
        self.pack = None;
        self.category = None;
        self.source_filter = SourceFilter::All;
        self.sort = SortKey::Name;
        self.sort_desc = false;
        self.dirty = true;
    }
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    if !app.data().is_some_and(|d| d.textures.ready) {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Indexing textures…"));
        });
        return;
    }

    if let Some((query, pack)) = app.panels.textures.request.take() {
        app.panels.textures.query = query.clone();
        app.panels.textures.pack = pack.clone();
        app.panels.textures.category = None;
        app.panels.textures.source_filter = SourceFilter::All;
        if !query.trim().is_empty() || pack.is_some() {
            app.panels.textures.pending_select_query = Some(query);
        }
        app.panels.textures.dirty = true;
    }

    if app.panels.textures.dirty
        && let Some(data) = app.data.as_deref() {
            let panel = &mut app.panels.textures;
            let mut list = data.textures.search_in(
                &panel.query,
                panel.pack.as_deref(),
                panel.category.as_deref(),
                None,
            );
            match panel.source_filter {
                SourceFilter::All => {}
                SourceFilter::Bflim => {
                    list.retain(|&i| data.textures.items[i].bflim_size.is_some());
                }
                SourceFilter::Raw => {
                    list.retain(|&i| data.textures.items[i].bflim_size.is_none());
                }
            }
            let desc = panel.sort_desc;
            list.sort_by(|a, b| {
                let ta = &data.textures.items[*a];
                let tb = &data.textures.items[*b];
                let ord = match panel.sort {
                    SortKey::Name => ta.name.to_lowercase().cmp(&tb.name.to_lowercase()),
                    SortKey::Size => ta.size.cmp(&tb.size),
                    SortKey::Pixels => {
                        let pa = ta.width.unwrap_or(0) as u64 * ta.height.unwrap_or(0) as u64;
                        let pb = tb.width.unwrap_or(0) as u64 * tb.height.unwrap_or(0) as u64;
                        pa.cmp(&pb)
                    }
                };
                if desc { ord.reverse() } else { ord }
            });
            panel.list = list;
            panel.dirty = false;

            if let Some(req_q) = panel.pending_select_query.take() {
                let q_low = req_q.trim().to_lowercase();
                let picked = if !q_low.is_empty() {
                    panel
                        .list
                        .iter()
                        .copied()
                        .find(|&i| data.textures.items[i].name.eq_ignore_ascii_case(&q_low))
                        .or_else(|| panel.list.first().copied())
                } else {
                    panel.list.first().copied()
                };
                if let Some(idx) = picked {
                    panel.selected = Some(idx);
                    panel.pane.fit = true;
                    panel.pane.offset = Vec2::ZERO;
                    panel.preview = None;
                    panel.scroll_to_selected = true;
                }
            } else if panel.selected.is_none() && !panel.list.is_empty() {
                panel.selected = Some(panel.list[0]);
                panel.pane.fit = true;
                panel.pane.offset = Vec2::ZERO;
            }
        }

    // Poll background export/replace unconditionally so previews update across tabs.
    {
        let root = app.dirs.root.clone();
        let selected_rel = app
            .panels
            .textures
            .selected
            .and_then(|i| app.data.as_deref().and_then(|d| d.textures.items.get(i)))
            .map(|t| t.rel.replace('\\', "/"));
        let panel = &mut app.panels.textures;
        if panel.tools.job.poll() {
            panel.tools.message = panel.tools.job.message.clone();
            panel.tools.error = panel.tools.job.error.clone();
            if let Some(path) = panel.tools.preview_path(&root) {
                let tag = format!("texture::{}::{}", selected_rel.as_deref().unwrap_or(""), path.display());
                panel.preview_tag = tag.clone();
                let version = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(1);
                panel.preview = crate::ui::asset_jobs::load_preview(ui.ctx(), &path, version, &tag);
            }
            app.status = match panel.tools.error.clone() {
                Some(error) => format!("replace failed: {error}"),
                None => panel.tools.message.clone(),
            };
        }
    }

    let panel = egui::Panel::left("texture_filters")
        .resizable(true)
        .default_size(276.0)
        .size_range(220.0..=380.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)));
    LIST_DOCK.show(ui, panel, |ui| show_left_dock(app, ui));

    let panel = egui::Panel::right("texture_preview")
        .resizable(true)
        .default_size(390.0)
        .size_range(280.0..=720.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)));
    SIDE_DOCK.show(ui, panel, |ui| show_right_dock(app, ui));

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG))
        .show(ui, |ui| show_center(app, ui));
}

fn show_left_dock(app: &mut ViewerApp, ui: &mut egui::Ui) {
    LIST_DOCK.header(ui, |_| {});
    let Some(data) = app.data.as_deref() else { return };
    let p = &mut app.panels.textures;

    if asset_chrome::search_bar(ui, &mut p.query, "Search name, pack…") {
        p.dirty = true;
    }
    ui.add_space(4.0);

    ui.horizontal(|ui| {
        if let Some(c) = icons::segmented(
            ui,
            &[
                ("All", p.source_filter == SourceFilter::All, true, "All extracted textures"),
                ("BFLIM", p.source_filter == SourceFilter::Bflim, true, "3DS BFLIM textures with format metadata"),
                ("2D", p.source_filter == SourceFilter::Raw, true, "2D sprites / tilesets / raw PNGs"),
            ],
        ) {
            p.source_filter = match c {
                1 => SourceFilter::Bflim,
                2 => SourceFilter::Raw,
                _ => SourceFilter::All,
            };
            p.dirty = true;
        }

        let has_filters = !p.query.is_empty()
            || p.category.is_some()
            || p.pack.is_some()
            || p.source_filter != SourceFilter::All;
        if has_filters && ui.link("Reset").clicked() {
            p.reset();
        }
    });

    if let Some(pack) = p.pack.clone() {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(theme::faint_label("Pack:"));
            asset_chrome::pill_badge(ui, &crate::utils::elide(&pack, 22), theme::INFO);
            if crate::ui::icons::small_icon_button(ui, crate::ui::icons::Icon::Close, true, "Clear pack filter").clicked() {
                p.pack = None;
                p.dirty = true;
            }
        });
    }

    ui.add_space(6.0);

    // Compute group totals and ordered group names
    let cats = data.textures.categories();
    let mut group_totals: Vec<(String, usize)> = Vec::new();
    for g in GROUP_ORDER {
        let sum: usize = cats
            .iter()
            .filter(|(n, _)| n.split(" / ").next() == Some(*g))
            .map(|(_, c)| *c)
            .sum();
        if sum > 0 {
            group_totals.push(((*g).to_string(), sum));
        }
    }
    for (n, c) in cats {
        let grp = n.split(" / ").next().unwrap_or(n);
        if !group_totals.iter().any(|(g, _)| g == grp) {
            group_totals.push((grp.to_string(), *c));
        }
    }

    let total_all = data.textures.items.len();
    let active_group: Option<String> = p
        .category
        .as_deref()
        .map(|c| c.split(" / ").next().unwrap_or(c).to_string());
    let has_subcat = p.category.as_deref().is_some_and(|c| c.contains(" / "));

    asset_chrome::category_card_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Categories").size(11.5).strong().color(theme::TEXT_DIM));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if has_subcat && ui.link("All subcategories").clicked() {
                    p.category = active_group.clone();
                    p.dirty = true;
                }
            });
        });
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            if asset_chrome::category_chip(
                ui,
                &format!("All ({})", human_count(total_all)),
                theme::ACCENT,
                p.category.is_none(),
            )
            .clicked()
            {
                p.category = None;
                p.dirty = true;
            }
            for (group, count) in &group_totals {
                let active = active_group.as_deref() == Some(group.as_str());
                if asset_chrome::category_chip(
                    ui,
                    &format!("{group} ({})", human_count(*count)),
                    group_color(group),
                    active,
                )
                .clicked()
                {
                    if active && !has_subcat {
                        p.category = None;
                    } else {
                        p.category = Some(group.clone());
                    }
                    p.dirty = true;
                }
            }
        });

        if let Some(grp) = &active_group {
            let prefix = format!("{grp} / ");
            let subcats: Vec<(&str, &str, usize)> = cats
                .iter()
                .filter_map(|(cat, count)| {
                    cat.strip_prefix(&prefix).map(|short| (cat.as_str(), short, *count))
                })
                .collect();
            if subcats.len() > 1 {
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 3.0);
                    let gcol = group_color(grp);
                    for (full_cat, short, count) in subcats {
                        let active = p.category.as_deref() == Some(full_cat);
                        if asset_chrome::category_chip(
                            ui,
                            &format!("{short} ({})", human_count(count)),
                            gcol,
                            active,
                        )
                        .clicked()
                        {
                            p.category = if active {
                                Some(grp.clone())
                            } else {
                                Some(full_cat.to_string())
                            };
                            p.dirty = true;
                        }
                    }
                });
            }
        }
    });

    ui.add_space(8.0);
    let total_bytes = data.textures.total_bytes;
    let shown_bytes: u64 = p.list.iter().map(|&i| data.textures.items[i].size).sum();

    asset_chrome::category_card_frame().show(ui, |ui| {
        ui.label(egui::RichText::new("Library Stats").size(11.5).strong().color(theme::TEXT_DIM));
        ui.add_space(3.0);
        asset_chrome::kv_grid(
            ui,
            "tex_left_stats",
            &[
                ("showing", format!("{} / {}", human_count(p.list.len()), human_count(total_all))),
                ("shown size", human_size(shown_bytes)),
                ("library", human_size(total_bytes)),
                ("cached", format!("{} decoded", human_count(app.thumbs.ready))),
                ("pending", format!("{} queued", human_count(app.thumbs.queued))),
            ],
        );
        if let Some(err) = app.thumbs.failures.values().next() {
            ui.add_space(3.0);
            ui.colored_label(
                theme::WARN,
                format!("Thumb error: {}", crate::utils::elide(err, 60)),
            );
        }
    });

    if app.thumbs.is_pending() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }

    ui.add_space(6.0);
    ui.label(theme::faint_label(
        "Thumbnails decode on worker threads and persist to cache. Arrow keys or PageUp/Down navigate the grid.",
    ));
}

fn show_right_dock(app: &mut ViewerApp, ui: &mut egui::Ui) {
    SIDE_DOCK.header(ui, |_| {});
    let texture = app
        .panels
        .textures
        .selected
        .and_then(|i| app.data.as_deref().and_then(|d| d.textures.items.get(i)))
        .cloned();
    let Some(tex) = texture else {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Select a texture card in the grid to inspect or replace it."));
        });
        return;
    };

    let grp = tex.category.split(" / ").next().unwrap_or("Other");
    let gcol = group_color(grp);

    // Header summary
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(tile_title(&tex)).size(14.0).strong().color(theme::TEXT));
        asset_chrome::pill_badge(ui, &tex.category, gcol);
        if tex.format != "-" {
            asset_chrome::pill_badge(ui, &tex.format, theme::INFO);
        }
    });
    ui.label(egui::RichText::new(&tex.rel).monospace().size(10.5).color(theme::TEXT_FAINT));
    ui.add_space(6.0);

    // Pinned Preview Well
    let preview_h = (ui.available_height() * 0.36).clamp(150.0, 310.0);
    egui::Frame::new()
        .fill(theme::BG_INPUT)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(5.0)
        .show(ui, |ui| {
            ui.allocate_ui(Vec2::new(ui.available_width(), preview_h), |ui| {
                let handle = app.thumbs.get(ui.ctx(), &app.pool, &tex.path);
                match handle {
                    Some(handle) => {
                        crate::ui::image_pane_bg(
                            ui,
                            &handle,
                            &mut app.panels.textures.pane,
                            app.panels.textures.bg,
                        );
                    }
                    None => {
                        ui.centered_and_justified(|ui| {
                            ui.label(theme::dim_label("Decoding texture…"));
                        });
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
                    }
                }
            });
        });

    ui.add_space(4.0);

    // Compact preview controls bar
    ui.horizontal(|ui| {
        let zoom_pct = (app.panels.textures.pane.zoom * 100.0).round() as i32;
        ui.label(egui::RichText::new(format!("{zoom_pct}%")).monospace().size(11.0).color(theme::TEXT_DIM));
        if icons::icon_button(ui, Icon::Focus, app.panels.textures.pane.fit, true, "Fit preview [F]").clicked() {
            app.panels.textures.pane.fit = true;
            app.panels.textures.pane.offset = Vec2::ZERO;
        }
        if ui
            .add(egui::Button::new(egui::RichText::new("100%").size(11.0)).min_size(Vec2::new(38.0, 22.0)))
            .on_hover_text("Reset preview zoom to 1:1")
            .clicked()
        {
            app.panels.textures.pane.fit = false;
            app.panels.textures.pane.zoom = 1.0;
            app.panels.textures.pane.offset = Vec2::ZERO;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::icon_button(ui, Icon::Copy, false, true, "Copy full file path").clicked() {
                ui.ctx().copy_text(tex.path.to_string_lossy().into_owned());
                app.status = "copied texture path".into();
            }
            if icons::icon_button(ui, Icon::External, false, true, "Open PNG with default app").clicked() {
                let _ = std::process::Command::new("cmd")
                    .args(["/C", "start", ""])
                    .arg(&tex.path)
                    .spawn();
            }
        });
    });

    ui.add_space(6.0);

    let replace_busy = app.panels.textures.tools.job.running;
    let has_preview = app.panels.textures.preview.is_some();
    let replace_lbl = if replace_busy {
        "Replace (running…)"
    } else if has_preview {
        "Replace & Export *"
    } else {
        "Replace & Export"
    };
    if let Some(c) = icons::segmented(
        ui,
        &[
            ("Inspector", app.panels.textures.right_tab == RightTab::Inspector, true, "Texture properties & cross-links"),
            (replace_lbl, app.panels.textures.right_tab == RightTab::Replace, true, "Export, edit externally, preview & save BFLIM to mod"),
        ],
    ) {
        app.panels.textures.right_tab = if c == 0 { RightTab::Inspector } else { RightTab::Replace };
    }

    ui.add_space(6.0);

    let mut jump_layout: Option<String> = None;
    let root = app.dirs.root.clone();
    let asset = tex.rel.replace('\\', "/");

    egui::ScrollArea::vertical()
        .id_salt("tex_right_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| match app.panels.textures.right_tab {
            RightTab::Inspector => {
                egui::CollapsingHeader::new(egui::RichText::new("Overview").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        asset_chrome::kv_grid(
                            ui,
                            "tex_overview_kv",
                            &[
                                ("category", tex.category.clone()),
                                ("pack", tex.pack.clone()),
                                ("resolution", tex.dims()),
                                ("format", tex.format.clone()),
                                ("file size", human_size(tex.size)),
                                ("rel path", tex.rel.clone()),
                            ],
                        );
                    });

                egui::CollapsingHeader::new(egui::RichText::new("BFLIM Metadata").strong())
                    .default_open(tex.bflim_size.is_some())
                    .show(ui, |ui| {
                        asset_chrome::kv_grid(
                            ui,
                            "tex_bflim_kv",
                            &[
                                ("bflim size", tex.bflim_size.map(human_size).unwrap_or_else(|| "-".into())),
                                ("alignment", tex.alignment.map(|v| v.to_string()).unwrap_or_else(|| "-".into())),
                                ("flags", tex.flags.map(flags_hint).map(str::to_string).unwrap_or_else(|| "-".into())),
                            ],
                        );
                    });

                egui::CollapsingHeader::new(egui::RichText::new("Quick Actions").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        if crate::ui::external_editor::row(ui, &root, "image", "image editor") {
                            let copy = prepare_working_copy(&root, &tex);
                            app.panels.textures.tools.import_path = copy.display().to_string();
                            app.panels.textures.right_tab = RightTab::Replace;
                            app.status = match crate::ui::external_editor::launch(&root, "image", &copy) {
                                Ok(()) => "opened working copy in editor - save, then press Replace".into(),
                                Err(e) => e,
                            };
                        }
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if app.panels.textures.pack.as_deref() != Some(tex.pack.as_str())
                                && !tex.pack.is_empty()
                                && crate::ui::widgets::btn(ui, &format!("Filter pack: {}", crate::utils::elide(&tex.pack, 18)))
                                    .clicked()
                            {
                                app.panels.textures.pack = Some(tex.pack.clone());
                                app.panels.textures.dirty = true;
                            }
                            if (tex.rel.starts_with("arcs/ui/") || tex.rel.starts_with("ui/"))
                                && !tex.pack.is_empty()
                                && crate::ui::widgets::btn(ui, "Find in Layouts ->")
                                    .on_hover_text("Search for layouts belonging to this UI pack")
                                    .clicked()
                            {
                                jump_layout = Some(tex.pack.clone());
                            }
                        });
                    });
            }
            RightTab::Replace => {
                let panel = &mut app.panels.textures;
                if crate::ui::external_editor::row(ui, &root, "image", "image editor") {
                    let copy = prepare_working_copy(&root, &tex);
                    panel.tools.import_path = copy.display().to_string();
                    app.status = match crate::ui::external_editor::launch(&root, "image", &copy) {
                        Ok(()) => "opened working copy in editor - save, then press Replace".into(),
                        Err(e) => e,
                    };
                }
                ui.add_space(6.0);
                asset_chrome::category_card_frame().show(ui, |ui| {
                    ui.label(theme::faint_label(
                        "Edit the working copy above in your image editor (keep dimensions unchanged), save, then \
                         re-encode. Respects original BFLIM format, flags, alignment, power-of-two rules & 3DS VRAM limits.",
                    ));
                });
                ui.add_space(6.0);
                ui.label(theme::faint_label("Your edited picture"));
                crate::ui::file_pick::path_field(ui, "texture_import", &mut panel.tools.import_path, "the edited PNG", "Choose the edited picture", crate::ui::file_pick::Pick::File(crate::ui::file_pick::PNG), f32::INFINITY);
                ui.add_space(4.0);
                ui.checkbox(&mut panel.tools.resize, "Scale a differently sized PNG")
                    .on_hover_text("Off by default. On = LANCZOS resize to the original dimensions.");
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if crate::ui::widgets::btn(ui, "Export…")
                        .on_hover_text("Copy PNG + meta.json to build/exports")
                        .clicked()
                    {
                        panel.tools.start_export(&root, "texture", &asset);
                    }
                    if crate::ui::widgets::btn(ui, "Replace + preview")
                        .on_hover_text("Re-encode to BFLIM and decode back to inspect 3DS compression")
                        .clicked()
                    {
                        panel.tools.start_replace(&root, "texture", &asset, Vec::new(), false);
                    }
                    let busy = panel.tools.job.running;
                    if asset_chrome::accent_button(
                        ui,
                        "Replace + save to mod",
                        !busy,
                        "Encode BFLIM, patch SARC/PACK and stage into mod/romfs",
                    )
                    .clicked()
                    {
                        panel.tools.start_replace(&root, "texture", &asset, Vec::new(), true);
                    }
                });
                ui.add_space(6.0);
                let _ = panel.tools.show_status(ui, &root);

                if let Some(handle) = &panel.preview {
                    ui.add_space(8.0);
                    asset_chrome::category_card_frame().show(ui, |ui| {
                        ui.label(egui::RichText::new("Decoded BFLIM Preview").size(12.0).strong().color(theme::TEXT));
                        ui.label(theme::faint_label("Round-tripped from the encoded BFLIM the 3DS will read."));
                        ui.add_space(4.0);
                        let size = handle.size_vec2();
                        let max_w = ui.available_width().max(64.0);
                        let scale = (max_w / size.x.max(1.0)).min(240.0 / size.y.max(1.0)).min(4.0);
                        let img_size = size * scale;
                        let (r, _) = ui.allocate_exact_size(img_size, egui::Sense::hover());
                        if matches!(panel.bg, ImageBg::Checker) {
                            asset_chrome::paint_checkerboard(ui.painter(), r, 10.0);
                        } else {
                            let bg_col = match panel.bg {
                                ImageBg::Black => Color32::from_rgb(11, 13, 18),
                                ImageBg::Slate => Color32::from_rgb(32, 37, 48),
                                ImageBg::Checker => theme::BG_INPUT,
                            };
                            ui.painter().rect_filled(r, 0.0, bg_col);
                        }
                        ui.painter().image(
                            handle.id(),
                            r,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
                    });
                }
            }
        });

    if let Some(pack) = jump_layout {
        app.open_layout(&pack);
    }
}

fn prepare_working_copy(root: &std::path::Path, tex: &crate::data::textures::Texture) -> std::path::PathBuf {
    let dir = root.join("build").join("edits");
    let _ = std::fs::create_dir_all(&dir);
    let copy = dir.join(format!("{}__{}.png", tex.pack, tex.name));
    if !copy.exists() {
        let _ = std::fs::copy(&tex.path, &copy);
    }
    copy
}

fn show_center(app: &mut ViewerApp, ui: &mut egui::Ui) {
    // Keyboard shortcuts (F: fit preview)
    if !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::F)) {
        app.panels.textures.pane.fit = true;
        app.panels.textures.pane.offset = Vec2::ZERO;
    }

    // 1. Top raised toolbar
    asset_chrome::toolbar_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let p = &mut app.panels.textures;
            if let Some(c) = icons::segmented(
                ui,
                &[
                    ("Name", p.sort == SortKey::Name, true, "Sort alphabetically"),
                    ("Size", p.sort == SortKey::Size, true, "Sort by PNG file size"),
                    ("Pixels", p.sort == SortKey::Pixels, true, "Sort by pixel area"),
                ],
            ) {
                p.sort = match c {
                    1 => SortKey::Size,
                    2 => SortKey::Pixels,
                    _ => SortKey::Name,
                };
                p.dirty = true;
            }
            let dir_lbl = if p.sort_desc { "Desc" } else { "Asc" };
            if asset_chrome::toggle_pill(ui, dir_lbl, p.sort_desc, "Toggle ascending/descending order").clicked() {
                p.sort_desc = !p.sort_desc;
                p.dirty = true;
            }

            icons::vsep(ui);

            if let Some(c) = icons::segmented(
                ui,
                &[
                    ("S", (p.thumb_size - 112.0).abs() < 1.0, true, "Small thumbnails (112px)"),
                    ("M", (p.thumb_size - 148.0).abs() < 1.0, true, "Medium thumbnails (148px)"),
                    ("L", (p.thumb_size - 200.0).abs() < 1.0, true, "Large thumbnails (200px)"),
                    ("XL", (p.thumb_size - 256.0).abs() < 1.0, true, "Extra large thumbnails (256px)"),
                ],
            ) {
                p.thumb_size = [112.0, 148.0, 200.0, 256.0][c];
            }

            icons::vsep(ui);

            if let Some(c) = icons::segmented(
                ui,
                &[
                    (ImageBg::Checker.label(), p.bg == ImageBg::Checker, true, "Checkerboard background for alpha inspection"),
                    (ImageBg::Black.label(), p.bg == ImageBg::Black, true, "Solid near-black background"),
                    (ImageBg::Slate.label(), p.bg == ImageBg::Slate, true, "Slate gray background"),
                ],
            ) {
                p.bg = [ImageBg::Checker, ImageBg::Black, ImageBg::Slate][c];
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut left = LIST_DOCK.shown();
                let mut right = SIDE_DOCK.shown();
                icons::icon_menu_button(ui, "tex_view_menu", Icon::Eye, Some("View"), "Dock visibility", |ui| {
                    ui.checkbox(&mut left, "Show Category & Search dock");
                    ui.checkbox(&mut right, "Show Preview & Inspector dock");
                });
                LIST_DOCK.set_shown(left);
                SIDE_DOCK.set_shown(right);
            });
        });
    });

    // 2. Dark header strip
    let sel_tex = app
        .panels
        .textures
        .selected
        .and_then(|i| app.data.as_deref().and_then(|d| d.textures.items.get(i)))
        .cloned();
    let scope_label = app
        .panels
        .textures
        .category
        .clone()
        .unwrap_or_else(|| "All Textures".into());
    let scope_group = scope_label.split(" / ").next().unwrap_or("Other");
    let scope_col = if app.panels.textures.category.is_some() {
        group_color(scope_group)
    } else {
        theme::ACCENT
    };
    let shown_count = app.panels.textures.list.len();

    asset_chrome::header_strip_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&scope_label).size(13.0).strong().color(theme::TEXT));
            asset_chrome::pill_badge(ui, &format!("{} shown", human_count(shown_count)), scope_col);
            if let Some(tex) = &sel_tex {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(theme::faint_label(human_size(tex.size)));
                    if tex.format != "-" {
                        asset_chrome::pill_badge(ui, &tex.format, theme::INFO);
                    }
                    ui.label(egui::RichText::new(tex.dims()).monospace().size(11.0).color(theme::TEXT_DIM));
                    ui.label(egui::RichText::new(&tex.name).size(12.0).color(theme::TEXT));
                });
            }
        });
    });

    // 3. Framed virtualized thumbnail grid
    egui::Frame::new()
        .fill(theme::BG)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            let list = app.panels.textures.list.clone();
            if list.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label(theme::dim_label("No textures match the current search and category filters."));
                });
                return;
            }

            let thumb = app.panels.textures.thumb_size;
            let footer_h = 34.0;
            let card_size = egui::vec2(thumb, thumb + footer_h);
            let spacing = 8.0;
            let columns = ((ui.available_width() + spacing) / (card_size.x + spacing))
                .floor()
                .max(1.0) as usize;
            let rows = list.len().div_ceil(columns);
            let row_stride = card_size.y + spacing;
            let selected = app.panels.textures.selected;
            let bg_mode = app.panels.textures.bg;
            let mut clicked: Option<usize> = None;

            let view_height = crate::ui::scroll_view_height(ui, "texture_grid");
            let mut scroll_row: Option<usize> = std::mem::take(&mut app.panels.textures.scroll_to_selected)
                .then(|| selected.and_then(|s| list.iter().position(|&x| x == s)).map(|p| p / columns))
                .flatten();

            if !ui.ctx().egui_wants_keyboard_input() {
                let (left, right, up, down, page_up, page_down, home, end) = ui.ctx().input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowLeft),
                        i.key_pressed(egui::Key::ArrowRight),
                        i.key_pressed(egui::Key::ArrowUp),
                        i.key_pressed(egui::Key::ArrowDown),
                        i.key_pressed(egui::Key::PageUp),
                        i.key_pressed(egui::Key::PageDown),
                        i.key_pressed(egui::Key::Home),
                        i.key_pressed(egui::Key::End),
                    )
                });
                if left || right || up || down || page_up || page_down || home || end {
                    let last = list.len() - 1;
                    let visible_rows = ((view_height / row_stride).floor() as usize).max(1);
                    let target = match selected.and_then(|s| list.iter().position(|x| *x == s)) {
                        None => 0,
                        Some(c) => {
                            if home {
                                0
                            } else if end {
                                last
                            } else if left {
                                c.saturating_sub(1)
                            } else if right {
                                (c + 1).min(last)
                            } else if up {
                                c.saturating_sub(columns)
                            } else if down {
                                (c + columns).min(last)
                            } else if page_up {
                                c.saturating_sub(columns * visible_rows)
                            } else {
                                (c + columns * visible_rows).min(last)
                            }
                        }
                    };
                    clicked = Some(list[target]);
                    scroll_row = Some(target / columns);
                }
            }

            crate::ui::show_rows_scrolled(
                ui,
                "texture_grid",
                card_size.y,
                spacing,
                rows,
                scroll_row,
                |ui, range| {
                    ui.spacing_mut().item_spacing.x = spacing;
                    for row in range {
                    ui.horizontal(|ui| {
                        for column in 0..columns {
                            let i = row * columns + column;
                            if i >= list.len() {
                                break;
                            }
                            let index = list[i];
                            let tex = app
                                .data
                                .as_deref()
                                .and_then(|d| d.textures.items.get(index))
                                .cloned();
                            let Some(tex) = tex else { continue };
                            let is_sel = selected == Some(index);
                            let (card_rect, response) =
                                ui.allocate_exact_size(card_size, egui::Sense::click());

                            if ui.is_rect_visible(card_rect) {
                                let card_bg = if is_sel {
                                    theme::BG_SELECT
                                } else if response.hovered() {
                                    theme::BG_HOVER
                                } else {
                                    theme::BG_PANEL
                                };
                                let border = if is_sel {
                                    Stroke::new(2.0, theme::ACCENT)
                                } else if response.hovered() {
                                    Stroke::new(1.0, theme::BORDER_LIGHT)
                                } else {
                                    Stroke::new(1.0, theme::BORDER)
                                };
                                let p = ui.painter();
                                p.rect_filled(card_rect, 6.0, card_bg);

                                // Image preview well
                                let well = Rect::from_min_max(
                                    Pos2::new(card_rect.left() + 4.0, card_rect.top() + 4.0),
                                    Pos2::new(card_rect.right() - 4.0, card_rect.bottom() - footer_h),
                                );
                                match bg_mode {
                                    ImageBg::Checker => asset_chrome::paint_checkerboard(p, well, 8.0),
                                    ImageBg::Black => {
                                        p.rect_filled(well, 3.0, Color32::from_rgb(11, 13, 18));
                                    }
                                    ImageBg::Slate => {
                                        p.rect_filled(well, 3.0, Color32::from_rgb(32, 37, 48));
                                    }
                                }

                                if let Some(handle) = app.thumbs.get(ui.ctx(), &app.pool, &tex.path) {
                                    let tex_size = handle.size_vec2();
                                    let scale = ((well.width() - 6.0) / tex_size.x.max(1.0))
                                        .min((well.height() - 6.0) / tex_size.y.max(1.0));
                                    let image_rect = Rect::from_center_size(well.center(), tex_size * scale);
                                    p.with_clip_rect(well).image(
                                        handle.id(),
                                        image_rect,
                                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                } else {
                                    p.text(
                                        well.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "…",
                                        egui::FontId::proportional(14.0),
                                        theme::TEXT_FAINT,
                                    );
                                    ui.ctx()
                                        .request_repaint_after(std::time::Duration::from_millis(60));
                                }

                                if thumb >= 136.0 && tex.width.is_some() && tex.height.is_some() {
                                    let dims = tex.dims();
                                    let pill_w = (dims.len() as f32 * 6.0 + 8.0).max(34.0);
                                    let pill = Rect::from_min_size(
                                        Pos2::new(well.right() - pill_w - 3.0, well.top() + 3.0),
                                        Vec2::new(pill_w, 14.0),
                                    );
                                    p.rect_filled(
                                        pill,
                                        3.0,
                                        Color32::from_rgba_unmultiplied(15, 17, 22, 200),
                                    );
                                    p.text(
                                        pill.center(),
                                        egui::Align2::CENTER_CENTER,
                                        dims,
                                        egui::FontId::monospace(9.0),
                                        theme::TEXT_DIM,
                                    );
                                }

                                p.rect_stroke(well, 3.0, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);

                                // Clipped 2-line footer inside card
                                let footer_clip = Rect::from_min_max(
                                    Pos2::new(card_rect.left() + 6.0, well.bottom() + 2.0),
                                    Pos2::new(card_rect.right() - 6.0, card_rect.bottom() - 3.0),
                                );
                                let fp = p.with_clip_rect(footer_clip);
                                let title_col = if is_sel { theme::TEXT } else { Color32::from_rgb(220, 224, 232) };
                                let title_g = fp.layout_no_wrap(
                                    tile_title(&tex),
                                    egui::FontId::proportional(11.5),
                                    title_col,
                                );
                                fp.galley(footer_clip.left_top(), title_g, title_col);

                                // what kind of picture it is (from the category), not the file format
                                let kind = tex.category.rsplit(" / ").next().unwrap_or(&tex.category);
                                let sub = format!("{} · {}", kind, human_size(tex.size));
                                let sub_g = fp.layout_no_wrap(
                                    sub,
                                    egui::FontId::monospace(10.0),
                                    theme::TEXT_FAINT,
                                );
                                fp.galley(
                                    Pos2::new(footer_clip.left(), footer_clip.top() + 15.0),
                                    sub_g,
                                    theme::TEXT_FAINT,
                                );

                                p.rect_stroke(card_rect, 6.0, border, egui::StrokeKind::Inside);
                            }

                            if response
                                .on_hover_text(format!(
                                    "{}\n{}  |  {}  |  {}\n{}",
                                    tex.name,
                                    tex.dims(),
                                    tex.format,
                                    tex.category,
                                    tex.rel
                                ))
                                .clicked()
                            {
                                clicked = Some(index);
                            }
                        }
                    });
                }
                },
            );

            if let Some(index) = clicked {
                app.panels.textures.selected = Some(index);
                app.panels.textures.pane.fit = true;
                app.panels.textures.pane.offset = Vec2::ZERO;
                app.panels.textures.preview = None;
                app.status = format!(
                    "{} selected",
                    app.data
                        .as_deref()
                        .and_then(|d| d.textures.items.get(index))
                        .map(|t| t.name.clone())
                        .unwrap_or_default()
                );
            }
        });
}

/// Grid caption: the file stem, unless it is just a frame number ("00", "01" ...), which
/// says nothing on its own; then the folder it lives in comes first ("c0310a · 00").
fn tile_title(tex: &crate::data::textures::Texture) -> String {
    if tex.name.len() <= 3 && tex.name.chars().all(|c| c.is_ascii_digit()) {
        let parent = tex.rel.rsplit('/').nth(1).unwrap_or(&tex.pack);
        format!("{parent} \u{b7} {}", tex.name)
    } else {
        tex.name.clone()
    }
}
