//! What was decompiled once, in one file: texts by address and `program::key`, so that every project and every
//! version of the game can use it, and changed code never shows an old text.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{Connection, params};

pub struct Store {
    path: PathBuf,
    db: Mutex<Connection>,
}

pub struct Entry {
    pub address: u32,
    pub key: i64,
    pub ms: u32,
    pub text: String,
}

fn bad(e: impl std::fmt::Display) -> String {
    format!("the file with the readable code: {e}")
}

fn unpack(z: &[u8]) -> Option<String> {
    let mut s = String::new();
    flate2::read::DeflateDecoder::new(z).read_to_string(&mut s).ok()?;
    Some(s)
}

impl Store {
    pub fn open(path: &Path) -> Result<Store, String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(bad)?;
        }
        let make = || -> rusqlite::Result<Connection> {
            let db = Connection::open(path)?;
            db.busy_timeout(std::time::Duration::from_secs(10))?;
            // a cache: a power cut may cost the last texts, not more
            db.execute_batch("PRAGMA journal_mode=TRUNCATE; PRAGMA synchronous=NORMAL; CREATE TABLE IF NOT EXISTS c(address INTEGER, key INTEGER, ms INTEGER, text BLOB, PRIMARY KEY(address, key)) WITHOUT ROWID;")?;
            db.query_row("SELECT count(*) FROM (SELECT 1 FROM c LIMIT 1)", [], |_| Ok(()))?;
            Ok(db)
        };
        let db = match make() {
            Ok(db) => db,
            // everything in it can be made again
            Err(rusqlite::Error::SqliteFailure(e, _)) if matches!(e.code, rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt) => {
                std::fs::remove_file(path).map_err(bad)?;
                make().map_err(bad)?
            }
            Err(e) => return Err(bad(e)),
        };
        Ok(Store { path: path.to_path_buf(), db: Mutex::new(db) })
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Time and text.
    pub fn get(&self, address: u32, key: i64) -> Option<(u32, String)> {
        let row = self.db().query_row("SELECT ms, text FROM c WHERE address=?1 AND key=?2", params![address, key], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, Vec<u8>>(1)?))).ok()?;
        Some((row.0, unpack(&row.1)?))
    }

    pub fn put(&self, all: &[Entry]) -> Result<(), String> {
        let packed: Vec<Vec<u8>> = all
            .iter()
            .map(|e| {
                let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                z.write_all(e.text.as_bytes()).and_then(|()| z.finish()).map_err(bad)
            })
            .collect::<Result<_, _>>()?;
        let mut db = self.db();
        let t = db.transaction().map_err(bad)?;
        for (e, z) in all.iter().zip(packed) {
            t.execute("INSERT OR REPLACE INTO c VALUES(?1, ?2, ?3, ?4)", params![e.address, e.key, e.ms, z]).map_err(bad)?;
        }
        t.commit().map_err(bad)
    }

    /// Which texts there are.
    pub fn keys(&self) -> HashSet<(u32, i64)> {
        let db = self.db();
        let Ok(mut q) = db.prepare("SELECT address, key FROM c") else { return HashSet::new() };
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// Number of texts and the milliseconds they took together, and the sum of the sizes `size` gives for them.
    pub fn speed(&self, size: impl Fn(u32) -> u32) -> (usize, u64, u64) {
        let db = self.db();
        let Ok(mut q) = db.prepare("SELECT address, ms FROM c") else { return (0, 0, 0) };
        let rows = q.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)));
        rows.map(|rows| rows.flatten().fold((0, 0, 0), |s, (a, ms)| (s.0 + 1, s.1 + ms as u64, s.2 + size(a) as u64))).unwrap_or_default()
    }

    pub fn bytes(&self) -> u64 {
        std::fs::metadata(&self.path).map_or(0, |m| m.len())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn clear(&self) -> Result<(), String> {
        self.db().execute_batch("DELETE FROM c; VACUUM;").map_err(bad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_texts_by_key_and_survives_damage() {
        let dir = std::env::temp_dir().join(format!("dqxi_store_{}", std::process::id()));
        let path = dir.join("c.db");
        {
            let s = Store::open(&path).unwrap();
            let e = |key, text: &str| Entry { address: 0x100000, key, ms: 3, text: text.into() };
            s.put(&[e(1, "one"), e(-2, "two")]).unwrap();
            assert_eq!(s.get(0x100000, -2), Some((3, "two".into())));
            assert_eq!(s.get(0x100000, 5), None);
            assert_eq!((s.keys().len(), s.speed(|_| 10)), (2, (2, 6, 20)));
            s.clear().unwrap();
            assert!(s.keys().is_empty());
        }
        std::fs::write(&path, vec![7u8; 9000]).unwrap();
        assert!(Store::open(&path).unwrap().keys().is_empty(), "a damaged file is made anew");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
