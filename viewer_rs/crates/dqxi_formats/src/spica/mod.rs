//! Rust port of SPICA's H3D (BCH) object model, deserializer and serializer: `H3D.Open` + `H3D.Save` byte for byte
//! (RP3f). `schema` is the C# field table, `de` / `ser` the reflection walkers, `hooks` the per-class custom code.
pub mod schema;
pub mod graph;
pub mod pica;
pub mod sort;
pub mod de;
pub mod ser;
pub mod hooks;
pub mod edit;
pub mod num;
pub mod build;
pub mod text;
pub mod imagesharp;

pub use graph::{Graph, Id};

/// H3D.Open: the graph and its root (the H3D scene)
pub fn open(data: &[u8]) -> Result<(Graph, Id), String> {
    let mut g = Graph::default();
    let root = de::open(data, &mut g)?;
    Ok((g, root))
}

/// H3D.Save
pub fn save(g: &mut Graph, root: Id) -> Result<Vec<u8>, String> { ser::save(g, root) }

/// H3D.Open then H3D.Save (SPICA's round trip, the parity reference)
pub fn roundtrip(data: &[u8]) -> Result<Vec<u8>, String> {
    let (mut g, root) = open(data)?;
    save(&mut g, root)
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    /// the 20-file sample against SPICA's own round trip (`BchBuild roundtrip-hash`), skipped without game data
    #[test]
    fn sample_matches_spica() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../build/rp/h3d/s20.tsv");
        let Ok(text) = std::fs::read_to_string(&p) else { return };
        let mut n = 0;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let cols: Vec<&str> = line.trim_end().split('\t').collect();
            let Ok(data) = std::fs::read(cols[0]) else { return };
            let out = super::roundtrip(&data).unwrap();
            let h: String = Sha256::digest(&out).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!((out.len().to_string(), h), (cols[1].to_string(), cols[2].to_string()), "{}", cols[0]);
            n += 1;
        }
        assert_eq!(n, 20);
    }
}
