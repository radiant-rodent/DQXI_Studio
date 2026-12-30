//! First-run extraction: the Rust versions of `tools/extract_rom.py`,
//! `tools/extract_game_data.py` and `tools/extract_arcs.py`, writing the same files.

use crate::paths::Shown;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;


use rayon::prelude::*;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::ctr::{read_exact_at, Image};
use crate::json::{dumps_indent2, OrderedMap};
use crate::pack::Pack;
use crate::paths::{join_parts, rel_str, safe_parts};
use crate::sarc::Sarc;
use crate::{blz, paths};


/// Runs `f` over `items` on the rayon pool's thread count, handing items out strictly in order
/// (a shared queue, like Python's ThreadPoolExecutor). Rayon's range splitting makes threads
/// write into distant folders at once, which measured twice as slow on NTFS for this tree.
pub fn par_in_order<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    par_in_order_with(items, || (), |_, item| f(item))
}

/// Like `par_in_order`, but initializes per-worker thread state `S` once per thread (e.g. a
/// dedicated `File` handle so Windows `seek_read` does not contend on one kernel file-object lock).
pub fn par_in_order_with<T: Sync, S, R: Send>(
    items: &[T],
    init: impl Fn() -> S + Sync,
    f: impl Fn(&mut S, &T) -> R + Sync,
) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let threads = rayon::current_num_threads().max(1).min(items.len().max(1));
    let slots: Vec<std::sync::Mutex<Option<R>>> = items.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut state = init();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= items.len() {
                        break;
                    }
                    let r = f(&mut state, &items[i]);
                    *slots[i].lock().unwrap() = Some(r);
                }
            });
        }
    });
    slots.into_iter().map(|m| m.into_inner().unwrap().expect("every item ran")).collect()
}

/// Create `target` as a fresh empty directory. Tries `create_dir` first so a fresh extraction pays
/// one syscall (no `exists()` handle open / Defender scan); only falls back to `remove_dir_all`
/// when the folder already exists.
fn fresh_dir(target: &Path) -> io::Result<()> {
    match fs::create_dir(target) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            fs::remove_dir_all(target)?;
            fs::create_dir(target)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(p) = target.parent() {
                mkdirs(p)?;
            }
            match fs::create_dir(target) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    fs::remove_dir_all(target)?;
                    fs::create_dir(target)
                }
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

/// Pre-create every unique directory in `dirs` (shallowest first) so parallel workers do not race
/// on redundant `CreateDirectoryW` calls for shared parent folders.
fn precreate_dirs(dirs: impl IntoIterator<Item = PathBuf>) -> io::Result<()> {
    let mut unique: Vec<PathBuf> = dirs.into_iter().collect::<std::collections::HashSet<_>>().into_iter().collect();
    unique.sort_by_key(|p| p.components().count());
    for d in unique {
        mkdirs(&d)?;
    }
    Ok(())
}

/// `mkdir -p` the way Python's `Path.mkdir(parents=True, exist_ok=True)` does it: try to create
/// first and treat "already exists" as success. `fs::create_dir_all` asks `is_dir()` first, which
/// opens a handle per call — several times slower here with the on-access scanner in the path.
pub fn mkdirs(p: &Path) -> io::Result<()> {
    match fs::create_dir(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = p.parent() {
                mkdirs(parent)?;
            }
            match fs::create_dir(p) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
                _ => Ok(()),
            }
        }
        Err(e) => Err(e),
    }
}

/// Python's `Path.write_text` / text-mode `open("w")`: `\n` becomes the platform line ending.
pub fn write_text(path: &Path, text: &str) -> io::Result<()> {
    if cfg!(windows) { fs::write(path, text.replace('\n', "\r\n")) } else { fs::write(path, text) }
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn other(e: impl ToString) -> io::Error {
    io::Error::other(e.to_string())
}

// ---------------------------------------------------------------------------
// extract-rom
// ---------------------------------------------------------------------------

const CHUNK: usize = 16 << 20;

fn extract_slice(img: &Image, offset: u64, size: u64, dst: &Path) -> io::Result<String> {
    if let Some(p) = dst.parent() {
        mkdirs(p)?;
    }
    let mut out = io::BufWriter::with_capacity(CHUNK, fs::File::create(dst)?);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    while done < size {
        let take = (size - done).min(CHUNK as u64) as usize;
        read_exact_at(&img.file, &mut buf[..take], offset + done)?;
        out.write_all(&buf[..take])?;
        h.update(&buf[..take]);
        done += take as u64;
    }
    out.flush()?;
    Ok(hex(&h.finalize()))
}

#[derive(Serialize)]
struct ExeFsFileMeta {
    offset: u64,
    size: u64,
    pad: u64,
}
#[derive(Serialize)]
struct Span {
    offset: u64,
    size: u64,
}
#[derive(Serialize)]
struct Trailing {
    offset: u64,
    size: u64,
    byte: &'static str,
}
#[derive(Serialize)]
struct RomMeta {
    rom_size: u64,
    ncsd_header_offset: u64,
    ncsd_header_size: u64,
    card_info_offset: u64,
    card_info_size: u64,
    ncch0_header_offset: u64,
    ncch0_header_size: u64,
    exheader_offset: u64,
    exheader_size: u64,
    logo_offset: u64,
    logo_size: u64,
    plain_offset: u64,
    plain_size: u64,
    exefs_header_offset: u64,
    exefs_header_size: u64,
    exefs_files: OrderedMap<ExeFsFileMeta>,
    exefs_total_size: u64,
    exefs_romfs_gap_offset: u64,
    exefs_romfs_gap_size: u64,
    romfs_offset: u64,
    romfs_size: u64,
    partitions: OrderedMap<Span>,
    trailing_padding: Trailing,
}

/// `original/`: the cartridge's containers, the decompressed executable, hashes.sha256 and
/// metadata.json. Offsets come from the headers (the Python tool hardcodes the same values for
/// the reference dump).
pub fn extract_rom(rom: &Path, out: &Path, log: &mut dyn FnMut(String)) -> io::Result<()> {
    let rom_size = fs::metadata(rom)?.len();
    log(format!("Extracting ROM: {} (Size: {rom_size} bytes)", rom.shown()));
    mkdirs(out)?;
    let img = Image::open(rom)?;
    let n = &img.ncch;
    let p0 = img.ncsd.partition(0).unwrap().offset;
    let exefs = n.exefs()?.ok_or_else(|| other("no ExeFS"))?;
    let exefs_abs = p0 + n.exefs_offset;
    let romfs_abs = p0 + n.romfs_offset;
    let mut hashes: BTreeMap<String, String> = BTreeMap::new();

    let mut put = |rel: &str, off: u64, size: u64| -> io::Result<()> {
        log(format!("  Extracting {rel}..."));
        let h = extract_slice(&img, off, size, &out.join(rel))?;
        hashes.insert(rel.to_string(), h);
        Ok(())
    };
    put("ncsd_header.bin", 0, 0x200)?;
    put("card_info.bin", 0x200, 0x3E00)?;
    put("ncch0_header.bin", p0, 0x200)?;
    put("exheader.bin", p0 + 0x200, 0x800)?;
    put("logo.bin", p0 + n.logo_offset, n.logo_size)?;
    put("plain.bin", p0 + n.plain_offset, n.plain_size)?;
    put("exefs/header.bin", exefs_abs, 0x200)?;
    let entry = |name: &str| exefs.entries.iter().find(|e| e.name == name).cloned().ok_or_else(|| other(format!("no ExeFS {name}")));
    let (code, banner, icon) = (entry(".code")?, entry("banner")?, entry("icon")?);
    put("exefs/.code", exefs_abs + 0x200 + code.offset, code.size)?;
    fs::copy(out.join("exefs/.code"), out.join("exefs/code.bin"))?;
    put("exefs/banner", exefs_abs + 0x200 + banner.offset, banner.size)?;
    put("exefs/icon", exefs_abs + 0x200 + icon.offset, icon.size)?;
    drop(put);
    let code_hash = hashes["exefs/.code"].clone();
    hashes.insert("exefs/code.bin".into(), code_hash);

    log("  Decompressing exefs/.code -> exefs/code.decompressed.bin...".into());
    let comp = fs::read(out.join("exefs/.code"))?;
    let dec = blz::decompress(&comp).map_err(other)?;
    fs::write(out.join("exefs/code.decompressed.bin"), &dec)?;
    hashes.insert("exefs/code.decompressed.bin".into(), hex(&Sha256::digest(&dec)));

    log(format!("  Extracting romfs.bin ({} bytes, streaming)...", n.romfs_size));
    hashes.insert("romfs.bin".into(), extract_slice(&img, romfs_abs, n.romfs_size, &out.join("romfs.bin"))?);
    let mut parts = OrderedMap::default();
    let mut end = 0u64;
    for (idx, name) in [(1usize, "manual"), (6, "update_n3ds"), (7, "update_o3ds")] {
        if let Some(p) = img.ncsd.partition(idx) {
            let rel = format!("partitions/{name}.ncch");
            log(format!("  Extracting {rel}..."));
            hashes.insert(rel.clone(), extract_slice(&img, p.offset, p.size, &out.join(&rel))?);
            parts.push(name, Span { offset: p.offset, size: p.size });
            end = end.max(p.offset + p.size);
        }
    }

    let mut manifest = String::new();
    for (rel, digest) in &hashes {
        manifest.push_str(&format!("{digest}  {rel}\n"));
    }
    write_text(&out.join("hashes.sha256"), &manifest)?;
    log(format!("  Written {} cryptographic baseline hashes", hashes.len()));

    let pad_after = |e: &crate::ctr::ExeFsEntry, next: u64| next - (e.offset + e.size);
    let exefs_payload = n.exefs_size - 0x200;
    let mut files = OrderedMap::default();
    files.push(".code", ExeFsFileMeta { offset: code.offset, size: code.size, pad: pad_after(&code, banner.offset) });
    files.push("banner", ExeFsFileMeta { offset: banner.offset, size: banner.size, pad: pad_after(&banner, icon.offset) });
    files.push("icon", ExeFsFileMeta { offset: icon.offset, size: icon.size, pad: pad_after(&icon, exefs_payload) });
    let exefs_end = exefs_abs + n.exefs_size;
    let meta = RomMeta {
        rom_size,
        ncsd_header_offset: 0,
        ncsd_header_size: 0x200,
        card_info_offset: 0x200,
        card_info_size: 0x3E00,
        ncch0_header_offset: p0,
        ncch0_header_size: 0x200,
        exheader_offset: p0 + 0x200,
        exheader_size: 0x800,
        logo_offset: p0 + n.logo_offset,
        logo_size: n.logo_size,
        plain_offset: p0 + n.plain_offset,
        plain_size: n.plain_size,
        exefs_header_offset: exefs_abs,
        exefs_header_size: 0x200,
        exefs_files: files,
        exefs_total_size: n.exefs_size,
        exefs_romfs_gap_offset: exefs_end,
        exefs_romfs_gap_size: romfs_abs - exefs_end,
        romfs_offset: romfs_abs,
        romfs_size: n.romfs_size,
        partitions: parts,
        trailing_padding: Trailing { offset: end, size: rom_size - end, byte: "0xFF" },
    };
    write_text(&out.join("metadata.json"), &dumps_indent2(&meta))?;
    log("Extraction complete! All components successfully unpacked and fingerprinted.".into());
    Ok(())
}

// ---------------------------------------------------------------------------
// extract-game-data
// ---------------------------------------------------------------------------

#[derive(Serialize, serde::Deserialize, Clone)]
struct RawRecord {
    path: String,
    size: u64,
    extracted: String,
}

#[derive(Serialize, serde::Deserialize, Clone)]
struct PackRecord {
    path: String,
    size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    compressed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    members: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize, serde::Deserialize, Clone)]
struct MemberRecord {
    pack: String,
    name: String,
    size: usize,
    flags: u16,
    header_size: u16,
    align: u32,
    extracted: String,
    magic: String,
}

#[derive(Serialize)]
struct GameDataManifest {
    generated_at: String,
    source_image: String,
    romfs_files: usize,
    romfs_bytes: u64,
    packs: usize,
    members: usize,
    member_bytes: u64,
    member_extensions: OrderedMap<u64>,
    raw_records: Vec<RawRecord>,
    pack_records: Vec<PackRecord>,
    member_records: Vec<MemberRecord>,
}

/// Python's `with_suffix("")` on the last part.
fn strip_suffix(parts: &mut [String]) {
    if let Some(last) = parts.last_mut()
        && let Some(dot) = last.rfind('.')
            && dot > 0 {
                last.truncate(dot);
            }
}

pub fn utc_now() -> String {
    // days-from-civil, so no date crate is needed
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn thousands(n: u64) -> String {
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

/// Python's `ROM` lookup in extract_game_data: original/DQXI.3ds first, then local_paths.
pub fn game_data_rom(root: &Path) -> PathBuf {
    let local = root.join("original").join("DQXI.3ds");
    if local.is_file() { local } else { paths::rom(root) }
}

pub struct GameDataOptions {
    pub raw: bool,
    pub packs: bool,
}

pub fn extract_game_data(root: &Path, opts: GameDataOptions, log: &(dyn Fn(String) + Sync)) -> io::Result<()> {
    let data_dir = root.join("game_data");
    let romfs_dir = data_dir.join("romfs");
    let pack_dir = data_dir.join("packs");
    mkdirs(&data_dir)?;
    let rom = game_data_rom(root);
    let img = Image::open(&rom)?;
    let romfs = img.ncch.romfs()?.ok_or_else(|| other("retail image has no RomFS"))?;

    let read_rf = |f: &mut Option<fs::File>, rf: &crate::ctr::RomFsFile| -> io::Result<Vec<u8>> {
        if let Some(fh) = f.as_ref() {
            let mut buf = vec![0u8; rf.size as usize];
            read_exact_at(fh, &mut buf, romfs.file_abs_offset(rf))?;
            Ok(buf)
        } else {
            romfs.read_file(rf)
        }
    };

    let explode_pack = |rf: &crate::ctr::RomFsFile, data: &[u8]| -> (PackRecord, Vec<MemberRecord>) {
        let r = (|| -> Result<(PackRecord, Vec<MemberRecord>), String> {
            let p = Pack::parse(data)?;
            let mut parts = safe_parts(&rf.path);
            if parts.last().is_some_and(|l| l.to_lowercase().ends_with(".pack")) {
                strip_suffix(&mut parts);
            } else {
                parts.push("_pack".into());
            }
            let target = join_parts(&pack_dir, &parts);
            fresh_dir(&target).map_err(|e| e.to_string())?;
            let mut members = Vec::with_capacity(p.entries.len());
            for e in &p.entries {
                let out = join_parts(&target, &safe_parts(&e.name));
                if let Some(par) = out.parent()
                    && par != target
                {
                    mkdirs(par).map_err(|e| e.to_string())?;
                }
                let d = p.data(e);
                fs::write(&out, d).map_err(|e| e.to_string())?;
                members.push(MemberRecord {
                    pack: rf.path.clone(),
                    name: e.name.clone(),
                    size: d.len(),
                    flags: e.flags,
                    header_size: e.header_size,
                    align: e.align,
                    extracted: rel_str(&out, root),
                    magic: hex(&d[..d.len().min(4)]),
                });
            }
            let meta = PackRecord {
                path: rf.path.clone(),
                size: rf.size,
                compressed: Some(p.compressed),
                target: Some(rel_str(&target, root)),
                members: Some(p.entries.len()),
                error: None,
            };
            write_text(&target.join("_pack.json"), &dumps_indent2(&meta)).map_err(|e| e.to_string())?;
            Ok((meta, members))
        })();
        r.unwrap_or_else(|err| {
            log(format!("  [ERROR] {}: {err}", rf.path));
            (PackRecord { path: rf.path.clone(), size: rf.size, compressed: None, target: None, members: None, error: Some(err) }, Vec::new())
        })
    };

    let pack_target_parent = |rf_path: &str| -> Option<PathBuf> {
        let mut parts = safe_parts(rf_path);
        if parts.last().is_some_and(|l| l.to_lowercase().ends_with(".pack")) {
            strip_suffix(&mut parts);
        } else {
            parts.push("_pack".into());
        }
        join_parts(&pack_dir, &parts).parent().map(Path::to_path_buf)
    };

    let mut raw: Option<Vec<RawRecord>> = None;
    let mut packs_out: Option<(Vec<PackRecord>, Vec<MemberRecord>)> = None;

    if opts.raw && opts.packs {
        mkdirs(&romfs_dir)?;
        mkdirs(&pack_dir)?;
        precreate_dirs(
            romfs
                .files
                .iter()
                .filter_map(|rf| join_parts(&romfs_dir, &safe_parts(&rf.path)).parent().map(Path::to_path_buf))
                .chain(romfs.files.iter().filter(|rf| rf.path.ends_with(".pack")).filter_map(|rf| pack_target_parent(&rf.path))),
        )?;
        let total = romfs.files.len();
        let pack_total = romfs.files.iter().filter(|rf| rf.path.ends_with(".pack")).count();
        log(format!("Extracting {total} RomFS files + exploding {pack_total} PACK/PACA archives ..."));
        let started = Instant::now();
        let done = AtomicUsize::new(0);
        let results: Vec<io::Result<(RawRecord, Option<(PackRecord, Vec<MemberRecord>)>)>> = par_in_order_with(
            &romfs.files,
            || fs::File::open(&rom).ok(),
            |fh, rf| {
                let out = join_parts(&romfs_dir, &safe_parts(&rf.path));
                let data = read_rf(fh, rf)?;
                fs::write(&out, &data)?;
                let pack_res = if rf.path.ends_with(".pack") { Some(explode_pack(rf, &data)) } else { None };
                let i = done.fetch_add(1, Ordering::Relaxed) + 1;
                if i % 2000 == 0 || i == total {
                    log(format!("  {i}/{total} files ({:.0}/s)", i as f64 / started.elapsed().as_secs_f64().max(1e-6)));
                }
                Ok((RawRecord { path: rf.path.clone(), size: rf.size, extracted: rel_str(&out, root) }, pack_res))
            },
        );
        let mut raw_records = Vec::with_capacity(total);
        let mut pack_records = Vec::with_capacity(pack_total);
        let mut member_records = Vec::new();
        for res in results {
            let (r, p) = res?;
            raw_records.push(r);
            if let Some((pr, ms)) = p {
                pack_records.push(pr);
                member_records.extend(ms);
            }
        }
        pack_records.sort_by(|a, b| a.path.cmp(&b.path));
        member_records.sort_by(|a, b| (&a.pack, &a.name).cmp(&(&b.pack, &b.name)));
        raw = Some(raw_records);
        packs_out = Some((pack_records, member_records));
    } else if opts.raw {
        mkdirs(&romfs_dir)?;
        precreate_dirs(romfs.files.iter().filter_map(|rf| join_parts(&romfs_dir, &safe_parts(&rf.path)).parent().map(Path::to_path_buf)))?;
        log(format!("Extracting {} RomFS files to {} ...", romfs.files.len(), romfs_dir.shown()));
        let started = Instant::now();
        let done = AtomicUsize::new(0);
        let total = romfs.files.len();
        let recs: io::Result<Vec<RawRecord>> = par_in_order_with(
            &romfs.files,
            || fs::File::open(&rom).ok(),
            |fh, rf| {
                let out = join_parts(&romfs_dir, &safe_parts(&rf.path));
                fs::write(&out, read_rf(fh, rf)?)?;
                let i = done.fetch_add(1, Ordering::Relaxed) + 1;
                if i % 2000 == 0 || i == total {
                    log(format!("  {i}/{total} files ({:.0}/s)", i as f64 / started.elapsed().as_secs_f64().max(1e-6)));
                }
                Ok(RawRecord { path: rf.path.clone(), size: rf.size, extracted: rel_str(&out, root) })
            },
        )
        .into_iter()
        .collect();
        raw = Some(recs?);
    } else if opts.packs {
        mkdirs(&pack_dir)?;
        let packs: Vec<_> = romfs.files.iter().filter(|rf| rf.path.ends_with(".pack")).collect();
        precreate_dirs(packs.iter().filter_map(|rf| pack_target_parent(&rf.path)))?;
        log(format!("Exploding {} PACK/PACA archives to {} ...", packs.len(), pack_dir.shown()));
        let started = Instant::now();
        let done = AtomicUsize::new(0);
        let total = packs.len();
        let results: Vec<(PackRecord, Vec<MemberRecord>)> = par_in_order_with(
            &packs,
            || fs::File::open(&rom).ok(),
            |fh, rf| {
                let res = match read_rf(fh, rf) {
                    Ok(data) => explode_pack(rf, &data),
                    Err(e) => {
                        let err = e.to_string();
                        log(format!("  [ERROR] {}: {err}", rf.path));
                        (PackRecord { path: rf.path.clone(), size: rf.size, compressed: None, target: None, members: None, error: Some(err) }, Vec::new())
                    }
                };
                let i = done.fetch_add(1, Ordering::Relaxed) + 1;
                if i % 500 == 0 || i == total {
                    log(format!("  {i}/{total} packs ({:.0}/s)", i as f64 / started.elapsed().as_secs_f64().max(1e-6)));
                }
                res
            },
        );
        let mut pack_records: Vec<PackRecord> = Vec::with_capacity(results.len());
        let mut member_records = Vec::new();
        for (p, m) in results {
            pack_records.push(p);
            member_records.extend(m);
        }
        pack_records.sort_by(|a, b| a.path.cmp(&b.path));
        member_records.sort_by(|a, b| (&a.pack, &a.name).cmp(&(&b.pack, &b.name)));
        packs_out = Some((pack_records, member_records));
    }

    // manifest: sections that were not run keep their previous values (as in Python)
    let manifest_path = data_dir.join("manifest.json");
    let previous: serde_json::Value = fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(serde_json::Value::Null);
    let prev_u64 = |k: &str| previous.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
    let prev_vec = |k: &str| previous.get(k).cloned().unwrap_or(serde_json::Value::Array(vec![]));

    let (pack_records, member_records): (Vec<PackRecord>, Vec<MemberRecord>) = match &packs_out {
        Some((p, m)) => (p.clone(), m.clone()),
        None => (
            serde_json::from_value(prev_vec("pack_records")).unwrap_or_default(),
            serde_json::from_value(prev_vec("member_records")).unwrap_or_default(),
        ),
    };
    let raw_records: Vec<RawRecord> = match &raw {
        Some(r) => r.clone(),
        None => serde_json::from_value(prev_vec("raw_records")).unwrap_or_default(),
    };
    let mut exts: OrderedMap<u64> = OrderedMap::default();
    for m in &member_records {
        let ext = match m.name.rsplit_once('.') {
            Some((_, e)) => e.to_lowercase(),
            None => "<none>".into(),
        };
        exts.add(&ext, 1);
    }
    let manifest = GameDataManifest {
        generated_at: utc_now(),
        source_image: rom.to_string_lossy().into_owned(),
        romfs_files: if raw.is_some() { raw_records.len() } else { prev_u64("romfs_files") as usize },
        romfs_bytes: if raw.is_some() { raw_records.iter().map(|r| r.size).sum() } else { prev_u64("romfs_bytes") },
        packs: if packs_out.is_some() { pack_records.len() } else { prev_u64("packs") as usize },
        members: if packs_out.is_some() { member_records.len() } else { prev_u64("members") as usize },
        member_bytes: if packs_out.is_some() { member_records.iter().map(|m| m.size as u64).sum() } else { prev_u64("member_bytes") },
        member_extensions: exts,
        raw_records,
        pack_records,
        member_records,
    };
    write_text(&manifest_path, &dumps_indent2(&manifest))?;
    write_game_data_readme(&data_dir, &manifest)?;
    log(format!("\nWrote {}", manifest_path.shown()));
    log(format!("Wrote {}", data_dir.join("README.md").shown()));
    Ok(())
}

fn write_game_data_readme(data_dir: &Path, m: &GameDataManifest) -> io::Result<()> {
    let mut lines: Vec<String> = [
        "# DQXI 3DS Extracted Game Data",
        "",
        "This directory is the single browsable home for the game's data.",
        "",
        "| Directory | Contents |",
        "|---|---|",
        "| `romfs/` | Exact RomFS tree. Original `.pack`/`.paca` containers are preserved byte-for-byte. |",
        "| `packs/` | Every archive member exploded by its stored name, ready to inspect or edit. |",
        "",
        "## Counts",
        "",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    lines.push(format!("- RomFS files: **{}**", thousands(m.romfs_files as u64)));
    lines.push(format!("- RomFS bytes: **{}**", thousands(m.romfs_bytes)));
    lines.push(format!("- PACK/PACA archives: **{}**", thousands(m.packs as u64)));
    lines.push(format!("- Exploded members: **{}**", thousands(m.members as u64)));
    lines.push(format!("- Member bytes: **{}**", thousands(m.member_bytes)));
    for s in ["", "## Member Types", "", "| Extension | Files |", "|---|---:|"] {
        lines.push(s.into());
    }
    let mut exts: Vec<(usize, &String, &u64)> = m.member_extensions.0.iter().enumerate().map(|(i, (k, v))| (i, k, v)).collect();
    exts.sort_by(|a, b| b.2.cmp(a.2).then(a.0.cmp(&b.0))); // Python's sort is stable
    for (_, ext, count) in exts {
        lines.push(if ext != "<none>" {
            format!("| `.{ext}` | {} |", thousands(*count))
        } else {
            format!("| *(no extension)* | {} |", thousands(*count))
        });
    }
    for s in [
        "",
        "## Rebuilding",
        "",
        "`game_data/romfs/` is the authoritative source for the repacker. To change an archive,",
        "edit `game_data/packs/<archive>/...` and run the patch/rebuild command (see the project",
        "README). Never edit the retail ROM or the reference translation workspace.",
    ] {
        lines.push(s.into());
    }
    write_text(&data_dir.join("README.md"), &(lines.join("\n") + "\n"))
}

// ---------------------------------------------------------------------------
// extract-arcs
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct ArcMember {
    name: String,
    size: usize,
    magic: String,
    path: String,
}
#[derive(Serialize)]
struct ArcMeta {
    source: String,
    target: String,
    members: Vec<ArcMember>,
}
#[derive(Serialize)]
struct ArcError {
    arc: String,
    error: String,
}
#[derive(Serialize)]
struct ArcSummary {
    archives: usize,
    errors: Vec<ArcError>,
    members: usize,
    by_extension: OrderedMap<u64>,
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        if e.file_type()?.is_dir() {
            walk_files(&p, out)?;
        } else {
            out.push(p);
        }
    }
    Ok(())
}

/// Lower-cased path parts, the key Windows pathlib sorts by.
fn path_key(p: &Path) -> Vec<String> {
    p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect()
}

pub fn extract_arcs(root: &Path, source: &Path, out_dir: &Path, log: &(dyn Fn(String) + Sync)) -> io::Result<()> {
    let mut all = Vec::new();
    if source.is_dir() {
        walk_files(source, &mut all)?;
    }
    let mut arcs: Vec<PathBuf> = all
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("arc")))
        .collect();
    arcs.sort_by_key(|p| path_key(p));
    log(format!("Found {} SARC archives under {}", arcs.len(), source.shown()));
    mkdirs(out_dir)?;
    let started = Instant::now();
    let done = AtomicUsize::new(0);
    let total = arcs.len();
    let results: Vec<Result<(String, usize, Vec<String>), ArcError>> = arcs
        .par_iter()
        .map(|arc| {
            let rel = arc.strip_prefix(source).unwrap_or(arc).to_path_buf();
            let rel_s = rel.to_string_lossy().into_owned();
            let mut target = out_dir.join(&rel);
            target.set_extension("");
            let r = (|| -> Result<(usize, Vec<String>), String> {
                let raw = fs::read(arc).map_err(|e| e.to_string())?;
                let sarc = Sarc::parse(&raw)?;
                fresh_dir(&target).map_err(|e| e.to_string())?;
                let mut members = Vec::with_capacity(sarc.nodes.len());
                let mut exts = Vec::with_capacity(sarc.nodes.len());
                for node in &sarc.nodes {
                    let data = sarc.data(node);
                    let out = join_parts(&target, &safe_parts(&node.name));
                    if let Some(p) = out.parent()
                        && p != target
                    {
                        mkdirs(p).map_err(|e| e.to_string())?;
                    }
                    fs::write(&out, data).map_err(|e| e.to_string())?;
                    let e = out
                        .extension()
                        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                        .unwrap_or_else(|| "<none>".into());
                    exts.push(e);
                    members.push(ArcMember { name: node.name.clone(), size: data.len(), magic: hex(&data[..data.len().min(4)]), path: rel_str(&out, root) });
                }
                let n = members.len();
                let meta = ArcMeta { source: rel_str(arc, root), target: rel_str(&target, root), members };
                write_text(&target.join("_arc.json"), &dumps_indent2(&meta)).map_err(|e| e.to_string())?;
                Ok((n, exts))
            })();
            let i = done.fetch_add(1, Ordering::Relaxed) + 1;
            if i % 50 == 0 || i == total {
                log(format!("  {i}/{total} archives ({:.0}/s)", i as f64 / started.elapsed().as_secs_f64().max(1e-6)));
            }
            match r {
                Ok((n, exts)) => Ok((rel_s, n, exts)),
                Err(error) => {
                    log(format!("  [ERROR] {rel_s}: {error}"));
                    Err(ArcError { arc: rel_s, error })
                }
            }
        })
        .collect();
    let mut errors = Vec::new();
    let mut members = 0;
    let mut archives = 0;
    let mut ext: OrderedMap<u64> = OrderedMap::default();
    for r in results {
        match r {
            Ok((_, n, exts)) => {
                archives += 1;
                members += n;
                for e in exts {
                    ext.add(&e, 1);
                }
            }
            Err(e) => errors.push(e),
        }
    }
    ext.sort_by_count_desc();
    let n_err = errors.len();
    let summary = ArcSummary { archives, errors, members, by_extension: ext };
    write_text(&out_dir.join("summary.json"), &dumps_indent2(&summary))?;
    log(format!("Exploded {} SARC members; {n_err} errors", thousands(members as u64)));
    Ok(())
}
