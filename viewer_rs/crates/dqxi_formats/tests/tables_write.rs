//! Rust twin of tests/test_tables.py on `dqxi_formats::table` (skipped without the extracted game).

use dqxi_formats::bxon_grow::{check_range, py_int0};
use dqxi_formats::table::{Field, Schemas, Table, Val};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn table_names(r: &Path) -> Vec<String> {
    let base = r.join("game_assets/tables/packs");
    let mut out = vec![];
    let mut stack = vec![base.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "json") {
                out.push(p.strip_prefix(&base).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

fn open(s: &Schemas, r: &Path, rel: &str) -> Option<Table> {
    let src = r.join("game_data/packs").join(Path::new(rel).with_extension("bxon"));
    Table::new(s, rel, std::fs::read(src).ok()?).ok()
}

fn ready() -> Option<(PathBuf, Schemas, Vec<String>)> {
    let r = root();
    let s = Schemas::load(&r).ok()?;
    let names = table_names(&r);
    (names.len() > 5000).then_some((r, s, names))
}

#[test]
fn every_table_loads_and_survives_a_write_restore_cycle() {
    let Some((r, s, names)) = ready() else { return };
    let mut checked = 0;
    for rel in &names {
        let src = r.join("game_data/packs").join(Path::new(rel).with_extension("bxon"));
        let Ok(original) = std::fs::read(&src) else { continue };
        let Ok(mut t) = Table::new(&s, rel, original.clone()) else { continue };
        assert_eq!(t.raw, original, "{rel}: a clean load changed the file");
        if !t.is_empty() {
            assert!(t.row_size > 0, "{rel}");
            assert!(t.rows[t.len() - 1] + t.row_size <= t.raw.len(), "{rel}: the last row runs past the end");
            assert_eq!(t.rows[t.len() - 1] + t.row_size - t.rows[0], t.row_size * t.len(), "{rel}: rows not evenly spaced");
            let mut off = 0;
            while off + 3 < t.row_size.min(32) {
                let probe = Field { name: "probe".into(), offset: off, kind: "u32".into(), spec: dqxi_formats::json::Py::dict() };
                let v = t.read(0, &probe).unwrap().as_i64();
                t.write(0, &probe, &Val::Int(v ^ 1)).unwrap();
                t.write(0, &probe, &Val::Int(v)).unwrap();
                off += 4;
            }
            assert_eq!(t.raw, original, "{rel}: a write/restore cycle changed the file");
        }
        checked += 1;
    }
    assert!(checked > 5000, "only {checked} tables had a source BXON");
}

// The named-field rewrite, the declared ranges and the Japanese spot values (tests/test_tables.py) are checked
// against Python by tools/parity_table_values.py: on this project the Python tests fail the same way (English
// game version active; encount_table fields overlap in its 10-byte rows; one npc_list range too strict).

#[test]
fn a_modified_value_reparses_and_bad_values_are_rejected() {
    let Some((r, s, _)) = ready() else { return };
    let mut t = open(&s, &r, "syscmn/item.json").unwrap();
    let original = t.raw.clone();
    assert_eq!(t.value(0, "buy_price").unwrap(), Val::Int(8));
    assert_eq!(t.value(0, "sell_price").unwrap(), Val::Int(4));
    let f = t.field("buy_price").unwrap().clone();
    let v = Val::Int(py_int0("5").unwrap());
    assert!(check_range(&f, &v).is_none());
    t.write(0, &f, &v).unwrap();
    assert_eq!(t.raw.len(), original.len());
    let saved = Table::new(&s, "syscmn/item.json", t.raw.clone()).unwrap();
    assert_eq!(saved.value(0, "buy_price").unwrap(), Val::Int(5));
    assert_eq!(saved.value(0, "sell_price").unwrap(), Val::Int(4));
    let changed: Vec<usize> = original.iter().zip(&saved.raw).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i).collect();
    assert_eq!(changed, vec![saved.rows[0] + f.offset]);
    assert!(check_range(&f, &Val::Int(999_999_999)).is_some());
    assert!(py_int0("not a number").is_none());
}
