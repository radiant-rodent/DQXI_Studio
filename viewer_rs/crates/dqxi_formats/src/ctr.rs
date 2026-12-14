//! Decrypted 3DS containers: CCI/NCSD -> NCCH -> ExeFS / RomFS (IVFC level 3 filesystem).
//!
//! Port of the translation toolkit's `dq11tool/ctr/formats.py` (read side). Reads are positional
//! (`read_at`), so one [`Image`] can be shared by many threads without a lock.

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;

pub const MEDIA_UNIT: u64 = 0x200;

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// Positional read of exactly `buf.len()` bytes at `offset`.
pub fn read_exact_at(f: &File, buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    let mut done = 0;
    while done < buf.len() {
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(f, &mut buf[done..], offset)?;
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::read_at(f, &mut buf[done..], offset)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("EOF at {offset:#x}")));
        }
        done += n;
        offset += n as u64;
    }
    Ok(())
}

/// A read-only region of a file.
#[derive(Clone)]
pub struct Window {
    pub file: Arc<File>,
    pub offset: u64,
    pub size: u64,
}

impl Window {
    pub fn read(&self, off: u64, size: u64) -> io::Result<Vec<u8>> {
        if off + size > self.size {
            return Err(bad(format!("read out of window: {off:#x}+{size:#x} > {:#x}", self.size)));
        }
        let mut buf = vec![0u8; size as usize];
        read_exact_at(&self.file, &mut buf, self.offset + off)?;
        Ok(buf)
    }

    pub fn sub(&self, off: u64, size: u64) -> Window {
        Window { file: self.file.clone(), offset: self.offset + off, size }
    }
}

#[derive(Clone, Debug)]
pub struct NcsdPartition {
    pub index: usize,
    pub offset: u64,
    pub size: u64,
    pub fs_type: u8,
    pub crypt_type: u8,
    pub partition_id: u64,
}

#[derive(Clone, Debug)]
pub struct Ncsd {
    /// first 0x4000 bytes: NCSD header + card info + padding
    pub header: Vec<u8>,
    pub image_size: u64,
    pub media_id: u64,
    pub partitions: Vec<NcsdPartition>,
}

impl Ncsd {
    pub fn parse(file: &File) -> io::Result<Ncsd> {
        let mut header = vec![0u8; 0x4000];
        read_exact_at(file, &mut header, 0)?;
        if &header[0x100..0x104] != b"NCSD" {
            return Err(bad("not an NCSD (.3ds/.cci) image"));
        }
        let mut partitions = Vec::new();
        for i in 0..8 {
            let off = u32le(&header, 0x120 + i * 8) as u64;
            let size = u32le(&header, 0x124 + i * 8) as u64;
            if size == 0 {
                continue;
            }
            partitions.push(NcsdPartition {
                index: i,
                offset: off * MEDIA_UNIT,
                size: size * MEDIA_UNIT,
                fs_type: header[0x110 + i],
                crypt_type: header[0x118 + i],
                partition_id: u64le(&header, 0x190 + i * 8),
            });
        }
        Ok(Ncsd {
            image_size: u32le(&header, 0x104) as u64 * MEDIA_UNIT,
            media_id: u64le(&header, 0x108),
            header,
            partitions,
        })
    }

    pub fn partition(&self, index: usize) -> Option<&NcsdPartition> {
        self.partitions.iter().find(|p| p.index == index)
    }
}

#[derive(Clone)]
pub struct Ncch {
    pub win: Window,
    pub header: Vec<u8>,
    pub content_size: u64,
    pub partition_id: u64,
    pub program_id: u64,
    pub product_code: String,
    pub exheader_size: u32,
    pub flags: [u8; 8],
    pub plain_offset: u64,
    pub plain_size: u64,
    pub logo_offset: u64,
    pub logo_size: u64,
    pub exefs_offset: u64,
    pub exefs_size: u64,
    pub exefs_hash_size: u64,
    pub romfs_offset: u64,
    pub romfs_size: u64,
    pub romfs_hash_size: u64,
}

impl Ncch {
    pub fn parse(win: Window) -> io::Result<Ncch> {
        let h = win.read(0, 0x200)?;
        if &h[0x100..0x104] != b"NCCH" {
            return Err(bad("not an NCCH partition"));
        }
        let mu = |o: usize| u32le(&h, o) as u64 * MEDIA_UNIT;
        let code = &h[0x150..0x160];
        let end = code.iter().rposition(|&b| b != 0).map_or(0, |p| p + 1);
        Ok(Ncch {
            content_size: mu(0x104),
            partition_id: u64le(&h, 0x108),
            program_id: u64le(&h, 0x118),
            product_code: String::from_utf8_lossy(&code[..end]).into_owned(),
            exheader_size: u32le(&h, 0x180),
            flags: h[0x188..0x190].try_into().unwrap(),
            plain_offset: mu(0x190),
            plain_size: mu(0x194),
            logo_offset: mu(0x198),
            logo_size: mu(0x19C),
            exefs_offset: mu(0x1A0),
            exefs_size: mu(0x1A4),
            exefs_hash_size: mu(0x1A8),
            romfs_offset: mu(0x1B0),
            romfs_size: mu(0x1B4),
            romfs_hash_size: mu(0x1B8),
            header: h,
            win,
        })
    }

    pub fn is_decrypted(&self) -> bool {
        self.flags[7] & 0x04 != 0
    }

    pub fn exheader(&self) -> io::Result<Vec<u8>> {
        self.win.read(0x200, if self.exheader_size != 0 { 0x800 } else { 0 })
    }

    pub fn exefs(&self) -> io::Result<Option<ExeFs>> {
        if self.exefs_size == 0 {
            return Ok(None);
        }
        ExeFs::parse(self.win.sub(self.exefs_offset, self.exefs_size)).map(Some)
    }

    pub fn romfs(&self) -> io::Result<Option<RomFs>> {
        if self.romfs_size == 0 {
            return Ok(None);
        }
        RomFs::parse(self.win.sub(self.romfs_offset, self.romfs_size)).map(Some)
    }
}

#[derive(Clone, Debug)]
pub struct ExeFsEntry {
    pub name: String,
    /// relative to the end of the 0x200 header
    pub offset: u64,
    pub size: u64,
}

pub struct ExeFs {
    pub win: Window,
    pub entries: Vec<ExeFsEntry>,
}

impl ExeFs {
    pub fn parse(win: Window) -> io::Result<ExeFs> {
        let h = win.read(0, 0x200)?;
        let mut entries = Vec::new();
        for i in 0..10 {
            let raw = &h[i * 16..i * 16 + 8];
            let end = raw.iter().rposition(|&b| b != 0).map_or(0, |p| p + 1);
            let name = String::from_utf8_lossy(&raw[..end]).into_owned();
            if !name.is_empty() {
                entries.push(ExeFsEntry {
                    name,
                    offset: u32le(&h, i * 16 + 8) as u64,
                    size: u32le(&h, i * 16 + 12) as u64,
                });
            }
        }
        Ok(ExeFs { win, entries })
    }

    pub fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let e = self.entries.iter().find(|e| e.name == name).ok_or_else(|| bad(format!("no ExeFS entry {name}")))?;
        self.win.read(0x200 + e.offset, e.size)
    }
}

#[derive(Clone, Debug)]
pub struct IvfcLevel {
    pub logical_offset: u64,
    pub size: u64,
    pub block_log2: u32,
}

#[derive(Clone, Debug)]
pub struct RomFsFile {
    /// "/a/b/c.bin"
    pub path: String,
    /// relative to the level-3 file data region
    pub offset: u64,
    pub size: u64,
    /// offset of this file's entry within level 3 (for rebuilding)
    pub meta_off: u64,
}

pub struct RomFs {
    pub win: Window,
    pub master_hash_size: u64,
    pub levels: Vec<IvfcLevel>,
    pub level3_offset: u64,
    pub data_offset: u64,
    /// in on-disk metadata order (depth-first: a directory's files, then its subdirectories)
    pub files: Vec<RomFsFile>,
    pub ivfc_header: Vec<u8>,
}

fn align(x: u64, a: u64) -> u64 {
    x.div_ceil(a) * a
}

fn utf16_name(buf: &[u8], off: usize) -> io::Result<String> {
    let len = u32le(buf, off) as usize;
    let units: Vec<u16> = buf[off + 4..off + 4 + len].chunks_exact(2).map(|c| u16le(c, 0)).collect();
    String::from_utf16(&units).map_err(|_| bad("bad UTF-16 name in RomFS"))
}

impl RomFs {
    pub fn parse(win: Window) -> io::Result<RomFs> {
        let h = win.read(0, 0x60)?;
        if &h[..4] != b"IVFC" || u32le(&h, 4) != 0x10000 {
            return Err(bad("bad IVFC header"));
        }
        let mhs = u32le(&h, 8) as u64;
        let levels: Vec<IvfcLevel> = (0..3)
            .map(|i| {
                let o = 0x0C + i * 0x18;
                IvfcLevel { logical_offset: u64le(&h, o), size: u64le(&h, o + 8), block_log2: u32le(&h, o + 16) }
            })
            .collect();
        let l3_off = align(0x60 + mhs, 1u64 << levels[2].block_log2);
        let l3 = win.sub(l3_off, levels[2].size);
        let lh = l3.read(0, 0x28)?;
        let f = |i: usize| u32le(&lh, i * 4) as u64;
        let (dmt_off, dmt_size, fmt_off, fmt_size, data_off) = (f(3), f(4), f(7), f(8), f(9));
        let dmt = l3.read(dmt_off, dmt_size)?;
        let fmt = l3.read(fmt_off, fmt_size)?;
        let mut files = Vec::new();

        fn join(path: &str, name: &str) -> String {
            format!("{}/{}", path.trim_end_matches('/'), name)
        }
        // explicit stack in the same visiting order as the recursive Python walk
        fn walk(dmt: &[u8], fmt: &[u8], fmt_off: u64, off: usize, path: &str, files: &mut Vec<RomFsFile>) -> io::Result<()> {
            let child = u32le(dmt, off + 8);
            let mut f_off = u32le(dmt, off + 12);
            while f_off != 0xFFFF_FFFF {
                let fo = f_off as usize;
                let next = u32le(fmt, fo + 4);
                let doff = u64le(fmt, fo + 8);
                let dsize = u64le(fmt, fo + 16);
                let name = utf16_name(fmt, fo + 0x1C)?;
                files.push(RomFsFile { path: join(path, &name), offset: doff, size: dsize, meta_off: fmt_off + f_off as u64 });
                f_off = next;
            }
            let mut c_off = child;
            while c_off != 0xFFFF_FFFF {
                let co = c_off as usize;
                let name = utf16_name(dmt, co + 0x14)?;
                walk(dmt, fmt, fmt_off, co, &join(path, &name), files)?;
                c_off = u32le(dmt, co + 4);
            }
            Ok(())
        }
        walk(&dmt, &fmt, fmt_off, 0, "/", &mut files)?;
        Ok(RomFs { win, master_hash_size: mhs, levels, level3_offset: l3_off, data_offset: data_off, files, ivfc_header: h })
    }

    pub fn read_file(&self, rf: &RomFsFile) -> io::Result<Vec<u8>> {
        self.win.read(self.level3_offset + self.data_offset + rf.offset, rf.size)
    }

    /// Absolute offset of the file data in the image file.
    pub fn file_abs_offset(&self, rf: &RomFsFile) -> u64 {
        self.win.offset + self.level3_offset + self.data_offset + rf.offset
    }
}

/// An opened `.3ds`/`.cci`: the NCSD and its game partition (0).
pub struct Image {
    pub file: Arc<File>,
    pub ncsd: Ncsd,
    pub ncch: Ncch,
}

impl Image {
    pub fn open(path: &Path) -> io::Result<Image> {
        let file = Arc::new(File::open(path)?);
        let ncsd = Ncsd::parse(&file)?;
        let p0 = ncsd.partition(0).ok_or_else(|| bad("no game partition"))?.clone();
        let ncch = Ncch::parse(Window { file: file.clone(), offset: p0.offset, size: p0.size })?;
        Ok(Image { file, ncsd, ncch })
    }
}
