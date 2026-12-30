//! Development only: `check <code.bin> <functions_merged.jsonl> <folder> all|<address>...`
use std::{path::Path, process::Command, sync::Arc, time::{Duration, Instant}};
use dqxi_decomp::{engine::*, program::*, worker};
fn start() -> Command { let mut c = Command::new(std::env::current_exe().unwrap()); c.arg("--decompiler"); c }
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a[0] == "--decompiler" { std::process::exit(worker::main()) }
    let code = Arc::new(std::fs::read(&a[0]).unwrap());
    let list: Vec<Func> = std::fs::read_to_string(&a[1]).unwrap().lines().map(|l| { let v: serde_json::Value = serde_json::from_str(l).unwrap(); Func { address: u32::from_str_radix(v["address"].as_str().unwrap(), 16).unwrap(), size: v["size"].as_u64().unwrap_or(0) as u32, thumb: v["mode"] == "thumb" } }).collect();
    let t = Instant::now();
    let (f, found) = complete(&code, &list, 0x72403c);
    println!("{} listed, {} with the missing ones ({} new), {:?}", list.len(), f.len(), found.len(), t.elapsed());
    let t = Instant::now(); let c = calls(&code, &f); println!("{} calls, {:?}", c.len(), t.elapsed());
    let t = Instant::now(); let e = Engine::open(Path::new(&a[2]), a[0].clone().into(), code, Arc::new(f), start).unwrap(); println!("open {:?} {:?}", t.elapsed(), e.estimate(None));
    if a[3] == "all" {
        let t = Instant::now(); let n = a.get(4).map_or(at_once(None), |n| n.parse().unwrap()); e.prepare(n);
        while e.all().running() { std::thread::sleep(Duration::from_secs(2)); if t.elapsed().as_secs() % 10 < 2 { println!("{:.0?} {:.0}% left {:?} {:?}", t.elapsed(), e.all().part() * 100.0, e.all().left(), e.prepared()); } }
        println!("{:?} {:?} failed {} error {:?} file {} speed {:?}", t.elapsed(), e.prepared(), e.all().failed.load(std::sync::atomic::Ordering::Relaxed), e.all().error(), e.store().bytes(), e.estimate(None));
        return;
    }
    for x in &a[3..] { let t = Instant::now(); let r = e.wait(u32::from_str_radix(x, 16).unwrap()); println!("== {x} {:?}\n{}", t.elapsed(), r.unwrap_or_else(|e| e.into())); }
}
