//! Compiles the replacement programs in `replace/`, each
//! `<short>.<stage>.hlsl` with its entry `main`, for shader model 6.6 with
//! the PC's shader compiler into the build's output folder, and hands the
//! crate the list of them as `replacements.rs`: each program's short hash,
//! stage and container (`src/pipeline/replace.rs`). The compiler is the
//! one `RAVANA_PC_DXC` names, else the newest Windows SDK's; with programs
//! to compile and no compiler, or a program that does not compile, the
//! build stops with the compiler's words.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The stages a replacement can be for, with their profiles.
const STAGES: [(&str, &str); 4] = [
    ("compute", "cs_6_6"),
    ("pixel", "ps_6_6"),
    ("vertex", "vs_6_6"),
    ("mesh", "ms_6_6"),
];

/// Where Windows SDKs install their tools.
const SDK_BINARIES: &str = r"C:\Program Files (x86)\Windows Kits\10\bin";

/// The switch naming the PC shader compiler.
const COMPILER_SWITCH: &str = "RAVANA_PC_DXC";

/// A replacement's source: its short hash, stage, profile and file.
type Source = (String, &'static str, &'static str, PathBuf);

/// Compiles every replacement and writes their list.
///
/// # Errors
///
/// Returns a message when the folders cannot be read or written, a source
/// is misnamed, no compiler is found or a program does not compile.
fn main() -> Result<(), String> {
    println!("cargo::rerun-if-changed=replace");
    println!("cargo::rerun-if-env-changed={COMPILER_SWITCH}");
    let root =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").map_err(|error| error.to_string())?);
    let out = PathBuf::from(std::env::var("OUT_DIR").map_err(|error| error.to_string())?);
    let sources = sources(&root.join("replace"))?;
    let mut list = String::from("&[\n");
    if !sources.is_empty() {
        let compiler = compiler().ok_or_else(|| {
            format!("replacement programs need the PC shader compiler: install the Windows SDK or set {COMPILER_SWITCH}")
        })?;
        for (short, stage, profile, path) in &sources {
            let output = out.join(format!("{short}.{stage}.dxil"));
            compile(&compiler, profile, path, &output)?;
            writeln!(
                list,
                "    (\"{short}\", \"{stage}\", include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{short}.{stage}.dxil\"))),"
            )
            .map_err(|error| error.to_string())?;
        }
    }
    list.push(']');
    std::fs::write(out.join("replacements.rs"), list).map_err(|error| error.to_string())
}

/// The replacements' sources in `folder`, by name; none without the
/// folder.
///
/// # Errors
///
/// Returns a message when the folder cannot be read or an `.hlsl` file in
/// it is not named `<16 lower-case hex digits>.<stage>.hlsl`.
fn sources(folder: &Path) -> Result<Vec<Source>, String> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".hlsl") else {
            continue;
        };
        let named = stem.split_once('.').and_then(|(short, stage)| {
            let hex = short.len() == 16
                && short
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
            let &(stage, profile) = STAGES.iter().find(|&&(named, _)| named == stage)?;
            hex.then(|| (short.to_owned(), stage, profile))
        });
        let (short, stage, profile) = named.ok_or_else(|| {
            format!("replace/{name} is not named <16 lower-case hex digits>.<compute|pixel|vertex|mesh>.hlsl")
        })?;
        found.push((short, stage, profile, path));
    }
    found.sort();
    Ok(found)
}

/// The PC shader compiler: the one `RAVANA_PC_DXC` names, else the newest
/// Windows SDK's.
fn compiler() -> Option<PathBuf> {
    std::env::var_os(COMPILER_SWITCH)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .or_else(|| {
            let mut found: Vec<PathBuf> = std::fs::read_dir(SDK_BINARIES)
                .ok()?
                .filter_map(Result::ok)
                .map(|entry| entry.path().join("x64").join("dxc.exe"))
                .filter(|path| path.exists())
                .collect();
            found.sort();
            found.pop()
        })
}

/// Compiles `source` for `profile` with `compiler` into `output`.
///
/// # Errors
///
/// Returns the compiler's words when it cannot run or refuses the program.
fn compile(compiler: &Path, profile: &str, source: &Path, output: &Path) -> Result<(), String> {
    let ran = Command::new(compiler)
        .args([
            "-T",
            profile,
            "-E",
            "main",
            "-HV",
            "2021",
            "-O3",
            "-Qstrip_debug",
            "-Fo",
        ])
        .arg(output)
        .arg(source)
        .output()
        .map_err(|error| format!("{} cannot run: {error}", compiler.display()))?;
    if ran.status.success() {
        return Ok(());
    }
    Err(format!(
        "{} does not compile:\n{}",
        source.display(),
        String::from_utf8_lossy(&ran.stderr)
    ))
}
