//! Builds Ghidra's decompiler core. Always optimized: without that a function takes seconds.

fn files(dir: &str, ext: &str) -> Vec<std::path::PathBuf> {
    println!("cargo:rerun-if-changed={dir}");
    let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == ext)).collect();
    v.sort();
    v
}

fn main() {
    println!("cargo:rerun-if-changed=src/bridge.cc");
    cc::Build::new().files(files("ghidra/zlib", "c")).define("NO_GZIP", None).define("NDEBUG", None).opt_level(2).warnings(false).compile("ghidra_zlib");
    let mut b = cc::Build::new();
    b.cpp(true).std("c++14").files(files("ghidra/cpp", "cc")).file("src/bridge.cc").include("ghidra/cpp");
    b.define("NDEBUG", None).define("LOCAL_ZLIB", None).opt_level(2).warnings(false);
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        b.define("_WINDOWS", None).define("_CRT_SECURE_NO_WARNINGS", None).flag_if_supported("/EHsc").flag_if_supported("/w");
    }
    // printers and compilers register themselves: nothing names them, so the linker would leave them out
    b.link_lib_modifier("+whole-archive").compile("ghidra_decompiler");
}
