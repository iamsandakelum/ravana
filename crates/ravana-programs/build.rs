//! Gives the translator a fingerprint of its own code and the names of
//! every switch it quotes, so a translation kept by one build, or under
//! other switches, is never taken for another's: `RAVANA_PROGRAMS_SOURCE`,
//! FNV-1a 64 run as two lanes over the code of every source file, and
//! `RAVANA_PROGRAMS_SWITCHES`, the `RAVANA_` names the translator's own
//! code quotes, sorted and joined by commas. Files of tests, modules a
//! `#[cfg(test)]` line declares with files of their own (the card and
//! exactness harnesses among them) and the test module a source file ends
//! with are left out of both, and of the code the comments and the layout
//! (`src/fingerprint/source.rs`), so a build whose translator changed only
//! in its tests, their harnesses, comments or layout keeps the
//! translations and the pipeline library kept under the fingerprint.
//! Names only tests quote are left out of the switches as the launcher
//! sets `RAVANA_GAME_DIR` for the game, which a test reads, and keying it
//! made the game's translations and those `ravana shaders` keeps two sets,
//! each moving the other aside.
//!
//! It also compiles the replacement programs in `replace/`, each
//! `<short>.<stage>.hlsl` with its entry `main` marked with its stage
//! (`[shader("compute")]`) and a line naming the interface of the
//! translation it was written against, for shader model 6.6 with the PC's
//! shader compiler into the build's output folder: as a library, linked
//! with a helper library exporting `fused`, the console's fused
//! multiply-add, which a replacement declares and calls for each of the
//! console's, so the `precise` its other arithmetic takes, as a
//! translation's does, never reaches them. It hands the crate the list of
//! them as `replacements.rs`: each program's
//! short hash, stage, interface and container (`src/replace.rs`). A line
//! `// variant: <define>` of a replacement names a variant of it: the
//! program compiled again with that define, a name of capitals, digits and
//! underscores, listed with it in `variants.rs`. The
//! compiler is the one `RAVANA_PC_DXC` names, else the newest Windows
//! SDK's; with programs to compile and no compiler, a program that does
//! not compile or one naming no interface or a define of other characters,
//! the build stops with the compiler's words or the file's name. The
//! replacements stay out of the fingerprint: a translation is the same
//! with or without them.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "src/fingerprint/source.rs"]
mod source;

use source::{TestModules, code_of, outside_tests};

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

/// What begins the line of a replacement's source naming the interface of
/// the translation it was written against.
const INTERFACE: &str = "// interface: ";

/// What begins a line of a replacement's source naming the define of a
/// variant of it.
const VARIANT: &str = "// variant: ";

/// The profile replacements and their helper are first compiled for, to be
/// linked.
const LIBRARY: &str = "lib_6_6";

/// The helper every replacement is linked with: the console's fused
/// multiply-add as a function compiled apart, which a replacement declares
/// and calls, so `precise` in a replacement, which marks every operation
/// its values come from, never reaches these mads and the card treats them
/// as it treats a translation's.
const FUSED: &str = "export float fused(float a, float b, float c) { return mad(a, b, c); }\n";

/// A replacement's source: its short hash, stage, profile and file.
type Source = (String, &'static str, &'static str, PathBuf);

/// Hashes every source file under `src` and collects the switches they
/// quote, handing both to the crate, and compiles the replacements.
///
/// # Errors
///
/// Returns a message when a source file cannot be read, or a replacement
/// cannot be compiled.
fn main() -> Result<(), String> {
    println!("cargo::rerun-if-changed=src");
    println!("cargo::rerun-if-changed=replace");
    println!("cargo::rerun-if-changed=Cargo.toml");
    println!("cargo::rerun-if-env-changed={COMPILER_SWITCH}");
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
    let mut sources = Vec::with_capacity(named.len());
    for (name, file) in named {
        let text = std::fs::read_to_string(&file)
            .map_err(|error| format!("reading {}: {error}", file.display()))?;
        sources.push((name, text));
    }
    let tests = TestModules::of(
        sources
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_str())),
    );
    let mut lanes = LANE_BASES;
    let mut switches = BTreeSet::new();
    for (name, text) in sources.iter().filter(|(name, _)| !tests.holds(name)) {
        let outside = outside_tests(text);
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
    let out = PathBuf::from(std::env::var("OUT_DIR").map_err(|error| error.to_string())?);
    replacements(&root.join("replace"), &out)
}

/// Compiles every replacement in `folder` into `out`, and each variant its
/// source names, and writes their lists there as `replacements.rs` and
/// `variants.rs`: empty lists without a folder.
///
/// # Errors
///
/// Returns a message when the folders cannot be read or written, a source
/// is misnamed, names no interface or a variant's define of other
/// characters, no compiler is found or a program does not compile.
fn replacements(folder: &Path, out: &Path) -> Result<(), String> {
    let sources = sources(folder)?;
    let mut list = String::from("&[\n");
    let mut variants = String::from("&[\n");
    if !sources.is_empty() {
        let compiler = compiler().ok_or_else(|| {
            format!("replacement programs need the PC shader compiler: install the Windows SDK or set {COMPILER_SWITCH}")
        })?;
        let helper = out.join("fused.hlsl");
        std::fs::write(&helper, FUSED).map_err(|error| error.to_string())?;
        let fused = out.join("fused.dxil");
        run(
            &compiler,
            &["-T", LIBRARY, "-O3", "-Qstrip_debug"],
            &fused,
            &helper,
        )?;
        for (short, stage, profile, path) in &sources {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("reading {}: {error}", path.display()))?;
            let interface = text
                .lines()
                .find_map(|line| line.strip_prefix(INTERFACE))
                .map(str::trim)
                .ok_or_else(|| {
                    format!(
                        "{} names no interface: a line `{INTERFACE}<what its translation declares>`",
                        path.display()
                    )
                })?;
            if !text.contains(&format!("[shader(\"{stage}\")]")) {
                return Err(format!(
                    "{} gives its entry no [shader(\"{stage}\")]",
                    path.display()
                ));
            }
            let replacement = Replacement {
                compiler: &compiler,
                fused: &fused,
                path,
                profile,
                out,
            };
            let name = format!("{short}.{stage}");
            replacement.compile(&name, None)?;
            writeln!(
                list,
                "    (\"{short}\", \"{stage}\", {interface:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{name}.dxil\"))),"
            )
            .map_err(|error| error.to_string())?;
            for define in defines(&text, path)? {
                let named = format!("{name}.{define}");
                replacement.compile(&named, Some(define))?;
                writeln!(
                    variants,
                    "    (\"{define}\", (\"{short}\", \"{stage}\", {interface:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{named}.dxil\")))),"
                )
                .map_err(|error| error.to_string())?;
            }
        }
    }
    list.push(']');
    variants.push(']');
    std::fs::write(out.join("replacements.rs"), list).map_err(|error| error.to_string())?;
    std::fs::write(out.join("variants.rs"), variants).map_err(|error| error.to_string())
}

/// A replacement's source and what it is compiled with: the compiler, the
/// helper library it is linked with, its profile and the build's output
/// folder.
struct Replacement<'a> {
    /// The PC shader compiler.
    compiler: &'a Path,
    /// The helper library exporting `fused`.
    fused: &'a Path,
    /// The source.
    path: &'a Path,
    /// The profile it is linked for.
    profile: &'a str,
    /// The build's output folder.
    out: &'a Path,
}

impl Replacement<'_> {
    /// Compiles the source, with `define` defined where given, as a
    /// library, `<name>.library.dxil`, then links it with the helper into
    /// `<name>.dxil`, both in the output folder.
    ///
    /// # Errors
    ///
    /// Returns the compiler's words when it cannot run or refuses the
    /// program.
    fn compile(&self, name: &str, define: Option<&str>) -> Result<(), String> {
        let library = self.out.join(format!("{name}.library.dxil"));
        let mut options = vec!["-T", LIBRARY, "-HV", "2021", "-O3", "-Qstrip_debug"];
        if let Some(define) = define {
            options.extend(["-D", define]);
        }
        run(self.compiler, &options, &library, self.path)?;
        let output = self.out.join(format!("{name}.dxil"));
        let inputs = format!("{};{}", self.fused.display(), library.display());
        run(
            self.compiler,
            &["-T", self.profile, "-E", "main", "-link"],
            &output,
            Path::new(&inputs),
        )
    }
}

/// The defines of the variants the replacement source `text`, at `path`,
/// names, a line `// variant: <define>` each, in their order.
///
/// # Errors
///
/// Returns a message naming the file where a define is empty, starts with
/// a digit or holds anything but capitals, digits and underscores.
fn defines<'a>(text: &'a str, path: &Path) -> Result<Vec<&'a str>, String> {
    text.lines()
        .filter_map(|line| line.strip_prefix(VARIANT))
        .map(str::trim)
        .map(|define| {
            let named = define
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
                && define
                    .bytes()
                    .next()
                    .is_some_and(|byte| !byte.is_ascii_digit());
            if named {
                Ok(define)
            } else {
                Err(format!(
                    "{} names a variant {define:?}: a define of capitals, digits and underscores",
                    path.display()
                ))
            }
        })
        .collect()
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

/// Runs `compiler` with `options` on `source`, the program written to
/// `output`.
///
/// # Errors
///
/// Returns the compiler's words when it cannot run or refuses the program.
fn run(compiler: &Path, options: &[&str], output: &Path, source: &Path) -> Result<(), String> {
    let ran = Command::new(compiler)
        .args(options)
        .arg("-Fo")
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
