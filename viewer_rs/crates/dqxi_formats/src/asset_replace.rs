//! The editor's asset Export / Replace / Inspect workflow: port of the `texture` and `layout` families of
//! `tools/asset_replace.py` (RP3c), the `map` family (RP3d: the Level Editor's Save to mod) and the `audio` family
//! (RP3g). The model families come with RP3f and are still run by the Python tool.
//!
//! `run` takes the same arguments as `asset_replace.py` and returns the result object plus the lines the tool prints,
//! so the editor can call it in-process and the CLI can print the same output.

use crate::paths::Shown;
use std::path::{Component, Path, PathBuf};

use crate::json::{self, Py};
use crate::{bflim, layout, sarc, texture_write as tw};

pub const PORTED: [&str; 6] = ["texture", "layout", "map", "audio", "model", "model-texture"];

/// Path text like Python's `str(WindowsPath)` (separators normalised).
fn pstr(p: &Path) -> String {
    let n: PathBuf = p.components().collect();
    n.shown()
}

/// Lexical `Path.resolve()` (no symlinks): `.` and `..` removed.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

struct Ctx {
    root: PathBuf,
    /// what a level save would write is collected here instead of being written
    probe: Option<std::cell::RefCell<Vec<crate::drafts::Written>>>,
}

/// What saving this level draft to the mod would write, without writing it.
pub fn would_write(root: &Path, map: &str, project: &Path) -> Result<Vec<crate::drafts::Written>, String> {
    let ctx = Ctx { root: std::path::absolute(root).map_err(|e| e.to_string())?, probe: Some(Default::default()) };
    match ctx.replace_map(map, project, true, false, &ctx.root.join("mod")) {
        Ok(_) => Ok(ctx.probe.map(|p| p.into_inner()).unwrap_or_default()),
        Err(Fail::Family(e) | Fail::Other(e) | Fail::Exit(e) | Fail::Crash(e)) => Err(e),
    }
}

enum Fail {
    Family(String),
    Other(String),
    /// `SystemExit(text)` escaping `main`: the text on stderr, exit code 1, no result
    Exit(String),
    /// an exception `main` does not catch: a traceback, exit code 1, no result
    Crash(String),
}

type R<T> = Result<T, Fail>;

fn other<E: ToString>(e: E) -> Fail {
    Fail::Other(e.to_string())
}

impl Ctx {
    fn game_data(&self) -> PathBuf {
        self.root.join("game_data")
    }
    fn edit_dir(&self) -> PathBuf {
        self.root.join("build").join("asset_edits")
    }

    fn rel(&self, p: &Path) -> R<String> {
        p.strip_prefix(&self.root)
            .map(pstr)
            .map_err(|_| Fail::Other(format!("ValueError: {} is not in the subpath of {}", crate::pyrepr::str_repr(&pstr(p)), crate::pyrepr::str_repr(&pstr(&self.root)))))
    }

    fn display(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).map(pstr).unwrap_or_else(|_| pstr(p))
    }

    fn require(&self, p: &Path, what: &str) -> R<()> {
        if p.is_file() { Ok(()) } else { Err(Fail::Family(format!("{what} not found: {}", self.rel(p)?))) }
    }

    /// `_arc_file_for`: the SARC that holds an extracted member, plus the member path inside it.
    fn arc_file_for(&self, member_rel: &Path) -> R<(PathBuf, String)> {
        let parts: Vec<String> = member_rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        for i in (1..parts.len()).rev() {
            let mut a = self.game_data().join("packs");
            for p in &parts[..i] {
                a.push(p);
            }
            let arc = a.with_extension("arc");
            if arc.is_file() {
                return Ok((arc, parts[i..].join("/")));
            }
        }
        Err(Fail::Family(format!("no SARC archive found for {}", parts.join("/"))))
    }

    /// `_arc_for_member`: (pack relative path, arc member name, member path inside the SARC).
    fn arc_for_member(&self, member_rel: &Path) -> R<(String, String, String)> {
        let (arc, inner) = self.arc_file_for(member_rel)?;
        let rel = arc.strip_prefix(self.game_data().join("packs")).map_err(other)?.to_path_buf();
        let parent = rel.parent().unwrap_or(Path::new(""));
        let pack = parent.parent().unwrap_or(Path::new("")).join(format!("{}.pack", parent.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        Ok((pack.to_string_lossy().replace('\\', "/"), rel.file_name().unwrap().to_string_lossy().into_owned(), inner))
    }

    fn save_binary(&self, kind: &str, name: &str, data: &[u8]) -> R<PathBuf> {
        let out = self.edit_dir().join(kind).join(name);
        std::fs::create_dir_all(out.parent().unwrap()).map_err(other)?;
        std::fs::write(&out, data).map_err(other)?;
        Ok(out)
    }

    fn stage(&self, pack: &str, member: &str, replacement: &Path, data: &[u8], mod_dir: &Path) -> R<Py> {
        let work = self.root.join("build").join("staged");
        let s = crate::modfs::stage_member(&self.root, pack, member, data, mod_dir, Some(&work)).map_err(Fail::Other)?;
        let mut d = Py::dict();
        d.set("pack", s.pack.as_str())
            .set("member", s.member.as_str())
            .set("replacement", pstr(replacement))
            .set("mod_file", pstr(&s.mod_file))
            .set("size", s.size)
            .set("original_size", s.original_size)
            .set("sha256", s.sha256.as_str());
        Ok(d)
    }
}

fn staged_dict(s: crate::modfs::Staged, file: &Path) -> Py {
    let mut d = Py::dict();
    d.set("pack", s.pack.as_str())
        .set("member", s.member.as_str())
        .set("replacement", pstr(file))
        .set("mod_file", pstr(&s.mod_file))
        .set("size", s.size)
        .set("original_size", s.original_size)
        .set("sha256", s.sha256.as_str());
    d
}

/// The table to write: values the levels changed, the original ones where the levels took back what they wrote (`last`),
/// else what the mod has (`cur`). `cell`: the bytes of the value at a position.
fn merge_level_table(original: &[u8], edited: &[u8], last: Option<&[u8]>, cur: Option<&[u8]>, cell: fn(usize) -> std::ops::Range<usize>) -> Vec<u8> {
    // rows added or removed: the positions do not match
    let Some(cur) = cur.filter(|c| c.len() >= edited.len() && c.get(0x20..0x28) == edited.get(0x20..0x28)) else { return edited.to_vec() };
    let mut out = cur.to_vec();
    let mut i = 0x2C;
    while i < edited.len() {
        let c = cell(i);
        let c = c.start..c.end.min(edited.len());
        i = c.end;
        let (was, now) = (original.get(c.clone()), &edited[c.clone()]);
        let wrote = last.and_then(|l| l.get(c.clone()));
        if was != Some(now) || (wrote.is_some() && wrote != was && wrote == Some(&cur[c.clone()])) {
            out[c].copy_from_slice(now);
        }
    }
    out
}

fn half_word(at: usize) -> std::ops::Range<usize> {
    at..at + 2
}

fn float(at: usize) -> std::ops::Range<usize> {
    at..at + 4
}

/// encount_table: 6 monsters of 10 bytes and 5 companions of 6, each starting with a 16-bit monster id; the rest are bytes.
fn group_value(at: usize) -> std::ops::Range<usize> {
    let o = (at - 0x2C) % 96;
    let id = if o < 60 { o % 10 == 0 } else { o < 90 && (o - 60) % 6 == 0 };
    at..at + 1 + id as usize
}

fn report(ok: bool, family: &str, action: &str) -> Py {
    let mut d = Py::dict();
    d.set("ok", ok).set("family", family).set("action", action);
    d
}

fn strs(v: &[String]) -> Py {
    Py::List(v.iter().map(|s| Py::Str(s.clone())).collect())
}

fn stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn copy2(src: &Path, dst: &Path) -> R<()> {
    std::fs::create_dir_all(dst.parent().unwrap()).map_err(other)?;
    std::fs::copy(src, dst).map_err(other)?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------- textures

impl Ctx {
    /// (PNG in game_assets/textures, source BFLIM, path relative to game_data/arcs)
    fn texture_paths(&self, asset: &str) -> R<(PathBuf, PathBuf, PathBuf)> {
        let png = self.root.join("game_assets").join("textures").join(asset);
        let source_rel = Path::new(asset).with_extension("bflim");
        let bflim = self.game_data().join(&source_rel);
        let member_rel = source_rel
            .strip_prefix("arcs")
            .map_err(|_| Fail::Family(format!("texture asset {} is not under game_assets/textures/arcs", crate::bxon_grow::py_repr_str(asset))))?
            .to_path_buf();
        Ok((png, bflim, member_rel))
    }

    fn inspect_texture(&self, asset: &str) -> R<Py> {
        let (png, bflim, member_rel) = self.texture_paths(asset)?;
        self.require(&png, "texture PNG")?;
        self.require(&bflim, "source BFLIM")?;
        let data = std::fs::read(&bflim).map_err(other)?;
        let info = bflim::info(&data).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
        let mips = tw::mip_count(&data).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
        let mut warnings = vec![];
        if matches!(info.format, 10 | 11) {
            warnings.push(format!("{} is lossy (4 bits per pixel)", info.format_name));
        }
        if mips > 1 {
            warnings.push(format!("{mips} mip levels; only the base level is editable"));
        }
        if info.width > 2048 || info.height > 2048 {
            warnings.push("larger than the 3DS 2048 px texture limit".into());
        }
        let (pack, arc_member, inner) = self.arc_for_member(&member_rel)?;
        let mut r = report(true, "texture", "inspect");
        r.set("asset", asset)
            .set("source", self.rel(&bflim)?)
            .set("width", info.width)
            .set("height", info.height)
            .set("format", info.format_name.as_str())
            .set("format_id", info.format)
            .set("mip_levels", mips)
            .set("vram_bytes", info.width as usize * info.height as usize * 4)
            .set("pack", pack)
            .set("arc_member", arc_member)
            .set("member", inner)
            .set("warnings", strs(&warnings));
        Ok(r)
    }

    fn export_texture(&self, asset: &str, out_dir: &Path) -> R<Py> {
        let (png, _, _) = self.texture_paths(asset)?;
        self.require(&png, "texture PNG")?;
        let target = out_dir.join("textures").join(asset);
        copy2(&png, &target)?;
        let meta = png.with_file_name(format!("{}.meta.json", stem(&png)));
        if meta.is_file() {
            copy2(&meta, &target.with_file_name(format!("{}.meta.json", stem(&target))))?;
        }
        let info = self.inspect_texture(asset)?;
        let mut r = report(true, "texture", "export");
        r.set("asset", asset).set("exported", self.display(&target));
        for k in ["width", "height", "format", "mip_levels", "warnings"] {
            r.set(k, info.get(k).cloned().unwrap_or(Py::Null));
        }
        Ok(r)
    }

    fn replace_texture(&self, asset: &str, edited: &Path, stage: bool, preview: bool, allow_resize: bool, mod_dir: &Path) -> R<Py> {
        let (_png, bflim_path, member_rel) = self.texture_paths(asset)?;
        self.require(&bflim_path, "source BFLIM")?;
        self.require(edited, "replacement PNG")?;
        let original = std::fs::read(&bflim_path).map_err(other)?;
        let (pw, ph) = tw::png_size(edited).map_err(|e| Fail::Other(format!("OSError: {e}")))?;
        let (warnings, errors) = tw::validate_replacement(&original, pw, ph, allow_resize).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
        if !errors.is_empty() {
            return Err(Fail::Family(errors.join("; ")));
        }
        let bi = bflim::info(&original).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
        let mut info = tw::TexInfo::from(&bi);
        let (w, h, rgba) = tw::read_png_rgba(edited).map_err(|e| Fail::Other(format!("OSError: {e}")))?;
        if allow_resize && (w, h) != (info.width, info.height) {
            info.width = w;
            info.height = h;
        }
        let rebuilt = tw::encode_bflim(&rgba, w, h, &info, Some(&original)).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
        if rebuilt.len() != original.len() && !allow_resize {
            return Err(Fail::Family(format!(
                "re-encoded BFLIM is {} bytes, original {}; pass --allow-resize to store a different image size",
                rebuilt.len(),
                original.len()
            )));
        }
        let astem = stem(Path::new(asset));
        let out_bflim = self.save_binary("textures", &format!("{astem}.bflim"), &rebuilt)?;
        let (pack, arc_member, inner) = self.arc_for_member(&member_rel)?;
        let (arc_file, _) = self.arc_file_for(&member_rel)?;
        self.require(&arc_file, "source SARC")?;
        let new_arc = sarc::replace_member(&std::fs::read(&arc_file).map_err(other)?, &inner, &rebuilt).map_err(Fail::Other)?;
        let arc_out = self.save_binary("textures", &format!("{astem}_{}.arc", stem(Path::new(&arc_member))), &new_arc)?;
        let mut r = report(true, "texture", "replace");
        r.set("asset", asset)
            .set("warnings", strs(&warnings))
            .set("encoded", self.rel(&out_bflim)?)
            .set("pack", pack.as_str())
            .set("arc_member", arc_member.as_str())
            .set("member", inner)
            .set("bytes", rebuilt.len());
        if stage {
            r.set("staged", self.stage(&pack, &arc_member, &arc_out, &new_arc, mod_dir)?);
        }
        if preview {
            let (prgba, pi) = bflim::decode(&rebuilt).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
            let pp = self.edit_dir().join("textures").join(format!("{astem}.preview.png"));
            std::fs::create_dir_all(pp.parent().unwrap()).map_err(other)?;
            crate::png_out::write_rgba(&pp, pi.width as u32, pi.height as u32, &prgba, &[]).map_err(Fail::Other)?;
            r.set("preview", self.display(&pp));
            r.set("preview_note", "decoded from the encoded BFLIM, so ETC1/quantisation artefacts are visible (that is what the 3DS shows)");
        }
        Ok(r)
    }
}

// ---------------------------------------------------------------------------------------------- layouts

impl Ctx {
    /// (JSON in game_assets/layouts, source BFLYT/BFLAN, path relative to game_data/arcs)
    fn layout_paths(&self, asset: &str) -> R<(PathBuf, PathBuf, PathBuf)> {
        let json_path = self.root.join("game_assets").join("layouts").join(asset);
        let source_rel = Path::new(asset);
        if source_rel.extension().map(|e| e.to_string_lossy().into_owned()) != Some("json".into()) {
            return Err(Fail::Family("layout asset must be a .json exported by layout_tool".into()));
        }
        let no_json = source_rel.with_extension("");
        let binary = self.game_data().join(&no_json);
        let member_rel = no_json
            .strip_prefix("arcs")
            .map_err(|_| Fail::Family(format!("layout asset {} is not under game_assets/layouts/arcs", crate::bxon_grow::py_repr_str(asset))))?
            .to_path_buf();
        Ok((json_path, binary, member_rel))
    }

    fn inspect_layout(&self, asset: &str) -> R<Py> {
        let (json_path, binary, member_rel) = self.layout_paths(asset)?;
        self.require(&json_path, "layout JSON")?;
        self.require(&binary, "source layout")?;
        let doc = json::load_file(&json_path).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
        let (pack, arc_member, inner) = self.arc_for_member(&member_rel)?;
        let mut warnings: Vec<String> = vec![];
        let fmt = doc.get("format").cloned().unwrap_or(Py::Null);
        let panes_n = doc.get("panes").and_then(|p| p.as_list()).map_or(0, |l| l.len());
        if fmt.as_str() == Some("BFLYT")
            && let Some(Py::List(raw)) = doc.get("raw_sections").filter(|r| r.as_list().is_some_and(|l| !l.is_empty())) {
                let n = raw.iter().filter(|s| s.get("magic").and_then(|m| m.as_str()).is_some_and(|m| layout::PANE_MAGICS.contains(&m))).count();
                if n != panes_n {
                    warnings.push("pane count in JSON differs from the raw sections; edits will be refused".into());
                }
            }
        if fmt.as_str() == Some("BFLAN") {
            warnings.push("BFLAN keyframe payloads are edited as raw sections; the Panes view is preview-only".into());
        }
        let mut r = report(true, "layout", "inspect");
        r.set("asset", asset)
            .set("format", fmt)
            .set("panes", panes_n)
            .set("pack", pack)
            .set("arc_member", arc_member)
            .set("member", inner)
            .set("source", self.rel(&binary)?)
            .set("warnings", strs(&warnings));
        Ok(r)
    }

    fn export_layout(&self, asset: &str, out_dir: &Path) -> R<Py> {
        let (json_path, _, _) = self.layout_paths(asset)?;
        self.require(&json_path, "layout JSON")?;
        let target = out_dir.join("layouts").join(asset);
        copy2(&json_path, &target)?;
        let info = self.inspect_layout(asset)?;
        let mut r = report(true, "layout", "export");
        r.set("asset", asset).set("exported", self.display(&target));
        for k in ["format", "panes", "warnings"] {
            r.set(k, info.get(k).cloned().unwrap_or(Py::Null));
        }
        Ok(r)
    }

    fn replace_layout(&self, asset: &str, edited: &Path, stage: bool, preview: bool, mod_dir: &Path) -> R<Py> {
        let (_json, binary, member_rel) = self.layout_paths(asset)?;
        self.require(&binary, "source layout")?;
        self.require(edited, "edited layout JSON")?;
        let text = std::fs::read_to_string(edited).map_err(other)?;
        let doc = json::loads(&text).map_err(|e| Fail::Family(format!("{} is not valid JSON: {e}", edited.file_name().unwrap().to_string_lossy())))?;
        let original = std::fs::read(&binary).map_err(other)?;
        let is_flan = doc.get("format").and_then(|f| f.as_str()) == Some("BFLAN") || binary.extension().is_some_and(|e| e.eq_ignore_ascii_case("bflan"));
        let mut added_note = None;
        if !is_flan {
            let names = |d: &Py| -> Vec<String> {
                d.get("panes").and_then(|p| p.as_list()).map(|l| l.iter().filter_map(|p| p.get("name").and_then(|n| n.as_str()).map(String::from)).collect()).unwrap_or_default()
            };
            let retail = names(&layout::parse_bflyt(&original).map_err(Fail::Family)?);
            let added: Vec<String> = names(&doc).into_iter().filter(|n| !retail.contains(n)).collect();
            if !added.is_empty() {
                added_note = Some(format!(
                    "added pane(s) {}: the game builds them but does not draw them - its window code draws only the panes it looks up by name (emulator-tested: a copied text pane and a copied window frame in win_talk_3d stay invisible); move, resize or edit existing panes instead",
                    added.join(", ")
                ));
            }
        }
        let (rebuilt, notes): (Vec<u8>, Vec<String>) = if is_flan {
            (layout::build_bflan(&doc).map_err(Fail::Family)?, vec!["BFLAN raw sections are rebuilt; tag/frame edits are not interpreted".into()])
        } else {
            let mut doc = layout::complete(doc, &original).map_err(Fail::Family)?;
            let (b, _w) = layout::build_bflyt(&mut doc).map_err(Fail::Family)?;
            // Python reads `doc.get("_warnings", [])` from the document, but build_bflyt stores its warnings on a copy,
            // so the pane-edit warnings never reach this list (kept for parity)
            let notes = doc.get("_warnings").and_then(|w| w.as_list()).map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            (b, notes)
        };
        let mut warnings = notes;
        warnings.extend(added_note);
        if rebuilt.len() != original.len() {
            warnings.push(format!(
                "rebuilt layout is {} bytes (retail {}); the archive and pack are rebuilt at the new size",
                group(rebuilt.len()),
                group(original.len())
            ));
        }
        let bstem = stem(&binary);
        let suffix = binary.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let out = self.save_binary("layouts", &format!("{bstem}{suffix}"), &rebuilt)?;
        let (pack, arc_member, inner) = self.arc_for_member(&member_rel)?;
        let (arc_file, _) = self.arc_file_for(&member_rel)?;
        self.require(&arc_file, "source SARC")?;
        let new_arc = sarc::replace_member(&std::fs::read(&arc_file).map_err(other)?, &inner, &rebuilt).map_err(Fail::Other)?;
        let arc_out = self.save_binary("layouts", &format!("{bstem}_{}.arc", stem(Path::new(&arc_member))), &new_arc)?;
        let mut r = report(true, "layout", "replace");
        r.set("asset", asset)
            .set("warnings", strs(&warnings))
            .set("encoded", self.rel(&out)?)
            .set("pack", pack.as_str())
            .set("arc_member", arc_member.as_str())
            .set("member", inner)
            .set("bytes", rebuilt.len());
        if stage {
            r.set("staged", self.stage(&pack, &arc_member, &arc_out, &new_arc, mod_dir)?);
        }
        if preview {
            let parsed = if rebuilt.starts_with(b"FLAN") { layout::parse_bflan(&rebuilt) } else { layout::parse_bflyt(&rebuilt) }.map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
            let pj = self.edit_dir().join("layouts").join(format!("{bstem}.preview.json"));
            std::fs::create_dir_all(pj.parent().unwrap()).map_err(other)?;
            crate::extract::write_text(&pj, &json::dumps_utf8_with_indent(&parsed, 2)).map_err(other)?;
            r.set("preview", self.display(&pj));
        }
        Ok(r)
    }
}

// ---------------------------------------------------------------------------------------------- entry point

/// What `asset_replace.py main` produces: the result, stdout lines, stderr lines and the exit code.
pub struct Outcome {
    pub result: Py,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
    pub code: i32,
}

/// True when `run` handles this argument list in Rust (texture / layout families).
pub fn handles(args: &[String]) -> bool {
    args.iter().position(|a| a == "--family").and_then(|i| args.get(i + 1)).is_some_and(|f| PORTED.contains(&f.as_str()))
}

/// `asset_replace.main(argv)` for the ported families.
pub fn run(root: &Path, args: &[String]) -> Result<Outcome, String> {
    let mut action = None;
    let (mut family, mut asset, mut file, mut out, mut mod_dir) = (None, None, None, None, None);
    let (mut stage, mut preview, mut resize, mut as_json) = (false, false, false, false);
    let mut codec = "dspadpcm".to_string();
    let (mut texture, mut indices): (Option<String>, bool) = (None, false);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let mut val = || -> Result<String, String> {
            i += 1;
            args.get(i).cloned().ok_or_else(|| format!("argument {a}: expected one argument"))
        };
        match a {
            "--family" => family = Some(val()?),
            "--asset" => asset = Some(val()?),
            "--file" => file = Some(PathBuf::from(val()?)),
            "--out" => out = Some(PathBuf::from(val()?)),
            "--mod" => mod_dir = Some(PathBuf::from(val()?)),
            "--texture" => texture = Some(val()?),
            "--codec" => {
                let c = val()?;
                if c != "dspadpcm" && c != "pcm16" {
                    return Err(format!("argument --codec: invalid choice: '{c}' (choose from 'dspadpcm', 'pcm16')"));
                }
                codec = c;
            }
            "--stage" => stage = true,
            "--preview" => preview = true,
            "--allow-resize" => resize = true,
            "--json" => as_json = true,
            "--indices" => indices = true,
            "inspect" | "export" | "replace" if action.is_none() => action = Some(a.to_string()),
            other => return Err(format!("unrecognized arguments: {other}")),
        }
        i += 1;
    }
    let action = action.ok_or("the following arguments are required: action")?;
    let family = family.ok_or("the following arguments are required: --family")?;
    let asset = asset.ok_or("the following arguments are required: --asset")?;
    if !PORTED.contains(&family.as_str()) {
        return Err(format!("family {family} is not ported to Rust yet (run tools/asset_replace.py)"));
    }
    if action == "replace" && file.is_none() {
        return Err("--file is required for replace".into());
    }
    let root = std::path::absolute(root).map_err(|e| e.to_string())?;
    let abs = |p: PathBuf| if p.is_absolute() { p } else { root.join(p) };
    let out = abs(out.unwrap_or_else(|| PathBuf::from("build").join("exports")));
    let mod_dir = abs(mod_dir.unwrap_or_else(|| PathBuf::from("mod")));
    let file = file.map(|f| if f.is_absolute() { f } else { normalize(&root.join(f)) });
    let ctx = Ctx { root, probe: None };
    if action == "replace" && family == "model-texture" && texture.is_none() {
        return Err("--texture is required to replace a model texture".into());
    }
    let res = match (action.as_str(), family.as_str()) {
        ("inspect", "model" | "model-texture") => ctx.inspect_model(&asset, texture.as_deref()),
        ("export", "model" | "model-texture") => ctx.export_model(&asset, &out),
        (_, "model") => ctx.replace_model_geometry(&asset, file.as_deref().unwrap(), indices, stage, preview, &mod_dir),
        (_, "model-texture") => ctx.replace_model_texture(&asset, texture.as_deref().unwrap(), file.as_deref().unwrap(), stage, preview, resize, &mod_dir),
        ("inspect", "texture") => ctx.inspect_texture(&asset),
        ("inspect", "map") => ctx.inspect_map(&asset),
        ("inspect", "audio") => ctx.inspect_audio(&asset),
        ("export", "audio") => ctx.export_audio(&asset, &out),
        (_, "audio") => ctx.replace_audio(&asset, file.as_deref().unwrap(), &codec, stage, preview, &mod_dir),
        ("inspect", _) => ctx.inspect_layout(&asset),
        ("export", "texture") => ctx.export_texture(&asset, &out),
        ("export", "map") => ctx.export_map(&asset, &out),
        ("export", _) => ctx.export_layout(&asset, &out),
        (_, "texture") => ctx.replace_texture(&asset, file.as_deref().unwrap(), stage, preview, resize, &mod_dir),
        (_, "map") => ctx.replace_map(&asset, file.as_deref().unwrap(), stage, preview, &mod_dir),
        _ => ctx.replace_layout(&asset, file.as_deref().unwrap(), stage, preview, &mod_dir),
    };
    let result = match res {
        Ok(r) => r,
        Err(Fail::Exit(e)) => return Ok(Outcome { result: Py::Null, stdout: vec![], stderr: vec![e], code: 1 }),
        Err(Fail::Crash(e)) => return Ok(Outcome { result: Py::Null, stdout: vec![], stderr: vec!["Traceback (most recent call last):".into(), e], code: 1 }),
        Err(Fail::Family(e)) | Err(Fail::Other(e)) => {
            let mut r = report(false, &family, &action);
            r.set("error", e);
            r
        }
    };
    let mut stdout = vec![];
    let mut stderr = vec![];
    for w in result.get("warnings").and_then(|w| w.as_list()).unwrap_or(&[]) {
        stderr.push(format!("warning: {}", w.as_str().unwrap_or("")));
    }
    if let Some(e) = result.get("error").and_then(|e| e.as_str()) {
        stderr.push(format!("error: {e}"));
    }
    if let Some(m) = result.get("staged").and_then(|s| s.get("mod_file")).and_then(|m| m.as_str()) {
        stdout.push(format!("staged {m}"));
    }
    if let Some(p) = result.get("preview").and_then(|p| p.as_str()) {
        stdout.push(format!("preview {p}"));
    }
    stdout.push(if as_json { json::dumps_compact(&result, false) } else { json::dumps_utf8_with_indent(&result, 2) });
    let code = if result.get("ok") == Some(&Py::Bool(true)) { 0 } else { 2 };
    Ok(Outcome { result, stdout, stderr, code })
}

// ---------------------------------------------------------------------------------------------- audio (RP3g)

impl Ctx {
    /// (WAV in game_assets/audio, source BCSTM in game_data)
    fn audio_paths(&self, asset: &str) -> R<(PathBuf, PathBuf)> {
        let wav = self.root.join("game_assets").join("audio").join(asset);
        if !wav.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) {
            return Err(Fail::Family("audio asset must be a .wav path under game_assets/audio".into()));
        }
        Ok((wav, self.game_data().join(Path::new(asset).with_extension("bcstm"))))
    }

    fn inspect_audio(&self, asset: &str) -> R<Py> {
        let (_, bcstm) = self.audio_paths(asset)?;
        self.require(&bcstm, "source BCSTM")?;
        let (info, _) = crate::audio::parse_info(&std::fs::read(&bcstm).map_err(other)?).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
        let codec = match info.codec {
            0 => "PCM8",
            1 => "PCM16",
            2 => "DSP-ADPCM",
            _ => "unknown",
        };
        let mut warnings = vec![];
        if info.codec == 2 {
            warnings.push("DSP-ADPCM is re-encoded from the WAV; it is lossy (about -40 dB noise)".to_string());
        }
        if info.looped {
            warnings.push(format!("the stream loops from sample {}; the loop point is kept", info.loop_start));
        }
        let mut r = report(true, "audio", "inspect");
        r.set("asset", asset)
            .set("source", self.rel(&bcstm)?)
            .set("codec", codec)
            .set("sample_rate", info.sample_rate)
            .set("channels", info.channels)
            .set("total_samples", info.total_samples)
            .set("loop", info.looped)
            .set("warnings", strs(&warnings));
        Ok(r)
    }

    fn export_audio(&self, asset: &str, out_dir: &Path) -> R<Py> {
        let (wav, _) = self.audio_paths(asset)?;
        self.require(&wav, "audio WAV")?;
        let target = out_dir.join("audio").join(asset);
        copy2(&wav, &target)?;
        let info = self.inspect_audio(asset)?;
        let mut r = report(true, "audio", "export");
        r.set("asset", asset).set("exported", self.display(&target));
        for k in ["codec", "sample_rate", "channels", "total_samples", "warnings"] {
            r.set(k, info.get(k).cloned().unwrap_or(Py::Null));
        }
        Ok(r)
    }

    fn replace_audio(&self, asset: &str, edited: &Path, codec: &str, stage: bool, preview: bool, mod_dir: &Path) -> R<Py> {
        use crate::audio_write as aw;
        let (_, bcstm) = self.audio_paths(asset)?;
        self.require(&bcstm, "source BCSTM")?;
        self.require(edited, "replacement WAV")?;
        let template = std::fs::read(&bcstm).map_err(other)?;
        let (info, _) = crate::audio::parse_info(&template).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
        let (pcm, rate, channels) = aw::wav_to_pcm16(&std::fs::read(edited).map_err(other)?).map_err(|e| Fail::Other(format!("Error: {e}")))?;
        let mut warnings = vec![];
        if channels != info.channels as usize {
            return Err(Fail::Family(format!(
                "the WAV is {channels} channel(s) but the stream is {0}; mix it to {0} channel(s) first",
                info.channels
            )));
        }
        if rate != info.sample_rate {
            warnings.push(format!("resampled from {rate} Hz to the stream's {} Hz", info.sample_rate));
        }
        let rebuilt = if codec == "dspadpcm" {
            let r = aw::build_bcstm_dsp(&template, &pcm, rate, channels).map_err(Fail::Other)?;
            warnings.push("DSP-ADPCM is lossy; the preview is the decoded encoded stream".into());
            r
        } else {
            let r = aw::build_bcstm(&template, &pcm, rate, channels).map_err(Fail::Other)?;
            warnings.push("PCM16 is lossless but ~4x larger than the retail DSP-ADPCM stream".into());
            r
        };
        if rebuilt.len() > template.len() {
            warnings.push(format!(
                "the stream grew by {} bytes; a Luma LayeredFS file handles that, but a same-slot RomFS patch does not (use tools/export_mod.py)",
                group(rebuilt.len() - template.len())
            ));
        }
        let name = Path::new(asset).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let out = self.save_binary("audio", &format!("{name}.bcstm"), &rebuilt)?;
        let mut r = report(true, "audio", "replace");
        r.set("asset", asset)
            .set("codec", codec)
            .set("warnings", strs(&warnings))
            .set("encoded", self.rel(&out)?)
            .set("bytes", rebuilt.len())
            .set("original_bytes", template.len());
        if stage {
            // asset already starts with "romfs/" (it mirrors game_data/romfs)
            let target = mod_dir.join(Path::new(asset).with_extension("bcstm"));
            std::fs::create_dir_all(target.parent().unwrap()).map_err(other)?;
            std::fs::write(&target, &rebuilt).map_err(other)?;
            let mut st = Py::dict();
            st.set("mod_file", self.display(&target)).set("bytes", rebuilt.len());
            r.set("staged", st);
        }
        if preview {
            let (pcm16, rate2, ch2) = crate::audio::decode(&rebuilt).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
            let wav = self.edit_dir().join("audio").join(format!("{name}.preview.wav"));
            std::fs::create_dir_all(wav.parent().unwrap()).map_err(other)?;
            std::fs::write(&wav, crate::audio::wav_bytes(&pcm16, rate2, ch2).map_err(Fail::Other)?).map_err(other)?;
            r.set("preview", self.display(&wav));
        }
        Ok(r)
    }
}

// ---------------------------------------------------------------------------------------------- maps (RP3d)

fn truthy(v: Option<&Py>) -> Option<&Py> {
    v.filter(|v| match v {
        Py::Null => false,
        Py::Bool(b) => *b,
        Py::Int(i) => *i != 0,
        Py::Float(f) => *f != 0.0,
        Py::Str(s) => !s.is_empty(),
        Py::List(l) => !l.is_empty(),
        Py::Dict(d) => !d.is_empty(),
    })
}

fn list_of(v: Option<&Py>) -> Vec<Py> {
    truthy(v).and_then(|x| x.as_list()).map(|l| l.to_vec()).unwrap_or_default()
}

/// Python `str(value)` in an f-string.
fn py_str(v: &Py) -> String {
    match v {
        Py::Str(s) => s.clone(),
        Py::Int(i) => i.to_string(),
        Py::Float(f) => json::py_float(*f),
        Py::Bool(b) => if *b { "True".into() } else { "False".into() },
        Py::Null => "None".into(),
        o => json::dumps_compact(o, false),
    }
}

fn group_signed(n: i64) -> String {
    if n < 0 { format!("-{}", group(n.unsigned_abs() as usize)) } else { group(n as usize) }
}

impl Ctx {
    fn map_paths(&self, map_id: &str) -> (PathBuf, PathBuf) {
        (
            self.root.join("game_assets").join("maps").join(map_id).join("scene.json"),
            self.game_data().join("packs").join("level3d").join(map_id).join("level3d.bxon"),
        )
    }

    fn inspect_map(&self, map_id: &str) -> R<Py> {
        let (scene, source) = self.map_paths(map_id);
        self.require(&scene, "decoded map scene")?;
        self.require(&source, "level3d source")?;
        let doc = json::load_file(&scene).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
        let objs = doc.get("objects").and_then(|o| o.as_list()).map_or(0, |l| l.len());
        let mut r = report(true, "map", "inspect");
        r.set("asset", map_id)
            .set("objects", objs)
            .set("source", self.rel(&source)?)
            .set("background", doc.get("background_bch").cloned().unwrap_or(Py::Null))
            .set("warnings", strs(&if truthy(doc.get("objects")).is_some() { vec![] } else { vec!["this map has no recovered placement records".to_string()] }));
        Ok(r)
    }

    fn export_map(&self, map_id: &str, out_dir: &Path) -> R<Py> {
        let (scene, _) = self.map_paths(map_id);
        self.require(&scene, "decoded map scene")?;
        let target = out_dir.join("maps").join(map_id).join("scene.json");
        copy2(&scene, &target)?;
        let info = self.inspect_map(map_id)?;
        let mut r = report(true, "map", "export");
        r.set("asset", map_id).set("exported", self.display(&target)).set("objects", info.get("objects").cloned().unwrap_or(Py::Null));
        Ok(r)
    }

    fn stage_file(&self, pack: &str, member: &str, file: &Path, mod_dir: &Path, work: Option<&Path>) -> R<Py> {
        let data = std::fs::read(file).map_err(other)?;
        if let Some(p) = &self.probe {
            p.borrow_mut().push(crate::drafts::Written { pack: pack.into(), member: member.into(), original: None, data, shared: false });
            return Ok(Py::Null);
        }
        let s = crate::modfs::stage_member(&self.root, pack, member, &data, mod_dir, work).map_err(Fail::Other)?;
        Ok(staged_dict(s, file))
    }

    /// Where the last Save to mod of a level noted what it wrote into a table; `None` for a mod in another folder.
    fn level_record(&self, pack: &str, member: &str, mod_dir: &Path) -> Option<PathBuf> {
        let same = std::path::absolute(mod_dir).ok() == std::path::absolute(self.root.join("mod")).ok();
        same.then(|| self.root.join("build").join("level_save").join(pack.trim_end_matches(".pack")).join(member))
    }

    /// Whether a level save has edits in this table that it may have to take back.
    fn level_wrote(&self, pack: &str, member: &str, mod_dir: &Path) -> bool {
        self.level_record(pack, member, mod_dir).is_some_and(|p| p.is_file())
    }

    /// Puts the edits of a level save into a table that all levels and the Tables page share. `original`: the game's
    /// table, `edited`: the same with every edit of the level drafts, also written to `game_assets/tables`.
    fn put_level_table(&self, pack: &str, member: &str, original: &[u8], edited: &[u8], cell: fn(usize) -> std::ops::Range<usize>, stage: bool, mod_dir: &Path) -> R<Py> {
        if let Some(p) = &self.probe {
            p.borrow_mut().push(crate::drafts::Written { pack: pack.into(), member: member.into(), original: Some(original.to_vec()), data: edited.to_vec(), shared: true });
            return Ok(Py::dict());
        }
        let stem = member.trim_end_matches(".bxon");
        let file = self.root.join("game_assets").join("tables").join(pack.trim_end_matches(".pack")).join(format!("{stem}.patched.bxon"));
        let record = self.level_record(pack, member, mod_dir);
        // saves from before there was a record left the same bytes in the patched file
        let last = record.as_ref().and_then(|p| std::fs::read(p).or_else(|_| std::fs::read(&file)).ok());
        std::fs::create_dir_all(file.parent().unwrap()).map_err(other)?;
        std::fs::write(&file, edited).map_err(other)?;
        let mut d = Py::dict();
        d.set("file", self.rel(&file)?);
        if stage {
            let s = crate::modfs::stage_member_with(&self.root, pack, member, mod_dir, |cur| Ok(merge_level_table(original, edited, last.as_deref(), cur, cell))).map_err(Fail::Other)?;
            d.set("staged", staged_dict(s, &file));
            if let Some(p) = record {
                if edited == original {
                    let _ = std::fs::remove_file(&p);
                } else {
                    std::fs::create_dir_all(p.parent().unwrap()).map_err(other)?;
                    std::fs::write(&p, edited).map_err(other)?;
                }
            }
        }
        Ok(d)
    }

    /// `patch_game.rebuild_pack`: `pack` with `member` replaced, written to `out`.
    fn rebuild_level_pack(&self, pack: &Path, data: &[u8], out: &Path, member: &str) -> R<usize> {
        if let Some(p) = &self.probe {
            let rel = out.strip_prefix(self.root.join("mod").join("romfs")).unwrap_or(out).to_string_lossy().replace('\\', "/");
            p.borrow_mut().push(crate::drafts::Written { pack: rel, member: member.into(), original: None, data: data.to_vec(), shared: false });
            return Ok(0);
        }
        let built = crate::pack::rebuild(&std::fs::read(pack).map_err(other)?, member, data)
            .map_err(|e| if e.starts_with("pack has no member") { Fail::Other(format!("ValueError: {} has no {member} entry", pstr(pack))) } else { Fail::Other(e) })?;
        std::fs::create_dir_all(out.parent().unwrap()).map_err(other)?;
        std::fs::write(out, &built).map_err(other)?;
        Ok(built.len())
    }

    /// `asset_replace._with_new_rows`: retail plus the rows table_extend added to the mod's copy.
    fn with_new_rows(&self, retail: &[u8], pack_rel: &str, member: &str, mod_dir: &Path) -> R<Vec<u8>> {
        let pack_file = mod_dir.join("romfs").join(pack_rel);
        if !pack_file.is_file() {
            return Ok(retail.to_vec());
        }
        let p = crate::pack::Pack::parse(&std::fs::read(&pack_file).map_err(other)?).map_err(Fail::Other)?;
        let grown = p.entries.iter().find(|e| e.name == member).map(|e| p.data(e).to_vec()).ok_or_else(|| Fail::Other("StopIteration".into()))?;
        let rd = |d: &[u8]| u32::from_le_bytes(d[0x20..0x24].try_into().unwrap()) as usize;
        let n_ret = rd(retail);
        if rd(&grown) <= n_ret {
            return Ok(retail.to_vec());
        }
        let mut out = grown[..0x2C].to_vec();
        out.extend_from_slice(&retail[0x2C..0x2C + n_ret * 8]);
        out.extend_from_slice(&grown[0x2C + n_ret * 8..]);
        Ok(out)
    }

    fn replace_map(&self, map_id: &str, project: &Path, stage: bool, preview: bool, mod_dir: &Path) -> R<Py> {
        use crate::level_write as lw;
        let (_scene, source) = self.map_paths(map_id);
        self.require(&source, "level3d source")?;
        self.require(project, "map project JSON")?;
        let doc = json::load_file(project).map_err(|e| Fail::Other(format!("JSONDecodeError: {e}")))?;
        let edits = list_of(doc.get("edits"));
        let source_bytes = std::fs::read(&source).map_err(other)?;
        let mut raw = source_bytes.clone();
        let mut warnings: Vec<String> = vec![];
        if edits.is_empty() {
            warnings.push("the project has no changed transforms; the BXON is rebuilt unchanged".into());
        }
        for edit in &edits {
            let offset = crate::bxon::py_int16(&py_str(edit.get("offset").ok_or_else(|| Fail::Other("KeyError: 'offset'".into()))?))
                .ok_or_else(|| Fail::Other("ValueError: invalid literal for int() with base 16".into()))?;
            if offset < 0 || offset as usize + 4 > raw.len() {
                return Err(Fail::Family(format!("offset 0x{offset:X} is outside the {}-byte level3d.bxon", raw.len())));
            }
            let value = edit.get("value").ok_or_else(|| Fail::Other("KeyError: 'value'".into()))?;
            if edit.get("type").and_then(|t| t.as_str()).unwrap_or("f32") == "f32" {
                let f = value.as_float().ok_or_else(|| Fail::Other("ValueError: could not convert string to float".into()))?;
                if !(-1e7 < f && f < 1e7) {
                    return Err(Fail::Family(format!("offset 0x{offset:X}: implausible value {}", py_str(value))));
                }
            }
            crate::maps::write_edit(&mut raw, offset as usize, edit).map_err(Fail::Family)?;
        }
        let ops = list_of(doc.get("ops"));
        let patched = if !ops.is_empty() {
            let (patched, _results) = crate::level_records::apply_ops(&self.root, &raw, &ops).map_err(|e| Fail::Family(format!("record operation refused: {e}")))?;
            warnings.push(format!("{} record operation(s) applied; the level grew by {} bytes", ops.len(), group_signed(patched.len() as i64 - raw.len() as i64)));
            warnings.push("Emulator-proven: an NPC record appended to its own array loads and appears in game (docs/reference/LEVEL_FORMAT.md). Also proven: deleting actor records (an array element is removed, or the layer-mask byte +0x5F of a lone record is zeroed so the game skips it), exits and collision. Not yet proven: 68/120-byte placements.".into());
            let has = |k: &str| ops.iter().any(|o| o.get("op").and_then(|x| x.as_str()) == Some(k));
            if has("import") {
                warnings.push("Records copied from another level (Add menu): the level decodes with them, but a record of a kind the level did not have is emulator-proven for a treasure chest (tools/emu/add_probe.py); other kinds are not.".into());
            }
            if has("npc_path") {
                warnings.push("Character walk paths (actor +0x10): the format is read from the 264 retail paths and every one rewrites and decodes, but a changed path is not emulator-tested yet (speed and the end-of-path rule are not traced).".into());
            }
            if has("delete") {
                warnings.push("deleted records shift the index of later records; scripts that refer to them by index may need a check".into());
            }
            patched
        } else {
            raw.clone()
        };
        let maps_dir = if self.probe.is_some() { self.root.join("build").join("draft_check").join(map_id) } else { self.root.join("game_assets").join("maps").join(map_id) };
        let out = maps_dir.join("level3d.patched.bxon");
        std::fs::create_dir_all(&maps_dir).map_err(other)?;
        std::fs::write(&out, &patched).map_err(other)?;
        let mut result = report(true, "map", "replace");
        result
            .set("asset", map_id)
            .set("edits", edits.len())
            .set("warnings", Py::List(vec![]))
            .set("encoded", self.rel(&out)?)
            .set("changed", patched != source_bytes)
            .set("bytes", patched.len());

        // collision
        let collision = list_of(doc.get("collision"));
        let moved = |m: &Py| -> R<bool> {
            let d = list_of(m.get("delta"));
            let any = d.iter().map(|v| v.as_float().map(|f| f.abs() > 1e-6)).collect::<Option<Vec<bool>>>().ok_or_else(|| Fail::Other("ValueError: delta".into()))?.into_iter().any(|x| x);
            Ok(any)
        };
        let mut moves = vec![];
        for m in &collision {
            if truthy(m.get("drop")).is_some() || moved(m)? || truthy(m.get("vertex_deltas")).is_some() {
                moves.push(m.clone());
            }
        }
        let boxes = list_of(doc.get("collision_boxes"));
        let meshes = list_of(doc.get("collision_meshes"));
        let in_file = |b: &Py, kind: &str| {
            let files = list_of(b.get("files"));
            if files.is_empty() { kind == "chit" } else { files.iter().any(|f| f.as_str() == Some(kind)) }
        };
        if !moves.is_empty() || !boxes.is_empty() || !meshes.is_empty() {
            let bg = lw::bg_name(&self.root, map_id);
            let mut coll = Py::dict();
            coll.set("shapes_moved", moves.len()).set("boxes_added", boxes.len() + meshes.len());
            for kind in ["chit", "yhit"] {
                let mine: Vec<&Py> = moves.iter().filter(|m| m.get("file").and_then(|f| f.as_str()).unwrap_or("chit") == kind).collect();
                let my_boxes: Vec<&Py> = boxes.iter().filter(|b| in_file(b, kind)).collect();
                let my_meshes: Vec<&Py> = meshes.iter().filter(|b| in_file(b, kind)).collect();
                if mine.is_empty() && my_boxes.is_empty() && my_meshes.is_empty() {
                    continue;
                }
                let src = self.game_data().join("packs").join("3d").join("bg").join(&bg).join(format!("{bg}_{kind}.rcb"));
                self.require(&src, "collision file")?;
                let mut blob = lw::base_rcb(&self.root, &bg, kind).map_err(|e| Fail::Other(format!("OSError: {e}")))?;
                let shape_of = |m: &Py| -> R<usize> { m.get("shape").and_then(crate::text::py_int).map(|v| v as usize).ok_or_else(|| Fail::Other("KeyError: 'shape'".into())) };
                for m in &mine {
                    if truthy(m.get("delta")).is_some() && moved(m)? {
                        let d = list_of(m.get("delta"));
                        let f = |i: usize| d.get(i).and_then(|v| v.as_float()).unwrap_or(0.0);
                        lw::translate_shape(&mut blob, shape_of(m)?, [f(0), f(1), f(2)]).map_err(|e| Fail::Other(format!("IndexError: {e}")))?;
                    }
                    if let Some(vd) = truthy(m.get("vertex_deltas")) {
                        let mut deltas = vec![];
                        for (k, v) in vd.items() {
                            let k = crate::text::py_int(&Py::Str(k.clone())).ok_or_else(|| Fail::Other(format!("ValueError: vertex index '{k}'")))?;
                            let l = list_of(Some(v));
                            let g = |i: usize| l.get(i).and_then(|x| x.as_float()).ok_or_else(|| Fail::Other("ValueError: vertex delta".into()));
                            deltas.push((k, [g(0)?, g(1)?, g(2)?]));
                        }
                        lw::apply_vertex_deltas(&mut blob, shape_of(m)?, &deltas).map_err(|e| Fail::Other(format!("IndexError: {e}")))?;
                    }
                }
                for m in &mine {
                    if truthy(m.get("drop")).is_some() {
                        lw::drop_shape(&mut blob, shape_of(m)?).map_err(|e| Fail::Other(format!("IndexError: {e}")))?;
                    }
                }
                for b in &my_boxes {
                    let v3 = |k: &str| -> R<[f64; 3]> {
                        let l = list_of(b.get(k));
                        let g = |i: usize| l.get(i).and_then(|v| v.as_float()).ok_or_else(|| Fail::Other(format!("KeyError: '{k}'")));
                        Ok([g(0)?, g(1)?, g(2)?])
                    };
                    blob = lw::add_box(&blob, v3("lo")?, v3("hi")?).map_err(Fail::Other)?;
                }
                for cm in &my_meshes {
                    let mut verts = vec![];
                    for v in list_of(cm.get("verts")) {
                        let l = list_of(Some(&v));
                        let g = |i: usize| l.get(i).and_then(|x| x.as_float()).ok_or_else(|| Fail::Other("ValueError: mesh vertex".into()));
                        verts.push([g(0)?, g(1)?, g(2)?]);
                    }
                    let mut tris = vec![];
                    for t in list_of(cm.get("tris")) {
                        let l = list_of(Some(&t));
                        let g = |i: usize| l.get(i).and_then(crate::text::py_int).ok_or_else(|| Fail::Other("ValueError: mesh triangle".into()));
                        tris.push([g(0)? as u16, g(1)? as u16, g(2)? as u16]);
                    }
                    let attribute = cm.get("attribute").and_then(crate::text::py_int).unwrap_or(0) as u16;
                    if !verts.is_empty() && !tris.is_empty() {
                        blob = lw::add_mesh(&blob, &verts, &tris, 0, attribute).map_err(Fail::Other)?;
                    }
                }
                let coll_out = maps_dir.join(format!("{bg}_{kind}.patched.rcb"));
                std::fs::write(&coll_out, &blob).map_err(other)?;
                if kind == "chit" {
                    coll.set("file", self.rel(&coll_out)?);
                }
                coll.set(&format!("{kind}_file"), self.rel(&coll_out)?);
                if stage {
                    let staged = self.stage_file(&format!("3d/bg/{bg}.pack"), &format!("{bg}_{kind}.rcb"), &coll_out, mod_dir, None)?;
                    coll.set(if kind == "yhit" { "staged_yhit" } else { "staged" }, staged);
                }
                let who = if kind == "chit" { "hero" } else { "monster symbols" };
                warnings.push(format!("{} shape edit(s) and {} added mesh(es) in {bg}_{kind}.rcb ({who}; proven in the emulator: docs/reference/COLLISION.md)", mine.len(), my_boxes.len() + my_meshes.len()));
            }
            result.set("collision", coll);
        }
        // lights and materials of the 3D background (same-size BCH patches)
        let light_edits = list_of(doc.get("lights"));
        let mat_edits = list_of(doc.get("materials"));
        if !light_edits.is_empty() || !mat_edits.is_empty() {
            let bg = lw::bg_name(&self.root, map_id);
            let bch_src = self.game_data().join("packs").join("3d").join("bg").join(&bg).join(format!("{bg}.bch"));
            self.require(&bch_src, "background BCH")?;
            let mut bch = std::fs::read(&bch_src).map_err(other)?;
            if !light_edits.is_empty() {
                bch = crate::level_extras::patch_lights(&bch, &light_edits).map_err(|e| Fail::Family(format!("light edit refused: {e}")))?;
            }
            if !mat_edits.is_empty() {
                bch = crate::level_extras::patch_materials(&bch, &mat_edits).map_err(|e| Fail::Family(format!("material edit refused: {e}")))?;
            }
            let bch_out = maps_dir.join(format!("{bg}.patched.bch"));
            std::fs::write(&bch_out, &bch).map_err(other)?;
            let staged = if stage { Some(self.stage_file(&format!("3d/bg/{bg}.pack"), &format!("{bg}.bch"), &bch_out, mod_dir, None)?) } else { None };
            for (key, n) in [("lights", light_edits.len()), ("materials", mat_edits.len())] {
                if n > 0 {
                    let mut d = Py::dict();
                    d.set("edited", n).set("file", self.rel(&bch_out)?);
                    if let Some(s) = &staged {
                        d.set("staged", s.clone());
                    }
                    result.set(key, d);
                }
            }
            warnings.push(format!("{} light edit(s) and {} material/UV/glow edit(s) patched in {bg}.bch (same size)", light_edits.len(), mat_edits.len()));
        }
        if stage {
            let pack = self.game_data().join("romfs").join("level3d").join(format!("{map_id}.pack"));
            self.require(&pack, "level3d pack")?;
            let target = mod_dir.join("romfs").join("level3d").join(format!("{map_id}.pack"));
            let n = self.rebuild_level_pack(&pack, &patched, &target, "level3d.bxon")?;
            let mut s = Py::dict();
            s.set("mod_file", self.display(&target)).set("bytes", n);
            result.set("staged", s);
        }

        // 2D
        let section = truthy(doc.get("level2d")).cloned().unwrap_or(Py::dict());
        let target2d = mod_dir.join("romfs").join("level2d").join(format!("{map_id}.pack"));
        let mut level2d_staged = false;
        if truthy(section.get("edits")).is_some() || truthy(section.get("ops")).is_some() {
            let src2d = self.game_data().join("packs").join("level2d").join(map_id).join("level2d.bxon");
            self.require(&src2d, "level2d source")?;
            let (patched2d, notes) = lw::apply_level2d(&self.root, &std::fs::read(&src2d).map_err(other)?, &section).map_err(|e| Fail::Family(format!("2D change refused: {e}")))?;
            let out2d = maps_dir.join("level2d.patched.bxon");
            std::fs::write(&out2d, &patched2d).map_err(other)?;
            warnings.extend(notes);
            warnings.push("2D-mode edits: moves are plain field writes; duplicates/deletes use the same append-only record tool as 3D. Emulator-proven: moving, duplicating and deleting 2D actors (Cobblestone church, tools/emu/map2d_probe.py).".into());
            let mut l2 = Py::dict();
            l2.set("edits", list_of(section.get("edits")).len()).set("ops", list_of(section.get("ops")).len()).set("file", self.rel(&out2d)?);
            if stage {
                let pack2d = self.game_data().join("romfs").join("level2d").join(format!("{map_id}.pack"));
                self.require(&pack2d, "level2d pack")?;
                let n = self.rebuild_level_pack(&pack2d, &patched2d, &target2d, "level2d.bxon")?;
                let mut s = Py::dict();
                s.set("mod_file", self.display(&target2d)).set("bytes", n);
                l2.set("staged", s);
                level2d_staged = self.probe.is_none();
            }
            result.set("level2d", l2);
        }
        let cells = list_of(section.get("cells"));
        let grid_edits = list_of(section.get("grid_edits"));
        let new_grids = list_of(section.get("new_grids"));
        if !cells.is_empty() || !grid_edits.is_empty() || !new_grids.is_empty() {
            let src_dm = self.game_data().join("packs").join("level2d").join(map_id).join("leveldmap.bxon");
            self.require(&src_dm, "leveldmap source")?;
            let patched_dm = lw::apply_dmap(&std::fs::read(&src_dm).map_err(other)?, &cells, &grid_edits, &new_grids).map_err(|e| Fail::Family(format!("2D collision change refused: {e}")))?;
            let out_dm = maps_dir.join("leveldmap.patched.bxon");
            std::fs::write(&out_dm, &patched_dm).map_err(other)?;
            let mut c2 = Py::dict();
            c2.set("cells", cells.len()).set("grid_edits", grid_edits.len()).set("new_grids", new_grids.len()).set("file", self.rel(&out_dm)?);
            warnings.push(format!(
                "2D collision updated in leveldmap.bxon ({} cell(s), {} grid edit(s), {} new grid(s))",
                cells.len(),
                grid_edits.len(),
                new_grids.len()
            ));
            if stage {
                let source_pack = if level2d_staged { target2d.clone() } else { self.game_data().join("romfs").join("level2d").join(format!("{map_id}.pack")) };
                self.require(&source_pack, "level2d pack")?;
                let tmp = self.root.join("build").join("staged").join(format!("level2d_{map_id}.src.pack"));
                std::fs::create_dir_all(tmp.parent().unwrap()).map_err(other)?;
                std::fs::write(&tmp, std::fs::read(&source_pack).map_err(other)?).map_err(other)?;
                let n = self.rebuild_level_pack(&tmp, &patched_dm, &target2d, "leveldmap.bxon")?;
                let mut s = Py::dict();
                s.set("mod_file", self.display(&target2d)).set("bytes", n);
                c2.set("staged", s);
            }
            result.set("collision2d", c2);
        }
        let tiles = list_of(section.get("tiles"));
        if !tiles.is_empty() {
            let bg2d = truthy(section.get("background")).map(py_str).unwrap_or_else(|| map_id.to_string());
            let src_chp = self.game_data().join("packs").join("2d").join("bg").join(&bg2d).join(format!("{bg2d}.chp"));
            self.require(&src_chp, "2D map (.chp)")?;
            let new_chips: Vec<Vec<i64>> = list_of(section.get("new_chips")).iter().map(|c| c.as_list().unwrap_or(&[]).iter().map(|v| crate::text::py_int(v).unwrap_or(0)).collect()).collect();
            let patched_chp = lw::apply_chp(&std::fs::read(&src_chp).map_err(other)?, &tiles, &new_chips, &list_of(section.get("new_anims"))).map_err(|e| Fail::Family(format!("2D tile change refused: {e}")))?;
            let out_chp = maps_dir.join(format!("{bg2d}.patched.chp"));
            std::fs::write(&out_chp, &patched_chp).map_err(other)?;
            let mut t2 = Py::dict();
            t2.set("tiles", tiles.len()).set("background", bg2d.as_str()).set("file", self.rel(&out_chp)?);
            warnings.push(format!("{} 2D tile(s) changed in {bg2d}.chp (same-size writes of chip ids; emulator-proven: tools/emu/edit2d_probe.py)", tiles.len()));
            if !new_chips.is_empty() {
                warnings.push(format!(
                    "{} new tile(s) added to the map's chip table: the .chp grew (tools/map2d.py add_chips; emulator-proven: tools/emu/edit2d_probe.py)",
                    new_chips.len()
                ));
            }
            if bg2d != map_id {
                warnings.push(format!("this level draws the 2D map of {bg2d}: every level that shares it shows the tile changes"));
            }
            if stage {
                t2.set("staged", self.stage_file(&format!("2d/bg/{bg2d}.pack"), &format!("{bg2d}.chp"), &out_chp, mod_dir, None)?);
            }
            result.set("tiles2d", t2);
        }
        let sheet_tiles = list_of(section.get("sheet_tiles"));
        if !sheet_tiles.is_empty() {
            let bg2d = truthy(section.get("background")).map(py_str).unwrap_or_else(|| map_id.to_string());
            let src_bch = self.game_data().join("packs").join("2d").join("bg").join(&bg2d).join(format!("{bg2d}.bch"));
            self.require(&src_bch, "2D tile sheets (.bch)")?;
            let (patched, names) = crate::level_extras::apply_sheet_tiles(&std::fs::read(&src_bch).map_err(other)?, &bg2d, &sheet_tiles)
                .map_err(|e| Fail::Family(format!("2D sheet tiles refused: {e}")))?;
            let out_bch = maps_dir.join(format!("{bg2d}.patched.bch"));
            std::fs::write(&out_bch, &patched).map_err(other)?;
            let mut s2 = Py::dict();
            s2.set("tiles", sheet_tiles.len()).set("sheets", strs(&names)).set("file", self.rel(&out_bch)?);
            warnings.push(format!(
                "{} added tile(s) drawn into {} tile sheet(s) of {bg2d}.bch (same-size RGB565 / RGBA5551 texture writes; emulator-proven: gap_sheet probe)",
                sheet_tiles.len(),
                names.len()
            ));
            if stage {
                s2.set("staged", self.stage_file(&format!("2d/bg/{bg2d}.pack"), &format!("{bg2d}.bch"), &out_bch, mod_dir, None)?);
            }
            result.set("sheets2d", s2);
        }
        let effect_sheets: Vec<String> = list_of(section.get("effect_sheets")).iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
        if let Some(p) = &self.probe {
            for name in &effect_sheets {
                if let Ok(data) = std::fs::read(crate::level_extras::effect_out(&self.root).join(format!("{name}.pack"))) {
                    p.borrow_mut().push(crate::drafts::Written { pack: format!("2d/model/{name}.pack"), member: String::new(), original: None, data, shared: false });
                }
            }
        } else if !effect_sheets.is_empty() && stage {
            let staged = crate::level_extras::stage_effects(&self.root, mod_dir, Some(&effect_sheets)).map_err(Fail::Other)?;
            if !staged.is_empty() {
                let mut e = Py::dict();
                e.set("staged", strs(&staged.iter().map(|p| self.display(p)).collect::<Vec<_>>()));
                result.set("effects2d", e);
                warnings.push(format!(
                    "{} custom effect sheet(s) staged as new 2d/model packs (new RomFS files: Azahar LayeredFS loads them; export_mod needs --allow-new-files)",
                    staged.len()
                ));
            }
        }

        // loot tables
        let loot_path = self.root.join("editor_projects").join("loot_tables.json");
        let (took_fixed, took_glitter) = (self.level_wrote("fieldcmn.pack", "fixed_drop_param.bxon", mod_dir), self.level_wrote("fieldcmn.pack", "glitter_drop_param.bxon", mod_dir));
        if loot_path.is_file() || (stage && (took_fixed || took_glitter)) {
            let loot = if loot_path.is_file() { json::load_file(&loot_path).map_err(|e| Fail::Other(format!("JSONDecodeError: {e}")))? } else { Py::dict() };
            let fixed = truthy(loot.get("fixed_drop_param")).map(|f| f.items().to_vec()).unwrap_or_default();
            let glitter = truthy(loot.get("glitter_drop_param")).map(|f| f.items().to_vec()).unwrap_or_default();
            let mut lr = Py::dict();
            let int_or = |e: &Py, k: &str, d: i64| -> R<i64> { e.get(k).map(|v| crate::text::py_int(v).ok_or_else(|| Fail::Other(format!("ValueError: {k}")))).unwrap_or(Ok(d)) };
            if !fixed.is_empty() || (stage && took_fixed) {
                let src = self.game_data().join("packs").join("fieldcmn").join("fixed_drop_param.bxon");
                self.require(&src, "fixed_drop_param.bxon")?;
                let original = self.with_new_rows(&std::fs::read(&src).map_err(other)?, "fieldcmn.pack", "fixed_drop_param.bxon", mod_dir)?;
                let mut blob = original.clone();
                let rows = u32::from_le_bytes(blob[0x20..0x24].try_into().unwrap()) as i64;
                for (k, entry) in &fixed {
                    let r = crate::text::py_int(&Py::Str(k.clone())).ok_or_else(|| Fail::Other(format!("ValueError: invalid literal for int() with base 10: '{k}'")))?;
                    if !(0..rows).contains(&r) {
                        return Err(Fail::Family(format!("fixed_drop_param row {r} out of range (0..{})", rows - 1)));
                    }
                    let vals = [int_or(entry, "item", 0xFFFF)?, int_or(entry, "count", 1)?, int_or(entry, "gold", 0)?, int_or(entry, "coins", 0)?];
                    let at = 0x2C + r as usize * 8;
                    for (i, v) in vals.iter().enumerate() {
                        blob[at + 2 * i..at + 2 * i + 2].copy_from_slice(&((v & 0xFFFF) as u16).to_le_bytes());
                    }
                }
                let mut f = self.put_level_table("fieldcmn.pack", "fixed_drop_param.bxon", &original, &blob, half_word, stage, mod_dir)?;
                f.set("rows", fixed.len());
                lr.set("fixed_drop_param", f);
                warnings.push(format!("{} custom loot row(s) written to fieldcmn/fixed_drop_param.bxon (applies to both 3D and 2D)", fixed.len()));
            }
            if !glitter.is_empty() || (stage && took_glitter) {
                let src = self.game_data().join("packs").join("fieldcmn").join("glitter_drop_param.bxon");
                self.require(&src, "glitter_drop_param.bxon")?;
                let original = std::fs::read(&src).map_err(other)?;
                let mut blob = original.clone();
                let rows = u32::from_le_bytes(blob[0x20..0x24].try_into().unwrap()) as i64;
                for (k, entry) in &glitter {
                    let r = crate::text::py_int(&Py::Str(k.clone())).ok_or_else(|| Fail::Other(format!("ValueError: invalid literal for int() with base 10: '{k}'")))?;
                    if !(0..rows).contains(&r) {
                        return Err(Fail::Family(format!("glitter_drop_param row {r} out of range (0..{})", rows - 1)));
                    }
                    let at = 0x2C + r as usize * 4;
                    blob[at..at + 2].copy_from_slice(&((int_or(entry, "item", 0xFFFF)? & 0xFFFF) as u16).to_le_bytes());
                }
                let mut g = self.put_level_table("fieldcmn.pack", "glitter_drop_param.bxon", &original, &blob, half_word, stage, mod_dir)?;
                g.set("rows", glitter.len());
                lr.set("glitter_drop_param", g);
                warnings.push(format!("{} custom sparkly spot row(s) written to fieldcmn/glitter_drop_param.bxon (applies to both 3D and 2D)", glitter.len()));
            }
            if !lr.items().is_empty() {
                result.set("loot_tables", lr);
            }
        }

        // encounter groups
        let enc_path = self.root.join("editor_projects").join("encounter_tables.json");
        let enc = if enc_path.is_file() { json::load_file(&enc_path).map_err(|e| Fail::Other(format!("JSONDecodeError: {e}")))? } else { Py::dict() };
        let groups = truthy(enc.get("rows")).map_or(0, |r| r.items().len());
        if groups > 0 || (stage && self.level_wrote("gamecmn.pack", "encount_table.bxon", mod_dir)) {
            let src = self.game_data().join("packs").join("gamecmn").join("encount_table.bxon");
            self.require(&src, "encount_table.bxon")?;
            let original = std::fs::read(&src).map_err(other)?;
            let edited = if groups > 0 { lw::apply_overrides(&original, &enc).map_err(|e| Fail::Family(format!("encounter group change refused: {e}")))? } else { original.clone() };
            let mut e = self.put_level_table("gamecmn.pack", "encount_table.bxon", &original, &edited, group_value, stage, mod_dir)?;
            e.set("groups", groups);
            result.set("encounter_tables", e);
            warnings.push(format!("{groups} monster group(s) written to gamecmn/encount_table.bxon (every level that uses a group changes; not emulator-tested)"));
        }
        // 24h colours (Lighting > 24h Cycle): global gamecmn tables
        const COLOURS: [&str; 2] = ["level_3dBGTime.bxon", "level_3dCharaTime.bxon"];
        let dc_path = self.root.join("editor_projects").join("day_cycle.json");
        let took = stage && COLOURS.iter().any(|m| self.level_wrote("gamecmn.pack", m, mod_dir));
        if dc_path.is_file() || took {
            let dc = if dc_path.is_file() { json::load_file(&dc_path).map_err(|e| Fail::Other(format!("JSONDecodeError: {e}")))? } else { Py::dict() };
            let [src_bg, src_ch] = COLOURS.map(|m| self.game_data().join("packs").join("gamecmn").join(m));
            if src_bg.is_file() && src_ch.is_file() {
                let (bg, ch) = (std::fs::read(&src_bg).map_err(other)?, std::fs::read(&src_ch).map_err(other)?);
                let edited = crate::level_extras::apply_day_cycle(&dc, &bg, &ch).or_else(|| took.then(|| (bg.clone(), ch.clone(), 0)));
                if let Some((bg_buf, ch_buf, n)) = edited {
                    let mut d = Py::dict();
                    d.set("entries", n);
                    for (key, member, original, edited) in [("staged_bg", COLOURS[0], &bg, &bg_buf), ("staged_chara", COLOURS[1], &ch, &ch_buf)] {
                        let one = self.put_level_table("gamecmn.pack", member, original, edited, float, stage, mod_dir)?;
                        if let Some(s) = one.get("staged") {
                            d.set(key, s.clone());
                        }
                    }
                    result.set("day_cycle", d);
                }
            }
        }
        result.set("warnings", strs(&warnings));
        if preview {
            let pj = self.edit_dir().join("maps").join(format!("{map_id}.preview.json"));
            std::fs::create_dir_all(pj.parent().unwrap()).map_err(other)?;
            crate::extract::write_text(&pj, &json::dumps_with_indent(&doc, 2)).map_err(other)?;
            result.set("preview", self.display(&pj));
        }
        Ok(result)
    }
}

// ---------------------------------------------------------------------------------------------- BCH models (RP3f part 3b)

fn perr(e: crate::bch_edit::PErr) -> Fail {
    use crate::bch_edit::PErr;
    match &e {
        PErr::Sys(m) => Fail::Exit(m.clone()),
        PErr::Exc(m) => match e.caught() {
            Some(_) => Fail::Other(m.clone()),
            None => Fail::Crash(m.clone()),
        },
    }
}

impl Ctx {
    fn bch_path(&self, asset: &str) -> R<PathBuf> {
        let p = self.game_data().join("packs").join(asset);
        if !p.extension().is_some_and(|e| e.to_string_lossy().to_lowercase() == "bch") {
            return Err(Fail::Family("model asset must be a .bch path under game_data/packs".into()));
        }
        Ok(p)
    }

    /// `_pack_for_bch`: game_data/packs/<a>/<b>/<name>.bch -> pack <a>/<b>.pack, member <name>.bch
    fn pack_for_bch(&self, bch: &Path) -> R<(String, String)> {
        let rel = bch.strip_prefix(self.game_data().join("packs")).map_err(|_| Fail::Family(format!("{} is not under game_data/packs", pstr(bch))))?;
        let parent = rel.parent().unwrap_or(Path::new(""));
        let pname = parent.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let pack = parent.parent().unwrap_or(Path::new("")).join(format!("{pname}.pack"));
        Ok((pack.to_string_lossy().replace('\\', "/"), rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
    }

    fn inspect_model(&self, asset: &str, texture: Option<&str>) -> R<Py> {
        let bch = self.bch_path(asset)?;
        self.require(&bch, "model BCH")?;
        let infos = crate::bch_edit::texture_infos(&std::fs::read(&bch).map_err(other)?).map_err(perr)?;
        let textures: Vec<Py> = infos
            .iter()
            .map(|t| {
                let mut d = Py::dict();
                d.set("name", t.name.as_str())
                    .set("width", t.width)
                    .set("height", t.height)
                    .set("format_name", t.format.name())
                    .set("mip_levels", t.mip_levels)
                    .set("base_size", t.base_size);
                d
            })
            .collect();
        let mut warnings = vec![];
        if infos.iter().any(|t| t.mip_levels > 1) {
            warnings.push("some textures have mip chains; only the base level is replaced".to_string());
        }
        let selectable: Vec<_> = infos.iter().filter(|t| texture.is_none_or(|x| t.name.to_lowercase() == x.to_lowercase())).collect();
        if let (Some(x), true) = (texture, selectable.is_empty()) {
            return Err(Fail::Family(format!("texture {} is not embedded in {}", crate::bxon_grow::py_repr_str(x), bch.file_name().unwrap().to_string_lossy())));
        }
        let (pack, member) = self.pack_for_bch(&bch)?;
        let mut r = report(true, "model", "inspect");
        r.set("asset", asset)
            .set("pack", pack)
            .set("member", member)
            .set("textures", Py::List(textures))
            .set("texture", selectable.first().map(|t| t.to_py()).unwrap_or(Py::Null))
            .set("warnings", strs(&warnings));
        Ok(r)
    }

    /// `_convert_bch`: glTF + OBJ + PNGs of one BCH in `target`; the OBJ path
    fn convert_bch(&self, bch: &Path, target: &Path, stem_name: Option<&str>, source: Option<&Path>) -> R<PathBuf> {
        let st = stem_name.map(String::from).unwrap_or_else(|| stem(bch));
        std::fs::create_dir_all(target).map_err(other)?;
        let bytes = std::fs::read(bch).map_err(other)?;
        let key = crate::bch_edit::source_key(&self.root, source.unwrap_or(bch));
        let maps = crate::bch_edit::load_maps(&self.root);
        let parser = crate::bch::BchParser::new(&bytes, key).map_err(|e| Fail::Other(format!("ValueError: {e}")))?;
        let Some(model) = parser.parse_model(&st, &maps).map_err(Fail::Crash)? else {
            return Err(Fail::Family(format!("{} has no mesh models to export", bch.file_name().unwrap().to_string_lossy())));
        };
        crate::model_export::write_model(&model, target, &st).map_err(Fail::Crash)?;
        Ok(target.join(format!("{st}.obj")))
    }

    fn export_model(&self, asset: &str, out_dir: &Path) -> R<Py> {
        let bch = self.bch_path(asset)?;
        self.require(&bch, "model BCH")?;
        let target = out_dir.join("models").join(stem(&bch));
        let obj = self.convert_bch(&bch, &target, None, None)?;
        let gltf = obj.with_extension("gltf");
        let mut r = report(true, "model", "export");
        r.set("asset", asset)
            .set("exported_dir", self.display(&target))
            .set("gltf", if gltf.is_file() { Py::Str(self.display(&gltf)) } else { Py::Null })
            .set("obj", if obj.is_file() { Py::Str(self.display(&obj)) } else { Py::Null });
        Ok(r)
    }

    fn model_preview(&self, st: &str, data: &[u8], source: &Path) -> R<String> {
        let target = self.edit_dir().join("models").join(st);
        std::fs::create_dir_all(&target).map_err(other)?;
        let tmp = target.join(format!("{st}.bch"));
        std::fs::write(&tmp, data).map_err(other)?;
        let obj = self.convert_bch(&tmp, &target, Some(st), Some(source))?;
        Ok(self.display(&obj))
    }

    fn replace_model_geometry(&self, asset: &str, edited: &Path, indices: bool, stage: bool, preview: bool, mod_dir: &Path) -> R<Py> {
        use crate::bch_edit as be;
        let bch = self.bch_path(asset)?;
        self.require(&bch, "model BCH")?;
        self.require(edited, "edited OBJ")?;
        let raw = std::fs::read(&bch).map_err(other)?;
        let text = String::from_utf8_lossy(&std::fs::read(edited).map_err(other)?).replace("\r\n", "\n").replace('\r', "\n");
        let key = be::source_key(&self.root, &bch);
        let maps = be::load_skin_map(&self.root);
        let mut warnings = vec![];
        let mut rep = Py::dict();
        let patched = if indices {
            let groups = be::obj_indices(&text).map_err(perr)?;
            if groups.is_empty() {
                return Err(Fail::Family("the OBJ has no face groups to import".into()));
            }
            let (p, n, m) = be::apply_indices(&raw, &groups, key, &maps).map_err(perr)?;
            rep.set("indices", n).set("meshes", m);
            warnings.push("triangle topology must keep the original index count; order is preserved".to_string());
            p
        } else {
            let positions = be::obj_positions(&text).map_err(perr)?;
            if positions.is_empty() {
                return Err(Fail::Family("the OBJ has no vertices".into()));
            }
            if positions.iter().any(|p| !p.iter().all(|c| c.is_finite())) {
                return Err(Fail::Family("the OBJ contains a non-finite vertex; Blender wrote NaN/inf".into()));
            }
            let (p, n, m) = be::apply_positions(&raw, &positions, key, &maps).map_err(perr)?;
            rep.set("vertices", n).set("meshes", m);
            warnings.push(
                "vertex positions must keep the original vertex count and order; the BCH vertex format (attribute types, strides, de-interleaving) and every other buffer are untouched"
                    .to_string(),
            );
            p
        };
        if patched.len() != raw.len() {
            return Err(Fail::Family("the patch changed the BCH size; only same-size geometry edits are supported".into()));
        }
        let st = stem(&bch);
        let out = self.save_binary("models", &format!("{st}.bch"), &patched)?;
        let (pack, member) = self.pack_for_bch(&bch)?;
        let mut r = report(true, "model", "replace");
        r.set("asset", asset)
            .set("mode", if indices { "indices" } else { "positions" })
            .set("warnings", strs(&warnings))
            .set("report", rep)
            .set("encoded", self.rel(&out)?)
            .set("pack", pack.as_str())
            .set("member", member.as_str())
            .set("bytes", patched.len());
        if stage {
            r.set("staged", self.stage(&pack, &member, &out, &patched, mod_dir)?);
        }
        if preview {
            r.set("preview", self.model_preview(&st, &patched, &bch)?);
        }
        Ok(r)
    }

    #[allow(clippy::too_many_arguments)]
    fn replace_model_texture(&self, asset: &str, texture: &str, edited: &Path, stage: bool, preview: bool, allow_resize: bool, mod_dir: &Path) -> R<Py> {
        use crate::bch_edit as be;
        let bch = self.bch_path(asset)?;
        self.require(&bch, "model BCH")?;
        self.require(edited, "replacement PNG")?;
        let raw = std::fs::read(&bch).map_err(other)?;
        let infos = be::texture_infos(&raw).map_err(perr)?;
        // {name.lower(): info}: the last texture of a name wins
        let Some(info) = infos.iter().rev().find(|t| t.name.to_lowercase() == texture.to_lowercase()) else {
            return Err(Fail::Family(format!("texture {} is not embedded in {}", crate::bxon_grow::py_repr_str(texture), bch.file_name().unwrap().to_string_lossy())));
        };
        let (w, h, _) = be::open_png(edited).map_err(perr)?;
        let mut warnings = vec![];
        if (w as u64, h as u64) != (info.width, info.height) {
            if !allow_resize {
                return Err(Fail::Family(format!(
                    "PNG is {w}x{h} but {texture} is {}x{}; export the embedded texture and keep its size",
                    info.width, info.height
                )));
            }
            warnings.push("the PNG was scaled to the original texture size".to_string());
        }
        let patched = be::replace_texture(&raw, texture, edited, allow_resize).map_err(perr)?;
        warnings.extend(be::encode_warnings(info));
        if patched.len() != raw.len() {
            return Err(Fail::Family("texture replacement changed the BCH size".into()));
        }
        let st = format!("{}_{texture}", stem(&bch));
        let out = self.save_binary("models", &format!("{st}.bch"), &patched)?;
        let (pack, member) = self.pack_for_bch(&bch)?;
        let mut r = report(true, "model-texture", "replace");
        r.set("asset", asset)
            .set("texture", texture)
            .set("warnings", strs(&warnings))
            .set("format", info.format.name())
            .set("encoded", self.rel(&out)?)
            .set("pack", pack.as_str())
            .set("member", member.as_str())
            .set("bytes", patched.len());
        if stage {
            r.set("staged", self.stage(&pack, &member, &out, &patched, mod_dir)?);
        }
        if preview {
            r.set("preview", self.model_preview(&st, &patched, &bch)?);
        }
        Ok(r)
    }
}
