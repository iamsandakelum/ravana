//! The probe: every DXIL program in a folder run on the card, each a
//! compute program reading four root constants at `b0` and writing a raw
//! view at slot 0 of the view heap. A program whose name starts with `sem`
//! runs one group once for each of 0.0, +infinity, -0.0 and a NaN, given
//! in all four constants, and what it stored is printed; any other is
//! timed on the card's clock: the median and least of 9 runs of 4096
//! groups, after 64 runs that warm the card.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ravana_d3d::{
    Buffer, BufferView, ComputeProgram, DescriptorHeap, Gpu, MemoryKind, RootParameter, Timestamps,
};

/// The inputs a semantics program runs with, by name, as float bits.
const INPUTS: [(&str, u32); 4] = [
    ("0.0", 0),
    ("+inf", 0x7F80_0000),
    ("-0.0", 0x8000_0000),
    ("NaN", 0x7FC0_0000),
];

/// The groups a timed run dispatches.
const GROUPS: u32 = 4096;

/// The timed runs.
const RUNS: usize = 9;

/// The runs that warm the card before the timed ones.
const WARMING: usize = 64;

/// The dwords of what a semantics program stored that are printed.
const PRINTED: usize = 8;

/// The bytes of the view the programs write.
const VIEW_BYTES: u64 = 1 << 20;

/// The name a semantics program's starts with.
const SEMANTICS: &str = "sem";

/// Probes every `.dxil` program in `folder` on the card, in name order,
/// printing what each gives.
///
/// # Errors
///
/// Returns why there is no card, the folder or a program cannot be read,
/// or the card refuses a program or a run.
pub(crate) fn run(folder: &Path) -> Result<()> {
    let mut gpu = Gpu::new().context("no card to probe on")?;
    for line in probe_folder(&mut gpu, folder)? {
        println!("{line}");
    }
    Ok(())
}

/// The lines probing every `.dxil` program in `folder` on `gpu` gives, in
/// name order.
///
/// # Errors
///
/// As [`run`].
pub(crate) fn probe_folder(gpu: &mut Gpu, folder: &Path) -> Result<Vec<String>> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(folder)
        .with_context(|| format!("reading {}", folder.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension() == Some(OsStr::new("dxil")))
        .collect();
    paths.sort();
    let mut lines = Vec::new();
    for path in paths {
        let name = path
            .file_stem()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
            .to_owned();
        let code = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        lines.extend(probe(gpu, &name, &code).with_context(|| format!("probing {name}"))?);
    }
    Ok(lines)
}

/// A program made on the card with its view and heap.
struct Probed {
    /// The program.
    program: ComputeProgram,
    /// The buffer its view sees.
    buffer: Buffer,
    /// The view heap holding the view at slot 0.
    heap: DescriptorHeap,
}

/// What probing the program `code`, named `name`, on `gpu` gives: a line
/// for each input of a semantics program, or one line of times.
///
/// # Errors
///
/// Returns why the card refuses the program, its view or a run.
fn probe(gpu: &mut Gpu, name: &str, code: &[u8]) -> Result<Vec<String>> {
    let parameters = [RootParameter::Constants {
        register: 0,
        count: 4,
    }];
    let program = ComputeProgram::from_dxil(gpu, code, &parameters, true)?;
    let buffer = Buffer::committed(gpu, MemoryKind::System, VIEW_BYTES, true)?;
    let heap = DescriptorHeap::new(gpu, 1)?;
    heap.buffer_view(gpu, 0, &buffer, BufferView::Raw, true)?;
    let probed = Probed {
        program,
        buffer,
        heap,
    };
    if name.starts_with(SEMANTICS) {
        INPUTS
            .iter()
            .map(|&(label, bits)| semantics(gpu, &probed, name, (label, bits)))
            .collect()
    } else {
        Ok(vec![timed(gpu, &probed, name)?])
    }
}

/// The line a semantics program `probed`, named `name`, gives on `gpu` for
/// the input `bits`, named `label`: the first dwords it stored.
///
/// # Errors
///
/// Returns why the card refuses the run, or the stores cannot be read.
fn semantics(
    gpu: &mut Gpu,
    probed: &Probed,
    name: &str,
    (label, bits): (&str, u32),
) -> Result<String> {
    let zeros = vec![0_u8; PRINTED * 4];
    if !probed.buffer.write(0, &zeros) {
        bail!("the view's buffer cannot be written");
    }
    gpu.run(|commands| {
        commands.use_heap(&probed.heap);
        commands.use_program(&probed.program);
        commands.root_constants(0, &[bits; 4]);
        commands.dispatch(1, 1, 1);
    })?;
    let mut stored = vec![0_u8; PRINTED * 4];
    if !probed.buffer.read(0, &mut stored) {
        bail!("the view's buffer cannot be read");
    }
    let mut line = format!("{name} {label}:");
    for dword in stored.as_chunks::<4>().0 {
        let _ = write!(line, " {:08x}", u32::from_le_bytes(*dword));
    }
    Ok(line)
}

/// The line a timed program `probed`, named `name`, gives on `gpu`: the
/// median and least card time of its runs of [`GROUPS`] groups, after the
/// warming runs.
///
/// # Errors
///
/// Returns why the card refuses a run or its timestamps.
fn timed(gpu: &mut Gpu, probed: &Probed, name: &str) -> Result<String> {
    gpu.run(|commands| {
        commands.use_heap(&probed.heap);
        commands.use_program(&probed.program);
        commands.root_constants(0, &[0; 4]);
        for _ in 0..WARMING {
            commands.dispatch(GROUPS, 1, 1);
        }
    })?;
    let timestamps = Timestamps::new(gpu, 2)?;
    let mut times = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        gpu.run(|commands| {
            commands.use_heap(&probed.heap);
            commands.use_program(&probed.program);
            commands.root_constants(0, &[0; 4]);
            commands.timestamp(&timestamps, 0);
            commands.dispatch(GROUPS, 1, 1);
            commands.timestamp(&timestamps, 1);
            commands.resolve(&timestamps);
        })?;
        let time = timestamps
            .between(0, 1)
            .context("the card's timestamps did not resolve")?;
        times.push(time);
    }
    times.sort();
    let milliseconds = |time: std::time::Duration| time.as_secs_f64() * 1000.0;
    Ok(format!(
        "{name}: median {:.3} ms, least {:.3} ms",
        milliseconds(times[RUNS / 2]),
        milliseconds(times[0])
    ))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use ravana_d3d::{Gpu, pc_compiler};

    use super::probe_folder;

    /// A semantics program: it stores its first constant, then the larger
    /// of it as a float and 1.0.
    const SEMANTICS: &str = "cbuffer Inputs : register(b0) { uint4 inputs; };
[numthreads(1, 1, 1)]
void main() {
    RWByteAddressBuffer view = ResourceDescriptorHeap[0];
    view.Store(0, inputs.x);
    view.Store(4, asuint(max(asfloat(inputs.x), 1.0f)));
}
";

    /// A timed program: every thread stores its id.
    const TIMED: &str = "cbuffer Inputs : register(b0) { uint4 inputs; };
[numthreads(64, 1, 1)]
void main(uint id : SV_DispatchThreadID) {
    RWByteAddressBuffer view = ResourceDescriptorHeap[0];
    view.Store((id & 1023) * 4, id + inputs.x);
}
";

    /// Compiles `source` with the PC compiler `compiler` into `folder` as
    /// `name.dxil`.
    fn compile(compiler: &Path, folder: &Path, name: &str, source: &str) {
        let hlsl = folder.join(format!("{name}.hlsl"));
        std::fs::write(&hlsl, source).unwrap();
        let status = Command::new(compiler)
            .args(["-T", "cs_6_6", "-E", "main", "-Fo"])
            .arg(folder.join(format!("{name}.dxil")))
            .arg(&hlsl)
            .status()
            .unwrap();
        assert!(status.success(), "{name}");
    }

    /// Spec 12 case 8.13: the probe runs every program of a folder on the
    /// card; a semantics program prints what it stores for 0.0, +inf, -0.0
    /// and a NaN, here the input and the larger of it and 1.0, and any
    /// other prints its median and least time. Without the PC compiler or a
    /// card there is nothing to probe.
    #[test]
    fn probes_a_folder() {
        let (Some(compiler), Ok(mut gpu)) = (pc_compiler(), Gpu::new()) else {
            return;
        };
        let folder = std::env::temp_dir().join(format!("ravana-probe-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        compile(&compiler, &folder, "sem_larger", SEMANTICS);
        compile(&compiler, &folder, "stores", TIMED);
        let lines = probe_folder(&mut gpu, &folder).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let rest = " 00000000 00000000 00000000 00000000 00000000 00000000";
        assert_eq!(
            lines[..4],
            [
                format!("sem_larger 0.0: 00000000 3f800000{rest}"),
                format!("sem_larger +inf: 7f800000 7f800000{rest}"),
                format!("sem_larger -0.0: 80000000 3f800000{rest}"),
                format!("sem_larger NaN: 7fc00000 3f800000{rest}"),
            ]
        );
        assert_eq!(lines.len(), 5);
        assert!(
            lines[4].starts_with("stores: median ") && lines[4].contains(" ms, least "),
            "{}",
            lines[4]
        );
    }
}
