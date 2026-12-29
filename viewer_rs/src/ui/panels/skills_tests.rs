//! The Skills page without a window.

use super::mod_save_tests::{Run, copy};
use crate::ui::panels::skills::*;
use crate::app::Section;
use eframe::egui;
use std::path::Path;

fn project(name: &str) -> Option<Run> {
    let r = Run::new(&format!("skills_{name}"))?;
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
    let mut files: Vec<String> = ["syscmn/panel", "syscmn/panel_line", "syscmn/player_spell", "gamecmn/passive_skill", "gamecmn/skill_param", "gamecmn/spell", "gamecmn/battle_act_text", "gamecmn/ui_text", "ui/panel_3d/panel_icon_conv", "ui/panel_3d/panel_text"]
        .map(|t| format!("game_data/packs/{t}.bxon"))
        .into();
    files.extend(["gamecmn", "ui/panel_3d"].map(|p| format!("game_data/romfs/{p}.pack")));
    let blyt = "game_assets/layouts/arcs/ui/panel_3d/panel_3d/blyt";
    files.extend(["common_3d_up_skill", "common_3d_lw_skill"].map(|l| format!("{blyt}/{l}.bflyt.json")));
    for w in &PARTY {
        files.push(format!("game_data/packs/ui/panel_3d/panel_{}.bxon", w.file));
        files.push(format!("{blyt}/menu_skill_panel_{}_l_3d.bflyt.json", w.layout));
    }
    if files.iter().any(|f| !real.join(f).is_file()) {
        return None;
    }
    copy(&r.root(), &files)?;
    let mut r = r;
    let dirs = r.app.dirs.clone();
    r.app.section = Section::Skills;
    r.app.panels.skills.ensure_loaded(&dirs);
    Some(r)
}

fn first(p: &SkillsPanel, who: usize, want: impl Fn(Give) -> bool) -> (usize, usize) {
    p.tiles(who).iter().filter_map(|t| Some((t.at, t.panel?))).find(|(_, n)| want(p.give(*n))).unwrap()
}

fn is_bonus(g: Give) -> bool {
    matches!(g, Give::Bonus(_))
}

#[test]
fn every_board_is_read_whole() {
    let Some(r) = project("read") else { return };
    let p = &r.app.panels.skills;
    assert!(p.ready());
    let counts: Vec<usize> = (0..PARTY.len()).map(|w| p.tiles(w).len() - 1).collect();
    assert_eq!(counts, [55, 50, 45, 45, 54, 52, 50, 59, 52]);
    for w in 0..PARTY.len() {
        let was = p.retail_tiles(w);
        let tiles = p.tiles(w);
        assert!(tiles[0].panel.is_none() && !p.groups(w).is_empty());
        for t in &tiles[1..] {
            let n = t.panel.unwrap();
            let g = p.give(n);
            assert_ne!(p.name(g), "No name", "{} {}", PARTY[w].name, t.at);
            assert!(!p.about(g).is_empty() && p.group(w, g).is_some(), "{} {}", PARTY[w].name, p.name(g));
            assert_eq!(p.words(w, t.at).is_some(), is_bonus(g), "{} {}", PARTY[w].name, p.name(g));
            assert!(!p.is_changed(w, t, &was) && t.icon < START_ICON && p.owners(g).contains(&w));
            // neighbours are mutual, and really next to it
            for o in &t.near {
                let o = tiles.iter().find(|x| x.at == *o).unwrap();
                assert!(o.near.contains(&t.at));
                assert!((o.pos[0] - t.pos[0]).hypot(o.pos[1] - t.pos[1]) < 50.0);
            }
            if t.secret {
                assert!(t.near.len() >= 4, "{} {}", PARTY[w].name, p.name(g));
            }
        }
        // one tile of each board gives points; Serena's two share it
        assert_eq!(tiles.iter().filter_map(|t| t.panel).filter(|n| p.points(*n) == 10).count(), 1, "{}", PARTY[w].name);
    }
    let flame = p.give(p.tile_at(0, 26).unwrap().panel.unwrap());
    assert_eq!((p.name(flame).as_str(), p.mp(flame)), ("Flame Slash", Some(2)));
    let names: Vec<String> = p.groups(0).into_iter().map(|g| g.1).collect();
    assert_eq!(names, ["Swords", "Greatswords", "Swordmastery", "Luminary"]);
    assert_eq!(p.learned(0)[0], (2, p.choices().iter().find_map(|g| match g { Give::Spell(s) if p.name(*g) == "Frizz" => Some(*s), _ => None }).unwrap()));
    assert!(SkillsPanel::changes_of(&r.root()).panels.is_empty());
}

#[test]
fn each_edit_is_one_step_and_goes_back() {
    let Some(mut r) = project("undo") else { return };
    let p = &mut r.app.panels.skills;
    let start = p.all_bytes();
    let (bonus_at, bonus) = first(p, 0, is_bonus);
    let Give::Bonus(b) = p.give(bonus) else { panic!() };
    let open = p.tiles(0).into_iter().find(|t| !t.secret && t.panel.is_some_and(|n| matches!(p.give(n), Give::Skill(_)))).unwrap();
    let (skill_at, skill) = (open.at, open.panel.unwrap());
    let g = p.give(skill);
    let late = p.tiles(0).iter().filter_map(|t| t.panel).find(|n| p.waits(*n)).unwrap();
    let other_group = p.groups(0).into_iter().map(|x| x.0).find(|x| Some(*x) != p.group(0, g)).unwrap();
    let foreign = p.choices().into_iter().find(|x| matches!(x, Give::Skill(_)) && p.owners(*x) == [6]).unwrap();
    let spell = p.learned(2)[0].1;
    type Do = Box<dyn Fn(&mut SkillsPanel)>;
    let edits: Vec<(&str, Do)> = vec![
        ("cost", Box::new(move |p| p.set_cost(skill, 200, None))),
        ("points", Box::new(move |p| p.set_points(skill, 5, None))),
        ("mp", Box::new(move |p| p.set_mp(g, 33, None))),
        ("weapon", Box::new(move |p| p.set_weapon(g, 7))),
        ("name", Box::new(move |p| p.set_text(g, false, "Wind Mill", None))),
        ("description", Box::new(move |p| p.set_text(g, true, "Two\nlines.", None))),
        ("bonus name", Box::new(move |p| p.set_text(Give::Bonus(b), false, "Power up {amount}", None))),
        ("icon", Box::new(move |p| p.set_icon(skill, 31))),
        ("secret", Box::new(move |p| p.set_secret(0, skill_at, true))),
        ("story", Box::new(move |p| p.set_opens(late, None))),
        ("amount", Box::new(move |p| p.set_amount(b, 321, None))),
        ("words", Box::new(move |p| p.set_words(0, bonus_at, "One\ntwo!", None))),
        ("group", Box::new(move |p| p.set_group(0, g, other_group))),
        ("swap", Box::new(move |p| p.swap(0, skill_at, bonus_at))),
        ("foreign", Box::new(move |p| p.set_give(skill, foreign))),
        ("to a bonus", Box::new(move |p| p.set_give(skill, Give::Bonus(109)))),
        ("levels", Box::new(move |p| p.set_learned(0, vec![(50, 3), (1, spell)], None))),
    ];
    for (name, run) in &edits {
        run(p);
        let new = p.all_bytes();
        assert_ne!(new, start, "{name}");
        assert_eq!(p.steps(), 1, "{name}");
        p.step(true);
        assert!(p.all_bytes() == start, "{name}: undo");
        p.step(false);
        assert!(p.all_bytes() == new, "{name}: redo");
        p.step(true);
    }
    // all of them, and back one by one
    edits.iter().for_each(|(_, run)| run(p));
    while p.can_undo() {
        p.step(true);
    }
    assert!(p.all_bytes() == start && !p.has_unsaved());
    // dragging a number is one step
    let id = Some(egui::Id::unique("drag"));
    (4..9).for_each(|v| p.set_cost(skill, v, id));
    assert_eq!((p.steps(), p.cost(skill)), (1, 8));
    p.step(true);
    assert!(p.all_bytes() == start);
}

#[test]
fn edits_do_what_they_say_and_nothing_else() {
    let Some(mut r) = project("mean") else { return };
    let p = &mut r.app.panels.skills;
    let (bonus_at, bonus) = first(p, 0, is_bonus);
    let Give::Bonus(b) = p.give(bonus) else { panic!() };
    let (skill_at, skill) = first(p, 0, |g| matches!(g, Give::Skill(_)));
    let old = p.give(skill);
    let others = |p: &SkillsPanel| (1..PARTY.len()).map(|w| (p.tiles(w), p.groups(w).iter().map(|g| p.tiles(w).iter().filter_map(|t| t.panel).filter(|n| p.group(w, p.give(*n)) == Some(g.0)).count()).collect::<Vec<_>>())).collect::<Vec<_>>();
    let before = others(p);

    p.set_amount(b, 77, None);
    assert!(p.name(Give::Bonus(b)).contains("77") && p.words(0, bonus_at).unwrap().contains("77"));

    let foreign = p.choices().into_iter().find(|x| matches!(x, Give::Skill(_)) && p.owners(*x) == [6]).unwrap();
    let home = p.group(0, old);
    p.set_give(skill, foreign);
    assert_eq!((p.give(skill), p.group(0, foreign), p.group(0, old)), (foreign, home, None));
    assert_eq!(p.words(0, skill_at), None);
    p.set_give(skill, Give::Bonus(109));
    assert!(p.words(0, skill_at).is_some() && p.group(0, Give::Bonus(109)) == home);
    p.original(0, skill_at);
    assert_eq!((p.give(skill), p.group(0, old), p.words(0, skill_at)), (old, home, None));

    // names and descriptions, with the number the game fills in; the original leaves nothing behind
    let start = p.all_bytes();
    let (name, about) = (p.name(old), p.about(old));
    let names: Vec<String> = p.choices().into_iter().map(|g| p.name(g)).collect();
    p.set_text(old, false, "Wind Mill", None);
    p.set_text(old, true, "Turns \u{e4}nd turns.", None);
    assert_eq!((p.name(old), p.about(old)), ("Wind Mill".into(), "Turns \u{e4}nd turns.".into()));
    let changed = p.choices().into_iter().map(|g| p.name(g)).filter(|n| !names.contains(n)).count();
    assert_eq!(changed, 1);
    p.set_text(Give::Bonus(b), false, "Power up {amount}!", None);
    assert_eq!((p.name(Give::Bonus(b)), p.typed(Give::Bonus(b), false).unwrap()), ("Power up 77!".into(), "Power up {amount}!".into()));
    (0..3).for_each(|_| p.step(true));
    assert!(p.all_bytes() == start && (p.name(old), p.about(old)) == (name.clone(), about));
    p.set_text(old, false, "Wind Mill", None);
    p.set_text(old, false, &name, None);
    assert_eq!((p.name(old), p.typed(old, false)), (name, p.retail_typed(old, false)));

    // Erik's skill in the Hero's hands: he has no such weapon
    let (cobra, sword) = (p.choices().into_iter().find(|g| p.name(*g) == "Cobra Strike").unwrap(), 0);
    assert_eq!((p.weapon(cobra), p.weapon_name(1), p.strange_weapon(0, cobra), p.strange_weapon(1, cobra)), (Some(1), "Knives", Some("Knives"), None));
    p.set_weapon(cobra, sword);
    assert_eq!((p.weapon(cobra), p.strange_weapon(0, cobra)), (Some(sword), None));
    p.step(true);
    assert_eq!(p.weapon(cobra), p.retail_weapon(cobra));

    // places keep their own rules, the tiles take the rest with them
    let secret = p.tiles(0).into_iter().find(|t| t.secret).unwrap();
    let words = p.words(0, bonus_at);
    p.swap(0, bonus_at, secret.at);
    let (a, z) = (p.tile_at(0, bonus_at).unwrap(), p.tile_at(0, secret.at).unwrap());
    assert_eq!((a.panel, a.secret, z.panel, z.secret), (secret.panel, false, Some(bonus), true));
    assert_eq!(p.words(0, secret.at), words);
    p.original(0, bonus_at);
    let was = p.retail_tiles(0);
    let left: Vec<Tile> = p.tiles(0).into_iter().filter(|t| p.is_changed(0, t, &was)).collect();
    assert!(left.is_empty(), "{left:?}");

    let late = p.tiles(0).iter().filter_map(|t| t.panel).find(|n| p.waits(*n)).unwrap();
    p.set_opens(late, None);
    assert!(!p.waits(late));
    p.set_opens(late, Some(400));
    assert!(p.opens(0, late) == Some(400));

    // the group hides its tiles as well: one of them free is enough to free it
    let luminary = p.group(0, p.give(late));
    let all: Vec<usize> = p.tiles(0).iter().filter_map(|t| t.panel).filter(|n| p.group(0, p.give(*n)) == luminary).collect();
    assert!(all.len() > 1 && all.iter().all(|n| p.late(0, *n)));
    let start = p.all_bytes();
    p.set_opens(late, None);
    assert!(!p.late(0, late) && all.iter().filter(|n| **n != late).all(|n| p.late(0, *n)));
    p.set_opens(late, Some(400));
    assert!(p.all_bytes() == start);
    // Flame Slash, which the story leaves alone
    let skill = p.tile_at(0, 26).unwrap().panel.unwrap();
    let old = p.give(skill);
    let home = p.group(0, old);
    p.set_group(0, old, luminary.unwrap());
    assert!(!p.waits(skill) && p.late(0, skill));
    p.set_opens(skill, None);
    assert!(!p.late(0, skill));
    p.set_group(0, old, home.unwrap());
    p.set_opens(late, Some(400));
    assert!(p.late(0, late));
    // an own moment frees the group, and the game's brings everything back
    let start = p.all_bytes();
    p.set_opens(late, Some(653));
    assert_eq!(p.opens(0, late), Some(653));
    assert!(all.iter().filter(|n| **n != late).all(|n| p.opens(0, *n) == p.retail_opens(*n)));
    p.set_opens(late, Some(400));
    assert!(p.all_bytes() == start);
    // Erik's board stays hidden while he has lost his memory
    let erik = p.tiles(1).iter().filter_map(|t| t.panel).find(|n| p.opens(1, *n) == Some(402)).unwrap();
    p.set_opens(erik, None);
    assert!(p.closes(erik) && !p.late(1, erik));
    p.set_opens(erik, p.retail_opens(erik));
    assert!(p.all_bytes() == start);

    p.set_learned(0, vec![(50, 3), (1, 4), (20, 5)], None);
    assert_eq!(p.learned(0), [(1, 4), (20, 5), (50, 3)]);
    assert_eq!(p.learned(1), p.retail_learned(1));
    assert!(others(p) == before);
}

#[test]
fn every_original_button_really_leads_back() {
    let Some(mut r) = project("back") else { return };
    let p = &mut r.app.panels.skills;
    let pool = p.choices();
    for w in 0..PARTY.len() {
        let places: Vec<(usize, usize)> = p.tiles(w).iter().filter_map(|t| Some((t.at, t.panel?))).collect();
        for (i, (at, n)) in places.iter().enumerate() {
            p.set_give(*n, pool[(i * 7 + w) % pool.len()]);
            p.set_cost(*n, 99, None);
            p.swap(w, *at, places[(i * 5 + 3) % places.len()].0);
        }
        // twice: a tile that goes home moves another one
        for _ in 0..2 {
            places.iter().for_each(|(at, _)| p.original(w, *at));
        }
    }
    for w in 0..PARTY.len() {
        let was = p.retail_tiles(w);
        for t in p.tiles(w) {
            assert!(!p.is_changed(w, &t, &was), "{} {}", PARTY[w].name, t.at);
        }
    }
    for (what, was, now) in SkillsPanel::changes_of(&p.root).panels {
        panic!("not saved, so nothing is in the mod: {what} {was} {now}");
    }
}

#[test]
fn a_save_reaches_the_mod_and_my_changes() {
    let Some(mut r) = project("save") else { return };
    let (bonus_at, bonus) = first(&r.app.panels.skills, 0, is_bonus);
    let (_, skill) = first(&r.app.panels.skills, 0, |g| matches!(g, Give::Skill(_)));
    let p = &mut r.app.panels.skills;
    let Give::Bonus(b) = p.give(bonus) else { panic!() };
    p.set_amount(b, 300, None);
    p.set_cost(bonus, 1, None);
    p.set_mp(p.give(skill), 9, None);
    p.set_weapon(p.give(skill), 0);
    p.set_text(p.give(skill), false, "Wind Mill", None);
    p.set_text(p.give(skill), true, "It turns.", None);
    p.set_text(Give::Bonus(b), true, "Makes you strong.", None);
    let mut list = p.learned(0);
    list[0].0 = 1;
    p.set_learned(0, list.clone(), None);
    // the shortcuts work on this page
    r.key(egui::Key::Z, false);
    assert_ne!(r.app.panels.skills.learned(0), list);
    r.key(egui::Key::Z, true);
    assert_eq!(r.app.panels.skills.learned(0), list);
    r.key(egui::Key::S, false);
    r.settle();
    let p = &r.app.panels.skills;
    assert_eq!((p.save_error(), p.has_unsaved()), (None, false), "{} {:?}", p.status, p.rescue().iter().map(|t| t.rel.clone()).collect::<Vec<_>>());

    // read again from the mod
    r.app.panels.skills.reset();
    let dirs = r.app.dirs.clone();
    r.app.panels.skills.ensure_loaded(&dirs);
    let p = &r.app.panels.skills;
    assert_eq!((p.amount(b), p.cost(bonus), p.mp(p.give(skill)), p.learned(0)), (300, 1, Some(9), list));
    assert!(p.words(0, bonus_at).unwrap().contains("300"));

    dqxi_formats::edits::refresh(&r.root()).unwrap();
    let records = dqxi_formats::edits::list(&r.root()).unwrap();
    let cards = crate::ui::change_words::cards(&r.root(), &records);
    let names: Vec<&str> = cards.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["MP costs and weapons of skills", "Names and descriptions of skills", "Skill panels", "Spells learned by level"]);
    let lines: Vec<String> = cards.iter().flat_map(|c| &c.lines).map(|l| format!("{}: {} > {}", l.what, l.was.as_deref().unwrap_or(""), l.now.as_deref().unwrap_or(""))).collect();
    for want in [" MP > 9 MP", "needs: nothing > Swords", "price: ", "amount: ", "Hero: Frizz: level 2 > level 1", ": name: ", "> Wind Mill", ": description: ", "> It turns.", "> Makes you strong."] {
        assert!(lines.iter().any(|l| l.contains(want)), "{want}: {lines:#?}");
    }
    // every card can be taken back, and then the game is as it was
    for c in &cards {
        assert_eq!(c.stuck, None, "{}", c.name);
        let what: Vec<_> = c.undo.iter().map(|(i, e)| (records[*i].record.clone(), e.map(|e| records[*i].record.edits[e].clone()))).collect();
        dqxi_formats::edits::revert_all(&r.root(), &what).unwrap();
    }
    assert!(dqxi_formats::edits::list(&r.root()).unwrap().is_empty());
}

#[test]
fn unsaved_skills_survive_a_crash() {
    let Some(mut r) = project("crash") else { return };
    let (at, bonus) = first(&r.app.panels.skills, 0, is_bonus);
    let p = &mut r.app.panels.skills;
    p.set_words(0, at, "Kept!", None);
    p.set_cost(bonus, 42, None);
    let kept = p.rescue();
    assert_eq!(kept.len(), 2);
    p.reset();
    let dirs = r.app.dirs.clone();
    let p = &mut r.app.panels.skills;
    kept.iter().for_each(|t| p.put_back(&dirs, t).unwrap());
    assert_eq!((p.words(0, at).as_deref(), p.cost(bonus)), (Some("Kept!"), 42));
    assert!(p.has_unsaved() && p.can_undo());
}

#[test]
fn looking_at_the_page_changes_nothing() {
    let Some(mut r) = project("look") else { return };
    r.page = Some(show);
    for w in 0..PARTY.len() {
        for t in r.app.panels.skills.tiles(w).into_iter().filter(|t| t.panel.is_some()) {
            r.app.panels.skills.open(w, t.at);
            r.frame(vec![]);
        }
        r.app.panels.skills.view.tab = crate::ui::panels::skills_view::Tab::Levels;
        r.frame(vec![]);
    }
    assert!(!r.app.panels.skills.has_unsaved() && !r.app.panels.skills.can_undo());
}

/// Another game version puts other files in place and then loads everything again.
#[test]
fn the_page_follows_the_game_version() {
    let Some(mut r) = project("version") else { return };
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let Ok(list) = std::fs::read(real.join("versions/original/version.json")) else { return };
    let list: serde_json::Value = serde_json::from_slice(&list).unwrap();
    if dqxi_formats::game_version::active(real) == "original" {
        return;
    }
    r.page = Some(show);
    r.settle();
    let (words, place) = r.app.panels.skills.view.shown();
    let flame = |r: &Run| {
        let p = &r.app.panels.skills;
        p.name(p.give(p.tile_at(0, 26).unwrap().panel.unwrap()))
    };
    assert_eq!((flame(&r).as_str(), words[2].as_str(), place.is_some()), ("Flame Slash", "Locked", true));
    for f in ["game_data/packs/gamecmn/battle_act_text.bxon", "game_data/packs/ui/panel_3d/panel_text.bxon", "game_assets/layouts/arcs/ui/panel_3d/panel_3d/blyt/common_3d_lw_skill.bflyt.json"] {
        let blob = dqxi_formats::game_version::blob_path(real, list["files"][f].as_str().unwrap());
        std::fs::copy(blob, r.root().join(f)).unwrap();
    }
    r.app.reload_all();
    r.app.section = Section::Skills;
    r.settle();
    let dirs = r.app.dirs.clone();
    r.app.panels.skills.ensure_loaded(&dirs);
    r.settle();
    let (now, moved) = r.app.panels.skills.view.shown();
    assert_eq!((flame(&r).as_str(), now[2].as_str()), ("\u{304b}\u{3048}\u{3093}\u{65ac}\u{308a}", "\u{672a}\u{958b}\u{653e}"));
    assert!(moved.is_some() && moved != place);
    // the readings of the Japanese texts can be typed, and nothing gets lost on the way
    let p = &mut r.app.panels.skills;
    let g = p.give(p.tile_at(0, 26).unwrap().panel.unwrap());
    assert_eq!(p.typed(g, false).unwrap(), "\u{304b}\u{3048}\u{3093}{ruby:\u{65ac}|\u{304e}}\u{308a}");
    p.set_text(g, false, "{ruby:\u{65ac}|\u{304e}}\u{308a}", None);
    assert_eq!((p.name(g).as_str(), p.typed(g, false).unwrap().as_str()), ("\u{65ac}\u{308a}", "{ruby:\u{65ac}|\u{304e}}\u{308a}"));
    for g in p.choices() {
        for about in [false, true] {
            let t = p.typed(g, about).unwrap();
            assert!(!t.chars().any(|c| c.is_control() && c != '\n'), "{t:?}");
        }
    }
}
