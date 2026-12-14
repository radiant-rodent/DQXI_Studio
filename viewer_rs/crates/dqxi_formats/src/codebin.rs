//! The mod's executable: the parts of `tools/game_version.py` (active version, its code), `tools/code_edit.py`
//! (`mod/code/code.bin` + `edits.json`) and `tools/luma_check.py` that the table growth needs.

use crate::json::{loads, Py};
use std::path::{Path, PathBuf};

pub const BASE: u32 = 0x0010_0000;
const ORIGINAL: &str = "original";

fn read_json(path: &Path) -> Option<Py> {
    std::fs::read_to_string(path).ok().and_then(|t| loads(&t).ok())
}

/// `game_version._write_json`: indent 1, UTF-8, trailing newline, written via a temporary file.
pub fn write_json(path: &Path, value: &Py) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    let text = crate::json::dumps_utf8_with_indent(value, 1) + "\n";
    crate::extract::write_text(&tmp, &text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub fn sha(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// `game_version.active()`.
pub fn active(root: &Path) -> String {
    if let Ok(v) = std::env::var("DQXI_GAME_VERSION")
        && !v.is_empty() {
            return v;
        }
    read_json(&root.join("versions").join("active.json"))
        .and_then(|s| s.get("active").and_then(Py::as_str).map(String::from))
        .unwrap_or_else(|| ORIGINAL.into())
}

fn retail_code(root: &Path) -> PathBuf {
    root.join("original").join("exefs").join("code.decompressed.bin")
}

/// `game_version.code_path()`: the active version's decompressed executable.
pub fn version_code_path(root: &Path) -> PathBuf {
    let name = active(root);
    if name == ORIGINAL {
        return retail_code(root);
    }
    let p = root.join("versions").join(&name).join("code").join("code.decompressed.bin");
    if p.is_file() { p } else { retail_code(root) }
}

pub struct ModCode {
    pub code_path: PathBuf,
    pub edits_path: PathBuf,
}

impl ModCode {
    pub fn new(root: &Path) -> ModCode {
        let dir = root.join("mod").join("code");
        ModCode { code_path: dir.join("code.bin"), edits_path: dir.join("edits.json") }
    }

    pub fn edits(&self) -> Py {
        match read_json(&self.edits_path) {
            Some(d @ Py::Dict(_)) => d,
            _ => Py::dict(),
        }
    }

    /// `code_edit.current_code()`.
    pub fn current(&self, root: &Path) -> Result<Vec<u8>, String> {
        let p = if self.code_path.is_file() { self.code_path.clone() } else { version_code_path(root) };
        std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))
    }

    /// `code_edit.check_base()`: mod/code/code.bin must have been made on the active version's executable.
    pub fn check_base(&self, root: &Path) -> Result<(), String> {
        let e = self.edits();
        if self.code_path.is_file()
            && let Some(want) = e.get("base_sha256").and_then(Py::as_str).filter(|s| !s.is_empty()) {
                let base = std::fs::read(version_code_path(root)).map_err(|e| e.to_string())?;
                if want != sha(&base) {
                    let v = e.get("base_version").map(|v| match v {
                        Py::Str(s) => format!("'{s}'"),
                        _ => "None".into(),
                    });
                    return Err(format!(
                        "mod/code/code.bin was edited on version {}, which no longer matches the active version's code (patch re-imported?). Revert or redo the edits.",
                        v.unwrap_or_else(|| "None".into())
                    ));
                }
            }
        Ok(())
    }

    /// `code_edit._save`.
    pub fn save(&self, root: &Path, code: &[u8], mut edits: Py) -> Result<(), String> {
        let base = std::fs::read(version_code_path(root)).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(self.code_path.parent().unwrap()).map_err(|e| e.to_string())?;
        if code == base {
            let _ = std::fs::remove_file(&self.code_path);
            let _ = std::fs::remove_file(&self.edits_path);
            return Ok(());
        }
        std::fs::write(&self.code_path, code).map_err(|e| e.to_string())?;
        edits.set("base_version", active(root)).set("base_sha256", sha(&base));
        write_json(&self.edits_path, &edits)
    }
}

/// `luma_check.check` against the retail code: problems if Luma's LayeredFS patching would overwrite or break
/// anything changed in `code`. Empty = safe.
pub fn luma_check(root: &Path, code: &[u8]) -> Result<Vec<String>, String> {
    let original = std::fs::read(retail_code(root)).map_err(|e| e.to_string())?;
    let exheader = std::fs::read(root.join(ORIGINAL).join("exheader.bin")).map_err(|e| e.to_string())?;
    crate::luma_check::check(code, &original, &exheader)
}
