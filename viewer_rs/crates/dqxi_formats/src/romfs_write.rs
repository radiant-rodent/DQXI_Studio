//! CTR RomFS IVFC hash tree rebuild/verify, Level-3 file replacement/addition,
//! and RomFS index reading: port of `tools/romfs_hash.py`, `tools/romfs_build.py`,
//! and `write_romfs_file` from `tools/patch_asset.py`.

use crate::paths::Shown;
use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde::Serialize;
use sha2::{Digest, Sha256};

pub const BLOCK: u64 = 0x1000;
pub const SHA: u64 = 32;
pub const MASTER_OFF: usize = 0x60;
pub const CHUNK: usize = 16 * 1024 * 1024;
pub const END_OF_CHAIN: u32 = 0xFFFF_FFFF;

const DIR_ENTRY_FIXED: usize = 0x18;
const FILE_ENTRY_FIXED: usize = 0x20;
const ROMFS_LEVEL3_OFFSET: u64 = 0x1000;

pub fn align(x: u64, a: u64) -> u64 {
    x.div_ceil(a) * a
}

pub fn align16(x: u64) -> u64 {
    (x + 0xF) & !0xF
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

// --------------------------------------------------------------------------- IVFC header & hashing

#[derive(Clone, Debug)]
pub struct IvfcLevelInfo {
    pub offset: u64,
    pub size: u64,
    pub block: u64,
}

#[derive(Clone, Debug)]
pub struct IvfcInfo {
    pub master_size: u64,
    pub block: u64,
    pub levels: [IvfcLevelInfo; 3],
    pub data_start: u64,
    pub level1_start: u64,
    pub level2_start: u64,
    pub level0_size: u64,
    pub level1_size: u64,
    pub data_size: u64,
}

impl IvfcInfo {
    pub fn total_size(&self) -> u64 {
        align(self.level2_start + self.level1_size, self.block)
    }

    pub fn counts(&self) -> (u64, u64, u64) {
        let b = self.block;
        (self.data_size.div_ceil(b), self.level1_size.div_ceil(b), self.level0_size.div_ceil(b))
    }
}

pub fn parse_header(data: &[u8]) -> Result<IvfcInfo, String> {
    if data.len() < MASTER_OFF || &data[..4] != b"IVFC" || u32le(data, 4) != 0x10000 {
        return Err("not an IVFC RomFS header".into());
    }
    let master_size = u32le(data, 8) as u64;
    let mut lv = Vec::with_capacity(3);
    for i in 0..3 {
        let base = 0x0C + i * 0x18;
        let off = u64le(data, base);
        let size = u64le(data, base + 8);
        let log2 = u32le(data, base + 16);
        lv.push(IvfcLevelInfo { offset: off, size, block: 1u64 << log2 });
    }
    let levels: [IvfcLevelInfo; 3] = lv.try_into().unwrap();
    let block = levels[2].block;
    let data_start = align(MASTER_OFF as u64 + master_size, block);
    let level1_start = align(data_start + levels[2].size, block);
    let level2_start = align(level1_start + levels[0].size, block);
    Ok(IvfcInfo {
        master_size,
        block,
        level0_size: levels[0].size,
        level1_size: levels[1].size,
        data_size: levels[2].size,
        levels,
        data_start,
        level1_start,
        level2_start,
    })
}

pub fn resized_header(head: &[u8], new_data_size: u64) -> Result<Vec<u8>, String> {
    let mut out = head[..MASTER_OFF].to_vec();
    let info = parse_header(&out)?;
    let block = info.block;
    let log2 = block.trailing_zeros();
    let data_hashes = new_data_size.div_ceil(block) * SHA;
    let level1 = data_hashes.div_ceil(block) * SHA;
    let master = level1.div_ceil(block) * SHA;
    if align(MASTER_OFF as u64 + master, block) != info.data_start {
        return Err("master hash table no longer fits in front of the data region".into());
    }
    let off0 = 0u64;
    let off1 = align(level1, block);
    let off2 = align(off1 + data_hashes, block);
    out[8..12].copy_from_slice(&(master as u32).to_le_bytes());
    let specs = [(off0, level1), (off1, data_hashes), (off2, new_data_size)];
    for (i, &(off, size)) in specs.iter().enumerate() {
        let base = 0x0C + i * 0x18;
        out[base..base + 8].copy_from_slice(&off.to_le_bytes());
        out[base + 8..base + 16].copy_from_slice(&size.to_le_bytes());
        out[base + 16..base + 20].copy_from_slice(&log2.to_le_bytes());
    }
    Ok(out)
}

pub fn resize_data(path: &Path, new_data_size: u64) -> Result<IvfcInfo, String> {
    let mut f = OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
    let mut head = [0u8; MASTER_OFF];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    let info = parse_header(&head)?;
    let new_head = resized_header(&head, new_data_size)?;
    let new_info = parse_header(&new_head)?;

    let keep = info.data_start + info.data_size.min(new_data_size);
    let new_total = new_info.total_size();
    f.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    f.write_all(&new_head).map_err(|e| e.to_string())?;
    let zero_master = vec![0u8; (info.data_start - MASTER_OFF as u64) as usize];
    f.seek(SeekFrom::Start(MASTER_OFF as u64)).map_err(|e| e.to_string())?;
    f.write_all(&zero_master).map_err(|e| e.to_string())?;
    f.set_len(keep).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(keep)).map_err(|e| e.to_string())?;
    let zeros = vec![0u8; CHUNK];
    let mut left = new_total.saturating_sub(keep);
    while left > 0 {
        let take = left.min(CHUNK as u64) as usize;
        f.write_all(&zeros[..take]).map_err(|e| e.to_string())?;
        left -= take as u64;
    }
    Ok(new_info)
}

/// SHA-256 of `count` consecutive blocks at `start` (zero-padded past EOF), hashed in parallel with rayon.
pub fn hash_blocks(f: &mut File, start: u64, count: u64, block: u64) -> Result<Vec<u8>, String> {
    let blk = block as usize;
    let mut out = Vec::with_capacity((count * SHA) as usize);
    f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    let per_read = (CHUNK / blk).max(1) as u64;
    let mut left = count;
    let mut buf = vec![0u8; per_read as usize * blk];
    while left > 0 {
        let n = left.min(per_read) as usize;
        let need = n * blk;
        let mut got = 0usize;
        while got < need {
            let r = f.read(&mut buf[got..need]).map_err(|e| e.to_string())?;
            if r == 0 {
                buf[got..need].fill(0);
                break;
            }
            got += r;
        }
        let hashes: Vec<[u8; 32]> = buf[..need]
            .par_chunks_exact(blk)
            .map(|chunk| Sha256::digest(chunk).into())
            .collect();
        for h in hashes {
            out.extend_from_slice(&h);
        }
        left -= n as u64;
    }
    Ok(out)
}

#[derive(Clone, Debug, Serialize)]
pub struct RebuildReport {
    pub data_blocks: u64,
    pub level1_blocks: u64,
    pub master_blocks: u64,
    pub master_size: u64,
    pub data_size: u64,
    pub romfs_size: u64,
    pub data_start: String,
    pub level1_start: String,
    pub level2_start: String,
}

pub fn rebuild_ivfc(path: &Path) -> Result<RebuildReport, String> {
    let mut f = OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
    let mut head = [0u8; MASTER_OFF];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    let info = parse_header(&head)?;
    let (l2_blocks, l1_blocks, master_blocks) = info.counts();

    let h2 = hash_blocks(&mut f, info.data_start, l2_blocks, info.block)?;
    f.seek(SeekFrom::Start(info.level2_start)).map_err(|e| e.to_string())?;
    f.write_all(&h2).map_err(|e| e.to_string())?;

    let h1 = hash_blocks(&mut f, info.level2_start, l1_blocks, info.block)?;
    f.seek(SeekFrom::Start(info.level1_start)).map_err(|e| e.to_string())?;
    f.write_all(&h1).map_err(|e| e.to_string())?;

    let hm = hash_blocks(&mut f, info.level1_start, master_blocks, info.block)?;
    f.seek(SeekFrom::Start(MASTER_OFF as u64)).map_err(|e| e.to_string())?;
    f.write_all(&hm).map_err(|e| e.to_string())?;

    Ok(RebuildReport {
        data_blocks: l2_blocks,
        level1_blocks: l1_blocks,
        master_blocks,
        master_size: info.master_size,
        data_size: info.data_size,
        romfs_size: info.total_size(),
        data_start: format!("0x{:X}", info.data_start),
        level1_start: format!("0x{:X}", info.level1_start),
        level2_start: format!("0x{:X}", info.level2_start),
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct VerifyReport {
    pub data_blocks: u64,
    pub level1_blocks: u64,
    pub master_blocks: u64,
    pub bad_level2: usize,
    pub bad_level1: usize,
    pub bad_master: usize,
    pub size_ok: bool,
    pub ok: bool,
}

fn count_bad(f: &mut File, data_start: u64, count: u64, block: u64, table_off: u64) -> Result<usize, String> {
    let got = hash_blocks(f, data_start, count, block)?;
    f.seek(SeekFrom::Start(table_off)).map_err(|e| e.to_string())?;
    let mut want = vec![0u8; (count * SHA) as usize];
    f.read_exact(&mut want).map_err(|_| "truncated hash table".to_string())?;
    let mut bad = 0usize;
    for i in 0..count as usize {
        if got[i * 32..(i + 1) * 32] != want[i * 32..(i + 1) * 32] {
            bad += 1;
        }
    }
    Ok(bad)
}

pub fn verify_ivfc_at(f: &mut File, base: u64) -> Result<VerifyReport, String> {
    f.seek(SeekFrom::Start(base)).map_err(|e| e.to_string())?;
    let mut head = [0u8; MASTER_OFF];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    let info = parse_header(&head)?;
    let (l2_blocks, l1_blocks, master_blocks) = info.counts();
    let bad_l2 = count_bad(f, base + info.data_start, l2_blocks, info.block, base + info.level2_start)?;
    let bad_l1 = count_bad(f, base + info.level2_start, l1_blocks, info.block, base + info.level1_start)?;
    let bad_master = count_bad(f, base + info.level1_start, master_blocks, info.block, base + MASTER_OFF as u64)?;
    let end = f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    let size_ok = end >= base + info.total_size();
    Ok(VerifyReport {
        data_blocks: l2_blocks,
        level1_blocks: l1_blocks,
        master_blocks,
        bad_level2: bad_l2,
        bad_level1: bad_l1,
        bad_master,
        size_ok,
        ok: bad_l2 == 0 && bad_l1 == 0 && bad_master == 0 && size_ok,
    })
}

pub fn verify_ivfc(path: &Path) -> Result<VerifyReport, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    verify_ivfc_at(&mut f, 0)
}

// --------------------------------------------------------------------------- RomFsIndex

#[derive(Clone, Debug)]
pub struct RomFsEntry {
    pub offset: u64,
    pub size: u64,
    pub entry_offset: u64,
    pub parent: u32,
}

pub struct RomFsIndex {
    pub path: PathBuf,
    pub base: u64,
    pub info: IvfcInfo,
    pub level3: u64,
    pub file_meta_off: u64,
    pub file_data_off: u64,
    pub files: BTreeMap<String, RomFsEntry>,
}

impl RomFsIndex {
    pub fn open(path: &Path, base: u64) -> Result<Self, String> {
        let mut f = File::open(path).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(base)).map_err(|e| e.to_string())?;
        let mut head = [0u8; MASTER_OFF];
        f.read_exact(&mut head).map_err(|e| e.to_string())?;
        let info = parse_header(&head)?;
        let level3 = info.data_start;
        f.seek(SeekFrom::Start(base + level3)).map_err(|e| e.to_string())?;
        let mut hdr = [0u8; 40];
        f.read_exact(&mut hdr).map_err(|e| e.to_string())?;
        let hdr_size = u32le(&hdr, 0);
        if hdr_size != 0x28 {
            return Err(format!("{}: unexpected RomFS header size {hdr_size:#x}", path.shown()));
        }
        let dir_meta_off = u32le(&hdr, 12) as u64;
        let dir_meta_len = u32le(&hdr, 16) as usize;
        let file_meta_off = u32le(&hdr, 28) as u64;
        let file_meta_len = u32le(&hdr, 32) as usize;
        let file_data_off = u32le(&hdr, 36) as u64;

        let mut dirs = vec![0u8; dir_meta_len];
        f.seek(SeekFrom::Start(base + level3 + dir_meta_off)).map_err(|e| e.to_string())?;
        f.read_exact(&mut dirs).map_err(|e| e.to_string())?;

        let mut files_buf = vec![0u8; file_meta_len];
        f.seek(SeekFrom::Start(base + level3 + file_meta_off)).map_err(|e| e.to_string())?;
        f.read_exact(&mut files_buf).map_err(|e| e.to_string())?;

        if dirs.is_empty() || files_buf.is_empty() {
            return Err(format!("{}: empty RomFS metadata tables", path.shown()));
        }

        let mut files = BTreeMap::new();
        fn decode_name(table: &[u8], off: usize, fixed: usize) -> Result<String, String> {
            let n = u32le(table, off + fixed) as usize;
            let raw = &table[off + fixed + 4..off + fixed + 4 + n];
            let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16(&units).map_err(|e| format!("bad RomFS entry name at 0x{off:X}: {e}"))
        }
        fn walk(
            dirs: &[u8],
            files_buf: &[u8],
            file_meta_off: u64,
            d_off: u32,
            prefix: &str,
            out: &mut BTreeMap<String, RomFsEntry>,
        ) -> Result<(), String> {
            let mut f_off = u32le(dirs, d_off as usize + 0x0C);
            while f_off != END_OF_CHAIN {
                let fo = f_off as usize;
                let entry_name = decode_name(files_buf, fo, 0x1C)?;
                let path = format!("{prefix}/{entry_name}");
                out.insert(
                    path,
                    RomFsEntry {
                        offset: u64le(files_buf, fo + 0x08),
                        size: u64le(files_buf, fo + 0x10),
                        entry_offset: file_meta_off + f_off as u64,
                        parent: d_off,
                    },
                );
                f_off = u32le(files_buf, fo + 0x04);
            }
            let mut d = u32le(dirs, d_off as usize + 0x08);
            while d != END_OF_CHAIN {
                let cname = decode_name(dirs, d as usize, 0x14)?;
                walk(dirs, files_buf, file_meta_off, d, &format!("{prefix}/{cname}"), out)?;
                d = u32le(dirs, d as usize + 0x04);
            }
            Ok(())
        }
        walk(&dirs, &files_buf, file_meta_off, 0, "", &mut files)?;
        if files.is_empty() {
            return Err(format!("{}: RomFS file table is empty", path.shown()));
        }
        Ok(Self {
            path: path.to_path_buf(),
            base,
            info,
            level3,
            file_meta_off,
            file_data_off,
            files,
        })
    }

    pub fn data_start(&self) -> u64 {
        self.base + self.level3 + self.file_data_off
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        let entry = self.files.get(path).ok_or_else(|| format!("RomFS has no {path}"))?;
        let mut f = File::open(&self.path).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(self.data_start() + entry.offset)).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; entry.size as usize];
        f.read_exact(&mut buf).map_err(|_| format!("short read for RomFS file {path}"))?;
        Ok(buf)
    }
}

// --------------------------------------------------------------------------- write_romfs_file

#[derive(Clone, Debug, Serialize)]
pub struct Placement {
    pub offset: u64,
    pub size: u64,
    pub relocated: bool,
}

fn find_romfs_file_entry(f: &mut File, file_offset: u64) -> Result<u64, String> {
    f.seek(SeekFrom::Start(ROMFS_LEVEL3_OFFSET)).map_err(|e| e.to_string())?;
    let mut hdr = [0u8; 40];
    f.read_exact(&mut hdr).map_err(|e| e.to_string())?;
    let meta_off = u32le(&hdr, 28) as u64;
    let meta_len = u32le(&hdr, 32) as usize;
    f.seek(SeekFrom::Start(ROMFS_LEVEL3_OFFSET + meta_off)).map_err(|e| e.to_string())?;
    let mut table = vec![0u8; meta_len];
    f.read_exact(&mut table).map_err(|e| e.to_string())?;
    let mut pos = 0usize;
    while pos + 0x20 <= table.len() {
        let data_offset = u64le(&table, pos + 8);
        let name_len = u32le(&table, pos + 0x1C) as usize;
        if data_offset == file_offset {
            return Ok(ROMFS_LEVEL3_OFFSET + meta_off + pos as u64);
        }
        pos += 0x20 + ((name_len + 3) & !3);
    }
    Err(format!("no RomFS file entry at data offset 0x{file_offset:X}"))
}

pub fn write_romfs_file(romfs: &Path, file_offset: u64, old_size: u64, built: &[u8]) -> Result<Placement, String> {
    let (info, file_data) = {
        let mut f = File::open(romfs).map_err(|e| e.to_string())?;
        let mut head = [0u8; MASTER_OFF];
        f.read_exact(&mut head).map_err(|e| e.to_string())?;
        let info = parse_header(&head)?;
        f.seek(SeekFrom::Start(info.data_start)).map_err(|e| e.to_string())?;
        let mut l3h = [0u8; 40];
        f.read_exact(&mut l3h).map_err(|e| e.to_string())?;
        let file_data = info.data_start + u32le(&l3h, 36) as u64;
        (info, file_data)
    };
    let new_size = built.len() as u64;
    if new_size <= old_size {
        let mut f = OpenOptions::new().read(true).write(true).open(romfs).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(file_data + file_offset)).map_err(|e| e.to_string())?;
        f.write_all(built).map_err(|e| e.to_string())?;
        if new_size < old_size {
            let pad = vec![0u8; (old_size - new_size) as usize];
            f.write_all(&pad).map_err(|e| e.to_string())?;
            let entry = find_romfs_file_entry(&mut f, file_offset)?;
            f.seek(SeekFrom::Start(entry + 0x10)).map_err(|e| e.to_string())?;
            f.write_all(&new_size.to_le_bytes()).map_err(|e| e.to_string())?;
        }
        return Ok(Placement { offset: file_offset, size: new_size, relocated: false });
    }

    let data_end = info.data_start + info.data_size;
    let new_offset = align(data_end - file_data, 0x10);
    resize_data(romfs, file_data + new_offset + new_size - info.data_start)?;
    let mut f = OpenOptions::new().read(true).write(true).open(romfs).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(file_data + new_offset)).map_err(|e| e.to_string())?;
    f.write_all(built).map_err(|e| e.to_string())?;
    let entry = find_romfs_file_entry(&mut f, file_offset)?;
    f.seek(SeekFrom::Start(entry + 8)).map_err(|e| e.to_string())?;
    f.write_all(&new_offset.to_le_bytes()).map_err(|e| e.to_string())?;
    f.write_all(&new_size.to_le_bytes()).map_err(|e| e.to_string())?;
    Ok(Placement { offset: new_offset, size: new_size, relocated: true })
}

// --------------------------------------------------------------------------- romfs_build (adding files)

pub fn calc_path_hash(name_bytes: &[u8], parent_offset: u32) -> u32 {
    let mut h = parent_offset ^ 123_456_789;
    for chunk in name_bytes.chunks_exact(2) {
        h = h.rotate_right(5);
        h ^= (chunk[0] as u32) | ((chunk[1] as u32) << 8);
    }
    h
}

pub fn hash_table_entry_count(entries: usize) -> usize {
    let mut count = entries;
    if count < 3 {
        count = 3;
    } else if count < 19 {
        count |= 1;
    } else {
        while [2, 3, 5, 7, 11, 13, 17].iter().any(|&p| count % p == 0) {
            count += 1;
        }
    }
    count
}

struct MetaItem {
    parent: u32,
    next: u32,
    name: String,
    off: u32,
}

fn encode_utf16le(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

fn build_hash_table(entries: &mut [MetaItem], buckets: usize) -> Vec<u8> {
    let mut table = vec![END_OF_CHAIN; buckets];
    for e in entries.iter_mut() {
        let nb = encode_utf16le(&e.name);
        let h = calc_path_hash(&nb, e.parent);
        let bucket = (h as usize) % buckets;
        e.next = table[bucket];
        table[bucket] = e.off;
    }
    let mut out = Vec::with_capacity(buckets * 4);
    for v in table {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn write_next_fields(table: &mut [u8], entries: &[MetaItem], field: usize) {
    for e in entries {
        let pos = e.off as usize + field;
        table[pos..pos + 4].copy_from_slice(&e.next.to_le_bytes());
    }
}

pub struct AddedPlacement {
    pub path: String,
    pub offset: u64,
    pub size: u64,
}

pub fn rebuild_metadata(dest: &Path, additions: &[(String, Vec<u8>)]) -> Result<(Vec<AddedPlacement>, VerifyReport), String> {
    let mut f = File::open(dest).map_err(|e| e.to_string())?;
    let mut head = [0u8; MASTER_OFF];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    let ivfc = parse_header(&head)?;
    let l3_start = ivfc.data_start;
    f.seek(SeekFrom::Start(l3_start)).map_err(|e| e.to_string())?;
    let mut l3h = [0u8; 40];
    f.read_exact(&mut l3h).map_err(|e| e.to_string())?;
    let dht_off = u32le(&l3h, 4) as u64;
    let dht_len = u32le(&l3h, 8) as usize;
    let dmt_off = u32le(&l3h, 12) as u64;
    let dmt_len = u32le(&l3h, 16) as usize;
    let fht_off = u32le(&l3h, 20) as u64;
    let fht_len = u32le(&l3h, 24) as usize;
    let fmt_off = u32le(&l3h, 28) as u64;
    let fmt_len = u32le(&l3h, 32) as usize;
    let data_off = u32le(&l3h, 36) as u64;

    let read_sec = |f: &mut File, off: u64, len: usize| -> Result<Vec<u8>, String> {
        let mut buf = vec![0u8; len];
        f.seek(SeekFrom::Start(l3_start + off)).map_err(|e| e.to_string())?;
        f.read_exact(&mut buf).map_err(|e| e.to_string())?;
        Ok(buf)
    };
    let retail_dht = read_sec(&mut f, dht_off, dht_len)?;
    let dmt_orig = read_sec(&mut f, dmt_off, dmt_len)?;
    let retail_fht = read_sec(&mut f, fht_off, fht_len)?;
    let fmt_orig = read_sec(&mut f, fmt_off, fmt_len)?;
    drop(f);

    let mut dirs = Vec::new();
    let mut pos = 0usize;
    while pos + DIR_ENTRY_FIXED <= dmt_orig.len() {
        let parent = u32le(&dmt_orig, pos);
        let next = u32le(&dmt_orig, pos + 16);
        let nlen = u32le(&dmt_orig, pos + 20) as usize;
        let units: Vec<u16> = dmt_orig[pos + DIR_ENTRY_FIXED..pos + DIR_ENTRY_FIXED + nlen]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        dirs.push(MetaItem { parent, next, name: String::from_utf16_lossy(&units), off: pos as u32 });
        pos += DIR_ENTRY_FIXED + ((nlen + 3) & !3);
    }

    let mut files = Vec::new();
    let mut pos = 0usize;
    while pos + FILE_ENTRY_FIXED <= fmt_orig.len() {
        let parent = u32le(&fmt_orig, pos);
        let next = u32le(&fmt_orig, pos + 24);
        let nlen = u32le(&fmt_orig, pos + 28) as usize;
        let units: Vec<u16> = fmt_orig[pos + FILE_ENTRY_FIXED..pos + FILE_ENTRY_FIXED + nlen]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        files.push(MetaItem { parent, next, name: String::from_utf16_lossy(&units), off: pos as u32 });
        pos += FILE_ENTRY_FIXED + ((nlen + 3) & !3);
    }

    // Self-test against retail hash tables and chains
    let retail_dir_next: HashMap<u32, u32> = dirs.iter().map(|d| (d.off, d.next)).collect();
    let retail_file_next: HashMap<u32, u32> = files.iter().map(|d| (d.off, d.next)).collect();
    if build_hash_table(&mut dirs, dht_len / 4) != retail_dht {
        return Err("recomputed directory hash table does not match the retail bytes".into());
    }
    if dirs.iter().any(|d| d.next != retail_dir_next[&d.off]) {
        return Err("recomputed directory chains do not match the retail bytes".into());
    }
    if build_hash_table(&mut files, fht_len / 4) != retail_fht {
        return Err("recomputed file hash table does not match the retail bytes".into());
    }
    if files.iter().any(|f| f.next != retail_file_next[&f.off]) {
        return Err("recomputed file chains do not match the retail bytes".into());
    }

    let mut new_dmt = dmt_orig;
    let mut new_fmt = fmt_orig;

    fn dir_for(dirpath: &str, dirs: &mut Vec<MetaItem>, new_dmt: &mut Vec<u8>) -> u32 {
        if dirpath.is_empty() || dirpath == "/" {
            return 0;
        }
        let parts: Vec<&str> = dirpath.trim_matches('/').split('/').filter(|p| !p.is_empty()).collect();
        let parent = if parts.len() > 1 {
            dir_for(&format!("/{}", parts[..parts.len() - 1].join("/")), dirs, new_dmt)
        } else {
            0
        };
        let name = parts[parts.len() - 1];
        if let Some(existing) = dirs.iter().find(|d| d.parent == parent && d.name == name) {
            return existing.off;
        }
        let nb = encode_utf16le(name);
        let nlen = nb.len() as u32;
        let off = new_dmt.len() as u32;
        for w in [parent, END_OF_CHAIN, END_OF_CHAIN, END_OF_CHAIN, END_OF_CHAIN, nlen] {
            new_dmt.extend_from_slice(&w.to_le_bytes());
        }
        new_dmt.extend_from_slice(&nb);
        let pad = (4 - (nb.len() % 4)) % 4;
        new_dmt.resize(new_dmt.len() + pad, 0);
        dirs.push(MetaItem { parent, next: END_OF_CHAIN, name: name.to_string(), off });
        let mut kids: Vec<u32> = dirs.iter().filter(|d| d.parent == parent && d.off != parent).map(|d| d.off).collect();
        kids.sort();
        if kids.len() > 1 {
            let prev = kids[kids.len() - 2] as usize + 4;
            new_dmt[prev..prev + 4].copy_from_slice(&off.to_le_bytes());
        } else {
            let p = parent as usize + 8;
            new_dmt[p..p + 4].copy_from_slice(&off.to_le_bytes());
        }
        off
    }

    let mut sorted_adds: Vec<(&str, &[u8])> = additions.iter().map(|(p, d)| (p.as_str(), d.as_slice())).collect();
    sorted_adds.sort_by_key(|(p, _)| *p);

    let mut placements = Vec::new();
    let mut payloads: Vec<(u64, &[u8])> = Vec::new();
    let mut data_pos = align16(ivfc.data_size - data_off);
    for (path, data) in sorted_adds {
        let trimmed = path.trim_end_matches('/');
        let (dirpath, name) = match trimmed.rsplit_once('/') {
            Some((d, n)) => (d, n),
            None => ("", trimmed),
        };
        let doff = dir_for(dirpath, &mut dirs, &mut new_dmt);
        let nb = encode_utf16le(name);
        let nlen = nb.len() as u32;
        let foff = new_fmt.len() as u32;
        new_fmt.extend_from_slice(&doff.to_le_bytes());
        new_fmt.extend_from_slice(&END_OF_CHAIN.to_le_bytes());
        new_fmt.extend_from_slice(&data_pos.to_le_bytes());
        new_fmt.extend_from_slice(&(data.len() as u64).to_le_bytes());
        new_fmt.extend_from_slice(&END_OF_CHAIN.to_le_bytes());
        new_fmt.extend_from_slice(&nlen.to_le_bytes());
        new_fmt.extend_from_slice(&nb);
        let pad = (4 - (nb.len() % 4)) % 4;
        new_fmt.resize(new_fmt.len() + pad, 0);

        let first = u32le(&new_dmt, doff as usize + 0x0C);
        new_fmt[foff as usize + 4..foff as usize + 8].copy_from_slice(&first.to_le_bytes());
        new_dmt[doff as usize + 0x0C..doff as usize + 0x10].copy_from_slice(&foff.to_le_bytes());

        files.push(MetaItem { parent: doff, next: END_OF_CHAIN, name: name.to_string(), off: foff });
        placements.push(AddedPlacement { path: path.to_string(), offset: data_pos, size: data.len() as u64 });
        payloads.push((data_pos, data));
        data_pos = align16(data_pos + data.len() as u64);
    }

    if placements.is_empty() {
        return Ok((placements, verify_ivfc(dest)?));
    }

    let dir_buckets = hash_table_entry_count(dirs.len());
    let file_buckets = hash_table_entry_count(files.len());
    let dht2 = build_hash_table(&mut dirs, dir_buckets);
    let fht2 = build_hash_table(&mut files, file_buckets);
    write_next_fields(&mut new_dmt, &dirs, 0x10);
    write_next_fields(&mut new_fmt, &files, 0x18);

    let blocks: [&[u8]; 4] = [&dht2, &new_dmt, &fht2, &new_fmt];
    let tables_start = l3_start + data_off + data_pos;
    let mut abs_offsets = [0u64; 4];
    let mut cur = tables_start;
    for i in 0..4 {
        abs_offsets[i] = cur;
        cur += blocks[i].len() as u64;
    }
    let new_l3_len = cur - l3_start;

    resize_data(dest, new_l3_len)?;
    let mut f = OpenOptions::new().read(true).write(true).open(dest).map_err(|e| e.to_string())?;
    for (off, data) in payloads {
        f.seek(SeekFrom::Start(l3_start + data_off + off)).map_err(|e| e.to_string())?;
        f.write_all(data).map_err(|e| e.to_string())?;
    }
    for i in 0..4 {
        f.seek(SeekFrom::Start(abs_offsets[i])).map_err(|e| e.to_string())?;
        f.write_all(blocks[i]).map_err(|e| e.to_string())?;
    }
    let header_words: [u32; 10] = [
        0x28,
        (abs_offsets[0] - l3_start) as u32,
        blocks[0].len() as u32,
        (abs_offsets[1] - l3_start) as u32,
        blocks[1].len() as u32,
        (abs_offsets[2] - l3_start) as u32,
        blocks[2].len() as u32,
        (abs_offsets[3] - l3_start) as u32,
        blocks[3].len() as u32,
        data_off as u32,
    ];
    let mut hdr_bytes = Vec::with_capacity(40);
    for w in header_words {
        hdr_bytes.extend_from_slice(&w.to_le_bytes());
    }
    f.seek(SeekFrom::Start(l3_start)).map_err(|e| e.to_string())?;
    f.write_all(&hdr_bytes).map_err(|e| e.to_string())?;
    drop(f);

    let _ = rebuild_ivfc(dest)?;
    let check = verify_ivfc(dest)?;
    if !check.ok {
        return Err("rebuilt RomFS failed IVFC verification".into());
    }
    Ok((placements, check))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_table_sizing_matches_romfs_builder() {
        assert_eq!(hash_table_entry_count(1), 3);
        assert_eq!(hash_table_entry_count(10), 11);
        assert_eq!(hash_table_entry_count(19), 19);
        assert_eq!(hash_table_entry_count(20), 23);
        assert_eq!(hash_table_entry_count(204), 211);
    }

    #[test]
    fn path_hash_matches_3dbrew() {
        let nb = encode_utf16le("syscmn.pack");
        assert_eq!(calc_path_hash(&nb, 0), 0xA7EC_3CDE);
    }
}
