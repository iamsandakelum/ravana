//! Spec 12 case 8.12, differential cases: HLSL compiled by the console's
//! compiler, the one `RAVANA_CONSOLE_DXC` names, and translated, against
//! the same HLSL compiled for the PC, dispatched with the same inputs on
//! WARP and the card. A compute program reads four root constants at `b0`
//! and writes a raw view at slot 0 of the view heap. Words must be equal,
//! both zero, or normal floats within 1e-3 of each other. Without the
//! console's compiler, or the PC's, the cases are skipped; the float
//! semantics are checked against the console's own answers.

use std::path::{Path, PathBuf};
use std::process::Command;

use ravana_d3d::{
    Buffer, BufferView, ComputeProgram, DescriptorHeap, Gpu, MemoryKind, RootParameter, pc_compiler,
};

use crate::emit::binding::WordKind;
use crate::emit::translate::{HostProgram, Options, translate};
use crate::lower::options::HostFacts;

/// The switch naming the console's shader compiler.
const CONSOLE_COMPILER: &str = "RAVANA_CONSOLE_DXC";

/// The dwords the output view holds.
const OUTPUT_DWORDS: usize = 256;

/// The root constants a translated program is given at most.
const USER_WORDS: usize = 16;

/// The largest relative difference of two normal floats taken as equal.
const TOLERANCE: f32 = 1e-3;

/// The root signature every case's HLSL declares.
const ROOT_SIGNATURE: &str = "[RootSignature(\"RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=4, b0)\")]";

/// The console's compiler; none where the switch names no file.
fn console_compiler() -> Option<PathBuf> {
    std::env::var_os(CONSOLE_COMPILER)
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

/// `source` compiled by `compiler` as a compute program, the root signature
/// put on its entry function, the container's bytes.
fn compiled(compiler: &Path, name: &str, source: &str) -> Vec<u8> {
    let folder =
        std::env::temp_dir().join(format!("ravana-differential-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let hlsl = folder.join("case.hlsl");
    let out = folder.join("case.dxil");
    let rooted = source.replacen("[numthreads", &format!("{ROOT_SIGNATURE}\n[numthreads"), 1);
    std::fs::write(&hlsl, rooted).unwrap();
    let status = Command::new(compiler)
        .args(["-T", "cs_6_6", "-E", "main", "-Fo"])
        .arg(&out)
        .arg(&hlsl)
        .status()
        .unwrap();
    assert!(status.success(), "{name}: {}", compiler.display());
    let bytes = std::fs::read(&out).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    bytes
}

/// The output view's dwords after `program` runs one group of `groups` on
/// `gpu`, with `constants` as root constants at `b0`.
fn dispatched(gpu: &mut Gpu, program: &ComputeProgram, constants: &[u32], groups: u32) -> Vec<u32> {
    let bytes = (OUTPUT_DWORDS * 4) as u64;
    let buffer = Buffer::committed(gpu, MemoryKind::System, bytes, true).unwrap();
    assert!(buffer.write(0, &vec![0; OUTPUT_DWORDS * 4]));
    let heap = DescriptorHeap::new(gpu, 1).unwrap();
    heap.buffer_view(gpu, 0, &buffer, BufferView::Raw, true)
        .unwrap();
    gpu.run(|commands| {
        commands.use_heap(&heap);
        commands.use_program(program);
        commands.root_constants(0, constants);
        commands.dispatch(groups, 1, 1);
    })
    .unwrap();
    let mut after = vec![0_u8; OUTPUT_DWORDS * 4];
    assert!(buffer.read(0, &mut after));
    after
        .as_chunks::<4>()
        .0
        .iter()
        .map(|dword| u32::from_le_bytes(*dword))
        .collect()
}

/// The root constants a translated `program` reads for the case's
/// `constants`: each user word of the title's constants its dword, any
/// other 0.
fn user_data(program: &HostProgram, constants: [u32; 4]) -> Vec<u32> {
    let mut words = vec![0; USER_WORDS];
    for word in &program.user_words {
        if word.kind == WordKind::Constants
            && let (Some(place), Some(&value)) = (
                words.get_mut(word.index as usize),
                constants.get(word.dword as usize),
            )
        {
            *place = value;
        }
    }
    words
}

/// Whether the words `a` and `b` agree: equal, both zero floats, or normal
/// floats within [`TOLERANCE`] of each other.
fn agree(a: u32, b: u32) -> bool {
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    a == b
        || (x == 0.0 && y == 0.0)
        || (x.is_normal() && y.is_normal() && (x - y).abs() <= TOLERANCE * x.abs().max(y.abs()))
}

/// A compute case: its name, its HLSL, its root constants and its groups.
struct Case {
    /// Its name.
    name: &'static str,
    /// Its HLSL, without the root signature.
    source: &'static str,
    /// Its root constants.
    constants: [u32; 4],
    /// The groups dispatched.
    groups: u32,
}

/// The compute cases run both ways.
const CASES: [Case; 3] = [
    Case {
        name: "ids and stores",
        source: "cbuffer Inputs : register(b0) { uint4 inputs; };
[numthreads(64, 1, 1)]
void main(uint id : SV_DispatchThreadID) {
    RWByteAddressBuffer view = ResourceDescriptorHeap[0];
    view.Store(id * 4, id * inputs.x + inputs.y);
}",
        constants: [3, 7, 0, 0],
        groups: 2,
    },
    Case {
        name: "shared memory and barriers",
        source: "cbuffer Inputs : register(b0) { uint4 inputs; };
groupshared uint shared[64];
[numthreads(64, 1, 1)]
void main(uint id : SV_GroupIndex) {
    RWByteAddressBuffer view = ResourceDescriptorHeap[0];
    shared[id] = id * inputs.x;
    GroupMemoryBarrierWithGroupSync();
    view.Store(id * 4, shared[63 - id] + shared[(id + 1) & 63]);
}",
        constants: [5, 0, 0, 0],
        groups: 1,
    },
    Case {
        name: "wave operations inside a branch",
        source: "cbuffer Inputs : register(b0) { uint4 inputs; };
[numthreads(32, 1, 1)]
void main(uint id : SV_GroupIndex) {
    RWByteAddressBuffer view = ResourceDescriptorHeap[0];
    uint value = id * inputs.x + 1;
    uint sum = 0;
    uint count = 0;
    uint least = 0;
    if ((id & 3) != 0) {
        sum = WaveActiveSum(value);
        count = WaveActiveCountBits(true);
        least = WaveActiveMin(value);
    }
    view.Store(id * 16, sum);
    view.Store(id * 16 + 4, count);
    view.Store(id * 16 + 8, least);
    view.Store(id * 16 + 12, WaveReadLaneFirst(value));
}",
        constants: [2, 0, 0, 0],
        groups: 1,
    },
];

/// Spec 12 case 8.12, compute: each case compiled by the console's compiler
/// and translated for each host, and compiled by the PC's, stores the same
/// words on WARP and the card. The wave operations run in one group of 32
/// threads, so no wave size changes what they give.
#[test]
fn compute_cases_agree() {
    let (Some(console), Some(pc)) = (console_compiler(), pc_compiler()) else {
        return;
    };
    for case in &CASES {
        let console_container = compiled(&console, case.name, case.source);
        let pc_container = compiled(&pc, case.name, case.source);
        for mut gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
            let widest = ravana_d3d::probe::device_capabilities(gpu.device()).wave_lanes_max;
            let options = Options {
                host: HostFacts {
                    widest_wave: widest,
                    ..HostFacts::default()
                },
                ..Options::default()
            };
            let translated = translate(&console_container, &options).unwrap();
            let parameters = [RootParameter::Constants {
                register: 0,
                count: u32::try_from(USER_WORDS).unwrap(),
            }];
            let program = ComputeProgram::from_dxil(
                &gpu,
                &crate::dxil::tests::signed(&translated.finished.container),
                &parameters,
                true,
            )
            .unwrap();
            let theirs = dispatched(
                &mut gpu,
                &program,
                &user_data(&translated, case.constants),
                case.groups,
            );
            let pc_parameters = [RootParameter::Constants {
                register: 0,
                count: 4,
            }];
            let reference =
                ComputeProgram::from_dxil(&gpu, &pc_container, &pc_parameters, true).unwrap();
            let ours = dispatched(&mut gpu, &reference, &case.constants, case.groups);
            for (place, (&a, &b)) in theirs.iter().zip(&ours).enumerate() {
                assert!(
                    agree(a, b),
                    "{}: dword {place}: {a:#x} and {b:#x}",
                    case.name
                );
            }
        }
    }
}

/// Spec 12 case 8.12, float semantics: a program compiled by the console's
/// compiler and translated converts as the console does, whatever the PC's
/// compile gives: int(1e30) 0x7FFFFFFF, int(-1e30) 0x80000000, int(NaN) 0,
/// int(3.5) 3; uint 0xFFFFFFFF, 0, 0, 3.
#[test]
fn float_semantics_are_the_consoles() {
    let Some(console) = console_compiler() else {
        return;
    };
    let source = "cbuffer Inputs : register(b0) { uint4 inputs; };
[numthreads(4, 1, 1)]
void main(uint id : SV_GroupIndex) {
    RWByteAddressBuffer view = ResourceDescriptorHeap[0];
    float x = asfloat(inputs[id]);
    view.Store(id * 8, asuint(int(x)));
    view.Store(id * 8 + 4, uint(x));
}";
    let container = compiled(&console, "float semantics", source);
    let inputs = [1e30_f32, -1e30, f32::NAN, 3.5].map(f32::to_bits);
    let expected = [0x7FFF_FFFF, 0xFFFF_FFFF, 0x8000_0000, 0, 0, 0, 3, 3];
    for mut gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        let translated = translate(&container, &Options::default()).unwrap();
        let parameters = [RootParameter::Constants {
            register: 0,
            count: u32::try_from(USER_WORDS).unwrap(),
        }];
        let program = ComputeProgram::from_dxil(
            &gpu,
            &crate::dxil::tests::signed(&translated.finished.container),
            &parameters,
            true,
        )
        .unwrap();
        let stored = dispatched(&mut gpu, &program, &user_data(&translated, inputs), 1);
        assert_eq!(stored[..8], expected);
    }
}

/// Words agree when equal, both zero, or normal floats within 1e-3; NaNs,
/// subnormals and floats further apart do not.
#[test]
fn agreement_follows_the_tolerance() {
    let f = f32::to_bits;
    assert!(agree(7, 7));
    assert!(agree(f(0.0), f(-0.0)));
    assert!(agree(f(1000.0), f(1000.5)));
    assert!(!agree(f(1000.0), f(1002.0)));
    assert!(!agree(f(f32::NAN), 0x7FC0_0001));
    assert!(!agree(1, 2));
}

/// The harness's own half without the console's compiler: the PC's compile
/// of the first case, two groups of 64 threads, stores each thread's id
/// times 3 plus 7 at its dword on WARP and the card, the rest 0.
#[test]
fn pc_half_runs() {
    let Some(pc) = pc_compiler() else {
        return;
    };
    let case = &CASES[0];
    let container = compiled(&pc, case.name, case.source);
    let parameters = [RootParameter::Constants {
        register: 0,
        count: 4,
    }];
    let mut expected: Vec<u32> = (0..128).map(|id| id * 3 + 7).collect();
    expected.resize(OUTPUT_DWORDS, 0);
    for mut gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        let program = ComputeProgram::from_dxil(&gpu, &container, &parameters, true).unwrap();
        assert_eq!(
            dispatched(&mut gpu, &program, &case.constants, case.groups),
            expected
        );
    }
}
