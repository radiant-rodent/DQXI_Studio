//! Bit-matching `.3ds` cartridge repacker (`tools/repack_rom.py`) and fakesigned
//! installable `.cia` builder/verifier (`tools/ctr_cia.py`).

use crate::paths::Shown;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::ctr::{Ncch, Ncsd, Window};

pub const TARGET_ROM_SIZE: u64 = 4_294_967_296;
pub const RETAIL_ROMFS_SIZE: u64 = 2_679_185_408;
pub const TARGET_ROM_SHA256: &str = "0f04b51bc6dc145106fb7bc957fa41991cd02d89e0af2c8775db9d12a37a9b74";
pub const MEDIA_UNIT: u64 = 0x200;
const CHUNK_SIZE: usize = 16 * 1024 * 1024;
const CIA_ALIGN: u64 = 64;
const CIA_META_SIZE: usize = 0x3AC0;
const CIA_BLOCK_SIZE: usize = 8 * 1024 * 1024;

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn u16be(b: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([b[o], b[o + 1]])
}
fn u32be(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64be(b: &[u8], o: usize) -> u64 {
    u64::from_be_bytes(b[o..o + 8].try_into().unwrap())
}

fn cia_align(x: u64) -> u64 {
    x.div_ceil(CIA_ALIGN) * CIA_ALIGN
}

fn hex_lower(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        use std::fmt::Write;
        let _ = write!(&mut s, "{x:02x}");
    }
    s
}

// --------------------------------------------------------------------------- repack_rom (.3ds)

fn copy_stream(src_path: &Path, dst: &mut File, hasher: &mut Sha256, expected_size: Option<u64>) -> Result<u64, String> {
    let mut sf = File::open(src_path).map_err(|e| format!("Required component file missing: {}: {e}", src_path.shown()))?;
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut written = 0u64;
    loop {
        let n = sf.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        hasher.update(&buf[..n]);
        written += n as u64;
    }
    if let Some(exp) = expected_size
        && written != exp {
            return Err(format!("Size mismatch in {}: expected {exp}, got {written}", src_path.shown()));
        }
    Ok(written)
}

fn read_component(path: &Path, expected_size: usize) -> Result<Vec<u8>, String> {
    let data = fs::read(path).map_err(|e| format!("Required component file missing: {}: {e}", path.shown()))?;
    if data.len() != expected_size {
        return Err(format!("Size mismatch in {}: expected {expected_size}, got {}", path.shown(), data.len()));
    }
    Ok(data)
}

pub fn repack_rom(
    orig_dir: &Path,
    out_rom_path: &Path,
    custom_code_path: Option<&Path>,
    allow_modified: bool,
    romfs_override: Option<&Path>,
    log: &dyn Fn(String),
) -> Result<String, String> {
    if !orig_dir.exists() {
        return Err(format!("Input original directory not found: {}", orig_dir.shown()));
    }
    let mut ncch0_hdr = read_component(&orig_dir.join("ncch0_header.bin"), 0x200)?;
    if &ncch0_hdr[0x100..0x104] != b"NCCH" {
        return Err("Invalid NCCH magic in ncch0_header.bin".into());
    }
    let mut ncsd_hdr = read_component(&orig_dir.join("ncsd_header.bin"), 0x200)?;
    let mut card_info = read_component(&orig_dir.join("card_info.bin"), 0x3E00)?;

    let romfs_path = romfs_override.map(Path::to_path_buf).unwrap_or_else(|| orig_dir.join("romfs.bin"));
    let romfs_size = fs::metadata(&romfs_path)
        .map_err(|e| format!("Required component file missing: {}: {e}", romfs_path.shown()))?
        .len();
    if !allow_modified && romfs_size != RETAIL_ROMFS_SIZE {
        return Err(format!("Size mismatch in {}: expected {RETAIL_ROMFS_SIZE}, got {romfs_size}", romfs_path.shown()));
    }
    if romfs_size % MEDIA_UNIT != 0 {
        return Err(format!("RomFS size {romfs_size} is not a multiple of the 0x200 media unit"));
    }

    let exefs_dir = orig_dir.join("exefs");
    let banner_data = fs::read(exefs_dir.join("banner")).map_err(|e| e.to_string())?;
    let icon_data = fs::read(exefs_dir.join("icon")).map_err(|e| e.to_string())?;

    let comp_code = if let Some(cp) = custom_code_path {
        log(format!("  Using custom executable from: {}", cp.shown()));
        let code_bytes = fs::read(cp).map_err(|e| e.to_string())?;
        if code_bytes.len() > 4_000_000 {
            log("  Compressing executable with CTR-SDK BLZ codec...".into());
            crate::blz::compress(&code_bytes, false).ok_or("BLZ compression failed")?
        } else {
            code_bytes
        }
    } else {
        let p = if exefs_dir.join(".code").is_file() { exefs_dir.join(".code") } else { exefs_dir.join("code.bin") };
        fs::read(&p).map_err(|e| e.to_string())?
    };

    let pad_to_512 = |len: usize| ((len + 0x1FF) & !0x1FF) - len;
    let code_size = comp_code.len();
    let code_pad_len = pad_to_512(code_size);
    let banner_offset = code_size + code_pad_len;
    let banner_size = banner_data.len();
    let banner_pad_len = pad_to_512(banner_size);
    let icon_offset = banner_offset + banner_size + banner_pad_len;
    let icon_size = icon_data.len();
    let icon_pad_len = pad_to_512(icon_size);

    let exefs_size = 0x200 + code_size + code_pad_len + banner_size + banner_pad_len + icon_size + icon_pad_len;

    // Changed code compresses to another size. The code area takes what it needs and the RomFS behind it moves on in
    // steps of 0x1000, so that its place in a page stays the same.
    let exefs_mu = u32le(&ncch0_hdr, 0x1A0);
    let retail_exefs_mu = u32le(&ncch0_hdr, 0x1A4);
    let retail_romfs_mu = u32le(&ncch0_hdr, 0x1B0);
    let new_exefs_mu = (exefs_size as u64 / MEDIA_UNIT) as u32;
    let page_mu = (0x1000 / MEDIA_UNIT) as u32;
    let romfs_mu = retail_romfs_mu + new_exefs_mu.saturating_sub(retail_exefs_mu).div_ceil(page_mu) * page_mu;
    let exefs_gap = (romfs_mu - exefs_mu - new_exefs_mu) as usize * MEDIA_UNIT as usize;
    ncch0_hdr[0x1A4..0x1A8].copy_from_slice(&new_exefs_mu.to_le_bytes());
    ncch0_hdr[0x1B0..0x1B4].copy_from_slice(&romfs_mu.to_le_bytes());

    // RomFS fields of NCCH header
    let (hash_region, superblock) = {
        let mut rf = File::open(&romfs_path).map_err(|e| e.to_string())?;
        let mut ivfc = [0u8; 0x60];
        rf.read_exact(&mut ivfc).map_err(|e| e.to_string())?;
        let master_size = u32le(&ivfc, 8) as u64;
        let hash_region = (0x60 + master_size).div_ceil(MEDIA_UNIT);
        rf.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let mut sb_buf = vec![0u8; (hash_region * MEDIA_UNIT) as usize];
        rf.read_exact(&mut sb_buf).map_err(|e| e.to_string())?;
        let digest: [u8; 32] = Sha256::digest(&sb_buf).into();
        (hash_region as u32, digest)
    };
    let old_content_mu = u32le(&ncch0_hdr, 0x104);
    let content_mu = romfs_mu + (romfs_size / MEDIA_UNIT) as u32;
    ncch0_hdr[0x104..0x108].copy_from_slice(&content_mu.to_le_bytes());
    ncch0_hdr[0x1B4..0x1B8].copy_from_slice(&((romfs_size / MEDIA_UNIT) as u32).to_le_bytes());
    ncch0_hdr[0x1B8..0x1BC].copy_from_slice(&hash_region.to_le_bytes());
    ncch0_hdr[0x1E0..0x200].copy_from_slice(&superblock);

    let shift = content_mu as i64 - old_content_mu as i64;
    if shift != 0 {
        ncsd_hdr[0x124..0x128].copy_from_slice(&content_mu.to_le_bytes());
        let mut used_mu = 0u64;
        for i in 0..8 {
            let mut off = u32le(&ncsd_hdr, 0x120 + i * 8) as i64;
            let size = u32le(&ncsd_hdr, 0x124 + i * 8) as u64;
            if size != 0 && i != 0 {
                off += shift;
                ncsd_hdr[0x120 + i * 8..0x124 + i * 8].copy_from_slice(&(off as u32).to_le_bytes());
            }
            used_mu = used_mu.max(off as u64 + size);
        }
        card_info[0x100..0x104].copy_from_slice(&((used_mu * MEDIA_UNIT) as u32).to_le_bytes());
    }

    if let Some(p) = out_rom_path.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    log(format!("Repacking ROM from '{}' -> '{}'...", orig_dir.shown(), out_rom_path.shown()));

    let mut exefs_hdr = vec![0u8; 0x200];
    exefs_hdr[0..5].copy_from_slice(b".code");
    exefs_hdr[8..12].copy_from_slice(&0u32.to_le_bytes());
    exefs_hdr[12..16].copy_from_slice(&(code_size as u32).to_le_bytes());
    exefs_hdr[16..22].copy_from_slice(b"banner");
    exefs_hdr[24..28].copy_from_slice(&(banner_offset as u32).to_le_bytes());
    exefs_hdr[28..32].copy_from_slice(&(banner_size as u32).to_le_bytes());
    exefs_hdr[32..36].copy_from_slice(b"icon");
    exefs_hdr[40..44].copy_from_slice(&(icon_offset as u32).to_le_bytes());
    exefs_hdr[44..48].copy_from_slice(&(icon_size as u32).to_le_bytes());
    exefs_hdr[0x1E0..0x200].copy_from_slice(&Sha256::digest(&comp_code));
    exefs_hdr[0x1C0..0x1E0].copy_from_slice(&Sha256::digest(&banner_data));
    exefs_hdr[0x1A0..0x1C0].copy_from_slice(&Sha256::digest(&icon_data));

    if custom_code_path.is_some() {
        ncch0_hdr[0x1C0..0x1E0].copy_from_slice(&Sha256::digest(&exefs_hdr));
    }

    let mut hasher = Sha256::new();
    let mut out_f = File::create(out_rom_path).map_err(|e| e.to_string())?;
    let mut write_hashed = |data: &[u8]| -> Result<(), String> {
        out_f.write_all(data).map_err(|e| e.to_string())?;
        hasher.update(data);
        Ok(())
    };

    write_hashed(&ncsd_hdr)?;
    write_hashed(&card_info)?;
    write_hashed(&ncch0_hdr)?;
    copy_stream(&orig_dir.join("exheader.bin"), &mut out_f, &mut hasher, Some(0x800))?;
    copy_stream(&orig_dir.join("logo.bin"), &mut out_f, &mut hasher, Some(0x2000))?;
    copy_stream(&orig_dir.join("plain.bin"), &mut out_f, &mut hasher, Some(0x200))?;

    let zeros_512 = [0u8; 0x200];
    let mut write_h = |data: &[u8]| -> Result<(), String> {
        out_f.write_all(data).map_err(|e| e.to_string())?;
        hasher.update(data);
        Ok(())
    };
    write_h(&exefs_hdr)?;
    write_h(&comp_code)?;
    write_h(&zeros_512[..code_pad_len])?;
    write_h(&banner_data)?;
    write_h(&zeros_512[..banner_pad_len])?;
    write_h(&icon_data)?;
    write_h(&zeros_512[..icon_pad_len])?;
    write_h(&vec![0u8; exefs_gap])?; // ExeFS-RomFS gap, 0x200 in the game

    log(format!("  Streaming RomFS container ({:.2} GB)...", romfs_size as f64 / 1e9));
    copy_stream(&romfs_path, &mut out_f, &mut hasher, Some(romfs_size))?;

    log("  Writing secondary partitions (Manual, Update N3DS, Update O3DS)...".into());
    let parts_dir = orig_dir.join("partitions");
    copy_stream(&parts_dir.join("manual.ncch"), &mut out_f, &mut hasher, Some(1_507_328))?;
    copy_stream(&parts_dir.join("update_n3ds.ncch"), &mut out_f, &mut hasher, Some(3_653_632))?;
    copy_stream(&parts_dir.join("update_o3ds.ncch"), &mut out_f, &mut hasher, Some(33_390_592))?;

    let pos = out_f.stream_position().map_err(|e| e.to_string())?;
    if pos > TARGET_ROM_SIZE {
        return Err(format!("RomFS grew past the 4 GiB cartridge by {} bytes", pos - TARGET_ROM_SIZE));
    }
    let mut rem_pad = TARGET_ROM_SIZE - pos;
    let pad_block = vec![0xFFu8; 4 * 1024 * 1024];
    while rem_pad > 0 {
        let take = rem_pad.min(pad_block.len() as u64) as usize;
        out_f.write_all(&pad_block[..take]).map_err(|e| e.to_string())?;
        hasher.update(&pad_block[..take]);
        rem_pad -= take as u64;
    }
    drop(out_f);

    let final_sha = hex_lower(&hasher.finalize());
    if custom_code_path.is_none() && !allow_modified && final_sha != TARGET_ROM_SHA256 {
        return Err(format!("Repacked ROM SHA-256 mismatch! Expected {TARGET_ROM_SHA256}, got {final_sha}"));
    }
    Ok(final_sha)
}

// --------------------------------------------------------------------------- CIA builder & verifier

fn find_template_cia(root: &Path, f: &Arc<File>, ncsd: &Ncsd) -> Result<Vec<u8>, String> {
    let check_ncch = |ncch: Ncch| -> Option<Vec<u8>> {
        let r = ncch.romfs().ok()??;
        for x in &r.files {
            if x.path.to_ascii_lowercase().ends_with(".cia") && x.size < (16 << 20)
                && let Ok(d) = r.read_file(x)
                    && d.len() >= 0x20 {
                        let hs = u32le(&d, 0);
                        let cs = u32le(&d, 8);
                        let ts = u32le(&d, 12);
                        if hs == 0x2020 && cs != 0 && ts == 0x350 {
                            return Some(d);
                        }
                    }
        }
        None
    };

    for idx in [7usize, 6] {
        if let Some(p) = ncsd.partition(idx)
            && let Ok(ncch) = Ncch::parse(Window { file: f.clone(), offset: p.offset, size: p.size })
                && let Some(d) = check_ncch(ncch) {
                    return Ok(d);
                }
    }
    for part_name in ["update_o3ds.ncch", "update_n3ds.ncch"] {
        let p = root.join("original").join("partitions").join(part_name);
        if p.is_file()
            && let Ok(pf) = File::open(&p) {
                let sz = pf.metadata().map(|m| m.len()).unwrap_or(0);
                if let Ok(ncch) = Ncch::parse(Window { file: Arc::new(pf), offset: 0, size: sz })
                    && let Some(d) = check_ncch(ncch) {
                        return Ok(d);
                    }
            }
    }
    Err("no system CIA found in the update partition to take the certificate chain from".into())
}

fn build_ticket(template_ticket: &[u8], title_id: u64) -> Vec<u8> {
    let mut t = template_ticket.to_vec();
    t[4..0x104].fill(0);
    t[0x1BF..0x1CF].fill(0);
    let ticket_id = 0x0004_0000_0000_0000u64 | (title_id & 0xFFFF_FFFF);
    t[0x1D0..0x1D8].copy_from_slice(&ticket_id.to_be_bytes());
    t[0x1D8..0x1DC].copy_from_slice(&0u32.to_be_bytes());
    t[0x1DC..0x1E4].copy_from_slice(&title_id.to_be_bytes());
    t[0x1E6..0x1E8].copy_from_slice(&0u16.to_be_bytes());
    t[0x1F0] = 0;
    t[0x1F1] = 0;
    t[0x21C..0x220].copy_from_slice(&0u32.to_be_bytes());
    t
}

fn build_tmd(title_id: u64, save_size: u32, contents: &[(u16, u16, u64, [u8; 32])]) -> Vec<u8> {
    let mut hdr = vec![0u8; 0xC4];
    let issuer = b"Root-CA00000003-CP0000000b";
    hdr[..issuer.len()].copy_from_slice(issuer);
    hdr[0x40] = 1;
    hdr[0x4C..0x54].copy_from_slice(&title_id.to_be_bytes());
    hdr[0x54..0x58].copy_from_slice(&0x40u32.to_be_bytes());
    hdr[0x5A..0x5E].copy_from_slice(&save_size.to_le_bytes());
    hdr[0x9C..0x9E].copy_from_slice(&0u16.to_be_bytes());
    hdr[0x9E..0xA0].copy_from_slice(&(contents.len() as u16).to_be_bytes());
    hdr[0xA0..0xA2].copy_from_slice(&0u16.to_be_bytes());

    let mut chunks = Vec::with_capacity(contents.len() * 0x30);
    for (i, &(index, flags, size, digest)) in contents.iter().enumerate() {
        chunks.extend_from_slice(&(i as u32).to_be_bytes());
        chunks.extend_from_slice(&index.to_be_bytes());
        chunks.extend_from_slice(&flags.to_be_bytes());
        chunks.extend_from_slice(&size.to_be_bytes());
        chunks.extend_from_slice(&digest);
    }

    let mut info = vec![0u8; 0x24 * 64];
    info[0..2].copy_from_slice(&0u16.to_be_bytes());
    info[2..4].copy_from_slice(&(contents.len() as u16).to_be_bytes());
    info[4..0x24].copy_from_slice(&Sha256::digest(&chunks));
    hdr[0xA4..0xC4].copy_from_slice(&Sha256::digest(&info));

    let mut out = Vec::with_capacity(0x140 + hdr.len() + info.len() + chunks.len());
    out.extend_from_slice(&0x0001_0004u32.to_be_bytes());
    out.resize(0x140, 0);
    out.extend_from_slice(&hdr);
    out.extend_from_slice(&info);
    out.extend_from_slice(&chunks);
    out
}

fn build_meta(exheader: &[u8], icon: &[u8]) -> Vec<u8> {
    let mut m = vec![0u8; CIA_META_SIZE];
    if exheader.len() >= 0x1C0 {
        m[0..0x180].copy_from_slice(&exheader[0x40..0x1C0]);
    }
    m[0x300..0x304].copy_from_slice(&2u32.to_le_bytes());
    if !icon.is_empty() {
        let n = icon.len().min(0x36C0);
        m[0x400..0x400 + n].copy_from_slice(&icon[..n]);
    }
    m
}

#[derive(Clone, Debug, Serialize)]
pub struct CiaContentInfo {
    pub index: u16,
    pub flags: u16,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CiaResult {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub title_id: String,
    pub cert_size: usize,
    pub ticket_size: usize,
    pub tmd_size: usize,
    pub meta_size: usize,
    pub content_size: u64,
    pub contents: Vec<CiaContentInfo>,
    pub valid: bool,
    pub problems: Vec<String>,
}

pub fn build_cia(root: &Path, src_path: &Path, out_path: &Path, log: &dyn Fn(String)) -> Result<CiaResult, String> {
    let file = Arc::new(File::open(src_path).map_err(|e| e.to_string())?);
    let ncsd = Ncsd::parse(&file).map_err(|e| e.to_string())?;
    let p0 = ncsd.partition(0).ok_or("NCSD image has no partition 0 (game)")?.clone();
    let ncch = Ncch::parse(Window { file: file.clone(), offset: p0.offset, size: p0.size }).map_err(|e| e.to_string())?;
    if ncch.flags[7] & 0x04 == 0 {
        return Err(format!(
            "{} is not a decrypted image (NCCH flags {}): dump/decrypt the cartridge first",
            src_path.shown(),
            hex_lower(&ncch.flags)
        ));
    }
    let title_id = ncch.program_id;
    let exheader = ncch.exheader().map_err(|e| e.to_string())?;
    let save_size = if exheader.len() >= 0x1C8 { u64le(&exheader, 0x1C0) as u32 } else { 0 };
    let icon = ncch
        .exefs()
        .ok()
        .flatten()
        .and_then(|e| e.read("icon").ok())
        .unwrap_or_default();

    let tpl = find_template_cia(root, &file, &ncsd)?;
    let hs = u32le(&tpl, 0) as u64;
    let cs = u32le(&tpl, 8) as usize;
    let ts = u32le(&tpl, 12) as usize;
    let cert_off = cia_align(hs) as usize;
    let certs = &tpl[cert_off..cert_off + cs];
    let tik_off = cia_align((cert_off + cs) as u64) as usize;
    let ticket = build_ticket(&tpl[tik_off..tik_off + ts], title_id);

    let mut parts: Vec<(u16, u16, u64, u64)> = vec![(0, 0x0000, p0.offset, p0.size)];
    if let Some(man) = ncsd.partition(1) {
        parts.push((1, 0x4000, man.offset, man.size));
    }

    // Pass 1: hash contents
    let mut digests = Vec::with_capacity(parts.len());
    let mut buf = vec![0u8; CIA_BLOCK_SIZE];
    for &(index, _, offset, size) in &parts {
        let mut h = Sha256::new();
        let mut remaining = size;
        let mut pos = offset;
        while remaining > 0 {
            let n = remaining.min(CIA_BLOCK_SIZE as u64) as usize;
            crate::ctr::read_exact_at(&file, &mut buf[..n], pos).map_err(|e| format!("partition {index}: {e}"))?;
            h.update(&buf[..n]);
            pos += n as u64;
            remaining -= n as u64;
        }
        let d: [u8; 32] = h.finalize().into();
        digests.push(d);
    }

    let contents: Vec<(u16, u16, u64, [u8; 32])> = parts
        .iter()
        .zip(digests.iter())
        .map(|(&(idx, fl, _, sz), &d)| (idx, fl, sz, d))
        .collect();
    let tmd = build_tmd(title_id, save_size, &contents);
    let meta = build_meta(&exheader, &icon);
    let content_size: u64 = parts.iter().map(|&(_, _, _, sz)| cia_align(sz)).sum();

    let mut header = vec![0u8; 0x2020];
    header[0..4].copy_from_slice(&0x2020u32.to_le_bytes());
    header[8..12].copy_from_slice(&(certs.len() as u32).to_le_bytes());
    header[12..16].copy_from_slice(&(ticket.len() as u32).to_le_bytes());
    header[16..20].copy_from_slice(&(tmd.len() as u32).to_le_bytes());
    header[20..24].copy_from_slice(&(meta.len() as u32).to_le_bytes());
    header[24..32].copy_from_slice(&content_size.to_le_bytes());
    for &(index, _, _, _) in &parts {
        header[0x20 + (index as usize) / 8] |= 0x80 >> (index % 8);
    }

    if let Some(p) = out_path.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let mut out = File::create(out_path).map_err(|e| e.to_string())?;
    let mut cia_hasher = Sha256::new();
    let zeros_64 = [0u8; 64];
    let mut written = 0u64;
    let put = |out: &mut File, hasher: &mut Sha256, written: &mut u64, data: &[u8]| -> Result<(), String> {
        out.write_all(data).map_err(|e| e.to_string())?;
        hasher.update(data);
        *written += data.len() as u64;
        let pad = (cia_align(*written) - *written) as usize;
        if pad > 0 {
            out.write_all(&zeros_64[..pad]).map_err(|e| e.to_string())?;
            hasher.update(&zeros_64[..pad]);
            *written += pad as u64;
        }
        Ok(())
    };
    put(&mut out, &mut cia_hasher, &mut written, &header)?;
    put(&mut out, &mut cia_hasher, &mut written, certs)?;
    put(&mut out, &mut cia_hasher, &mut written, &ticket)?;
    put(&mut out, &mut cia_hasher, &mut written, &tmd)?;
    for &(index, _, offset, size) in &parts {
        log(format!("  Writing CIA partition {index} ({:.1} MB)...", size as f64 / 1e6));
        let mut remaining = size;
        let mut pos = offset;
        while remaining > 0 {
            let n = remaining.min(CIA_BLOCK_SIZE as u64) as usize;
            crate::ctr::read_exact_at(&file, &mut buf[..n], pos).map_err(|e| e.to_string())?;
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            cia_hasher.update(&buf[..n]);
            pos += n as u64;
            remaining -= n as u64;
            written += n as u64;
        }
        let pad = (cia_align(written) - written) as usize;
        if pad > 0 {
            out.write_all(&zeros_64[..pad]).map_err(|e| e.to_string())?;
            cia_hasher.update(&zeros_64[..pad]);
            written += pad as u64;
        }
    }
    put(&mut out, &mut cia_hasher, &mut written, &meta)?;
    drop(out);

    let problems = verify_cia(out_path);
    if !problems.is_empty() {
        return Err(format!("built CIA failed verification: {}", problems.join("; ")));
    }
    let cia_sha = hex_lower(&cia_hasher.finalize());
    Ok(CiaResult {
        path: out_path.to_string_lossy().into_owned(),
        size: written,
        sha256: cia_sha,
        title_id: format!("{title_id:016X}"),
        cert_size: certs.len(),
        ticket_size: ticket.len(),
        tmd_size: tmd.len(),
        meta_size: meta.len(),
        content_size,
        contents: contents
            .iter()
            .map(|&(index, flags, size, d)| CiaContentInfo { index, flags, size, sha256: hex_lower(&d) })
            .collect(),
        valid: true,
        problems: Vec::new(),
    })
}

pub fn verify_cia(path: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let Ok(mut fp) = File::open(path) else {
        return vec![format!("CIA file does not exist: {}", path.shown())];
    };
    let file_size = fp.metadata().map(|m| m.len()).unwrap_or(0);
    if file_size < 0x2020 {
        return vec![format!("CIA file is too small ({file_size} bytes)")];
    }
    let mut h = [0u8; 0x2020];
    if fp.read_exact(&mut h).is_err() {
        return vec!["truncated CIA header".into()];
    }
    let hs = u32le(&h, 0) as u64;
    let cs = u32le(&h, 8) as usize;
    let ts = u32le(&h, 12) as usize;
    let tms = u32le(&h, 16) as usize;
    let ms = u32le(&h, 20) as u64;
    if hs != 0x2020 {
        problems.push(format!("unexpected CIA header size: 0x{hs:X} (expected 0x2020)"));
    }

    let off = cia_align(hs);
    let mut certs = vec![0u8; cs];
    if fp.seek(SeekFrom::Start(off)).is_err() || fp.read_exact(&mut certs).is_err() {
        problems.push("truncated certificate chain".into());
    } else if cs == 0 {
        problems.push("certificate chain is empty".into());
    } else if cs % CIA_ALIGN as usize != 0 {
        problems.push(format!("certificate chain size {cs} is not {CIA_ALIGN}-byte aligned"));
    } else if !certs.windows(7).any(|w| w == b"Root-CA") {
        problems.push("certificate chain has no Root-CA issuer name".into());
    }

    let tik_off = off + cia_align(cs as u64);
    let mut tik = vec![0u8; ts];
    if fp.seek(SeekFrom::Start(tik_off)).is_err() || fp.read_exact(&mut tik).is_err() {
        problems.push("truncated ticket".into());
    }

    let tmd_off = tik_off + cia_align(ts as u64);
    let mut tmd = vec![0u8; tms];
    if fp.seek(SeekFrom::Start(tmd_off)).is_err() || fp.read_exact(&mut tmd).is_err() {
        problems.push("truncated TMD".into());
    }

    if tmd.len() >= 0x140 + 0xA0 {
        let n = u16be(&tmd, 0x140 + 0x9E) as usize;
        if tmd.len() < 0xB04 + 0x30 * n {
            problems.push("TMD is smaller than expected for stored content count".into());
        } else {
            let info = &tmd[0x204..0xB04];
            let chunks = &tmd[0xB04..0xB04 + 0x30 * n];
            if Sha256::digest(info).as_slice() != &tmd[0x1E4..0x204] {
                problems.push("TMD content info hash mismatch".into());
            }
            if Sha256::digest(chunks).as_slice() != &info[4..0x24] {
                problems.push("TMD chunk records hash mismatch".into());
            }
            let mut pos = tmd_off + cia_align(tms as u64);
            let mut buf = vec![0u8; CIA_BLOCK_SIZE];
            for i in 0..n {
                let _cid = u32be(chunks, i * 0x30);
                let idx = u16be(chunks, i * 0x30 + 4);
                let size = u64be(chunks, i * 0x30 + 8);
                let digest = &chunks[i * 0x30 + 0x10..i * 0x30 + 0x30];
                let mut hh = Sha256::new();
                let mut remaining = size;
                if fp.seek(SeekFrom::Start(pos)).is_err() {
                    problems.push(format!("seek failed for content {i}"));
                    break;
                }
                while remaining > 0 {
                    let take = remaining.min(CIA_BLOCK_SIZE as u64) as usize;
                    if fp.read_exact(&mut buf[..take]).is_err() {
                        problems.push(format!("unexpected EOF reading content {i}"));
                        break;
                    }
                    hh.update(&buf[..take]);
                    remaining -= take as u64;
                }
                if remaining == 0 && hh.finalize().as_slice() != digest {
                    problems.push(format!("content {i} (index {idx}) hash mismatch"));
                }
                let mut ncch_hdr = [0u8; 0x200];
                if fp.seek(SeekFrom::Start(pos)).is_err()
                    || fp.read_exact(&mut ncch_hdr).is_err()
                    || &ncch_hdr[0x100..0x104] != b"NCCH"
                {
                    problems.push(format!("content {i} (index {idx}) is not a valid NCCH"));
                }
                pos += cia_align(size);
            }
            let expected_size = pos + cia_align(ms);
            if file_size != expected_size {
                problems.push(format!("file size mismatch: actual {file_size} != expected {expected_size}"));
            }
        }
    }
    if tik.len() >= 0x1E4 && tmd.len() >= 0x194 {
        let tik_tid = u64be(&tik, 0x1DC);
        let tmd_tid = u64be(&tmd, 0x18C);
        if tik_tid != tmd_tid {
            problems.push(format!("ticket and TMD title IDs differ ({tik_tid:016X} != {tmd_tid:016X})"));
        }
    }
    let _ = u16le(&h, 4);
    problems
}
