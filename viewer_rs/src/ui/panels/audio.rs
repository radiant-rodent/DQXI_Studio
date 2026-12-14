//! Audio library studio: searchable WAV stream & BCSAR archive browser,
//! hardware playback transport, interactive scrubbable waveform, and WAV -> BCSTM replacement.

use eframe::egui::{self, Color32, Rect, Stroke, Vec2};

use crate::app::ViewerApp;
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::ui::panels::asset_chrome;
use crate::utils::{human_count, human_size, waveform_peaks, WavInfo};

const LIST_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::left("audio_list", "Sounds", crate::ui::icons::Icon::Tree);
const SIDE_DOCK: crate::ui::dock::Dock = crate::ui::dock::Dock::right("audio_inspector", "Inspector", crate::ui::icons::Icon::Inspector);

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Name,
    Length,
    Size,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum LeftTab {
    #[default]
    Streams,
    Archives,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ActiveView {
    #[default]
    Stream,
    Archive,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum RightTab {
    #[default]
    Inspector,
    Replace,
}

fn kind_style(kind: &str) -> (&'static str, Color32) {
    match kind {
        "OST" => ("OST", Color32::from_rgb(108, 178, 245)),
        "Jingle" => ("JNG", Color32::from_rgb(232, 184, 75)),
        "Stream" => ("STR", Color32::from_rgb(94, 201, 138)),
        _ => ("VOX", Color32::from_rgb(196, 134, 240)),
    }
}

pub struct AudioPanel {
    pub query: String,
    pub kind: Option<String>,
    sort: SortKey,
    sort_desc: bool,
    left_tab: LeftTab,
    active_view: ActiveView,
    right_tab: RightTab,
    archive_query: String,
    list: Vec<usize>,
    selected: Option<usize>,
    dirty: bool,
    request: Option<String>,
    pending_select_name: Option<String>,
    scroll_to_selected: bool,
    info: Option<WavInfo>,
    peaks: Option<(Vec<f32>, Vec<f32>)>,
    playing: Option<std::path::PathBuf>,
    paused: bool,
    position_ms: u64,
    /// playback volume 0..1 (the app's own wave-out volume, not the system mixer)
    volume: f32,
    length_ms: u64,
    archive_selected: Option<usize>,
    /// Export/Replace workflow state (WAV -> BCSTM, DSP-ADPCM by default).
    tools: crate::ui::asset_jobs::AssetTools,
    /// 0 = DSP-ADPCM (retail bandwidth), 1 = PCM16 (lossless, larger).
    codec: usize,
    preview_wav: Option<std::path::PathBuf>,
    preview_info: Option<WavInfo>,
    preview_peaks: Option<(Vec<f32>, Vec<f32>)>,
}

impl Default for AudioPanel {
    fn default() -> Self {
        Self {
            query: String::new(),
            kind: Some("OST".into()),
            sort: SortKey::Name,
            sort_desc: false,
            left_tab: LeftTab::Streams,
            active_view: ActiveView::Stream,
            right_tab: RightTab::Inspector,
            archive_query: String::new(),
            list: Vec::new(),
            selected: None,
            dirty: true,
            request: None,
            pending_select_name: None,
            scroll_to_selected: false,
            info: None,
            peaks: None,
            playing: None,
            paused: false,
            position_ms: 0,
            volume: 1.0,
            length_ms: 0,
            archive_selected: None,
            tools: Default::default(),
            codec: 0,
            preview_wav: None,
            preview_info: None,
            preview_peaks: None,
        }
    }
}

impl AudioPanel {
    pub fn request(&mut self, query: &str) {
        self.request = Some(query.to_string());
        self.dirty = true;
    }

    pub fn reset(&mut self) {
        self.query.clear();
        self.archive_query.clear();
        self.kind = Some("OST".into());
        self.sort = SortKey::Name;
        self.sort_desc = false;
        self.dirty = true;
    }

    fn sort_list(&mut self, audio: &crate::data::audio::AudioIndex) {
        let desc = self.sort_desc;
        self.list.sort_by(|a, b| {
            let sa = &audio.streams[*a];
            let sb = &audio.streams[*b];
            let ord = match self.sort {
                SortKey::Name => sa.title.to_lowercase().cmp(&sb.title.to_lowercase()),
                SortKey::Length => sa.duration.total_cmp(&sb.duration),
                SortKey::Size => sa.size.cmp(&sb.size),
            };
            if desc { ord.reverse() } else { ord }
        });
    }
}

fn select_stream(panel: &mut AudioPanel, data: &crate::app::Data, index: usize) {
    let Some(stream) = data.audio.streams.get(index) else { return };
    panel.selected = Some(index);
    panel.active_view = ActiveView::Stream;
    panel.preview_wav = None;
    panel.preview_info = None;
    panel.preview_peaks = None;
    let info = stream.info();
    panel.length_ms = (info.duration() * 1000.0) as u64;
    panel.info = Some(info);
    panel.peaks = Some(waveform_peaks(&stream.path, 900));
    panel.position_ms = 0;
}

#[cfg(windows)]
mod winsound {
    use std::path::Path;

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn mciSendStringW(
            command: *const u16,
            ret: *mut u16,
            ret_len: u32,
            hwnd: *mut u8,
        ) -> u32;
    }

    const ALIAS: &str = "dqxi_audio";

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn send(command: &str) -> Result<String, String> {
        let cmd = wide(command);
        let mut buf = vec![0u16; 1024];
        let rc = unsafe {
            mciSendStringW(cmd.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, std::ptr::null_mut())
        };
        if rc != 0 {
            return Err(format!("MCI error {rc}"));
        }
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Ok(String::from_utf16_lossy(&buf[..end]).trim().to_string())
    }

    pub fn play(path: &Path) -> bool {
        let _ = send(&format!("close {ALIAS}"));
        let quoted = path.to_string_lossy().replace('"', "");
        if send(&format!("open \"{quoted}\" type waveaudio alias {ALIAS}")).is_err() {
            return false;
        }
        let _ = send(&format!("set {ALIAS} time format milliseconds"));
        send(&format!("play {ALIAS}")).is_ok()
    }

    pub fn stop() {
        let _ = send(&format!("stop {ALIAS}"));
        let _ = send(&format!("close {ALIAS}"));
    }

    pub fn seek(ms: u64) {
        let _ = send(&format!("seek {ALIAS} to {ms}"));
    }

    pub fn pause() {
        let _ = send(&format!("pause {ALIAS}"));
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn waveOutSetVolume(hwo: *mut u8, volume: u32) -> u32;
    }

    /// Volume of this app's sound output, 0..1 (both channels). MCI has no volume command for
    /// WAV files, but it plays through wave-out, and device 0's volume is this app's own stream.
    pub fn set_volume(v: f32) {
        let level = (v.clamp(0.0, 1.0) * 65535.0).round() as u32;
        unsafe {
            waveOutSetVolume(std::ptr::null_mut(), level | (level << 16));
        }
    }

    pub fn resume() {
        let _ = send(&format!("play {ALIAS}"));
    }

    pub fn position() -> u64 {
        send(&format!("status {ALIAS} position"))
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    }

    pub fn length() -> u64 {
        send(&format!("status {ALIAS} length"))
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    }
}

#[cfg(not(windows))]
mod winsound {
    use std::path::Path;
    pub fn play(_path: &Path) -> bool {
        false
    }
    pub fn stop() {}
    pub fn seek(_ms: u64) {}
    pub fn pause() {}
    pub fn set_volume(_v: f32) {}
    pub fn resume() {}
    pub fn position() -> u64 {
        0
    }
    pub fn length() -> u64 {
        0
    }
}

/// Play a WAV for a quick listen from another panel (the level editor's music pickers). Shares the Audio panel's player.
pub fn preview_play(path: &std::path::Path) -> bool {
    winsound::set_volume(preview_volume());
    winsound::play(path)
}

/// Listening volume of the editor's music previews, 0..1 (default 30 %; kept for the session).
static PREVIEW_VOLUME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(30);

pub fn preview_volume() -> f32 {
    PREVIEW_VOLUME.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.0
}

pub fn preview_set_volume(v: f32) {
    let pct = (v.clamp(0.0, 1.0) * 100.0).round() as u32;
    PREVIEW_VOLUME.store(pct, std::sync::atomic::Ordering::Relaxed);
    winsound::set_volume(pct as f32 / 100.0);
}

pub fn preview_stop() {
    winsound::stop();
}

/// Position and length of what the shared player has, in ms.
pub fn preview_progress() -> (u64, u64) {
    (winsound::position(), winsound::length())
}

/// Jump to a point (ms) of what the shared player has.
pub fn preview_seek(ms: u64) {
    winsound::seek(ms);
    winsound::resume();
}

/// Whether the shared player is still playing (position before the end).
pub fn preview_playing() -> bool {
    let (p, l) = (winsound::position(), winsound::length());
    l > 0 && p < l
}

pub fn show(app: &mut ViewerApp, ui: &mut egui::Ui) {
    if !app.data().is_some_and(|d| d.audio.ready) {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Indexing audio…"));
        });
        return;
    }

    if let Some(query) = app.panels.audio.request.take() {
        let panel = &mut app.panels.audio;
        panel.query = query.clone();
        panel.pending_select_name = (!query.trim().is_empty()).then_some(query);
        panel.kind = None;
        panel.left_tab = LeftTab::Streams;
        panel.active_view = ActiveView::Stream;
        panel.dirty = true;
    }

    if app.panels.audio.dirty
        && let Some(data) = app.data.as_deref() {
            let panel = &mut app.panels.audio;
            panel.list = data.audio.search_streams(&panel.query, panel.kind.as_deref());
            panel.sort_list(&data.audio);
            panel.dirty = false;

            if let Some(name) = panel.pending_select_name.take() {
                let picked = panel
                    .list
                    .iter()
                    .copied()
                    .find(|i| data.audio.streams[*i].name.eq_ignore_ascii_case(&name))
                    .or_else(|| {
                        data.audio
                            .streams
                            .iter()
                            .position(|s| s.name.eq_ignore_ascii_case(&name))
                    })
                    .or_else(|| panel.list.first().copied());
                if let Some(idx) = picked {
                    select_stream(panel, data, idx);
                    panel.scroll_to_selected = true;
                }
            } else if panel.selected.is_none() && panel.active_view == ActiveView::Stream
                && let Some(idx) = panel.list.first().copied() {
                    select_stream(panel, data, idx);
                }
        }

    // Unconditional background job poll so replace previews load across tabs.
    {
        let root = app.dirs.root.clone();
        let panel = &mut app.panels.audio;
        if panel.tools.job.poll() {
            panel.tools.message = panel.tools.job.message.clone();
            panel.tools.error = panel.tools.job.error.clone();
            if let Some(path) = panel.tools.preview_path(&root) {
                panel.preview_info = crate::utils::read_wav_info(&path).ok();
                panel.preview_peaks = Some(waveform_peaks(&path, 700));
                panel.preview_wav = Some(path);
            }
            app.status = match panel.tools.error.clone() {
                Some(error) => format!("audio replace failed: {error}"),
                None => panel.tools.message.clone(),
            };
        }
    }

    let panel = egui::Panel::left("audio_list")
        .resizable(true)
        .default_size(288.0)
        .size_range(230.0..=400.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)));
    LIST_DOCK.show(ui, panel, |ui| show_left_dock(app, ui));

    let panel = egui::Panel::right("audio_inspector")
        .resizable(true)
        .default_size(308.0)
        .size_range(250.0..=440.0)
        .frame(egui::Frame::new().fill(theme::BG_PANEL).inner_margin(egui::Margin::same(8)));
    SIDE_DOCK.show(ui, panel, |ui| show_right_dock(app, ui));

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG))
        .show(ui, |ui| show_center(app, ui));
}

fn show_left_dock(app: &mut ViewerApp, ui: &mut egui::Ui) {
    LIST_DOCK.header(ui, |_| {});
    let Some((streams_n, archives_n)) = app
        .data
        .as_deref()
        .map(|d| (d.audio.streams.len(), d.audio.archives.len()))
    else {
        return;
    };
    let streams_lbl = format!("Streams ({})", human_count(streams_n));
    let archives_lbl = format!("Archives ({})", human_count(archives_n));
    if let Some(c) = icons::segmented(
        ui,
        &[
            (&streams_lbl, app.panels.audio.left_tab == LeftTab::Streams, true, "Extracted WAV streams (BGM, jingles, voices)"),
            (&archives_lbl, app.panels.audio.left_tab == LeftTab::Archives, true, "Nintendo 3DS BCSAR sound archives"),
        ],
    ) {
        app.panels.audio.left_tab = if c == 0 { LeftTab::Streams } else { LeftTab::Archives };
    }
    ui.add_space(6.0);

    match app.panels.audio.left_tab {
        LeftTab::Streams => show_streams_browser(app, ui),
        LeftTab::Archives => show_archives_browser(app, ui),
    }
}

fn show_streams_browser(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let Some(data) = app.data.as_deref() else { return };
    let p = &mut app.panels.audio;

    if asset_chrome::search_bar(ui, &mut p.query, "Search streams…") {
        p.dirty = true;
    }
    ui.add_space(4.0);

    ui.horizontal(|ui| {
        if let Some(c) = icons::segmented(
            ui,
            &[
                ("Name", p.sort == SortKey::Name, true, "Sort by track name"),
                ("Length", p.sort == SortKey::Length, true, "Sort by duration"),
                ("Size", p.sort == SortKey::Size, true, "Sort by file size"),
            ],
        ) {
            p.sort = match c {
                1 => SortKey::Length,
                2 => SortKey::Size,
                _ => SortKey::Name,
            };
            p.dirty = true;
        }
        if asset_chrome::toggle_pill(
            ui,
            if p.sort_desc { "Desc" } else { "Asc" },
            p.sort_desc,
            "Toggle ascending/descending order",
        )
        .clicked()
        {
            p.sort_desc = !p.sort_desc;
            p.dirty = true;
        }
        if (!p.query.is_empty() || p.kind.is_some()) && ui.link("Reset").clicked() {
            p.query.clear();
            p.kind = None;
            p.dirty = true;
        }
    });

    ui.add_space(6.0);

    let total_all = data.audio.streams.len();
    let kinds = [
        ("OST", data.audio.kind_count("OST")),
        ("Jingle", data.audio.kind_count("Jingle")),
        ("Stream", data.audio.kind_count("Stream")),
        ("Voice/SFX", data.audio.kind_count("Voice/SFX")),
    ];

    asset_chrome::category_card_frame().show(ui, |ui| {
        ui.label(egui::RichText::new("Categories").size(11.5).strong().color(theme::TEXT_DIM));
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            if asset_chrome::category_chip(
                ui,
                &format!("All ({})", human_count(total_all)),
                theme::ACCENT,
                p.kind.is_none(),
            )
            .clicked()
            {
                p.kind = None;
                p.dirty = true;
            }
            for (kind_key, count) in kinds {
                if count == 0 {
                    continue;
                }
                let active = p.kind.as_deref() == Some(kind_key);
                let (_, col) = kind_style(kind_key);
                if asset_chrome::category_chip(
                    ui,
                    &format!("{kind_key} ({})", human_count(count)),
                    col,
                    active,
                )
                .clicked()
                {
                    p.kind = if active { None } else { Some(kind_key.to_string()) };
                    p.dirty = true;
                }
            }
        });
    });

    ui.add_space(5.0);
    ui.label(theme::faint_label(format!(
        "Showing {} / {} streams",
        human_count(p.list.len()),
        human_count(total_all),
    )));
    ui.add_space(2.0);

    let list = p.list.clone();
    let selected = p.selected;
    let playing_path = p.playing.clone();
    let row_h = 38.0;
    let mut clicked: Option<usize> = None;

    let mut scroll_row = std::mem::take(&mut p.scroll_to_selected)
        .then(|| selected.and_then(|s| list.iter().position(|&v| v == s)))
        .flatten();
    if let Some((item, nav_row)) = crate::ui::list_nav(ui.ctx(), &list, selected.as_ref()) {
        clicked = Some(item);
        scroll_row = Some(nav_row);
    }

    crate::ui::show_rows_scrolled(
        ui,
        "audio_list_scroll",
        row_h,
        2.0,
        list.len(),
        scroll_row,
        |ui, range| {
            for r in range {
                let index = list[r];
                let Some(s) = data.audio.streams.get(index) else { continue };
                let (tag, col) = kind_style(&s.kind);
                let khz = if s.rate > 0 {
                    format!("{:.1} kHz", s.rate as f32 / 1000.0)
                } else {
                    "- kHz".into()
                };
                let ch = match s.channels {
                    1 => "1ch",
                    2 => "2ch",
                    _ => "?ch",
                };
                let sub = format!("{} · {} · {} · {}", s.duration_text(), khz, ch, human_size(s.size));
                let title = if s.title.is_empty() { &s.name } else { &s.title };
                let is_playing = playing_path.as_deref() == Some(s.path.as_path());
                let is_sel = selected == Some(index) && p.active_view == ActiveView::Stream;
                let resp = asset_chrome::list_row(
                    ui,
                    tag,
                    col,
                    title,
                    &sub,
                    is_sel,
                    is_playing.then_some(theme::OK),
                )
                .on_hover_text(&s.name);
                if resp.clicked() {
                    clicked = Some(index);
                }
            }
        },
    );

    if let Some(index) = clicked {
        select_stream(&mut app.panels.audio, data, index);
    }
}

fn show_archives_browser(app: &mut ViewerApp, ui: &mut egui::Ui) {
    let Some(data) = app.data.as_deref() else { return };
    let p = &mut app.panels.audio;
    asset_chrome::search_bar(ui, &mut p.archive_query, "Search BCSAR archives…");
    ui.add_space(4.0);

    let q = p.archive_query.trim().to_lowercase();
    let visible: Vec<usize> = data
        .audio
        .archives
        .iter()
        .enumerate()
        .filter(|(_, a)| q.is_empty() || a.name.to_lowercase().contains(&q))
        .map(|(i, _)| i)
        .collect();

    ui.label(theme::faint_label(format!(
        "Showing {} / {} BCSAR archives",
        human_count(visible.len()),
        human_count(data.audio.archives.len())
    )));
    ui.add_space(2.0);

    let selected_arch = p.archive_selected;
    let active_arch = p.active_view == ActiveView::Archive;
    let mut clicked_arch: Option<usize> = None;
    let arc_col = Color32::from_rgb(238, 152, 92);

    let mut scroll_row = None;
    if let Some((item, nav_row)) = crate::ui::list_nav(ui.ctx(), &visible, selected_arch.as_ref()) {
        clicked_arch = Some(item);
        scroll_row = Some(nav_row);
    }

    crate::ui::show_rows_scrolled(
        ui,
        "archive_scroll",
        38.0,
        2.0,
        visible.len(),
        scroll_row,
        |ui, range| {
            for r in range {
                let idx = visible[r];
                let a = &data.audio.archives[idx];
                let sub = format!("{} sections · {}", a.sections.len(), human_size(a.total_bytes));
                let is_sel = active_arch && selected_arch == Some(idx);
                if asset_chrome::list_row(ui, "ARC", arc_col, &a.name, &sub, is_sel, None).clicked() {
                    clicked_arch = Some(idx);
                }
            }
        },
    );

    if let Some(idx) = clicked_arch {
        p.archive_selected = Some(idx);
        p.active_view = ActiveView::Archive;
    }
}

fn show_right_dock(app: &mut ViewerApp, ui: &mut egui::Ui) {
    SIDE_DOCK.header(ui, |_| {});
    if app.panels.audio.active_view == ActiveView::Archive
        && let Some(archive) = app
            .panels
            .audio
            .archive_selected
            .and_then(|i| app.data.as_deref().and_then(|d| d.audio.archives.get(i)))
            .cloned()
        {
            ui.label(egui::RichText::new("Archive Inspector").size(13.5).strong().color(theme::TEXT));
            ui.add_space(6.0);
            egui::CollapsingHeader::new(egui::RichText::new("BCSAR Archive").strong())
                .default_open(true)
                .show(ui, |ui| {
                    asset_chrome::kv_grid(
                        ui,
                        "audio_arch_kv",
                        &[
                            ("name", archive.name.clone()),
                            ("sections", human_count(archive.sections.len())),
                            ("total size", human_size(archive.total_bytes)),
                        ],
                    );
                });
            ui.add_space(6.0);
            asset_chrome::category_card_frame().show(ui, |ui| {
                ui.label(theme::faint_label(
                    "Switch to the Streams tab in the left dock to browse, listen to, or replace extracted WAV streams.",
                ));
            });
            return;
        }

    let stream = app
        .panels
        .audio
        .selected
        .and_then(|i| app.data.as_deref().and_then(|d| d.audio.streams.get(i)))
        .cloned();
    let Some(stream) = stream else {
        ui.centered_and_justified(|ui| {
            ui.label(theme::dim_label("Select an audio stream in the list."));
        });
        return;
    };

    let replace_busy = app.panels.audio.tools.job.running;
    let replace_lbl = if replace_busy {
        "Replace (running…)"
    } else if app.panels.audio.preview_wav.is_some() {
        "Replace & Export *"
    } else {
        "Replace & Export"
    };

    if let Some(c) = icons::segmented(
        ui,
        &[
            ("Inspector", app.panels.audio.right_tab == RightTab::Inspector, true, "Stream details & PCM format"),
            (replace_lbl, app.panels.audio.right_tab == RightTab::Replace, true, "Export WAV & encode BCSTM replacement"),
        ],
    ) {
        app.panels.audio.right_tab = if c == 0 { RightTab::Inspector } else { RightTab::Replace };
    }
    ui.add_space(6.0);

    let root = app.dirs.root.clone();
    let asset = stream
        .path
        .strip_prefix(&app.dirs.audio)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();

    egui::ScrollArea::vertical()
        .id_salt("audio_right_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| match app.panels.audio.right_tab {
            RightTab::Inspector => {
                egui::CollapsingHeader::new(egui::RichText::new("Stream").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        asset_chrome::kv_grid(
                            ui,
                            "audio_stream_kv",
                            &[
                                ("name", stream.name.clone()),
                                ("kind", stream.kind.clone()),
                                ("file", stream.rel.clone()),
                                ("size", human_size(stream.size)),
                            ],
                        );
                    });

                let kbps = if stream.duration > 0.01 {
                    format!("{:.0} kbps", (stream.size as f64 * 8.0 / stream.duration as f64) / 1000.0)
                } else {
                    "-".into()
                };
                egui::CollapsingHeader::new(egui::RichText::new("Audio Format").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        asset_chrome::kv_grid(
                            ui,
                            "audio_fmt_kv",
                            &[
                                ("duration", format!("{:.2} s ({})", stream.duration, stream.duration_text())),
                                ("sample rate", format!("{} Hz", stream.rate)),
                                (
                                    "channels",
                                    match stream.channels {
                                        1 => "Mono (1)".into(),
                                        2 => "Stereo (2)".into(),
                                        other => other.to_string(),
                                    },
                                ),
                                ("bit depth", "16-bit PCM (decoded WAV)".into()),
                                ("frames", human_count(stream.frames as usize)),
                                ("wav bitrate", kbps),
                            ],
                        );
                    });

                egui::CollapsingHeader::new(egui::RichText::new("Quick Actions").strong())
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if crate::ui::widgets::btn(ui, "Open in default player").clicked() {
                                let _ = std::process::Command::new("cmd")
                                    .args(["/C", "start", ""])
                                    .arg(&stream.path)
                                    .spawn();
                            }
                            if crate::ui::widgets::btn(ui, "Copy WAV path").clicked() {
                                ui.ctx().copy_text(stream.path.to_string_lossy().into_owned());
                                app.status = "copied WAV path".into();
                            }
                            if crate::ui::widgets::btn(ui, "Export WAV…").clicked() {
                                app.panels.audio.tools.start_export(&root, "audio", &asset);
                                app.panels.audio.right_tab = RightTab::Replace;
                            }
                        });
                    });
            }
            RightTab::Replace => {
                let panel = &mut app.panels.audio;
                asset_chrome::category_card_frame().show(ui, |ui| {
                    ui.label(theme::faint_label(
                        "Export the WAV, edit it at the exact same sample rate & channel count, and import it below. \
                         DSP-ADPCM matches retail bandwidth/streaming size; PCM16 is lossless (~4x larger in PACK).",
                    ));
                });
                ui.add_space(6.0);

                ui.label(theme::faint_label("Target BCSTM codec"));
                if let Some(c) = icons::segmented(
                    ui,
                    &[
                        ("DSP-ADPCM (retail)", panel.codec == 0, true, "4-bit Nintendo DSP-ADPCM (retail size)"),
                        ("PCM16 (lossless)", panel.codec == 1, true, "Uncompressed 16-bit PCM (~4x larger)"),
                    ],
                ) {
                    panel.codec = c;
                }

                ui.add_space(6.0);
                ui.label(theme::faint_label("Your sound file"));
                crate::ui::file_pick::path_field(ui, "audio_import", &mut panel.tools.import_path, "the WAV to use instead", "Choose the sound file", crate::ui::file_pick::Pick::File(crate::ui::file_pick::WAV), f32::INFINITY);
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if crate::ui::widgets::btn(ui, "Export WAV…").clicked() {
                        panel.tools.start_export(&root, "audio", &asset);
                    }
                    let extra = vec![
                        "--codec".to_string(),
                        if panel.codec == 0 { "dspadpcm".into() } else { "pcm16".into() },
                    ];
                    if crate::ui::widgets::btn(ui, "Replace + preview").clicked() {
                        panel.tools.start_replace(&root, "audio", &asset, extra.clone(), false);
                    }
                    let busy = panel.tools.job.running;
                    if asset_chrome::accent_button(
                        ui,
                        "Replace + save to mod",
                        !busy,
                        "Encode BCSTM and stage into mod/romfs",
                    )
                    .clicked()
                    {
                        panel.tools.start_replace(&root, "audio", &asset, extra, true);
                    }
                });
                ui.add_space(6.0);
                let _ = panel.tools.show_status(ui, &root);

                if panel.preview_wav.is_some() {
                    ui.add_space(6.0);
                    asset_chrome::category_card_frame().show(ui, |ui| {
                        ui.label(egui::RichText::new("Encoded preview ready").size(12.0).strong().color(theme::OK));
                        ui.label(theme::faint_label("Use the Encoded Preview panel below the main waveform to listen and compare."));
                    });
                }
            }
        });
}

fn show_center(app: &mut ViewerApp, ui: &mut egui::Ui) {
    if app.panels.audio.active_view == ActiveView::Archive
        && let Some(archive) = app
            .panels
            .audio
            .archive_selected
            .and_then(|i| app.data.as_deref().and_then(|d| d.audio.archives.get(i)))
            .cloned()
        {
            show_archive_center(app, ui, &archive);
            return;
        }

    let Some(index) = app.panels.audio.selected else {
        crate::ui::widgets::empty_state(ui, crate::ui::icons::Icon::Play, "No sound selected", "Pick a track or sound effect on the left to see its waveform and play it. Space plays and pauses.");
        return;
    };
    let Some(stream) = app
        .data
        .as_deref()
        .and_then(|d| d.audio.streams.get(index))
        .cloned()
    else {
        return;
    };

    let name = stream.name.clone();
    let path = stream.path.clone();
    let size = stream.size;
    let info = app.panels.audio.info.clone().unwrap_or_default();
    let playing_this = app.panels.audio.playing.as_deref() == Some(path.as_path());
    let paused = app.panels.audio.paused;

    // 1. Top Transport Toolbar
    asset_chrome::toolbar_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let active_play = playing_this && !paused;
            let play_tip = if playing_this {
                if paused { "Resume playback [Space]" } else { "Pause playback [Space]" }
            } else {
                "Play stream [Space / Enter]"
            };
            if icons::icon_button(
                ui,
                if active_play { Icon::Pause } else { Icon::Play },
                active_play,
                true,
                play_tip,
            )
            .clicked()
            {
                if playing_this {
                    toggle_pause(&mut app.panels.audio);
                } else {
                    start_playback(&mut app.panels.audio, &mut app.status, &path, &name);
                }
            }

            if icons::icon_button(
                ui,
                Icon::Stop,
                false,
                app.panels.audio.playing.is_some(),
                "Stop playback",
            )
            .clicked()
            {
                winsound::stop();
                app.panels.audio.playing = None;
                app.panels.audio.paused = false;
                app.panels.audio.position_ms = 0;
            }

            icons::vsep(ui);

            if icons::icon_button(ui, Icon::SkipBack, false, true, "Jump back 10s").clicked() {
                let pos = app.panels.audio.position_ms.saturating_sub(10_000);
                winsound::seek(pos);
                app.panels.audio.position_ms = pos;
                if app.panels.audio.playing.is_some() && !app.panels.audio.paused {
                    winsound::resume();
                }
            }
            if icons::icon_button(ui, Icon::SkipForward, false, true, "Jump forward 10s").clicked() {
                let max = app.panels.audio.length_ms.max(1);
                let pos = (app.panels.audio.position_ms + 10_000).min(max);
                winsound::seek(pos);
                app.panels.audio.position_ms = pos;
                if app.panels.audio.playing.is_some() && !app.panels.audio.paused {
                    winsound::resume();
                }
            }

            icons::vsep(ui);

            let length_ms = app.panels.audio.length_ms.max(1);
            let mut pos = app.panels.audio.position_ms.min(length_ms);
            ui.label(
                egui::RichText::new(format!(
                    "{:02}:{:02} / {:02}:{:02}",
                    pos / 60_000,
                    (pos / 1000) % 60,
                    length_ms / 60_000,
                    (length_ms / 1000) % 60
                ))
                .monospace()
                .size(11.5)
                .color(theme::TEXT),
            );
            // the bar is BG_RAISED like the default slider rail: give the rails a visible track and
            // fill the played part, so the knob runs along a bar instead of floating
            ui.visuals_mut().widgets.inactive.bg_fill = theme::BG_INPUT;
            ui.visuals_mut().selection.bg_fill = theme::ACCENT_DIM;
            ui.spacing_mut().slider_width = (ui.available_width() * 0.35).clamp(120.0, 420.0);
            if ui
                .add(egui::Slider::new(&mut pos, 0..=length_ms).show_value(false).trailing_fill(true))
                .on_hover_text("Drag to seek")
                .changed()
            {
                winsound::seek(pos);
                app.panels.audio.position_ms = pos;
                if app.panels.audio.playing.is_some() && !app.panels.audio.paused {
                    winsound::resume();
                }
            }

            icons::vsep(ui);
            let mut vol = app.panels.audio.volume;
            ui.label(theme::faint_label("Volume"));
            ui.spacing_mut().slider_width = 90.0;
            let r = ui
                .add(egui::Slider::new(&mut vol, 0.0..=1.0).show_value(false).trailing_fill(true))
                .on_hover_text(format!("{:.0} %  (this app only, not the system volume)", vol * 100.0));
            if r.changed() {
                app.panels.audio.volume = vol;
                winsound::set_volume(vol);
            }
            ui.label(egui::RichText::new(format!("{:.0}%", vol * 100.0)).monospace().size(11.0).color(theme::TEXT_DIM));

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut left = LIST_DOCK.shown();
                let mut right = SIDE_DOCK.shown();
                icons::icon_menu_button(ui, "audio_view_menu", Icon::Eye, Some("View"), "Dock visibility", |ui| {
                    ui.checkbox(&mut left, "Show Audio Library dock");
                    ui.checkbox(&mut right, "Show Inspector & Replace dock");
                });
                LIST_DOCK.set_shown(left);
                SIDE_DOCK.set_shown(right);

                if icons::icon_button(ui, Icon::Copy, false, true, "Copy full WAV path").clicked() {
                    ui.ctx().copy_text(path.to_string_lossy().into_owned());
                    app.status = "copied WAV path".into();
                }
                if icons::icon_button(ui, Icon::External, false, true, "Open WAV externally").clicked() {
                    let _ = std::process::Command::new("cmd")
                        .args(["/C", "start", ""])
                        .arg(&path)
                        .spawn();
                }
            });
        });
    });

    // Keyboard transport controls (list_nav owns Up/Down/PageUp/Down/Home/End)
    if !ui.ctx().egui_wants_keyboard_input() {
        let (space, enter, left, right, shift) = ui.ctx().input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.modifiers.shift,
            )
        });
        if enter || (space && !playing_this) {
            start_playback(&mut app.panels.audio, &mut app.status, &path, &name);
        } else if space {
            toggle_pause(&mut app.panels.audio);
        }
        if (left || right) && app.panels.audio.playing.is_some() {
            let step: u64 = if shift { 10_000 } else { 5_000 };
            let max = app.panels.audio.length_ms.max(1);
            let current = app.panels.audio.position_ms;
            let pos = if right { (current + step).min(max) } else { current.saturating_sub(step) };
            winsound::seek(pos);
            app.panels.audio.position_ms = pos;
            if !app.panels.audio.paused {
                winsound::resume();
            }
        }
    }

    if app.panels.audio.playing.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        let live = winsound::position();
        if live > 0 {
            app.panels.audio.position_ms = live;
            if app.panels.audio.length_ms > 0 && live + 250 >= app.panels.audio.length_ms {
                app.panels.audio.playing = None;
            }
        }
    }

    // 2. Dark Stream Header Strip
    let (_, kcol) = kind_style(&stream.kind);
    let ch_lbl = match info.channels {
        1 => "Mono",
        2 => "Stereo",
        _ => "Multi",
    };
    asset_chrome::header_strip_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            let title = if stream.title.is_empty() || stream.title == name { name.clone() } else { stream.title.clone() };
            ui.label(egui::RichText::new(&title).size(13.5).strong().color(theme::TEXT));
            asset_chrome::pill_badge(ui, &stream.kind, kcol);
            if title != name {
                ui.label(theme::faint_label(&name));
            }
            if playing_this {
                if app.panels.audio.paused {
                    asset_chrome::pill_badge(ui, "PAUSED", theme::WARN);
                } else {
                    asset_chrome::pill_badge(ui, "PLAYING", theme::OK);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                asset_chrome::pill_badge(ui, &human_size(size), theme::TEXT_DIM);
                asset_chrome::pill_badge(ui, &format!("{}-bit", info.width), theme::TEXT_DIM);
                asset_chrome::pill_badge(ui, ch_lbl, theme::TEXT_DIM);
                asset_chrome::pill_badge(ui, &format!("{} Hz", info.rate), theme::INFO);
                ui.label(egui::RichText::new(info.duration_text()).monospace().size(11.5).color(theme::TEXT));
            });
        });
    });

    // 3. Main Waveform Studio Workspace + optional Encoded Preview Comparator
    let (mins, maxs) = app.panels.audio.peaks.clone().unwrap_or_default();
    let length_ms = app.panels.audio.length_ms.max(1);
    let playhead = if playing_this {
        Some(app.panels.audio.position_ms as f32 / length_ms as f32)
    } else {
        None
    };
    let preview_wav = app.panels.audio.preview_wav.clone();

    let body_h = (ui.available_height() - 24.0).max(160.0);
    ui.allocate_ui(Vec2::new(ui.available_width(), body_h), |ui| {
        egui::Frame::new()
            .fill(theme::BG)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                let avail_h = ui.available_height();
                let main_h = if preview_wav.is_some() {
                    (avail_h * 0.56).max(140.0)
                } else {
                    avail_h.max(160.0)
                };
                let resp = ui
                    .allocate_ui(Vec2::new(ui.available_width(), main_h), |ui| {
                        crate::ui::waveform(ui, &mins, &maxs, info.duration(), playhead)
                    })
                    .inner
                    .on_hover_text("Click or drag across the waveform to seek");
                if let Some(fraction) = crate::ui::waveform_seek_fraction(&resp) {
                    let pos = (fraction * length_ms as f32) as u64;
                    winsound::seek(pos);
                    app.panels.audio.position_ms = pos;
                    if !playing_this {
                        start_playback(&mut app.panels.audio, &mut app.status, &path, &name);
                        if app.panels.audio.playing.as_deref() == Some(path.as_path()) {
                            // an MCI seek leaves the device stopped: play again from the new position
                            winsound::seek(pos);
                            winsound::resume();
                            app.panels.audio.position_ms = pos;
                        }
                    } else if !app.panels.audio.paused {
                        winsound::resume();
                    }
                }

                if let Some(preview) = preview_wav {
                    ui.add_space(8.0);
                    asset_chrome::category_card_frame().show(ui, |ui| {
                        let playing_prev = app.panels.audio.playing.as_deref() == Some(preview.as_path());
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Encoded Preview").size(12.5).strong().color(theme::TEXT));
                            if icons::icon_button(
                                ui,
                                Icon::Play,
                                playing_prev,
                                true,
                                "Play encoded BCSTM->WAV preview",
                            )
                            .clicked()
                                && winsound::play(&preview) {
                                    app.panels.audio.playing = Some(preview.clone());
                                    app.panels.audio.paused = false;
                                    app.status = "playing the encoded replacement".into();
                                }
                            if icons::icon_button(ui, Icon::Stop, false, playing_prev, "Stop preview").clicked() {
                                winsound::stop();
                                app.panels.audio.playing = None;
                                app.panels.audio.paused = false;
                            }
                            if let Some(pinfo) = &app.panels.audio.preview_info {
                                ui.label(theme::faint_label(format!(
                                    "{} · {} Hz · {} ch",
                                    pinfo.duration_text(),
                                    pinfo.rate,
                                    pinfo.channels
                                )));
                            }
                        });
                        ui.add_space(4.0);
                        let (pmins, pmaxs) = app.panels.audio.preview_peaks.clone().unwrap_or_default();
                        let ph = ui.available_height().clamp(85.0, 180.0);
                        ui.allocate_ui(Vec2::new(ui.available_width(), ph), |ui| {
                            let pdur = app.panels.audio.preview_info.as_ref().map(|i| i.duration()).unwrap_or(0.0);
                            crate::ui::waveform(ui, &pmins, &pmaxs, pdur, None);
                        });
                    });
                }
            });
    });

    asset_chrome::bottom_hint_bar(
        ui,
        "Space: play/pause  ·  Enter: restart  ·  Left/Right: -/+5s (Shift: 10s)  ·  Click or drag waveform: seek",
    );
}

fn show_archive_center(app: &mut ViewerApp, ui: &mut egui::Ui, archive: &crate::data::audio::Archive) {
    asset_chrome::toolbar_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            if crate::ui::widgets::btn(ui, "<- Streams").clicked() {
                app.panels.audio.left_tab = LeftTab::Streams;
                app.panels.audio.active_view = ActiveView::Stream;
            }
            icons::vsep(ui);
            if icons::icon_button(ui, Icon::Copy, false, true, "Copy archive name").clicked() {
                ui.ctx().copy_text(archive.name.clone());
                app.status = "copied archive name".into();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut left = LIST_DOCK.shown();
                let mut right = SIDE_DOCK.shown();
                icons::icon_menu_button(ui, "audio_arch_view_menu", Icon::Eye, Some("View"), "Dock visibility", |ui| {
                    ui.checkbox(&mut left, "Show Audio Library dock");
                    ui.checkbox(&mut right, "Show Inspector dock");
                });
                LIST_DOCK.set_shown(left);
                SIDE_DOCK.set_shown(right);
            });
        });
    });

    asset_chrome::header_strip_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&archive.name).size(13.5).strong().color(theme::TEXT));
            asset_chrome::pill_badge(ui, "BCSAR", Color32::from_rgb(238, 152, 92));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                asset_chrome::pill_badge(ui, &human_size(archive.total_bytes), theme::TEXT_DIM);
                asset_chrome::pill_badge(
                    ui,
                    &format!("{} sections", human_count(archive.sections.len())),
                    theme::INFO,
                );
            });
        });
    });

    egui::Frame::new()
        .fill(theme::BG)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            use egui_extras::{Column, TableBuilder};
            let total = archive.total_bytes.max(1) as f32;
            TableBuilder::new(ui)
                .id_salt("bcsar_sections_table")
                .striped(true)
                .auto_shrink([false, false])
                .column(Column::exact(42.0))
                .column(Column::remainder().at_least(180.0))
                .column(Column::exact(100.0))
                .column(Column::exact(130.0))
                .header(22.0, |mut h| {
                    for label in ["#", "Section", "Size", "Share"] {
                        h.col(|ui| {
                            ui.label(theme::faint_label(label));
                        });
                    }
                })
                .body(|body| {
                    body.rows(22.0, archive.sections.len(), |mut row| {
                        let i = row.index();
                        let (sec_name, sec_size) = &archive.sections[i];
                        let frac = (*sec_size as f32 / total).clamp(0.0, 1.0);
                        row.col(|ui| {
                            ui.label(theme::faint_label(format!("{i}")));
                        });
                        row.col(|ui| {
                            ui.label(theme::mono(sec_name));
                        });
                        row.col(|ui| {
                            ui.label(theme::dim_label(human_size(*sec_size)));
                        });
                        row.col(|ui| {
                            ui.horizontal(|ui| {
                                let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(66.0, 10.0), egui::Sense::hover());
                                ui.painter().rect_filled(bar_rect, 2.0, theme::BG_INPUT);
                                let fill_w = (bar_rect.width() * frac).max(if *sec_size > 0 { 2.0 } else { 0.0 });
                                ui.painter().rect_filled(
                                    Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_rect.height())),
                                    2.0,
                                    Color32::from_rgb(238, 152, 92),
                                );
                                ui.painter().rect_stroke(
                                    bar_rect,
                                    2.0,
                                    Stroke::new(1.0, theme::BORDER),
                                    egui::StrokeKind::Inside,
                                );
                                ui.label(theme::faint_label(format!("{:.1}%", frac * 100.0)));
                            });
                        });
                    });
                });
        });
}

fn start_playback(panel: &mut AudioPanel, status: &mut String, path: &std::path::Path, name: &str) {
    if winsound::play(path) {
        panel.playing = Some(path.to_path_buf());
        panel.paused = false;
        panel.length_ms = winsound::length().max(panel.length_ms);
        panel.position_ms = 0;
        *status = format!("playing {name}");
    } else {
        *status = "playback failed".into();
    }
}

fn toggle_pause(panel: &mut AudioPanel) {
    if panel.playing.is_none() {
        return;
    }
    if panel.paused {
        winsound::resume();
    } else {
        winsound::pause();
    }
    panel.paused = !panel.paused;
}
