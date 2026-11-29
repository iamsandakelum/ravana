//! Gives the translator a fingerprint of its own sources, so translations
//! saved by one build are never taken for another's.

use std::path::{Path, PathBuf};

/// The FNV-1a offset basis.
const BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// The FNV-1a prime.
const PRIME: u64 = 0x0100_0000_01b3;

/// Hashes every source file and hands the result to the crate as
/// `RAVANA_TRANSLATOR_FINGERPRINT`.
///
/// # Errors
///
/// Returns a message when a source file cannot be read.
fn main() -> Result<(), String> {
    println!("cargo::rerun-if-changed=src");
    let root =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").map_err(|error| error.to_string())?);
    let mut files = Vec::new();
    collect(&root.join("src"), &mut files)?;
    files.sort();
    let mut hash = BASIS;
    for file in &files {
        let relative = file.strip_prefix(&root).unwrap_or(file);
        let name = relative.to_string_lossy().replace('\\', "/");
        let text =
            std::fs::read(file).map_err(|error| format!("reading {}: {error}", file.display()))?;
        for byte in name
            .bytes()
            .chain([0])
            .chain(text.iter().copied().filter(|&byte| byte != b'\r'))
        {
            hash = (hash ^ u64::from(byte)).wrapping_mul(PRIME);
        }
    }
    println!("cargo::rustc-env=RAVANA_TRANSLATOR_FINGERPRINT={hash:016x}");
    Ok(())
}

/// Every file under `dir`, appended to `files`.
///
/// # Errors
///
/// Returns a message when a directory cannot be listed.
fn collect(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|error| format!("listing {}: {error}", dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.is_dir() {
            collect(&path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}
