//! Exe icon and version details; with the `standalone` feature also the repository's data files,
//! packed into the exe so it runs without a clone (src/workspace.rs unpacks them).

use std::io::Write;
use std::path::{Path, PathBuf};

#[path = "src/icon.rs"]
mod icon;

/// What the editor reads from the repository at run time. Only files the public repository holds.
const DATA: &[&str] = &[
    "tools/table_schemas.json",
    "tools/monster_names.json",
    "tools/assets/custom_room",
    "symbols.json",
    "decomp/ghidra/functions_merged.jsonl",
    // names of the readable C
    "orchestration/types/merged/fields.json",
    "orchestration/types/merged/functions.json",
    "orchestration/types/merged/globals.json",
    "orchestration/types/merged/c_locals.json",
    "orchestration/naming/out",
    "include",
    "src",
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    if std::env::var("CARGO_FEATURE_STANDALONE").is_ok() {
        pack(&out);
    }
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        let ico = out.join("app.ico");
        std::fs::write(&ico, ico_file(&[16, 24, 32, 48, 64, 256])).unwrap();
        let mut res = winresource::WindowsResource::new();
        res.set_icon(&ico.to_string_lossy())
            .set("ProductName", "DQXI Studio")
            .set("FileDescription", "DQXI Studio, an editor for Dragon Quest XI (3DS)")
            .set("CompanyName", "radiant-rodent")
            .set("OriginalFilename", "DQXI-Studio.exe")
            .set("InternalName", "DQXI-Studio")
            .set("LegalCopyright", "radiant-rodent. Fan project, not affiliated with Square Enix.");
        res.compile().expect("the exe's icon and version details");
    }
}

fn collect(root: &Path, rel: &str, out: &mut Vec<String>) {
    let p = root.join(rel);
    println!("cargo:rerun-if-changed={}", p.display());
    if p.is_dir() {
        let mut names: Vec<_> = std::fs::read_dir(&p).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for n in names {
            // of the naming notes the editor only reads the native functions' ones
            if rel == "orchestration/naming/out" && !(n.to_lowercase().starts_with("n_") && n.ends_with(".json")) {
                continue;
            }
            collect(root, &format!("{rel}/{n}"), out);
        }
    } else {
        assert!(p.is_file(), "{} is missing: the standalone exe needs it", p.display());
        out.push(rel.to_string());
    }
}

fn pack(out: &Path) {
    use sha2::Digest;
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).parent().unwrap().to_path_buf();
    let mut files = Vec::new();
    for d in DATA {
        let before = files.len();
        collect(&root, d, &mut files);
        assert!(files.len() > before, "{d} holds no data files");
    }
    let mut hash = sha2::Sha256::new();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    for f in &files {
        let data = std::fs::read(root.join(f)).unwrap();
        let mut entry = (f.len() as u32).to_le_bytes().to_vec();
        entry.extend_from_slice(f.as_bytes());
        entry.extend_from_slice(&(data.len() as u32).to_le_bytes());
        for part in [&entry[..], &data[..]] {
            hash.update(part);
            z.write_all(part).unwrap();
        }
    }
    let packed = z.finish().unwrap();
    println!("cargo:warning=packed {} data files, {} KB", files.len(), packed.len() >> 10);
    std::fs::write(out.join("data.bin"), packed).unwrap();
    let id: String = hash.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
    println!("cargo:rustc-env=DQXI_DATA_ID={id}");
}

fn ico_file(sizes: &[usize]) -> Vec<u8> {
    let (mut dir, mut body) = (vec![0, 0, 1, 0, sizes.len() as u8, 0], Vec::new());
    for &s in sizes {
        let mut img = Vec::new();
        let mut e = png::Encoder::new(&mut img, s as u32, s as u32);
        e.set_color(png::ColorType::Rgba);
        e.write_header().unwrap().write_image_data(&icon::rgba(s)).unwrap();
        dir.extend_from_slice(&[s as u8, s as u8, 0, 0, 1, 0, 32, 0]); // 256 is written as 0
        dir.extend_from_slice(&(img.len() as u32).to_le_bytes());
        dir.extend_from_slice(&((6 + 16 * sizes.len() + body.len()) as u32).to_le_bytes());
        body.extend_from_slice(&img);
    }
    dir.extend_from_slice(&body);
    dir
}
