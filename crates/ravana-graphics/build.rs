//! Compiles Ravana's helper programs, those the runtime would compile from
//! HLSL as it starts its passes, with the PC's shader compiler, as the
//! runtime compiles them on Windows: optimised, tables of views over a
//! whole heap allowed but for the copy-back's, which compiles without, and
//! each program's root signature in its code. Each program's text is put
//! together as the runtime puts it together: read from its file, with the
//! defines a pass puts in front of it, the sharpening's from the very code
//! the pass builds it with (`src/upscale/sharpen/text.rs`). The crate is
//! handed `helpers.rs`, the code of each program by the FNV-1a 64 of its
//! text, its entry and its target, with the texts for tests beside them
//! (`src/helpers.rs`). The compiler is the one `RAVANA_PC_FXC` names, else
//! the newest Windows SDK's; without one, or where a program does not
//! compile, the build stops with the compiler's words.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "src/upscale/sharpen/text.rs"]
mod nis;

/// Where Windows SDKs install their tools.
const SDK_BINARIES: &str = r"C:\Program Files (x86)\Windows Kits\10\bin";

/// The switch naming the PC's compiler of HLSL for shader model 5.
const COMPILER_SWITCH: &str = "RAVANA_PC_FXC";

/// The widest dispatches along X the clamps of indirect work are built
/// for: D3D12's own limit, and the one cards of AMD and NVIDIA run.
const WIDEST: [u32; 2] = [65_535, 1 << 20];

/// The fill light's passes: each one's define and entry.
const FILL_LIGHT: [(&str, &str); 14] = [
    ("SAMPLE_PASS", "sample_tiles"),
    ("SETTLE_PASS", "settle_mean"),
    ("LOCATE_PASS", "locate_tiles"),
    ("SPREAD_PASS", "spread_grid"),
    ("SPLIT_PASS", "spread_split"),
    ("COVER_PASS", "cover_grid"),
    ("STEADY_PASS", "steady_sky"),
    ("LIFT_PASS", "lift_diffuse"),
    ("HAZE_PASS", "cap_haze"),
    ("REFLECT_PASS", "fill_reflections"),
    ("REMEMBER_PASS", "remember_room"),
    ("BLUR_PASS", "blur_room"),
    ("KEEP_PASS", "keep_depth"),
    ("PARTICLES_PASS", "hold_particles"),
];

/// The batch clamp's defines but its widest dispatch, in the order it
/// puts them in front of its program, with their values.
const BATCH: [(&str, u32); 7] = [
    ("COUNT_BYTE", 28),
    ("RUN_RECORD", 1 << 31),
    ("RUN_HEAD", 1 << 30),
    ("RUN_TRIM", 1 << 29),
    ("PREFIX_SHIFT", 18),
    ("PREFIX_FIRST", (1 << 18) - 1),
    ("RUN_HEADER_BYTES", 8),
];

/// A compute program's only entry, for shader model 5.1.
const MAIN: &[(&str, &str)] = &[("main", "cs_5_1")];

/// A program the build compiles: its text, its entries with their
/// targets, and whether it allows tables of views over a whole heap.
#[derive(Debug)]
struct Program {
    /// The text the runtime compiles.
    text: String,
    /// The entries compiled, each with its target.
    entries: Vec<(&'static str, &'static str)>,
    /// Whether tables of views over a whole heap are allowed.
    unbounded: bool,
}

impl Program {
    /// A program of `text` with `entries`, tables over a whole heap
    /// allowed, as the runtime's compiles have them.
    fn new(text: String, entries: &[(&'static str, &'static str)]) -> Self {
        Self {
            text,
            entries: entries.to_vec(),
            unbounded: true,
        }
    }
}

/// The FNV-1a 64 of `bytes`, as the crate keys the programs by.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The text of the file at `path` under `src`, the build rerun when it
/// changes.
///
/// # Errors
///
/// Returns a message when the file cannot be read.
fn source(path: &str) -> Result<String, String> {
    let file = Path::new("src").join(path);
    println!("cargo::rerun-if-changed={}", file.display());
    std::fs::read_to_string(&file).map_err(|error| format!("{}: {error}", file.display()))
}

/// Every helper program the runtime compiles, each text as the runtime
/// puts it together.
///
/// # Errors
///
/// Returns a message when a file cannot be read, or the sharpening's
/// program cannot be put together.
fn programs() -> Result<Vec<Program>, String> {
    let mut list = vec![
        Program::new(
            source("output/composer.hlsl")?,
            &[
                ("corner", "vs_5_1"),
                ("both", "ps_5_1"),
                ("boxed", "ps_5_1"),
                ("placed", "ps_5_1"),
                ("alone", "ps_5_1"),
            ],
        ),
        Program::new(
            source("output/overlay/blend.hlsl")?,
            &[("corner", "vs_5_1"), ("lay", "ps_5_1")],
        ),
        Program::new(
            source("output/logo/look.hlsl")?,
            &[("look", "cs_5_1"), ("judge", "cs_5_1")],
        ),
        Program::new(
            source("output/logo/draw.hlsl")?,
            &[("vs", "vs_5_1"), ("ps", "ps_5_1")],
        ),
        Program::new(source("output/keepalive.hlsl")?, MAIN),
        Program::new(source("memory/own.hlsl")?, MAIN),
        Program {
            text: source("memory/compare.hlsl")?,
            entries: MAIN.to_vec(),
            unbounded: false,
        },
        Program::new(source("upscale/finite.hlsl")?, MAIN),
        Program::new(
            source("upscale/finite_signature.hlsl")?,
            &[("SIGNATURE", "rootsig_1_1")],
        ),
        Program::new(source("upscale/scale.hlsl")?, MAIN),
        Program::new(
            String::from(nis::SIGNATURE),
            &[("SIGNATURE", "rootsig_1_1")],
        ),
        Program::new(
            source("structures/decode.hlsl")?,
            &[
                ("unpack_indices", "cs_5_1"),
                ("unpack_positions", "cs_5_1"),
                ("copy_indices16", "cs_5_1"),
                ("copy_indices32", "cs_5_1"),
                ("copy_positions", "cs_5_1"),
                ("copy_halves", "cs_5_1"),
                ("copy_bytes", "cs_5_1"),
            ],
        ),
        Program::new(
            source("structures/instances.hlsl")?,
            &[("make_instances", "cs_5_1")],
        ),
        Program::new(
            source("structures/positions.hlsl")?,
            &[("write_triangles", "cs_5_1"), ("move_quads", "cs_5_1")],
        ),
        Program::new(
            source("structures/stamps.hlsl")?,
            &[("write_stamps", "cs_5_1")],
        ),
        Program::new(
            source("list/twins_corners.hlsl")?,
            &[("whole_target", "vs_5_1")],
        ),
        Program::new(source("list/twins_steps.hlsl")?, &[("plane", "ps_5_1")]),
        Program::new(source("list/twins_floats.hlsl")?, &[("plane", "ps_5_1")]),
    ];
    let clamp = source("draw/clamp.hlsl")?;
    let batch = source("draw/batch.hlsl")?;
    for widest in WIDEST {
        list.push(Program::new(
            format!("#define WIDEST {widest}u\n{clamp}"),
            MAIN,
        ));
        let mut text = format!("#define WIDEST {widest}u\n");
        for (name, value) in BATCH {
            let _ = writeln!(text, "#define {name} {value}u");
        }
        text.push_str(&batch);
        list.push(Program::new(text, MAIN));
    }
    let passes = source("draw/fill_light/passes.hlsl")?;
    list.extend(FILL_LIGHT.into_iter().map(|(define, entry)| {
        Program::new(format!("#define {define}\n{passes}"), &[(entry, "cs_5_1")])
    }));
    println!("cargo::rerun-if-changed=src/upscale/sharpen/text.rs");
    println!("cargo::rerun-if-changed=src/upscale/nis");
    for (linear, bounded) in [(false, false), (false, true), (true, false)] {
        let text = nis::source(linear, bounded)
            .ok_or("the sharpening's shader does not include its header")?;
        list.push(Program::new(text, MAIN));
    }
    Ok(list)
}

/// The PC's compiler of HLSL for shader model 5: the one `RAVANA_PC_FXC`
/// names, else the newest Windows SDK's.
fn compiler() -> Option<PathBuf> {
    std::env::var_os(COMPILER_SWITCH)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .or_else(|| {
            let mut found: Vec<PathBuf> = std::fs::read_dir(SDK_BINARIES)
                .ok()?
                .filter_map(Result::ok)
                .map(|entry| entry.path().join("x64").join("fxc.exe"))
                .filter(|path| path.exists())
                .collect();
            found.sort();
            found.pop()
        })
}

/// Compiles `entry` of the program at `file` for `target` with
/// `compiler`, the code written to `output`; tables over a whole heap
/// allowed when `unbounded`.
///
/// # Errors
///
/// Returns the compiler's words when it cannot run or refuses the program.
fn compile(
    compiler: &Path,
    file: &Path,
    (entry, target): (&str, &str),
    unbounded: bool,
    output: &Path,
) -> Result<(), String> {
    let mut command = Command::new(compiler);
    command.args(["/nologo", "/O3", "/T", target, "/E", entry]);
    if unbounded {
        command.arg("/enable_unbounded_descriptor_tables");
    }
    let ran = command
        .arg("/Fo")
        .arg(output)
        .arg(file)
        .output()
        .map_err(|error| format!("{} cannot run: {error}", compiler.display()))?;
    if ran.status.success() {
        return Ok(());
    }
    Err(format!(
        "{} does not compile {entry} for {target}:\n{}{}",
        file.display(),
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    ))
}

/// One compile of the build: the program's place, its text's file, the
/// entry and target, whether it is unbounded, and the code's file.
type Job = (usize, PathBuf, (&'static str, &'static str), bool, PathBuf);

/// Writes each program's text into `folder` and lists its compiles, each
/// code's file in `folder` too.
///
/// # Errors
///
/// Returns a message when a text cannot be written.
fn jobs(programs: &[Program], folder: &Path) -> Result<Vec<Job>, String> {
    let mut jobs = Vec::new();
    for (place, program) in programs.iter().enumerate() {
        let file = folder.join(format!("{place}.hlsl"));
        std::fs::write(&file, &program.text)
            .map_err(|error| format!("{}: {error}", file.display()))?;
        for &(entry, target) in &program.entries {
            let code = folder.join(format!("{place}.{entry}.{target}.cso"));
            jobs.push((
                place,
                file.clone(),
                (entry, target),
                program.unbounded,
                code,
            ));
        }
    }
    Ok(jobs)
}

/// Runs `jobs` with `compiler` on as many threads as the PC has, a few
/// compiles each.
///
/// # Errors
///
/// Returns the first refusal.
fn run(compiler: &Path, jobs: &[Job]) -> Result<(), String> {
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let share = jobs.len().div_ceil(threads.max(1)).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = jobs
            .chunks(share)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .try_for_each(|(_, file, entry, unbounded, code)| {
                            compile(compiler, file, *entry, *unbounded, code)
                        })
                })
            })
            .collect();
        workers.into_iter().try_for_each(|worker| {
            worker
                .join()
                .map_err(|_| String::from("a compiling thread failed"))?
        })
    })
}

/// `value` as a Rust literal in groups of four hexadecimal digits.
fn hex(value: u64) -> String {
    format!(
        "{:#06x}_{:04x}_{:04x}_{:04x}",
        value >> 48,
        (value >> 32) & 0xFFFF,
        (value >> 16) & 0xFFFF,
        value & 0xFFFF
    )
}

/// `value` as a Rust literal in groups of three digits.
fn grouped(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (place, digit) in digits.chars().enumerate() {
        if place > 0 && (digits.len() - place).is_multiple_of(3) {
            grouped.push('_');
        }
        grouped.push(digit);
    }
    grouped
}

/// The Rust the crate includes: the code of every compile, by its
/// program's text, and the texts for tests.
fn table(programs: &[Program], jobs: &[Job]) -> String {
    let mut built = String::new();
    let mut texts = String::new();
    for (place, file, (entry, target), unbounded, code) in jobs {
        let text = &programs[*place].text;
        let _ = writeln!(
            built,
            "    Built {{ text: {}, length: {}, entry: {entry:?}, target: {target:?}, #[cfg(test)] unbounded: {unbounded}, code: include_bytes!({:?}) }},",
            hex(fnv1a(text.as_bytes())),
            grouped(text.len()),
            code.display().to_string(),
        );
        let _ = writeln!(texts, "    include_str!({:?}),", file.display().to_string());
    }
    format!(
        "/// The helper programs the build compiled.\nstatic BUILT: [Built; {count}] = [\n{built}];\n\n\
         /// Each of [`BUILT`]'s texts, for tests.\n#[cfg(test)]\nstatic TEXTS: [&str; {count}] = [\n{texts}];\n",
        count = jobs.len(),
    )
}

/// Compiles every helper program and hands the crate their code.
///
/// # Errors
///
/// Returns a message when a program cannot be read or compiled, no
/// compiler is found, or the table cannot be written.
fn main() -> Result<(), String> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed={COMPILER_SWITCH}");
    let out = PathBuf::from(std::env::var("OUT_DIR").map_err(|error| error.to_string())?);
    let folder = out.join("helpers");
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let programs = programs()?;
    let compiler = compiler()
        .ok_or("no fxc.exe: install the Windows SDK, or name the compiler with RAVANA_PC_FXC")?;
    let jobs = jobs(&programs, &folder)?;
    run(&compiler, &jobs)?;
    let table = table(&programs, &jobs);
    let path = out.join("helpers.rs");
    std::fs::write(&path, table).map_err(|error| format!("{}: {error}", path.display()))
}
