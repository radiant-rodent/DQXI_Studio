//! Outfits of the user's own in the Costume card (`dqxi_formats::outfit`): make one from a look of the game, paint its
//! pictures, change its shape in Blender. Files saved in another program are picked up while the card is on screen.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, SystemTime};

use dqxi_formats::gltf_import::outfit_model::Report;
use dqxi_formats::outfit::{self, Outfit};
use eframe::egui;

use crate::theme;
use crate::ui::{file_pick, widgets};

pub enum Done {
    /// new files for these: (the file it was made from, its own file)
    Made { sel: (usize, usize), files: Vec<(String, String)> },
    Built,
    Model(Report),
    Blender(String, PathBuf),
    Removed,
    Restored(Vec<String>),
}

type Answer = (String, Option<SystemTime>, Result<Done, String>);

#[derive(Default)]
pub struct Outfits {
    pub list: BTreeMap<String, Outfit>,
    /// outfit -> version of its preview files
    pub versions: HashMap<String, u64>,
    ready: bool,
    job: Option<(&'static str, Receiver<Answer>)>,
    /// changes that could not be used: not tried again until the file changes once more
    failed: HashMap<String, SystemTime>,
    next_look: f64,
    error: Option<String>,
    /// (outfit, what happened to it)
    note: Option<(String, String)>,
    name: Option<(String, String)>,
    /// outfit -> when it was loaded, and its pictures: file name, texture, size
    pictures: HashMap<String, (Option<SystemTime>, Vec<(String, egui::TextureHandle, [usize; 2])>)>,
}

fn time(p: &Path) -> Option<SystemTime> {
    p.metadata().ok()?.modified().ok()
}

/// When the game files of an outfit were made.
fn built(root: &Path, code: &str) -> Option<SystemTime> {
    time(&outfit::preview_bch(root, code)?)
}

/// "cha05001i_body_high" -> "Body"
fn picture_name(tex: &str) -> String {
    let rest = if tex.starts_with("cha") { tex.split_once('_').map_or("", |x| x.1) } else { tex };
    let rest = rest.trim_end_matches("high").trim_end_matches('_');
    match rest.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "" => "Eyes, mouth".into(),
        "face" => "Face".into(),
        "harp" | "hair" => "Hair".into(),
        "met" => "Headgear".into(),
        "own_" => "New part".into(),
        r if r.starts_with('p') && r.len() <= 6 && r[1..].starts_with(|c: char| c.is_ascii_digit()) => "2D look".into(),
        r => {
            let r = r.replace('_', " ");
            r[..1].to_uppercase() + &r[1..]
        }
    }
}

fn told(r: &Report) -> String {
    let mut out: Vec<String> = [("Changed", &r.changed), ("New", &r.added), ("Removed", &r.removed)].iter().filter(|x| !x.1.is_empty()).map(|(w, l)| format!("{w}: {}.", l.join(", "))).collect();
    if out.is_empty() && r.notes.is_empty() {
        out.push("The model from Blender has the same shape as the game's.".into());
    }
    out.extend(r.notes.iter().cloned());
    out.join(" ")
}

/// What the user wants from the section.
pub enum Wish {
    /// the look goes back to the file the outfit was made from
    Leave,
}

impl Outfits {
    pub fn ensure(&mut self, root: &Path) {
        if !std::mem::replace(&mut self.ready, true) {
            self.reload(root);
            if !self.list.is_empty() {
                let r = root.to_path_buf();
                self.start("Loading your outfits", String::new(), None, move || Ok(Done::Restored(outfit::restore(&r))));
            }
        }
    }

    fn reload(&mut self, root: &Path) {
        self.list = outfit::list(root);
        let version = |c: &String| Some(built(root, c)?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_millis() as u64);
        self.versions = self.list.keys().filter_map(|c| Some((c.clone(), version(c)?))).collect();
        crate::render::mesh::forget_textures(&outfit::preview_dir(root));
    }

    fn start(&mut self, what: &'static str, code: String, stamp: Option<SystemTime>, f: impl FnOnce() -> Result<Done, String> + Send + 'static) {
        if self.job.is_some() {
            return;
        }
        let (tx, rx) = channel();
        self.job = Some((what, rx));
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err("this file cannot be used".into()));
            let _ = tx.send((code, stamp, r));
        });
    }

    pub fn busy(&self) -> Option<&'static str> {
        self.job.as_ref().map(|j| j.0)
    }

    /// The finished job. The list is up to date then.
    pub fn poll(&mut self, root: &Path) -> Option<Done> {
        let (code, stamp, r) = self.job.as_ref()?.1.try_recv().ok()?;
        self.job = None;
        self.reload(root);
        self.pictures.remove(&code);
        match r {
            Ok(d) => {
                self.error = None;
                self.failed.remove(&code);
                match &d {
                    Done::Model(r) => self.note = Some((code.clone(), told(r))),
                    Done::Built | Done::Made { .. } | Done::Removed => self.note = None,
                    Done::Blender(code, p) => {
                        self.note = Some((code.clone(), "When you are done, press \"Save to DQXI Studio\" in Blender (sidebar, tab DQXI).".into()));
                        let to = outfit::blender_file(root, code);
                        if let Err(e) = super::models::open_for_editing(p, Some(&to)) {
                            (self.error, self.note) = (Some(e), None);
                        }
                    }
                    Done::Restored(bad) => self.error = (!bad.is_empty()).then(|| format!("Some of your outfits could not be made: {}", bad.join("; "))),
                }
                Some(d)
            }
            Err(e) => {
                if let Some(s) = stamp {
                    self.failed.insert(code, s);
                }
                self.error = Some(e);
                None
            }
        }
    }

    pub fn make(&mut self, root: &Path, sel: (usize, usize), from: Vec<String>, name: String, own: bool) {
        let r = root.to_path_buf();
        self.start("Making it", String::new(), None, move || {
            let files = from.into_iter().map(|f| outfit::create(&r, &f, &name, own).map(|to| (f, to))).collect::<Result<_, _>>()?;
            Ok(Done::Made { sel, files })
        });
    }

    pub fn remove(&mut self, root: &Path, code: &str) {
        let (r, c) = (root.to_path_buf(), code.to_string());
        self.start("Removing it", c.clone(), None, move || outfit::remove(&r, &c).map(|_| Done::Removed));
    }

    /// Picks up files that were saved in a paint program or in Blender.
    fn watch(&mut self, ui: &egui::Ui, root: &Path, codes: &[&String]) {
        ui.ctx().request_repaint_after(Duration::from_millis(700));
        let now = ui.input(|i| i.time);
        if self.job.is_some() || now < self.next_look {
            return;
        }
        self.next_look = now + 0.6;
        for code in codes {
            let Some(at) = outfit::stamp(root, code) else { continue };
            let settled = at.elapsed().is_ok_and(|e| e > Duration::from_millis(400));
            if !settled || built(root, code).is_some_and(|b| b >= at) || self.failed.get(*code) == Some(&at) {
                continue;
            }
            let glb = outfit::blender_file(root, code);
            let model = ["_h", "_l", ""].iter().find_map(|s| time(&outfit::folder(root, code).join(format!("model{s}.bch"))));
            let shape = time(&glb).filter(|t| model.is_none_or(|m| *t > m) && self.failed.get(*code) != Some(t));
            let (r, c) = (root.to_path_buf(), code.to_string());
            self.start("Updating", c.clone(), Some(shape.unwrap_or(at)), move || {
                if shape.is_some() { outfit::take_model(&r, &c, &glb).map(Done::Model) } else { outfit::build(&r, &c).map(|_| Done::Built) }
            });
            return;
        }
    }

    fn load(&mut self, ctx: &egui::Context, root: &Path, code: &str) {
        let at = outfit::stamp(root, code);
        if self.pictures.get(code).is_some_and(|p| p.0 == at) {
            return;
        }
        let mut all = Vec::new();
        for e in std::fs::read_dir(outfit::folder(root, code)).into_iter().flatten().flatten() {
            let p = e.path();
            let name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if p.extension().is_some_and(|x| x == "png")
                && !outfit::is_effect(&name)
                && let Ok(img) = crate::utils::decode_image(&p, None)
            {
                let size = img.size;
                all.push((name.clone(), ctx.load_texture(format!("outfit/{code}/{name}"), img, egui::TextureOptions::NEAREST), size));
            }
        }
        // the body first, the small ones last
        all.sort_by_key(|(n, _, s)| (!n.contains("body"), std::cmp::Reverse(s[0] * s[1]), n.clone()));
        self.pictures.insert(code.into(), (at, all));
    }

    /// Everything to change about the outfits a look uses.
    pub fn section(&mut self, ui: &mut egui::Ui, root: &Path, model: Option<&String>, sprite: Option<&String>) -> Option<Wish> {
        let codes: Vec<&String> = model.into_iter().chain(sprite).collect();
        self.watch(ui, root, &codes);
        let first = codes.first()?.to_string();
        let o = self.list.get(&first)?.clone();
        let own = o.base != first;
        let mut wish = None;
        egui::Frame::new().fill(theme::BG_PANEL).stroke(egui::Stroke::new(1.0, theme::BORDER)).corner_radius(6.0).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if own {
                    ui.label(theme::dim_label("Your outfit"));
                    if self.name.as_ref().is_none_or(|n| n.0 != first) {
                        self.name = Some((first.clone(), o.name.clone()));
                    }
                    let text = &mut self.name.as_mut().expect("just set").1;
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(200.0)).on_hover_text("Only you see this name");
                    if r.lost_focus() && !text.trim().is_empty() && *text != o.name {
                        for c in &codes {
                            if let Err(e) = outfit::rename(root, c, text.trim()) {
                                self.error = Some(e);
                            }
                        }
                        self.list = outfit::list(root);
                    }
                } else {
                    ui.label(theme::dim_label("You are changing the game's own look")).on_hover_text("Everyone and every costume with this look gets the change");
                }
            });
            ui.add_space(4.0);
            ui.label(theme::faint_label("Click a picture to paint it. It shows up here and in the preview when you save the file."));
            ui.add_space(4.0);
            for code in &codes {
                self.load(ui.ctx(), root, code);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for code in &codes {
                    for (tex, handle, size) in self.pictures.get(*code).into_iter().flat_map(|p| &p.1) {
                        if picture(ui, &picture_name(tex), handle, *size).clicked() {
                            widgets::open_file(&outfit::folder(root, code).join(format!("{tex}.png")));
                        }
                    }
                }
            });
            ui.add_space(6.0);
            let idle = self.job.is_none();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                if let Some(m) = model {
                    let tip = "Opens the model in Blender with its bones. Change parts, delete them or add your own; new parts need a vertex group named after a bone.";
                    if small(ui, "Change the shape in Blender", idle).on_hover_text(tip).clicked() {
                        let (r, c) = (root.to_path_buf(), m.clone());
                        self.start("Preparing the model", c.clone(), None, move || outfit::for_blender(&r, &c).map(|p| Done::Blender(c, p)));
                    }
                    let pick = format!("outfit_glb_{m}");
                    if let Some(p) = file_pick::take(&pick) {
                        // written, not copied: a copy keeps its old date and would not count as a change
                        let to = outfit::blender_file(root, m);
                        let done = std::fs::read(&p).and_then(|b| std::fs::create_dir_all(to.parent().unwrap_or(root)).and_then(|_| std::fs::write(&to, b)));
                        self.error = done.err().map(|e| format!("{p}: {e}"));
                    }
                    if widgets::btn_small(ui, "Load a model\u{2026}").on_hover_text("A .glb file that uses the character's skeleton").clicked() {
                        file_pick::open(ui.ctx(), &pick, "Choose a 3D model", file_pick::Pick::File("3D models (*.glb)|*.glb"));
                    }
                    if outfit::has_own_model(root, m) && small(ui, "Undo the new shape", idle).on_hover_text("Back to the game's shape. Your pictures stay.").clicked() {
                        let (r, c) = (root.to_path_buf(), m.clone());
                        self.start("Updating", c.clone(), None, move || outfit::drop_model(&r, &c).map(|_| Done::Built));
                    }
                }
                if widgets::btn_small(ui, "Open the folder").on_hover_text("All pictures of this outfit").clicked() {
                    widgets::open_folder(&outfit::folder(root, &first));
                }
                let (label, tip) = if own { ("Use the game's look again", "Your outfit stays in the list of looks") } else { ("Back to original", "Removes your changes. Your pictures are kept in editor_projects/archive.") };
                if widgets::button(ui, widgets::BtnKind::Destructive, label, None, None, false, idle, true).on_hover_text(tip).clicked() {
                    if own {
                        wish = Some(Wish::Leave);
                    } else {
                        let (r, all): (_, Vec<String>) = (root.to_path_buf(), codes.iter().filter(|c| self.list.get(**c).is_some_and(|o| o.base == ***c)).map(|c| c.to_string()).collect());
                        self.start("Removing it", first.clone(), None, move || all.iter().try_for_each(|c| outfit::remove(&r, c)).map(|_| Done::Removed));
                    }
                }
            });
            if let Some((_, n)) = self.note.as_ref().filter(|n| codes.iter().any(|c| **c == n.0)) {
                ui.add_space(4.0);
                ui.label(n);
            }
            if own {
                ui.add_space(4.0);
                ui.label(theme::faint_label("New outfits work in Azahar and in the .3ds and .cia export, not in a Luma folder."));
            }
        });
        wish
    }

    /// What is going on, under the section or the buttons.
    pub fn status(&self, ui: &mut egui::Ui) {
        if let Some(b) = self.busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(theme::faint_label(format!("{b}\u{2026}")));
            });
        }
        if let Some(e) = &self.error {
            ui.label(egui::RichText::new(e).size(11.5).color(theme::WARN));
        }
    }
}

/// A small button that wraps to the next line like any other (`add_enabled_ui` does not).
pub fn small(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    widgets::button(ui, widgets::BtnKind::Secondary, label, None, None, false, enabled, true)
}

fn picture(ui: &mut egui::Ui, name: &str, tex: &egui::TextureHandle, size: [usize; 2]) -> egui::Response {
    let wide = size[0] > size[1] * 3;
    let (rect, r) = ui.allocate_exact_size(egui::vec2(if wide { 240.0 } else { 74.0 }, if wide { 52.0 } else { 90.0 }), egui::Sense::click());
    ui.painter().rect(rect, 4.0, if r.hovered() { theme::BG_RAISED } else { theme::BG }, egui::Stroke::new(1.0, if r.hovered() { theme::ACCENT } else { theme::BORDER }), egui::StrokeKind::Inside);
    let area = egui::Rect::from_min_max(rect.min + egui::vec2(5.0, 5.0), rect.max - egui::vec2(5.0, 18.0));
    super::items_pick::draw(ui, area, Some(&(tex.clone(), super::items_pick::FULL, size[0] as f32 / size[1].max(1) as f32)));
    ui.painter().text(egui::pos2(rect.center().x, rect.bottom() - 10.0), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(10.5), theme::TEXT_DIM);
    r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("{name}, {} x {} pixels\nClick to open it in your paint program", size[0], size[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_have_plain_names() {
        for (tex, name) in [("cha05001i_body_high", "Body"), ("cha05001a_high", "Eyes, mouth"), ("cha05001a_face", "Face"), ("cha05000a_harp", "Hair"), ("cha05001j_met01", "Headgear"), ("p0501f", "2D look"), ("cape_anime", "Cape anime"), ("own_2", "New part"), ("cha01002b_mask", "Mask")] {
            assert_eq!(picture_name(tex), name, "{tex}");
        }
    }
}
