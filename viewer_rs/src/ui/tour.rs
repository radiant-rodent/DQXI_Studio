//! In-editor project tour: a small window that walks through the sections in order, switching
//! the editor to each one as it explains it. Started from Help > Tour, or
//! on launch with `DQXI_TOUR=1`. The long-form version is docs/reference/PROJECT_TOUR.md.

use eframe::egui;

use crate::app::Section;
use crate::theme;

pub struct Step {
    pub section: Section,
    pub title: &'static str,
    pub body: &'static str,
}

pub const STEPS: &[Step] = &[
    Step {
        section: Section::Overview,
        title: "Welcome to DQXI Studio",
        body: "This editor changes Dragon Quest XI for the 3DS: places, characters, items, monsters, text, pictures and more. Saving puts your changes into your mod; the original game is never touched. The tour opens each page as it explains it.",
    },
    Step {
        section: Section::Editor,
        title: "Places",
        body: "Open a town, a dungeon or a field, pick people, chests and exits, move them and change what they say. Music and battles belong to the level too. Press 3D or 2D to switch between the two versions of a place.",
    },
    Step {
        section: Section::Items,
        title: "Items and equipment",
        body: "Names, descriptions, prices, icons and what every item does. \"+ New Item\" makes one of your own.",
    },
    Step {
        section: Section::Shops,
        title: "Shops",
        body: "What every shop sells, its prices and what the shopkeeper says.",
    },
    Step {
        section: Section::Skills,
        title: "Skills and spells",
        body: "The skill boards as the game shows them: what each tile teaches, what it costs, its name and description, and who learns which spell at which level.",
    },
    Step {
        section: Section::Monsters,
        title: "Monsters",
        body: "Stats, weaknesses, rewards and how a monster fights. You can make new ones as well.",
    },
    Step {
        section: Section::Quests,
        title: "Quests",
        body: "What the player has to do, the reward and who gives the quest.",
    },
    Step {
        section: Section::Recipes,
        title: "Recipes",
        body: "What can be forged, from what, and in which recipe book it is.",
    },
    Step {
        section: Section::Titles,
        title: "Titles",
        body: "The accolades the game hands out and the titles of the party members.",
    },
    Step {
        section: Section::Dialogues,
        title: "Dialogue",
        body: "Every line of the game in its own talk window. Lines that do not fit are marked.",
    },
    Step {
        section: Section::Tables,
        title: "All tables",
        body: "The lists the game is made of, for everything that has no page of its own.",
    },
    Step {
        section: Section::Textures,
        title: "Pictures",
        body: "Look at every picture of the game and put your own in its place.",
    },
    Step {
        section: Section::Models,
        title: "3D models",
        body: "Characters, monsters and objects. Open them in Blender, change them and bring them back.",
    },
    Step {
        section: Section::Audio,
        title: "Music and sound",
        body: "Listen to every track and swap one for your own.",
    },
    Step {
        section: Section::Layouts,
        title: "Menus",
        body: "The menus and windows of both screens. Move, resize or reword their parts.",
    },
    Step {
        section: Section::Scripts,
        title: "Scripts",
        body: "The scripts that run the story and its events, as readable text. For people who like to program.",
    },
    Step {
        section: Section::Code,
        title: "Game code",
        body: "The program of the game in readable form. You need it only for changes that no other page can make.",
    },
    Step {
        section: Section::Search,
        title: "Find anything",
        body: "Looks through names, dialogue and files of the whole game at once. Ctrl+F opens it from anywhere.",
    },
    Step {
        section: Section::Playtest,
        title: "Play and export",
        body: "Play starts the game with your mod; with a level open it starts right there. Export builds the mod for a real 3DS or 2DS.",
    },
];

#[derive(Default)]
pub struct Tour {
    /// Index into STEPS while the tour is open.
    pub step: Option<usize>,
    /// The step whose page was opened: after that the user is free to look at another one.
    pub opened: Option<usize>,
}

impl Tour {
    pub fn start(&mut self) {
        self.step = Some(0);
        self.opened = None;
    }

    /// Draws the tour window and moves the editor to the current step's section.
    pub fn show(&mut self, ctx: &egui::Context, section: &mut Section) {
        let Some(i) = self.step else { return };
        let step = &STEPS[i.min(STEPS.len() - 1)];
        if self.opened != Some(i) {
            self.opened = Some(i);
            *section = step.section;
        }
        let mut open = true;
        let mut next = Some(i);
        crate::ui::window::AppWindow::floating("project_tour", "Tour")
            .subtitle(format!("Step {} of {}", i + 1, STEPS.len()))
            .width(380.0)
            .order(egui::Order::Foreground)
            .placement(crate::ui::window::Placement::Screen(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -40.0)))
            .show(ctx, &mut open, |ui| {
                ui.label(theme::heading(step.title));
                ui.add_space(4.0);
                ui.label(step.body);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(i > 0, egui::Button::new("Back")).clicked() {
                        next = Some(i - 1);
                    }
                    if i + 1 < STEPS.len() {
                        if ui.add(theme::filled_button("Next", theme::ACCENT)).clicked() {
                            next = Some(i + 1);
                        }
                    } else if ui.add(theme::filled_button("Finish", theme::ACCENT)).clicked() {
                        next = None;
                    }
                    if crate::ui::widgets::btn(ui, "Skip tour").clicked() {
                        next = None;
                    }
                });
            });
        self.step = if open { next } else { None };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_opens_its_page_once() {
        let (ctx, mut tour, mut section) = (egui::Context::default(), Tour::default(), Section::Items);
        tour.start();
        let draw = |tour: &mut Tour, section: &mut Section| {
            ctx.run_ui(Default::default(), |ui| tour.show(&ui.ctx().clone(), section)).textures_delta.clear();
        };
        draw(&mut tour, &mut section);
        assert_eq!(section, STEPS[0].section);
        section = Section::Playtest; // the user clicks another page
        draw(&mut tour, &mut section);
        assert_eq!(section, Section::Playtest);
        tour.step = Some(1);
        draw(&mut tour, &mut section);
        assert_eq!(section, STEPS[1].section);
    }

    #[test]
    fn every_section_with_content_is_in_the_tour_once() {
        let mut seen = std::collections::HashSet::new();
        for s in STEPS {
            assert!(seen.insert(s.section), "{:?} appears twice", s.section);
            assert!(!s.body.is_empty() && !s.title.is_empty());
        }
        assert_eq!(STEPS[0].section, Section::Overview);
        assert_eq!(STEPS.last().unwrap().section, Section::Playtest);
    }
}
