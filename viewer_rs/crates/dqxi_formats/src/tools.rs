//! Runs a ported `tools/<module>.py` command in-process: same stdout, stderr and exit code as
//! `python -m tools.<module> ...` (RP3d part 2). The editor's tool jobs and `dqxi tool` call this.

use std::path::Path;

use crate::level_tools::{self as lt, Exit};

/// What a Python tool run printed and returned.
#[derive(Clone, Debug, Default)]
pub struct ToolOut {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

/// The modules `run` handles ("tools.level_settings" and "tools/level_settings.py" both name one).
pub const PORTED: [&str; 34] = [
    "effect2d", "level_settings", "level_music", "collision_gen", "new_map", "level_map_image", "npc_talk", "field_anim_map", "script_build",
    "level_events", "item_icon", "weapon_model", "level_model", "monster_import", "character_import", "model_import", "model_patch",
    "bch_texture_patch", "asset_replace", "custom_room", "check_armv6k", "code_edit", "game_version", "luma_check", "export_mod",
    "playtest_build", "azahar_install", "event_actions", "preview_cache", "emu", "face_expressions",
    "verify_assets", "verify_model_textures", "export_glb",
];

/// The bare module name of "tools.x", "tools/x.py" or "x".
pub fn module_name(module: &str) -> &str {
    let m = module.trim_end_matches(".py");
    let m = m.rsplit(['/', '\\']).next().unwrap_or(m);
    m.strip_prefix("tools.").unwrap_or(m)
}

/// True when `run` handles this module in Rust.
pub fn handles(module: &str) -> bool {
    PORTED.contains(&module_name(module))
}

fn prog(module: &str) -> String {
    match module {
        "new_map" | "npc_talk" => format!("{module}.py"),
        m => format!("{m}.py"),
    }
}

/// `python -m tools.<module> <args>` with the project at `root`.
pub fn run(root: &Path, module: &str, args: &[String], stdin: Option<&str>) -> ToolOut {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let name = module_name(module);
    if name == "effect2d" {
        return crate::level_extras::run_cli(&root, args);
    }
    if name == "check_armv6k" {
        return crate::check_armv6k::run_cli(&root, args);
    }
    if name == "code_edit" {
        return crate::code_edit::run_cli(&root, args, stdin);
    }
    if name == "game_version" {
        return crate::game_version::run_cli(&root, args);
    }
    if name == "luma_check" {
        return crate::luma_check::run_cli(&root, args);
    }
    if name == "preview_cache" {
        return crate::preview_cache::run_cli(&root, args);
    }
    if name == "emu" {
        return crate::emu::run_cli(&root, args);
    }
    if name == "face_expressions" {
        return crate::faces::run_cli(&root, args);
    }
    if name == "export_glb" {
        return crate::glb_export::run_cli(&root, args);
    }
    if name == "verify_assets" {
        return crate::verify::assets_cli(&root, args);
    }
    if name == "verify_model_textures" {
        return crate::verify::model_textures_cli(&root, args);
    }
    if name == "export_mod" {
        return crate::export_mod::run_cli(&root, args);
    }
    if name == "playtest_build" {
        return crate::playtest_build::run_cli(&root, args);
    }
    if name == "azahar_install" {
        return crate::azahar::run_install_cli(&root, args);
    }
    if name == "event_actions" {
        return crate::event_actions::run_cli(&root, args);
    }
    if name == "asset_replace" {
        // the editor asset workflow (its ported families; `asset_replace::handles` says which)
        return match crate::asset_replace::run(&root, args) {
            Ok(o) => {
                let lines = |v: &[String]| v.iter().map(|l| format!("{l}\n")).collect::<String>();
                ToolOut { stdout: lines(&o.stdout), stderr: lines(&o.stderr), code: o.code }
            }
            Err(msg) => ToolOut { stdout: String::new(), stderr: format!("usage: asset_replace.py\nasset_replace.py: error: {msg}\n"), code: 2 },
        };
    }
    let res = match name {
        "level_settings" => lt::cmd_level_settings(&root, args),
        "level_music" => lt::cmd_level_music(&root, args),
        "collision_gen" => lt::cmd_collision_gen(&root, args),
        "new_map" => lt::cmd_new_map(&root, args),
        "level_map_image" => crate::level_map_image::cmd(&root, args),
        "npc_talk" => crate::npc_talk::cmd(&root, args),
        "field_anim_map" => crate::field_anim::cmd(&root, args),
        "script_build" => crate::script_build::cmd(&root, args),
        "level_events" => crate::level_events::cmd(&root, args),
        "item_icon" => crate::model_tools::cmd_item_icon(&root, args),
        "weapon_model" => crate::model_tools::cmd_weapon_model(&root, args),
        "level_model" => crate::model_tools::cmd_level_model(&root, args),
        "monster_import" => crate::gltf_import::cmd_monster_import(&root, args, stdin),
        "character_import" => crate::gltf_import::cmd_character_import(&root, args, stdin),
        "model_import" => crate::bch_edit::cmd_model_import(&root, args),
        "model_patch" => crate::bch_edit::cmd_model_patch(&root, args),
        "bch_texture_patch" => crate::bch_edit::cmd_bch_texture_patch(&root, args),
        "custom_room" => crate::custom_room::cmd(&root, args),
        other => Err(Exit::Err(format!("No module named tools.{other} (not ported to Rust)"))),
    };
    match res {
        Ok(stdout) => ToolOut { stdout, stderr: String::new(), code: 0 },
        Err(Exit::Sys(msg)) => ToolOut { stdout: String::new(), stderr: msg + "\n", code: 1 },
        Err(Exit::Usage(msg)) => ToolOut { stdout: String::new(), stderr: format!("usage: {}\n{}: error: {msg}\n", prog(name), prog(name)), code: 2 },
        Err(Exit::Code(stdout, code)) => ToolOut { stdout, stderr: String::new(), code },
        Err(Exit::Err(msg)) => {
            // the exception class Python names for an OSError text ("[Errno 2] ...")
            let class = if msg.starts_with("[Errno 2]") { "FileNotFoundError" } else if msg.starts_with("[Errno 13]") { "PermissionError" } else { "Error" };
            // a message that already names its class ("ValueError: ...")
            let named = msg.split_once(": ").is_some_and(|(c, _)| {
                !c.is_empty() && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') && (c.ends_with("Error") || c == "error" || c.ends_with("Exception"))
            });
            let text = if named { msg.clone() } else { format!("{class}: {msg}") };
            ToolOut { stdout: String::new(), stderr: format!("Traceback (most recent call last):\n{text}\n"), code: 1 }
        }
    }
}

/// `run` that keeps what was printed before a failure (a tool printing lines and then failing).
pub fn run_args(root: &Path, module: &str, args: &[&str]) -> ToolOut {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    run(root, module, &args, None)
}
