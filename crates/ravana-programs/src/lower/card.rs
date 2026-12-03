//! What the lowering's card tests share: compute programs reading four
//! root constants and a root view, lowered tidied and untidied and taken
//! by the validator, and run once over a buffer on WARP and on the card.

use ravana_d3d::{Buffer, ComputeProgram, Gpu, MemoryKind, RootParameter as Root, RootView};

use super::options::{HostFacts, LowerSwitches};
use super::{LowerInput, LowerOutput, Refusal, lower_program};
use crate::dxil::tests::signed;
use crate::emit::binding::ROOT_SPACE;
use crate::emit::switches::Optimisation;
use crate::encode::{LITERAL, code, int, sop1, sop2};
use crate::native::{
    self, Binding, Dispatch, ResourceKind, RootKind, RootParameter, Stage, StageIo,
};
use crate::prepare::prepare;

/// The root parameter slot of the root view.
pub(super) const SLOT: u8 = 1;

/// The user-data dword the root view's address starts at.
pub(super) const VIEW_WORD: u8 = 4;

/// The first of the SGPRs a program builds its descriptor in.
pub(super) const DESCRIPTOR: u32 = 8;

/// The inline constant -1.
pub(super) const MINUS_ONE: u32 = 193;

/// Dword 3 of the descriptors the programs build.
const KIND: u32 = 0x1101_4FAC;

/// The VGPRs a program has.
const VGPRS: u16 = 24;

/// How a program reads its root view, as its binding says: the kind and
/// the stride; none without a binding.
pub(super) type Reading = Option<(ResourceKind, u32)>;

/// How a program builds its descriptor around the root view's address.
#[derive(Debug, Clone, Copy)]
pub(super) enum Around {
    /// At the address.
    Plain,
    /// At the address plus a constant.
    Constant(u32),
    /// At the address plus root constant 2.
    Computed,
}

/// The words building a descriptor in s8 to s11 around the root view's
/// address in s4 and s5, as `around` says.
pub(super) fn descriptor(around: Around) -> Vec<u32> {
    let mut words = match around {
        Around::Plain => vec![
            sop1("s_mov_b32", DESCRIPTOR, 4),
            sop1("s_mov_b32", DESCRIPTOR + 1, 5),
        ],
        Around::Constant(offset) => vec![
            sop2("s_add_u32", DESCRIPTOR, 4, LITERAL),
            offset,
            sop2("s_addc_u32", DESCRIPTOR + 1, 5, int(0)),
        ],
        Around::Computed => vec![
            sop2("s_add_u32", DESCRIPTOR, 4, 2),
            sop2("s_addc_u32", DESCRIPTOR + 1, 5, int(0)),
        ],
    };
    words.extend([
        sop1("s_mov_b32", DESCRIPTOR + 2, MINUS_ONE),
        sop1("s_mov_b32", DESCRIPTOR + 3, LITERAL),
        KIND,
    ]);
    words
}

/// The root parameter of `kind` at user data `user_data`, `dwords` long,
/// in `slot`.
const fn parameter(kind: RootKind, user_data: u8, dwords: u32, slot: u8) -> RootParameter {
    RootParameter {
        kind,
        table_offset: 0,
        dwords,
        base_register: 0,
        user_data,
        slot,
    }
}

/// A compute program of `threads` threads a group running `words`, with
/// four dwords of root constants in s0 to s3 and a root view's address in
/// s4 and s5, read as `binding` says: a kind and a stride.
pub(super) fn viewing(words: &[u32], binding: Reading, threads: u32) -> native::Program {
    native::Program {
        stage: Stage::Cs,
        wave64: false,
        vgprs: VGPRS,
        sgprs: 106,
        lds_bytes: 0,
        layout: vec![
            parameter(RootKind::Constants, 0, 4, 0),
            parameter(RootKind::Descriptor, VIEW_WORD, 2, SLOT),
        ],
        bindings: binding
            .map(|(kind, stride)| Binding {
                kind,
                root: RootKind::Descriptor,
                table_offset: 0,
                lower_bound: 0,
                stride,
                descriptor_dwords: 4,
                user_data: VIEW_WORD,
                slot: SLOT,
            })
            .into_iter()
            .collect(),
        io: StageIo::Compute(Dispatch {
            rsrc2: 6 << 1,
            threads: [threads, 1, 1],
        }),
        code: code(words),
    }
}

/// `native` lowered with every clean-up pass on, or with none when
/// `untidied`.
pub(super) fn lowered(native: &native::Program, untidied: bool) -> Result<LowerOutput, Refusal> {
    let prepared = prepare(native).unwrap();
    let mut switches = LowerSwitches::default();
    if untidied {
        switches.optimisation = Optimisation::parse(Some("0"));
    }
    lower_program(&LowerInput {
        native,
        prepared: &prepared,
        host: HostFacts::default(),
        switches,
    })
}

/// `native` lowered tidied and untidied, each program as the validator
/// takes it; the tidied one.
pub(super) fn validated(native: &native::Program) -> LowerOutput {
    let raw = lowered(native, true).unwrap();
    assert_eq!(signed(&raw.finished.container), raw.finished.container);
    let tidied = lowered(native, false).unwrap();
    assert_eq!(
        signed(&tidied.finished.container),
        tidied.finished.container
    );
    tidied
}

/// WARP, and the card when there is one.
pub(super) fn gpus() -> Vec<Gpu> {
    [Gpu::warp(), Gpu::new()].into_iter().flatten().collect()
}

/// The buffer's dwords after one group of `output`'s program runs on
/// `gpu` with `user_data` as its root constants and a buffer of `start`'s
/// dwords as its root view.
pub(super) fn ran(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32; 8],
    start: &[u32],
) -> Vec<u32> {
    let program = ComputeProgram::from_dxil(
        gpu,
        &signed(&output.finished.container),
        &[
            Root::Constants {
                register: 0,
                count: 8,
            },
            Root::View {
                kind: RootView::Uav,
                register: u32::from(SLOT),
                space: ROOT_SPACE,
            },
        ],
        false,
    )
    .unwrap();
    let bytes: Vec<u8> = start.iter().flat_map(|dword| dword.to_le_bytes()).collect();
    let size = u64::try_from(bytes.len()).unwrap();
    let buffer = Buffer::committed(gpu, MemoryKind::System, size, true).unwrap();
    assert!(buffer.write(0, &bytes));
    gpu.run(|commands| {
        commands.use_program(&program);
        commands.root_constants(0, user_data);
        commands.root_uav(1, &buffer);
        commands.dispatch(1, 1, 1);
    })
    .unwrap();
    let mut after = vec![0; bytes.len()];
    assert!(buffer.read(0, &mut after));
    after
        .as_chunks::<4>()
        .0
        .iter()
        .map(|dword| u32::from_le_bytes(*dword))
        .collect()
}
