//! `dqxi` — the Rust replacement for the project's Python tools (docs/agents/RUST_PORT_PLAN.md).
//! Subcommands take the same arguments as the Python tool they replace.

/// The setup and the imports allocate on all cores at once, which the Windows heap is slow at.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

use dqxi_formats::paths::Shown;
use std::path::PathBuf;
use std::time::Instant;

use dqxi_formats::{extract, paths};

pub mod setup;

const USAGE: &str = "\
dqxi <command> [options]          (global: --root <repo>  --workers <n>)

  extract-rom [ROM] [OUT] [--rom ROM] [--out OUT]
        unpack the cartridge into original/        (replaces tools/extract_rom.py)
  extract-game-data [--raw] [--packs] [--all]
        RomFS tree + every PACK/PACA member         (replaces tools/extract_game_data.py)
  extract-arcs [--source DIR] [--out DIR]
        explode the SARC (.arc) UI archives         (replaces tools/extract_arcs.py)
  convert [--textures] [--layouts] [--scripts] [--tables] [--audio] [--models] [--all]
  pictures                              (after convert: item icons, 2D sprites, banners)
        standard-format assets into game_assets/    (replaces tools/convert_assets.py;
        families are ported one by one, the rest are reported as not ported yet)
  decompile-scripts (--all | FILE.cnut [-o OUT])
        Squirrel bytecode -> editable source + audit  (replaces tools/squirrel_decompile.py)
  model-maps [--out DIR]
        per-draw material / skin manifests          
  maps-export [--all] [--only ID] [--limit N]
        level3d packs -> game_assets/maps scenes    (replaces tools/map_tool.py export)
  model-names    model / area name indexes          (replaces tools/build_model_names.py)
  audio-catalog  OST + jingle catalogue             (replaces tools/audio_catalog.py)
  face-expressions  face animation catalogue        (replaces tools/face_expressions.py scan)
  setup check | set-rom PATH | set-toolkit PATH | translate original|wtt|en | run [--redo] [--only ID ...]
        first-run setup, the wizard's backend      (replaces tools/setup_project.py)
  table save-mod TABLE --patched FILE [--mod DIR]
        rebuild a table's pack into mod/romfs       (replaces tools/table_edit.py save-mod)
  item-catalog [--table FILE]  item_catalog.json + item_names.json (replaces tools/item_catalog.py)
  drop-row-users  levels per fixed_drop_param row  (replaces tools/drop_row_users.py)
  slot-info      level slots free for new maps      (replaces tools/slot_info.py)
  version [status [--json] | use NAME | import NAME [--from PATCH.zip] [--use]]
        which game the project reads: original, wtt (World Tree Translation), en, or a patch of your own
  table-extend editor (map|item|monster|chest|status) [DONOR] [NAME] [--gold N] [--coins N]
  table-extend (add-map DONOR NAME | add-item ROW NAME | add-monster ROW NAME | add-chest ITEM_ROW COUNT) MOD [--code CODE.bin]
        new ids by table growth                     (replaces tools/table_extend.py)
  bxon-grow --table T [--rows N] [--from-row N] [--at N] [--set F=V ...] [--pointer-offsets A,B] [--row-size N] [--out F] [--save-mod]
        add rows to a BXON table                    (replaces tools/bxon_grow.py)
  save-ext install CODE.bin OUT                     (tools/save_ext.py install, for checks)
  blz (-c [--overlap] | -d) IN OUT
        BLZ compress / decompress                   (replaces tools/blz.py -c / -d)
  disasm [INPUT_BIN] [OUT_DIR]
        game code -> asm/ (capstone)                (replaces tools/disasm.py)
  text (tags | banks [--grep T] [--limit N] | export [--only KEY ...] [--no-csv] [--out DIR]
        | import --bank KEY --json FILE [--out FILE] | save-mod --bank KEY --json FILE [--mod DIR]
        | verify [--bank KEY] [--limit N])
        text banks: dump, rebuild, stage            (replaces tools/text_tool.py)
  asset-replace (inspect | export | replace) --family (texture | layout) --asset A [--file F] [--out DIR]
        [--stage] [--preview] [--allow-resize] [--mod DIR] [--json]
        editor asset round trip                     (replaces tools/asset_replace.py for these families)
  layout (rebuild JSON --out F | add-pane INPUT --copy P --name N --out F [--base BFLYT] | verify [--limit N])
        BFLYT / BFLAN writer                        (replaces tools/layout_tool.py rebuild / add-pane / verify)
  texture (rebuild PNG --out F [--orig BFLIM] | verify [--limit N])
        BFLIM encoder incl. ETC1                    (replaces tools/texture_tool.py rebuild / verify)
  npc-ie dump --region N --char N   one NPC's talk tree as JSON (replaces tools/npc_ie_edit.py dump)
  tool tools.script_build (compile | pack | verify | index) ...
        Squirrel compiler + assembler               (replaces tools/script_build.py; also level_events and the
        level tools through `dqxi tool tools.<module>`)
  bcstm-encode --template T.bcstm --wav W.wav --out O.bcstm [--codec dspadpcm|pcm16]
        WAV -> BCSTM in a retail stream's layout     (replaces tools/bcstm_encode.py)
  script-parity-dump OUT.json [--extra DIR] [--only AREA,AREA]
        per-script builds for tools/parity_scripts.py (developer)
  fonts-export [--font STEM] [--out DIR]
        BFFNT glyph sheets + glyph maps             (replaces tools/font_tool.py export)
  editor-data    Add-menu donors (3D, 2D) + script links (replaces map_tool.py donors, map2d.py donors2d, script_links.py)
  map-index [--only free_flags|npc_usage|encounters|entity_models|level_labels]
        Level Editor indexes in game_assets/maps    (replaces free_flags.py, npc_usage.py, encounters.py,
        entity_table.py, level_labels.py)
  map2d [export | only2d | refresh-objects]
        2D-mode maps, tile maps, scene2d.json        (replaces tools/map2d.py export / only2d / refresh-objects)
  table-titles   readable table names               (replaces tools/table_titles.py)
  layout-catalog layout_catalog.json                (replaces tools/build_layout_catalog.py)
  anim-compat
        which animations fit which rig              (replaces tools/anim_compat.py)
";

/// Minimal argument reader: flags, `--key value`, and positionals in order.
struct Args {
    items: Vec<String>,
}

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        match self.items.iter().position(|a| a == name) {
            Some(i) => {
                self.items.remove(i);
                true
            }
            None => false,
        }
    }

    fn value(&mut self, name: &str) -> Option<String> {
        let i = self.items.iter().position(|a| a == name)?;
        if i + 1 >= self.items.len() {
            return None;
        }
        self.items.remove(i);
        Some(self.items.remove(i))
    }

    fn positional(&mut self) -> Option<String> {
        let i = self.items.iter().position(|a| !a.starts_with("--"))?;
        Some(self.items.remove(i))
    }

    fn finish(self) -> Result<(), String> {
        if self.items.is_empty() { Ok(()) } else { Err(format!("unexpected arguments: {}", self.items.join(" "))) }
    }
}

fn run(items: Vec<String>) -> Result<(), String> {
    let mut args = Args { items };
    let root_arg = args.value("--root");
    let root = paths::project_root(root_arg.as_deref());
    let workers = args.value("--workers").and_then(|w| w.parse::<usize>().ok());
    rayon::ThreadPoolBuilder::new()
        .num_threads(workers.unwrap_or(0))
        .build_global()
        .map_err(|e| e.to_string())?;
    let Some(cmd) = args.positional() else {
        print!("{USAGE}");
        return Ok(());
    };
    let started = Instant::now();
    let log = |s: String| println!("{s}");
    if cmd == "setup" {
        let code = setup::main(&root, workers, &args.items);
        std::process::exit(code);
    }
    match cmd.as_str() {
        "extract-rom" => {
            let opt_rom = args.value("--rom");
            let opt_out = args.value("--out");
            let pos_rom = args.positional();
            let pos_out = args.positional();
            args.finish()?;
            let rom = opt_rom.or(pos_rom).map(PathBuf::from).unwrap_or_else(|| paths::rom(&root));
            let out = opt_out.or(pos_out).map(PathBuf::from).unwrap_or_else(|| root.join("original"));
            let mut l = |s: String| println!("{s}");
            extract::extract_rom(&rom, &out, &mut l).map_err(|e| format!("Error during ROM extraction: {e}"))?;
        }
        "extract-game-data" => {
            let raw = args.flag("--raw");
            let packs = args.flag("--packs");
            let all = args.flag("--all");
            args.finish()?;
            let none = !(raw || packs || all);
            let opts = extract::GameDataOptions { raw: raw || all || none, packs: packs || all || none };
            extract::extract_game_data(&root, opts, &log).map_err(|e| e.to_string())?;
        }
        "extract-arcs" => {
            let source = args.value("--source").map(PathBuf::from).unwrap_or_else(|| root.join("game_data").join("packs"));
            let out = args.value("--out").map(PathBuf::from).unwrap_or_else(|| root.join("game_data").join("arcs"));
            args.finish()?;
            extract::extract_arcs(&root, &source, &out, &log).map_err(|e| e.to_string())?;
        }
        "convert" => {
            let all = args.flag("--all");
            let mut selected: Vec<String> = dqxi_formats::convert::FAMILIES
                .iter()
                .filter(|f| args.flag(&format!("--{f}")))
                .map(|f| f.to_string())
                .collect();
            args.finish()?;
            if all || selected.is_empty() {
                selected = dqxi_formats::convert::FAMILIES.iter().map(|f| f.to_string()).collect();
            }
            let skipped = dqxi_formats::convert::convert(&root, &selected, &log).map_err(|e| e.to_string())?;
            if !skipped.is_empty() {
                eprintln!("not ported yet: {}", skipped.join(", "));
            }
        }
        "decompile-scripts" => {
            let all = args.flag("--all");
            let output = args.value("-o").or_else(|| args.value("--output")).map(PathBuf::from);
            let file = args.positional();
            args.finish()?;
            if all {
                let errors = dqxi_formats::squirrel::decompile_all(&root, &log).map_err(|e| e.to_string())?;
                if errors > 0 {
                    return Err(format!("{errors} scripts failed"));
                }
            } else {
                let file = PathBuf::from(file.ok_or("give a .cnut file or --all")?);
                let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
                let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let (text, _) = dqxi_formats::squirrel::decompile_bytes(&bytes, &name)?;
                match output {
                    Some(o) => std::fs::write(o, text).map_err(|e| e.to_string())?,
                    None => print!("{text}"),
                }
            }
        }
        "model-maps" => {
            let out = args.value("--out").map(PathBuf::from).unwrap_or_else(|| root.join("game_assets").join("models"));
            args.finish()?;
            dqxi_formats::h3d::write_maps(&root, &out, &log).map_err(|e| e.to_string())?;
        }
        "maps-export" => {
            let _ = args.flag("--all");
            let only = args.value("--only");
            let limit = args.value("--limit").map(|v| v.parse::<usize>().map_err(|e| e.to_string())).transpose()?;
            args.finish()?;
            let errors = dqxi_formats::maps::export_maps(&root, only.as_deref(), limit, &log).map_err(|e| e.to_string())?;
            if errors > 0 {
                return Err(format!("{errors} maps failed"));
            }
        }
        "model-names" => {
            args.finish()?;
            dqxi_formats::catalogs::build_model_names(&root, &log).map_err(|e| e.to_string())?;
        }
        "table" => {
            let sub = args.positional().ok_or("give a table subcommand (save-mod)")?;
            match sub.as_str() {
                "save-mod" => {
                    let patched = PathBuf::from(args.value("--patched").ok_or("--patched FILE is required")?);
                    let mod_dir = args.value("--mod").map(PathBuf::from);
                    let table = args.positional().ok_or("give the table, e.g. syscmn/item.json")?;
                    args.finish()?;
                    let data = std::fs::read(&patched).map_err(|_| format!("missing patched table {}", patched.shown()))?;
                    let line = dqxi_formats::modfs::save_mod(&root, &table, &data, mod_dir.as_deref())?;
                    println!("{line}");
                    println!("export it with: dqxi tool export_mod --target luma   (see docs/reference/REBUILD.md)");
                }
                "values" => {
                    // every named field of every row, then the SHA-256 after rewriting each scalar with its own value
                    let table = args.positional().ok_or("give the table, e.g. syscmn/item.json")?;
                    args.finish()?;
                    let s = dqxi_formats::table::Schemas::load(&root)?;
                    let src = root.join("game_data/packs").join(std::path::Path::new(&table).with_extension("bxon"));
                    let mut t = dqxi_formats::table::Table::new(&s, &table, std::fs::read(&src).map_err(|e| e.to_string())?)?;
                    let fields = t.fields().to_vec();
                    let mut rows = vec![];
                    for r in 0..t.len() {
                        let mut row = vec![];
                        for f in &fields {
                            row.push(match t.read(r, f) {
                                Ok(dqxi_formats::table::Val::Int(i)) => dqxi_formats::json::Py::Int(i),
                                Ok(dqxi_formats::table::Val::Float(x)) => dqxi_formats::json::Py::Float(x),
                                Ok(dqxi_formats::table::Val::Str(x)) => dqxi_formats::json::Py::Str(x),
                                Err(_) => dqxi_formats::json::Py::Null,
                            });
                            if f.kind != "string"
                                && let Ok(v) = t.read(r, f) {
                                    t.write(r, f, &v)?;
                                }
                        }
                        rows.push(dqxi_formats::json::Py::List(row));
                    }
                    let mut out = dqxi_formats::json::Py::dict();
                    out.set("rows", dqxi_formats::json::Py::List(rows)).set("rewritten_sha256", dqxi_formats::codebin::sha(&t.raw));
                    println!("{}", dqxi_formats::json::dumps_compact(&out, false));
                }
                other => return Err(format!("unknown table subcommand {other:?}")),
            }
        }
        "item-catalog" => {
            let table = args.value("--table").map(PathBuf::from);
            args.finish()?;
            println!("{}", dqxi_formats::editor_index::item_catalog(&root, table.as_deref())?);
        }
        "drop-row-users" => {
            args.finish()?;
            println!("{}", dqxi_formats::editor_index::drop_row_users(&root)?);
        }
        "slot-info" => {
            args.finish()?;
            println!("{}", dqxi_formats::editor_index::slot_info(&root)?);
        }
        "version" => {
            let mut rest = vec![];
            let source = args.value("--from");
            let flags = [args.flag("--json").then_some("--json"), args.flag("--use").then_some("--use")];
            while let Some(a) = args.positional() {
                rest.push(a);
            }
            args.finish()?;
            rest.extend(source.into_iter().flat_map(|f| ["--from".to_string(), f]));
            rest.extend(flags.into_iter().flatten().map(String::from));
            let out = dqxi_formats::game_version::run_cli(&root, &rest);
            print!("{}", out.stdout);
            if out.code != 0 {
                return Err(out.stderr.trim().trim_start_matches("error: ").to_string());
            }
        }
        "table-extend" => {
            use dqxi_formats::table_extend as te;
            let sub = args.positional().ok_or("give a table-extend subcommand")?;
            let gold = args.value("--gold").map(|v| v.parse::<u32>().map_err(|e| e.to_string())).transpose()?.unwrap_or(0);
            let coins = args.value("--coins").map(|v| v.parse::<u32>().map_err(|e| e.to_string())).transpose()?.unwrap_or(0);
            let code = args.value("--code").map(PathBuf::from);
            let a = args.positional();
            let b = args.positional();
            let c = args.positional();
            args.finish()?;
            let int = |s: &Option<String>| -> Result<usize, String> { s.as_deref().ok_or("missing argument")?.parse::<usize>().map_err(|e| e.to_string()) };
            if sub == "editor" {
                let what = a.ok_or("give map, item, monster, chest or status")?;
                let r = match what.as_str() {
                    "status" => te::editor_status(&root),
                    "map" => te::editor_add_map(&root, b.as_deref().unwrap_or(""), c.as_deref().unwrap_or("")),
                    "item" => int(&b).and_then(|d| te::editor_add_item(&root, d, c.as_deref().unwrap_or(""))),
                    "chest" => int(&b).and_then(|d| {
                        let n = c.as_deref().filter(|s| !s.is_empty()).map(|s| s.parse::<u32>().map_err(|e| e.to_string())).transpose()?.unwrap_or(1);
                        te::editor_add_chest(&root, d as u32, n, gold, coins)
                    }),
                    "monster" => int(&b).and_then(|d| te::editor_add_monster(&root, d, c.as_deref().unwrap_or(""))),
                    "delete-monster" => int(&b).and_then(|d| te::editor_delete_monster(&root, d)),
                    other => Err(format!("unknown editor target {other:?}")),
                };
                match r {
                    Ok(rep) => println!("{}", dqxi_formats::json::dumps_compact(&rep, false)),
                    Err(e) => {
                        eprintln!("error: {e}");
                        std::process::exit(1);
                    }
                }
            } else {
                let mod_dir = PathBuf::from(c.ok_or("give the mod folder")?);
                let ctx = te::Ctx::new(&root, &mod_dir, None);
                let rep = match sub.as_str() {
                    "add-map" => ctx.add_map(a.as_deref().unwrap_or(""), b.as_deref().unwrap_or(""), code.as_deref())?,
                    "add-item" => ctx.add_item(int(&a)?, b.as_deref().unwrap_or(""), code.as_deref())?,
                    "add-monster" => ctx.add_monster(int(&a)?, b.as_deref().unwrap_or(""), code.as_deref())?,
                    "add-chest" => ctx.add_chest(int(&a)? as u32, int(&b)? as u32, code.as_deref(), gold, coins)?,
                    other => return Err(format!("unknown table-extend subcommand {other:?}")),
                };
                println!("{}", dqxi_formats::json::dumps_utf8_with_indent(&rep, 1));
            }
        }
        "bxon-grow" => {
            let num = |v: Option<String>, d: i64| -> Result<i64, String> { v.map(|x| x.parse::<i64>().map_err(|e| e.to_string())).transpose().map(|o| o.unwrap_or(d)) };
            let table = args.value("--table").ok_or("--table is required")?;
            let rows = num(args.value("--rows"), 1)? as usize;
            let from_row = num(args.value("--from-row"), -1)?;
            let at = num(args.value("--at"), -1)?;
            let mut set = vec![];
            while let Some(v) = args.value("--set") {
                set.push(v);
            }
            let pointer_offsets = args
                .value("--pointer-offsets")
                .map(|v| v.split(',').map(|x| x.trim().parse::<usize>().map_err(|e| e.to_string())).collect::<Result<Vec<_>, _>>())
                .transpose()?;
            let row_size = args.value("--row-size").map(|v| v.parse::<usize>().map_err(|e| e.to_string())).transpose()?;
            let out = args.value("--out").map(PathBuf::from);
            let save_mod = args.flag("--save-mod");
            args.finish()?;
            let a = dqxi_formats::bxon_grow::GrowArgs { table, rows, from_row, at, set, pointer_offsets, row_size, out, save_mod };
            for line in dqxi_formats::bxon_grow::grow_cli(&root, &a)? {
                println!("{line}");
            }
        }
        "save-ext" => {
            let sub = args.positional().ok_or("give install")?;
            let input = PathBuf::from(args.positional().ok_or("give CODE.bin")?);
            let output = PathBuf::from(args.positional().ok_or("give OUT")?);
            args.finish()?;
            if sub != "install" {
                return Err(format!("unknown save-ext subcommand {sub:?}"));
            }
            let (code, log) = dqxi_formats::save_ext::install(&std::fs::read(&input).map_err(|e| e.to_string())?)?;
            std::fs::write(&output, code).map_err(|e| e.to_string())?;
            println!("{}", log.join("
"));
        }
        "blz" => {
            let c = args.flag("-c");
            let d = args.flag("-d");
            let overlap = args.flag("--overlap");
            let input = PathBuf::from(args.positional().ok_or("give IN and OUT")?);
            let output = PathBuf::from(args.positional().ok_or("give IN and OUT")?);
            args.finish()?;
            let data = std::fs::read(&input).map_err(|e| e.to_string())?;
            let out = match (c, d) {
                (true, false) => dqxi_formats::blz::compress(&data, overlap).ok_or("Data could not be compressed")?,
                (false, true) => dqxi_formats::blz::decompress(&data).map_err(|e| e.to_string())?,
                _ => return Err("give -c or -d".into()),
            };
            std::fs::write(&output, &out).map_err(|e| e.to_string())?;
            println!("{} -> {} bytes", data.len(), out.len());
        }
        "disasm" => {
            let input = args.positional().map(PathBuf::from).unwrap_or_else(|| root.join("original/exefs/code.decompressed.bin"));
            let out = args.positional().map(PathBuf::from).unwrap_or_else(|| root.join("asm"));
            args.finish()?;
            dqxi_formats::disasm::disassemble(&input, &out, &log).map_err(|e| e.to_string())?;
        }
        "face-expressions" => {
            args.finish()?;
            dqxi_formats::faces::scan(&root, &log).map_err(|e| e.to_string())?;
        }
        "editor-data" => {
            args.finish()?;
            dqxi_formats::editor_data::build_all(&root, &log)?;
        }
        "pictures" => {
            args.finish()?;
            dqxi_formats::pictures::export_all(&root, &log)?;
        }
        "map2d" => {
            let what = args.positional().unwrap_or_else(|| "export".into());
            args.finish()?;
            use dqxi_formats::map2d_export as m2;
            match what.as_str() {
                "export" => {
                    m2::export(&root, &log)?;
                    log(m2::only2d(&root)?);
                }
                "only2d" => log(m2::only2d(&root)?),
                "refresh-objects" => log(m2::refresh_objects(&root)?),
                o => return Err(format!("map2d {o}: expected export, only2d or refresh-objects").into()),
            }
        }
        "anim-compat" => {
            args.finish()?;
            dqxi_formats::anim_compat::build(&root, &log)?;
        }
        "table-titles" => {
            args.finish()?;
            log(dqxi_formats::table_titles::build(&root)?);
        }
        "layout-catalog" => {
            args.finish()?;
            log(dqxi_formats::layout_catalog::build(&root)?);
        }
        "map-index" => {
            let only = args.value("--only");
            args.finish()?;
            use dqxi_formats::map_index as mi;
            match only.as_deref() {
                None => mi::build_all(&root, &log)?,
                Some("free_flags") => log(mi::free_flags(&root)?),
                Some("npc_usage") => log(mi::npc_usage(&root)?),
                Some("encounters") => log(mi::encounters(&root)?),
                Some("entity_models") => log(mi::entity_models(&root)?),
                Some("level_labels") => log(mi::level_labels(&root)?),
                Some(o) => return Err(format!("map-index --only {o}: expected free_flags, npc_usage, encounters, entity_models or level_labels").into()),
            }
        }
        "audio-catalog" => {
            args.finish()?;
            dqxi_formats::catalogs::audio_catalog(&root, &log).map_err(|e| e.to_string())?;
        }
        "fonts-export" => {
            let font = args.value("--font");
            let out = args.value("--out").map(PathBuf::from);
            args.finish()?;
            dqxi_formats::catalogs::export_fonts(&root, font.as_deref(), out.as_deref(), &log).map_err(|e| e.to_string())?;
        }
        "text" => {
            use dqxi_formats::text;
            let sub = args.positional().ok_or("give a text subcommand (tags, banks, export, import, save-mod, verify)")?;
            let num = |v: Option<String>| -> Result<usize, String> { v.map_or(Ok(0), |x| x.parse().map_err(|_| format!("not a number: {x}"))) };
            match sub.as_str() {
                "tags" => {
                    args.finish()?;
                    print!("{}", text::tags_text());
                }
                "banks" => {
                    let grep = args.value("--grep").unwrap_or_default();
                    let limit = num(args.value("--limit"))?;
                    args.finish()?;
                    text::cmd_banks(&root, &grep, limit, &log)?;
                }
                "export" => {
                    let mut only = vec![];
                    while let Some(k) = args.value("--only") {
                        only.push(k);
                    }
                    let no_csv = args.flag("--no-csv");
                    let out = args.value("--out").map(PathBuf::from);
                    args.finish()?;
                    text::cmd_export(&root, (!only.is_empty()).then_some(only.as_slice()), no_csv, out.as_deref(), &log)?;
                }
                "import" => {
                    let bank = args.value("--bank").ok_or("--bank KEY is required")?;
                    let json = PathBuf::from(args.value("--json").ok_or("--json FILE is required")?);
                    let out = args.value("--out").map(PathBuf::from);
                    args.finish()?;
                    println!("{}", text::cmd_import(&root, &bank, &json, out.as_deref())?);
                }
                "save-mod" => {
                    let bank = args.value("--bank").ok_or("--bank KEY is required")?;
                    let json = PathBuf::from(args.value("--json").ok_or("--json FILE is required")?);
                    let mod_dir = args.value("--mod").map(PathBuf::from);
                    args.finish()?;
                    for line in text::cmd_save_mod(&root, &bank, &json, mod_dir.as_deref())? {
                        println!("{line}");
                    }
                }
                "verify" => {
                    let bank = args.value("--bank");
                    let limit = num(args.value("--limit"))?;
                    args.finish()?;
                    if text::cmd_verify(&root, bank.as_deref(), limit, &log)? > 0 {
                        eprintln!("[dqxi text: {:.1}s]", started.elapsed().as_secs_f64());
                        std::process::exit(1);
                    }
                }
                other => return Err(format!("unknown text subcommand {other:?}")),
            }
        }
        "pil-check" => {
            // dqxi pil-check DIR: runs DIR/cases.json through dqxi_formats::pil, writes c<i>_rs.raw (parity with Pillow)
            use dqxi_formats::json::Py;
            use dqxi_formats::pil::{self, Img};
            let dir = PathBuf::from(args.positional().ok_or("give the case folder")?);
            args.finish()?;
            let cases = dqxi_formats::json::load_file(&dir.join("cases.json"))?;
            let num = |c: &Py, k: &str| c.get(k).and_then(Py::as_float).unwrap_or(0.0);
            let load = |c: &Py, k: &str, bands: usize| -> Result<Img, String> {
                let raw = std::fs::read(dir.join(c.get(k).and_then(Py::as_str).ok_or("in")?)).map_err(|e| e.to_string())?;
                Ok(Img { w: num(c, "w") as usize, h: num(c, "h") as usize, bands, px: raw })
            };
            for (i, c) in cases.as_list().ok_or("cases.json: a list")?.iter().enumerate() {
                let bands = if c.get("mode").and_then(Py::as_str) == Some("RGBA") { 4 } else { 1 };
                let (w, h) = (num(c, "w") as usize, num(c, "h") as usize);
                let ink: Vec<u8> = c.get("ink").and_then(Py::as_list).unwrap_or(&[]).iter().map(|v| v.as_int().unwrap_or(0) as u8).collect();
                let xy: Vec<(f64, f64)> = c
                    .get("xy")
                    .and_then(Py::as_list)
                    .unwrap_or(&[])
                    .iter()
                    .map(|p| {
                        let l = p.as_list().unwrap();
                        (l[0].as_float().unwrap(), l[1].as_float().unwrap())
                    })
                    .collect();
                let out = match c.get("op").and_then(Py::as_str).unwrap_or("") {
                    "polygon" => {
                        let mut im = Img::new(w, h, bands, &[0, 0, 0, 0]);
                        pil::polygon(&mut im, &xy, &ink);
                        im
                    }
                    "lines" => {
                        let mut im = Img::new(w, h, bands, &[0, 0, 0, 0]);
                        pil::lines(&mut im, &xy, &ink, num(c, "width") as i32);
                        im
                    }
                    "max" => pil::max_filter(&load(c, "in", 1)?, num(c, "size") as usize),
                    "blur" => pil::gaussian_blur(&load(c, "in", 1)?, num(c, "radius") as f32),
                    "resize" => pil::resize_lanczos(&load(c, "in", bands)?, num(c, "w2") as usize, num(c, "h2") as usize),
                    "composite" => {
                        let mut a = load(c, "in", 4)?;
                        pil::alpha_composite(&mut a, &load(c, "in2", 4)?);
                        a
                    }
                    "multiply" => pil::multiply(&load(c, "in", 1)?, &load(c, "in2", 1)?),
                    op => return Err(format!("unknown op {op}")),
                };
                std::fs::write(dir.join(format!("c{i}_rs.raw")), &out.px).map_err(|e| e.to_string())?;
            }
        }
        "bch-clips" => {
            // dqxi bch-clips FILE...: "<file>\t<clip names>" (what BchBuild clipdump names, for parity checks)
            for f in std::mem::take(&mut args.items) {
                let data = std::fs::read(&f).map_err(|e| format!("{f}: {e}"))?;
                match dqxi_formats::field_anim::bch_clip_names(&data) {
                    Ok(names) => println!("{f}\t{}", names.into_iter().collect::<Vec<_>>().join(" ")),
                    Err(e) => println!("{f}\terror {e}"),
                }
            }
        }
        "export" => {
            let rest: Vec<String> = std::mem::take(&mut args.items);
            let o = dqxi_formats::export_mod::run_cli(&root, &rest);
            print!("{}", o.stdout);
            eprint!("{}", o.stderr);
            if o.code != 0 {
                std::process::exit(o.code);
            }
        }
        "play" => {
            let rom = args
                .value("--rom")
                .map(PathBuf::from)
                .unwrap_or_else(|| dqxi_formats::paths::rom(&root));
            let mod_dir = args.value("--mod").map(PathBuf::from);
            let save = args.value("--save");
            let gpu = args.value("--gpu").unwrap_or_else(|| "vulkan".into());
            args.finish()?;
            let pid = dqxi_formats::azahar::launch_project_azahar(
                &root,
                &rom,
                mod_dir.as_deref(),
                save.as_deref(),
                &gpu,
                false,
                &|l| println!("{l}"),
            )?;
            println!("Azahar launched (pid {pid})");
        }
        "tool" => {
            // dqxi tool tools.<module> args...  (the ported Python tools, same output and exit code)
            let rest: Vec<String> = std::mem::take(&mut args.items);
            if rest.first().map(String::as_str) == Some("--batch") {
                // lines of JSON ["module", [args...]] -> one JSON line {stdout, stderr, code} each, in order (parity sweeps)
                use dqxi_formats::json::Py;
                let list = rest.get(1).ok_or("--batch FILE is required")?;
                let text = std::fs::read_to_string(list).map_err(|e| format!("{list}: {e}"))?;
                for line in text.lines().filter(|l| !l.trim().is_empty()) {
                    let job = dqxi_formats::json::loads(line)?;
                    let job = job.as_list().ok_or("each line: [module, [args]]")?;
                    let module = job.first().and_then(Py::as_str).ok_or("module")?;
                    let a: Vec<String> = job.get(1).and_then(Py::as_list).unwrap_or(&[]).iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
                    let o = dqxi_formats::tools::run(&root, module, &a, None);
                    let mut r = Py::dict();
                    r.set("stdout", o.stdout).set("stderr", o.stderr).set("code", o.code as i64);
                    println!("{}", dqxi_formats::json::dumps_compact(&r, false));
                }
                return Ok(());
            }
            let (module, rest) = rest.split_first().ok_or("give a module: dqxi tool tools.level_settings get b011_001a")?;
            if !dqxi_formats::tools::handles(module) {
                return Err(format!("{module} is not ported to Rust (ported: {})", dqxi_formats::tools::PORTED.join(", ")));
            }
            let stdin_buf = if rest.iter().any(|a| a == "-") {
                use std::io::Read;
                let mut s = String::new();
                let _ = std::io::stdin().read_to_string(&mut s);
                Some(s)
            } else {
                None
            };
            let o = dqxi_formats::tools::run(&root, module, rest, stdin_buf.as_deref());
            print!("{}", o.stdout);
            eprint!("{}", o.stderr);
            if o.code != 0 {
                std::process::exit(o.code);
            }
        }
        "bcstm-encode" => {
            if let Some(list) = args.value("--batch") {
                // developer parity: tab-separated lines (template, wav, codec) -> sha256 of the output or "ERR message"
                use rayon::prelude::*;
                use sha2::{Digest, Sha256};
                let text = std::fs::read_to_string(&list).map_err(|e| format!("{list}: {e}"))?;
                let jobs: Vec<Vec<String>> = text.lines().filter(|l| !l.is_empty()).map(|l| l.split('\t').map(str::to_string).collect()).collect();
                let res: Vec<String> = jobs
                    .par_iter()
                    .map(|j| {
                        let r = (|| -> Result<Vec<u8>, String> {
                            let t = std::fs::read(&j[0]).map_err(|e| e.to_string())?;
                            let (pcm, rate, ch) = dqxi_formats::audio_write::wav_to_pcm16(&std::fs::read(&j[1]).map_err(|e| e.to_string())?)?;
                            if j[2] == "dspadpcm" {
                                dqxi_formats::audio_write::build_bcstm_dsp(&t, &pcm, rate, ch)
                            } else {
                                dqxi_formats::audio_write::build_bcstm(&t, &pcm, rate, ch)
                            }
                        })();
                        match r {
                            Ok(d) => Sha256::digest(&d).iter().map(|b| format!("{b:02x}")).collect(),
                            Err(e) => format!("ERR {e}"),
                        }
                    })
                    .collect();
                for r in res {
                    println!("{r}");
                }
                return Ok(());
            }
            let template = args.value("--template").ok_or("--template is required")?;
            let wav = args.value("--wav").ok_or("--wav is required")?;
            let out = args.value("--out").ok_or("--out is required")?;
            let codec = args.value("--codec").unwrap_or_else(|| "dspadpcm".into());
            if codec != "dspadpcm" && codec != "pcm16" {
                return Err(format!("argument --codec: invalid choice: '{codec}' (choose from 'dspadpcm', 'pcm16')"));
            }
            args.finish()?;
            let line = dqxi_formats::audio_write::cmd_encode(&PathBuf::from(template), &PathBuf::from(wav), &PathBuf::from(out), &codec)?;
            println!("{line}");
        }
        "bch-build" => {
            // dqxi bch-build (build SPEC OUT | anims MOTION SPEC OUT | retex IN PNG OUT [FORMAT]): tools/bch_build on the
            // Rust SPICA port, same arguments, output bytes and "wrote" line
            let usage = "bch-build (build SPEC.json OUT.bch | anims MOTION.bch SPEC.json OUT.bch | retex IN.bch PNG OUT.bch [FORMAT])";
            let mut p = vec![];
            while let Some(x) = args.positional() { p.push(x); }
            args.finish()?;
            let rd = |f: &str| std::fs::read(f).map_err(|e| format!("{f}: {e}"));
            let rs = |f: &str| std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"));
            use dqxi_formats::spica::text;
            let shown = match p.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
                ["info", f] => Some(text::info(&rd(f)?, false)?),
                ["info", f, _, ..] => Some(text::info(&rd(f)?, true)?),
                ["clips", f, ..] => Some(text::clips(&rd(f)?)?),
                ["clipdump", f] => Some(text::clipdump(&rd(f)?, None)?),
                ["clipdump", f, clip, ..] => Some(text::clipdump(&rd(f)?, Some(clip))?),
                _ => None,
            };
            if let Some(t) = shown {
                print!("{t}");
                return Ok(());
            }
            let (bytes, line, out) = match p.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
                ["build", spec, out] => { let (b, l) = dqxi_formats::spica::build::build(&rs(spec)?)?; (b, l, out.to_string()) }
                ["anims", motion, spec, out] => { let (b, l) = dqxi_formats::spica::build::anims(&rd(motion)?, &rs(spec)?)?; (b, l, out.to_string()) }
                ["retex", inp, png, out] => { let (b, l) = dqxi_formats::spica::build::retex(&rd(inp)?, png, "RGBA8")?; (b, l, out.to_string()) }
                ["retex", inp, png, out, fmt] => { let (b, l) = dqxi_formats::spica::build::retex(&rd(inp)?, png, fmt)?; (b, l, out.to_string()) }
                _ => return Err(usage.into()),
            };
            std::fs::write(&out, &bytes).map_err(|e| format!("{out}: {e}"))?;
            println!("wrote {out}: {line}");
        }
        "h3d-roundtrip" => {
            // developer parity (RP3f): SPICA H3D.Open + H3D.Save of every listed BCH, the format of
            // `BchBuild roundtrip-hash`: "path, size, sha256" or "path, ERR, message"; --keep DIR writes the outputs
            use rayon::prelude::*;
            use sha2::{Digest, Sha256};
            let keep = args.value("--keep").map(PathBuf::from);
            let rebuild = args.flag("--rebuild");
            let list = args.positional().ok_or("h3d-roundtrip LIST OUT.tsv")?;
            let out = args.positional().ok_or("h3d-roundtrip LIST OUT.tsv")?;
            args.finish()?;
            let text = std::fs::read_to_string(&list).map_err(|e| format!("{list}: {e}"))?;
            let paths: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
            let rows: Vec<String> = paths
                .par_iter()
                .enumerate()
                .map(|(i, p)| {
                    let r = std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| {
                        let (mut g, root) = dqxi_formats::spica::open(&b)?;
                        if rebuild { dqxi_formats::spica::edit::readd_all(&mut g, root); }
                        dqxi_formats::spica::save(&mut g, root)
                    });
                    match r {
                        Ok(bytes) => {
                            if let Some(k) = &keep { let _ = std::fs::write(k.join(format!("{i:05}.bch")), &bytes); }
                            let h: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
                            format!("{p}\t{}\t{h}", bytes.len())
                        }
                        Err(e) => format!("{p}\tERR\t{}", e.replace(['\t', '\n'], " ")),
                    }
                })
                .collect();
            let errs = rows.iter().filter(|r| r.contains("\tERR\t")).count();
            std::fs::write(&out, rows.join("\n") + "\n").map_err(|e| format!("{out}: {e}"))?;
            println!("{} files, {errs} errors -> {out}", rows.len());
        }
        "asm-corpus" => {
            // developer command (tools/parity_asm_corpus.py): assemble every corpus line, keystone's columns out
            let inp = args.positional().ok_or("asm-corpus CORPUS.tsv OUT.tsv")?;
            let out = args.positional().ok_or("asm-corpus CORPUS.tsv OUT.tsv")?;
            args.finish()?;
            use rayon::prelude::*;
            let text = std::fs::read_to_string(&inp).map_err(|e| format!("{inp}: {e}"))?;
            let lines: Vec<&str> = text.lines().collect();
            let res: Vec<String> = lines
                .par_iter()
                .map(|l| {
                    let mut p = l.splitn(4, '\t');
                    let (mode, addr, line) = (p.next().unwrap_or(""), p.next().unwrap_or("0"), p.next().unwrap_or(""));
                    let a = u32::from_str_radix(addr, 16).unwrap_or(0);
                    let r = match dqxi_formats::arm_asm::assemble(line, a, mode == "thumb") {
                        Ok(b) => b.iter().map(|x| format!("{x:02x}")).collect::<String>(),
                        Err(dqxi_formats::arm_asm::AsmError::Empty) => "!empty".into(),
                        Err(dqxi_formats::arm_asm::AsmError::NotOn3ds(w)) => format!("!3ds {w}"),
                        Err(e) => format!("!{}", e.keystone_text()),
                    };
                    format!("{mode}\t{addr}\t{line}\t{r}\n")
                })
                .collect();
            std::fs::write(&out, res.concat()).map_err(|e| format!("{out}: {e}"))?;
        }
        "bch-text-hash" => {
            // developer parity (RP3f part 3): the format of `BchBuild text-hash`: per BCH the sha256 of `info x`, `clips`,
            // `clipdump`, and `clipdump` of the first and last clip ("ERR ..." when the command fails); --keep DIR
            use rayon::prelude::*;
            use sha2::{Digest, Sha256};
            use dqxi_formats::spica::text;
            let keep = args.value("--keep").map(PathBuf::from);
            let list = args.positional().ok_or("bch-text-hash LIST OUT.tsv")?;
            let out = args.positional().ok_or("bch-text-hash LIST OUT.tsv")?;
            args.finish()?;
            let listing = std::fs::read_to_string(&list).map_err(|e| format!("{list}: {e}"))?;
            let paths: Vec<&str> = listing.lines().filter(|l| !l.is_empty()).collect();
            let rows: Vec<String> = paths
                .par_iter()
                .enumerate()
                .map(|(i, p)| {
                    let data = std::fs::read(p).unwrap_or_default();
                    let names = text::clip_names(&data).unwrap_or_default();
                    let mut jobs: Vec<(&str, Result<String, String>)> =
                        vec![("info", text::info(&data, true)), ("clips", text::clips(&data)), ("clipdump", text::clipdump(&data, None))];
                    if let Some(f) = names.first() { jobs.push(("first", text::clipdump(&data, Some(f)))); }
                    if names.len() > 1 { jobs.push(("last", text::clipdump(&data, Some(names.last().unwrap())))); }
                    let mut cols = vec![p.to_string()];
                    for (name, r) in jobs {
                        let t = r.unwrap_or_else(|_| "ERR".into());
                        if let Some(k) = &keep { let _ = std::fs::write(k.join(format!("{i:05}.{name}.txt")), &t); }
                        cols.push(if t == "ERR" { "ERR".into() } else { Sha256::digest(t.as_bytes()).iter().map(|b| format!("{b:02x}")).collect() });
                    }
                    cols.join("\t")
                })
                .collect();
            std::fs::write(&out, rows.join("\n") + "\n").map_err(|e| format!("{out}: {e}"))?;
            println!("{} files -> {out}", rows.len());
        }
        "script-parity-dump" => {
            let extra = args.value("--extra").map(PathBuf::from);
            let only: Option<Vec<String>> = args.value("--only").map(|v| v.split(',').map(str::to_string).collect());
            let out = args.positional().ok_or("script-parity-dump OUT.json")?;
            args.finish()?;
            let v = dqxi_formats::script_build::parity_dump(&root, extra.as_deref(), only.as_deref());
            std::fs::write(&out, dqxi_formats::json::dumps_compact(&v, false)).map_err(|e| format!("{out}: {e}"))?;
            println!("dumped -> {out}");
        }
        "asset-replace" => {
            let rest: Vec<String> = std::mem::take(&mut args.items);
            let o = dqxi_formats::asset_replace::run(&root, &rest)?;
            for l in &o.stderr {
                eprintln!("{l}");
            }
            for l in &o.stdout {
                println!("{l}");
            }
            if o.code != 0 {
                std::process::exit(o.code);
            }
        }
        "layout" => {
            use dqxi_formats::layout;
            let sub = args.positional().ok_or("give a layout subcommand (rebuild, add-pane, verify)")?;
            match sub.as_str() {
                "rebuild" if args.items.iter().any(|a| a == "--batch") => {
                    // lines "json<TAB>out"; one result line each (for parity runs)
                    use rayon::prelude::*;
                    let list = PathBuf::from(args.value("--batch").ok_or("--batch FILE is required")?);
                    args.finish()?;
                    let text = std::fs::read_to_string(&list).map_err(|e| e.to_string())?;
                    let jobs: Vec<Vec<String>> = text.lines().filter(|l| !l.is_empty()).map(|l| l.split('\t').map(String::from).collect()).collect();
                    let res: Vec<String> = jobs
                        .par_iter()
                        .map(|j| {
                            let r = (|| -> Result<(usize, Vec<String>), String> {
                                let mut d = dqxi_formats::json::load_file(std::path::Path::new(&j[0]))?;
                                let fmt = d.get("format").and_then(|f| f.as_str()).unwrap_or("").to_string();
                                let (b, w) = match fmt.as_str() {
                                    "BFLYT" => layout::build_bflyt(&mut d)?,
                                    "BFLAN" => (layout::build_bflan(&d)?, vec![]),
                                    f => return Err(format!("Unknown format in JSON: {f}")),
                                };
                                std::fs::write(&j[1], &b).map_err(|e| e.to_string())?;
                                Ok((b.len(), w))
                            })();
                            match r {
                                Ok((n, w)) => format!("ok {n} {}", dqxi_formats::json::dumps_compact(&w, false)),
                                Err(e) => format!("error {e}"),
                            }
                        })
                        .collect();
                    for r in res {
                        println!("{r}");
                    }
                }
                "rebuild" => {
                    let out = PathBuf::from(args.value("--out").ok_or("--out FILE is required")?);
                    let input = PathBuf::from(args.positional().ok_or("give the JSON file")?);
                    args.finish()?;
                    let mut d = dqxi_formats::json::load_file(&input)?;
                    let fmt = d.get("format").and_then(|f| f.as_str()).unwrap_or("").to_string();
                    let b = match fmt.as_str() {
                        "BFLYT" => layout::build_bflyt(&mut d)?.0,
                        "BFLAN" => layout::build_bflan(&d)?,
                        f => return Err(format!("Unknown format in JSON: {f}")),
                    };
                    if let Some(p) = out.parent() {
                        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                    }
                    std::fs::write(&out, &b).map_err(|e| e.to_string())?;
                    println!("Rebuilt binary saved to {} ({} bytes)", out.shown(), b.len());
                }
                "add-pane" => {
                    let copy = args.value("--copy").ok_or("--copy PANE is required")?;
                    let name = args.value("--name").ok_or("--name NAME is required")?;
                    let out = PathBuf::from(args.value("--out").ok_or("--out FILE is required")?);
                    let base = args.value("--base").map(PathBuf::from);
                    let input = PathBuf::from(args.positional().ok_or("give the .bflyt or .layout.json")?);
                    args.finish()?;
                    let raw = std::fs::read(&input).map_err(|e| format!("{}: {e}", input.shown()))?;
                    let mut d = if raw.starts_with(b"FLYT") { layout::parse_bflyt(&raw)? } else { dqxi_formats::json::loads(&String::from_utf8_lossy(&raw))? };
                    if !d.contains("raw_sections") {
                        let base = base.ok_or("this JSON has no raw sections; pass --base <original .bflyt>")?;
                        d = layout::complete(d, &std::fs::read(&base).map_err(|e| e.to_string())?)?;
                    }
                    let mut d = layout::add_pane(&d, &copy, &name)?;
                    if let Some(p) = out.parent() {
                        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                    }
                    if out.extension().is_some_and(|e| e == "json") {
                        dqxi_formats::extract::write_text(&out, &dqxi_formats::json::dumps_utf8_with_indent(&d, 2)).map_err(|e| e.to_string())?;
                    } else {
                        std::fs::write(&out, layout::build_bflyt(&mut d)?.0).map_err(|e| e.to_string())?;
                    }
                    let r = dqxi_formats::bxon_grow::py_repr_str;
                    println!("added pane {} (copy of {}) -> {}", r(&name), r(&copy), out.shown());
                }
                "verify" => {
                    let limit = args.value("--limit").map(|v| v.parse::<usize>().map_err(|_| "--limit: not a number")).transpose()?;
                    args.finish()?;
                    let (passed, tested) = layout_verify(&root, limit, &log)?;
                    if passed != tested || tested == 0 {
                        std::process::exit(1);
                    }
                }
                other => return Err(format!("unknown layout subcommand {other:?}")),
            }
        }
        "texture" => {
            use dqxi_formats::texture_write as tw;
            let sub = args.positional().ok_or("give a texture subcommand (rebuild, verify)")?;
            match sub.as_str() {
                "rebuild" if args.items.iter().any(|a| a == "--batch") => {
                    // lines "png<TAB>orig<TAB>out" (orig may be empty); one result line each (for parity runs)
                    use rayon::prelude::*;
                    let list = PathBuf::from(args.value("--batch").ok_or("--batch FILE is required")?);
                    args.finish()?;
                    let text = std::fs::read_to_string(&list).map_err(|e| e.to_string())?;
                    let jobs: Vec<Vec<String>> = text.lines().filter(|l| !l.is_empty()).map(|l| l.split('\t').map(String::from).collect()).collect();
                    let res: Vec<String> = jobs
                        .par_iter()
                        .map(|j| {
                            let orig = if j[1].is_empty() { None } else { std::fs::read(&j[1]).ok() };
                            match tw::png_to_bflim(std::path::Path::new(&j[0]), orig.as_deref(), false) {
                                Ok(b) => match std::fs::write(&j[2], &b) {
                                    Ok(()) => format!("ok {}", b.len()),
                                    Err(e) => format!("error {e}"),
                                },
                                Err(e) => format!("error {e}"),
                            }
                        })
                        .collect();
                    for r in res {
                        println!("{r}");
                    }
                }
                "rebuild" => {
                    let out = PathBuf::from(args.value("--out").ok_or("--out FILE is required")?);
                    let orig = args.value("--orig").map(PathBuf::from);
                    let png = PathBuf::from(args.positional().ok_or("give the PNG")?);
                    args.finish()?;
                    let orig_bytes = match orig.filter(|p| p.exists()) {
                        Some(p) => Some(std::fs::read(&p).map_err(|e| e.to_string())?),
                        None => None,
                    };
                    let b = tw::png_to_bflim(&png, orig_bytes.as_deref(), false)?;
                    if let Some(p) = out.parent() {
                        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                    }
                    std::fs::write(&out, &b).map_err(|e| e.to_string())?;
                    println!("Rebuilt BFLIM saved to {} ({} bytes)", out.shown(), b.len());
                }
                "verify" => {
                    let limit = args.value("--limit").map(|v| v.parse::<usize>().map_err(|_| "--limit: not a number")).transpose()?;
                    args.finish()?;
                    let (passed, tested) = texture_verify(&root, limit, &log)?;
                    if passed != tested || tested == 0 {
                        std::process::exit(1);
                    }
                }
                other => return Err(format!("unknown texture subcommand {other:?}")),
            }
        }
        "level-records" => {
            // batch FILE: lines "<level bxon><TAB><ops json file><TAB><out>"; one result line each
            use rayon::prelude::*;
            let sub = args.positional().ok_or("give a level-records subcommand (batch)")?;
            if sub != "batch" {
                return Err(format!("unknown level-records subcommand {sub:?}"));
            }
            let list = PathBuf::from(args.positional().ok_or("give the batch file")?);
            args.finish()?;
            let text = std::fs::read_to_string(&list).map_err(|e| e.to_string())?;
            let jobs: Vec<Vec<String>> = text.lines().filter(|l| !l.is_empty()).map(|l| l.split('\t').map(String::from).collect()).collect();
            let res: Vec<String> = jobs
                .par_iter()
                .map(|j| {
                    let r = (|| -> Result<String, String> {
                        let raw = std::fs::read(&j[0]).map_err(|e| e.to_string())?;
                        let ops = dqxi_formats::json::load_file(std::path::Path::new(&j[1]))?;
                        let (out, results) = dqxi_formats::level_records::apply_ops(&root, &raw, ops.as_list().unwrap_or(&[]))?;
                        std::fs::write(&j[2], &out).map_err(|e| e.to_string())?;
                        Ok(dqxi_formats::json::dumps_compact(&dqxi_formats::json::Py::List(results), false))
                    })();
                    match r {
                        Ok(s) => format!("ok {s}"),
                        Err(e) => format!("error {e}"),
                    }
                })
                .collect();
            for r in res {
                println!("{r}");
            }
        }
        "npc-ie" => {
            let sub = args.positional().ok_or("give an npc-ie subcommand (dump)")?;
            if sub != "dump" {
                return Err(format!("unknown npc-ie subcommand {sub:?}"));
            }
            let region: u32 = args.value("--region").ok_or("--region N is required")?.parse().map_err(|_| "--region: not a number")?;
            let ch: usize = args.value("--char").ok_or("--char N is required")?.parse().map_err(|_| "--char: not a number")?;
            args.finish()?;
            let p = root.join("game_data").join("packs").join("param").join("region").join(format!("r{region:03}")).join("npc_ie.bxon");
            let d = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.shown()))?;
            println!("{}", dqxi_formats::json::dumps_compact(&dqxi_formats::text::dump_char(&d, ch)?, false));
        }
        "help" | "--help" | "-h" => print!("{USAGE}"),
        other => return Err(format!("unknown command {other:?}\n\n{USAGE}")),
    }
    eprintln!("[dqxi {cmd}: {:.1}s]", started.elapsed().as_secs_f64());
    Ok(())
}

/// Every extracted file under game_data/arcs with one of `exts`, sorted.
fn arc_files(root: &std::path::Path, exts: &[&str]) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![root.join("game_data").join("arcs")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(p);
            } else if p.extension().is_some_and(|x| exts.iter().any(|e| x.eq_ignore_ascii_case(e))) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Every layout / animation under game_data/arcs: parse -> rebuild must give the same bytes.
fn layout_verify(root: &std::path::Path, limit: Option<usize>, log: &dyn Fn(String)) -> Result<(usize, usize), String> {
    use rayon::prelude::*;
    let mut files = arc_files(root, &["bflyt", "bflan"]);
    if let Some(l) = limit {
        files.truncate(l);
    }
    let bad: Vec<String> = files
        .par_iter()
        .filter_map(|p| {
            let raw = std::fs::read(p).ok()?;
            let rebuilt = if raw.starts_with(b"FLAN") {
                dqxi_formats::layout::parse_bflan(&raw).and_then(|d| dqxi_formats::layout::build_bflan(&d))
            } else {
                dqxi_formats::layout::parse_bflyt(&raw).and_then(|mut d| dqxi_formats::layout::build_bflyt(&mut d).map(|x| x.0))
            };
            match rebuilt {
                Ok(b) if b == raw => None,
                Ok(b) => Some(format!("  [MISMATCH] {}: len {} vs {}", p.shown(), b.len(), raw.len())),
                Err(e) => Some(format!("  [ERROR] {}: {e}", p.shown())),
            }
        })
        .collect();
    for b in &bad {
        log(b.clone());
    }
    let tested = files.len();
    let passed = tested - bad.len();
    log(format!("Round-trip validation: {passed}/{tested} passed bit-matching ({:.1}%)", if tested > 0 { passed as f64 * 100.0 / tested as f64 } else { 0.0 }));
    Ok((passed, tested))
}

/// Every uncompressed BFLIM under game_data/arcs: decode -> encode must give the same bytes.
fn texture_verify(root: &std::path::Path, limit: Option<usize>, log: &dyn Fn(String)) -> Result<(usize, usize), String> {
    use dqxi_formats::{bflim, texture_write as tw};
    use rayon::prelude::*;
    let files = arc_files(root, &["bflim"]);
    let mut todo: Vec<(PathBuf, Vec<u8>)> = files
        .into_iter()
        .filter_map(|p| {
            let d = std::fs::read(&p).ok()?;
            let i = bflim::info(&d).ok()?;
            [0u8, 1, 2, 3, 5, 7, 8, 9].contains(&i.format).then_some((p, d))
        })
        .collect();
    if let Some(l) = limit {
        todo.truncate(l);
    }
    let bad: Vec<String> = todo
        .par_iter()
        .filter_map(|(p, d)| {
            let r = bflim::decode(d).and_then(|(rgba, i)| tw::encode_bflim(&rgba, i.width as usize, i.height as usize, &tw::TexInfo::from(&i), Some(d)));
            match r {
                Ok(b) if &b == d => None,
                Ok(b) => Some(format!("  [MISMATCH] {}: len {} vs {}", p.shown(), b.len(), d.len())),
                Err(e) => Some(format!("  [ERROR] {}: {e}", p.shown())),
            }
        })
        .collect();
    for b in &bad {
        log(b.clone());
    }
    let tested = todo.len();
    let passed = tested - bad.len();
    log(format!("Round-trip validation: {passed}/{tested} passed bit-matching ({:.1}%)", if tested > 0 { passed as f64 * 100.0 / tested as f64 } else { 0.0 }));
    Ok((passed, tested))
}

/// How this program starts itself for a command: nothing for dqxi.exe, `--cli` for the editor.
pub(crate) static SELF_ARGS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Runs one command line (without the program name) and returns the exit code.
pub fn main(args: Vec<String>, self_args: &[&str]) -> i32 {
    let _ = SELF_ARGS.set(self_args.iter().map(|s| s.to_string()).collect());
    match run(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
