//! Development only: `show <repository> <folder with functions.db> <address>...|all`
use std::{path::Path, time::Instant, collections::HashMap};
use dqxi_decomp::{names::*, readable::*, store::Store};
use rayon::prelude::*;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let root = Path::new(&a[0]);
    let t = Instant::now(); let names = Names::load(root); eprintln!("names {:?}", t.elapsed());
    let code = std::fs::read(root.join("original/exefs/code.decompressed.bin")).unwrap();
    let store = Store::open(&Path::new(&a[1]).join("functions.db")).unwrap();
    let keys: HashMap<u32, i64> = store.keys().into_iter().collect();
    let one = |at: u32| { let raw = store.get(at, keys[&at]).unwrap().1; let t = Instant::now(); let s = write(&names, &Source { at, text: &raw, retail: None, code: &code, foreign: false }); (raw, s, t.elapsed()) };
    if a[2] == "all" {
        let t = Instant::now(); let mut l: Vec<(u32, String, String, _)> = keys.par_iter().map(|(at, _)| { let x = one(*at); (*at, x.0, x.1, x.2) }).collect(); l.sort();
        println!("{} in {:?}, slowest {:?}", l.len(), t.elapsed(), l.iter().map(|x| (x.3, x.0)).max());
        std::fs::write(&a[3], l.iter().map(|x| format!("@@{:08x}\n{}", x.0, x.2)).collect::<String>()).unwrap();
        std::fs::write(format!("{}.raw", a[3]), l.iter().map(|x| format!("@@{:08x}\n{}", x.0, x.1)).collect::<String>()).unwrap();
        return;
    }
    for x in &a[2..] { let r = one(u32::from_str_radix(x, 16).unwrap()); println!("{}\n// {:?}", r.1, r.2); }
}
