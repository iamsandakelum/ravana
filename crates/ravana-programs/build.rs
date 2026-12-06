//! Gives the translator a fingerprint of its own code and the names of
//! every switch it quotes, so a translation kept by one build, or under
//! other switches, is never taken for another's: `RAVANA_PROGRAMS_SOURCE`,
//! FNV-1a 64 run as two lanes over the code of every source file, and
//! `RAVANA_PROGRAMS_SWITCHES`, the `RAVANA_` names the translator's own
//! code quotes, sorted and joined by commas. Files of tests and the test
//! module a source file ends with are left out of both, and of the code
//! the comments and the layout (`src/fingerprint/source.rs`), so a build
//! whose translator changed only in its tests, comments or layout keeps
//! the translations and the pipeline library kept under the fingerprint.
//! Names only tests quote are left out of the switches as the launcher
//! sets `RAVANA_GAME_DIR` for the game, which a test reads, and keying it
//! made the game's translations and those `ravana shaders` keeps two sets,
//! each moving the other aside.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[path = "src/fingerprint/source.rs"]
mod source;

use source::{code_of, is_tests_file, outside_tests};

/// The two lanes' FNV-1a offset bases.
const LANE_BASES: [u64; 2] = [0xCBF2_9CE4_8422_2325, 0x8422_2325_CBF2_9CE4];

/// The FNV-1a prime.
const PRIME: u64 = 0x0100_0000_01B3;

/// What each lane's index is multiplied by before it is mixed into each
/// byte.
const LANE_SALT: u8 = 0x9E;

/// The prefix of a switch's name.
const SWITCH: &str = "RAVANA_";

/// The prefix of the build's own values, which are no switches.
const BUILT: &str = "RAVANA_PROGRAMS_";

/// Hashes every source file under `src` and collects the switches they
/// quote, handing both to the crate.
///
/// # Errors
///
/// Returns a message when a source file cannot be read.
fn main() -> Result<(), String> {
    println!("cargo::rerun-if-changed=src");
    println!("cargo::rerun-if-changed=Cargo.toml");
    let root =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").map_err(|error| error.to_string())?);
    let source = root.join("src");
    let mut files = Vec::new();
    collect(&source, &mut files)?;
    let mut named: Vec<(String, PathBuf)> = files
        .into_iter()
        .map(|file| {
            let relative = file.strip_prefix(&source).unwrap_or(&file);
            (relative.to_string_lossy().replace('\\', "/"), file)
        })
        .collect();
    named.sort();
    let mut lanes = LANE_BASES;
    let mut switches = BTreeSet::new();
    for (name, file) in named.iter().filter(|(name, _)| !is_tests_file(name)) {
        let text = std::fs::read_to_string(file)
            .map_err(|error| format!("reading {}: {error}", file.display()))?;
        let outside = outside_tests(&text);
        let code = code_of(outside);
        let length = u64::try_from(code.len()).unwrap_or(u64::MAX).to_le_bytes();
        for byte in name.bytes().chain(length).chain(code.bytes()) {
            for (lane, hash) in (0_u8..).zip(lanes.iter_mut()) {
                let mixed = byte ^ lane.wrapping_mul(LANE_SALT);
                *hash = (*hash ^ u64::from(mixed)).wrapping_mul(PRIME);
            }
        }
        quoted_switches(outside, &mut switches);
    }
    let [low, high] = lanes;
    println!("cargo::rustc-env=RAVANA_PROGRAMS_SOURCE={low:016x}{high:016x}");
    let list: Vec<&str> = switches.iter().map(String::as_str).collect();
    println!(
        "cargo::rustc-env=RAVANA_PROGRAMS_SWITCHES={}",
        list.join(",")
    );
    Ok(())
}

/// Adds to `found` every name `text` quotes that starts with `RAVANA_` and
/// goes on in capitals, digits and underscores up to the closing quote,
/// but the build's own values.
fn quoted_switches(text: &str, found: &mut BTreeSet<String>) {
    let mut rest = text;
    while let Some(at) = rest.find("\"RAVANA_") {
        let after = &rest[at + 1..];
        let length = after
            .bytes()
            .take_while(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_')
            .count();
        let name = &after[..length];
        if after[length..].starts_with('"') && name.len() > SWITCH.len() && !name.starts_with(BUILT)
        {
            found.insert(name.to_owned());
        }
        rest = &after[length..];
    }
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
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    Ok(())
}
