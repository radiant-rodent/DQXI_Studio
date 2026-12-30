//! Development only. The names of local variables belong to the text of the decompiler they were written for. This
//! finds the same variables in the text of the decompiler in this crate, and writes the file Studio uses:
//! `names <repository> <folder with functions.db>`
use std::{path::Path, sync::Mutex, collections::BTreeMap};
use dqxi_decomp::{align, names::{self, address, text_hash}, store::Store};
use rayon::prelude::*;
use serde_json::{Value, json};
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let root = Path::new(&a[0]);
    let store = Store::open(&Path::new(&a[1]).join("functions.db")).unwrap();
    let keys: Vec<(u32, i64)> = store.keys().into_iter().collect();
    let locals: Value = serde_json::from_slice(&std::fs::read(root.join("orchestration/types/merged/locals.json")).unwrap()).unwrap();
    let mut by: BTreeMap<u32, &Value> = BTreeMap::new();
    for f in locals["functions"].as_object().unwrap().values() { by.insert(address(&f["address"]).unwrap(), f); }
    let list = std::fs::read_to_string(root.join("decomp/ghidra/functions_merged.jsonl")).unwrap();
    let files: BTreeMap<u32, String> = list.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).filter_map(|v| Some((address(&v["address"])?, v["file"].as_str()?.to_string()))).collect();
    let out = Mutex::new((BTreeMap::new(), [0usize; 4]));
    keys.par_iter().for_each(|(at, key)| {
        let (Some(l), Some(file)) = (by.get(at), files.get(at)) else { return };
        let Ok(old) = std::fs::read_to_string(root.join("decomp/ghidra").join(file)) else { return };
        let Some((_, new)) = store.get(*at, *key) else { return };
        let same = align::same(&old, &new);
        let known = align::variables(&old);
        let mut got = serde_json::Map::new();
        let mut want = 0;
        for (k, v) in l["locals"].as_object().unwrap() {
            if !known.contains(k) { continue }
            want += 1;
            if let Some((n, _)) = same.iter().find(|(_, o)| *o == k) { got.insert(n.clone(), v.clone()); }
        }
        for (k, v) in l["params"].as_object().unwrap() {
            if let Some(n) = k.strip_prefix("arg") { got.insert(format!("param_{n}"), v.clone()); }
        }
        let mut o = out.lock().unwrap();
        o.1[0] += 1; o.1[1] += want; o.1[2] += got.keys().filter(|k| !k.starts_with("param_")).count(); o.1[3] += got.iter().filter(|(k, v)| l["locals"].get(k.as_str()) == Some(v)).count();
        if !got.is_empty() { o.0.insert(format!("0x{at:08X}"), json!({"text": format!("{:x}", text_hash(&new)), "names": got})); }
    });
    let (all, n) = out.into_inner().unwrap();
    println!("{} functions, {} names, {} found again ({} under the same variable name)", n[0], n[1], n[2], n[3]);
    // one function in a line: changes stay small in git
    let lines: Vec<String> = all.iter().map(|(k, v)| format!("{}:{v}", json!(k))).collect();
    std::fs::write(root.join(names::LOCALS), format!("{{\"functions\":{{\n{}\n}}}}\n", lines.join(",\n"))).unwrap();
}
