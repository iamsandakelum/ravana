//! Spec 03 3.10 with `RAVANA_FETCH_WITH_FLIGHT`, on the card: what a
//! flight's program stores into ranges it declares of a copy with a card
//! side reaches title memory byte for byte alike whether its landing
//! merges it from the copies its compare's list made or fetches it with
//! the switch at 0; a batch with one plan to fetch fetches nothing, while
//! one with two plans to fetch, or one whose plan declares more than such
//! copies take, fetches as before.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_FENCE_FLAG_NONE, D3D12_SHADER_BYTECODE, ID3D12Fence,
    ID3D12PipelineState, ID3D12RootSignature,
};

use crate::host::Host;
use crate::list::flights;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::memory::copy::Copy;
use crate::memory::table::{register, unregister};

/// A program storing `count` dwords from byte `at` of the buffer at `u0`,
/// each `word` plus its index.
const WRITER: &str = r#"
#define ROOT "RootFlags(0), RootConstants(num32BitConstants=3, b0), UAV(u0)"
cbuffer Constants : register(b0)
{
    uint at;
    uint count;
    uint word;
};
RWByteAddressBuffer side : register(u0);
[RootSignature(ROOT)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x < count)
    {
        side.Store(at + id.x * 4, word + id.x);
    }
}
"#;

/// The writer program made for the card: its root signature and pipeline.
struct Writer {
    /// The root signature the program carries.
    root: ID3D12RootSignature,
    /// The pipeline.
    pipeline: ID3D12PipelineState,
}

impl Writer {
    /// The program on `host`'s device; none where it cannot be compiled.
    fn made(host: &Host) -> Option<Self> {
        let code = ravana_d3d::compile_hlsl(WRITER, "main", "cs_5_1").ok()?;
        let root: ID3D12RootSignature =
            unsafe { host.device().CreateRootSignature(0, &code) }.ok()?;
        let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let pipeline = unsafe {
            host.device()
                .CreateComputePipelineState(&raw const description)
        };
        drop(std::mem::ManuallyDrop::into_inner(
            description.pRootSignature,
        ));
        Some(Self {
            root,
            pipeline: pipeline.ok()?,
        })
    }

    /// Records on `list` the stores of `count` dwords from byte `at` of the
    /// buffer at card address `side`, each `word` plus its index.
    fn record(&self, list: &HostList, side: u64, (at, count, word): (u32, u32, u32)) {
        let commands = list.list();
        let constants = [at, count, word];
        unsafe { commands.SetComputeRootSignature(&self.root) };
        unsafe { commands.SetPipelineState(&self.pipeline) };
        unsafe { commands.SetComputeRoot32BitConstants(0, 3, constants.as_ptr().cast(), 0) };
        unsafe { commands.SetComputeRootUnorderedAccessView(1, side) };
        unsafe { commands.Dispatch(count.div_ceil(64), 1, 1) };
    }
}

/// A write of a flight: the range it declares, as offsets of its copy,
/// and what its program stores there: the first byte, the dwords and the
/// first word.
type Write = ((u64, u64), (u32, u32, u32));

/// The batches the test lands, each of flights, each of writes: one flight
/// with one plan to fetch; two flights each with a plan to fetch; two
/// flights of which the second declares nothing; and one flight declaring
/// 1.5 MiB, more than copies with flights take.
const BATCHES: [&[&[Write]]; 4] = [
    &[&[((0x1_0000, 0x1_1000), (0x1_0040, 64, 0x1000))]],
    &[
        &[((0x4_0000, 0x4_1000), (0x4_0040, 64, 0x2000))],
        &[((0x6_0000, 0x6_1000), (0x6_0080, 32, 0x3000))],
    ],
    &[&[((0x8_0000, 0x8_2000), (0x8_1000, 128, 0x4000))], &[]],
    &[&[((0, 0x18_0000), (0x14_0000, 64, 0x5000))]],
];

/// What each batch makes, as [`Made`] says, with the switch at 0 and on:
/// on, each flight with something to fetch copies in a queue call of its
/// own, as no read-back objects' copies go behind it, save the one past
/// the copies' most.
const MADE: [[Made; 4]; 2] = [
    [(1, 0, 0, 0), (1, 0, 0, 0), (1, 0, 0, 0), (1, 0, 0, 0)],
    [(0, 1, 1, 1), (1, 0, 1, 2), (0, 1, 1, 1), (1, 0, 1, 0)],
];

/// Of a batch: the fetches made, the landings merged from copies made
/// with flights, the batches the relay counted for those copies and the
/// queue calls those copies took of their own.
type Made = (u64, u64, u64, u64);

/// Sends one flight over `copy`, from title address `start`, each of
/// `writes` declared and stored by `program`.
fn fly(host: &Host, program: &Writer, copy: &std::sync::Arc<Copy>, start: u64, writes: &[Write]) {
    let Some(card) = copy.card() else {
        panic!("no card side");
    };
    let mut list = HostList::fresh(host).unwrap();
    for &((from, to), stored) in writes {
        list.declare_written(copy, start + from, to - from);
        program.record(&list, card.card.gpu, stored);
    }
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
}

/// The host queue held behind a fence and the relay held, so that the
/// flights sent meanwhile land as one batch.
struct Held(ID3D12Fence);

impl Held {
    /// Holds `host`'s queue and the relay.
    fn new(host: &Host) -> Self {
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        flights::hold_relay(true);
        Self(blocker)
    }

    /// Lets the queue go, waits for the card to run what it held, then
    /// lets the relay land it all and waits until it has.
    fn land(self, host: &Host) {
        unsafe { self.0.Signal(1) }.unwrap();
        assert!(host.run_now(&[]).is_ok());
        flights::hold_relay(false);
        flights::drain();
    }
}

/// What the batches left: the title memory, and what each batch made.
type Landed = (Vec<u8>, Vec<Made>);

/// What the batches made so far, as [`Made`] says.
fn counts() -> Made {
    let (batches, own_calls) = crate::memory::back::with_flight_counted();
    (
        crate::memory::back::fetches(),
        crate::memory::back::from_flights(),
        batches,
        own_calls,
    )
}

/// Lands [`BATCHES`] over a title buffer of 2 MiB of its own, registered
/// as the buffer object `object`, with `RAVANA_FETCH_WITH_FLIGHT` `on` or
/// at 0 for every thread, the relay's among them: the title memory left
/// and what each batch made; none where the copy has no card side.
fn landed(host: &Host, program: &Writer, on: bool, object: usize) -> Option<Landed> {
    let length = 2_usize << 20;
    let title = vec![0x5A_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    register(start, length as u64, object);
    let Some(copy) = crate::memory::table::find(host, start, 64) else {
        unregister(start, object);
        return None;
    };
    if copy.card().is_none() {
        unregister(start, object);
        return None;
    }
    crate::memory::back::force_with_flight(Some(on));
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    let mut made = Vec::new();
    for batch in BATCHES {
        let before = counts();
        if let [alone] = batch {
            fly(host, program, &copy, start, alone);
            flights::drain();
        } else {
            let held = Held::new(host);
            for writes in batch {
                fly(host, program, &copy, start, writes);
            }
            held.land(host);
        }
        let after = counts();
        made.push((
            after.0 - before.0,
            after.1 - before.1,
            after.2 - before.2,
            after.3 - before.3,
        ));
    }
    crate::memory::back::force_with_flight(None);
    let left = title.clone();
    drop(copy);
    unregister(start, object);
    Some((left, made))
}

/// The dwords `(at, count, word)` stores, as bytes.
fn stored((at, count, word): (u32, u32, u32)) -> (usize, Vec<u8>) {
    let bytes = (0..count)
        .flat_map(|index| (word + index).to_le_bytes())
        .collect();
    (usize::try_from(at).unwrap(), bytes)
}

/// On the card with flights on for this thread: the batches land with
/// `RAVANA_FETCH_WITH_FLIGHT` at 0 and on, over title buffers of their own.
/// Title memory is left byte for byte alike, each program's dwords in it
/// and the title's bytes beside them; with the switch on the batches with
/// one plan to fetch fetch nothing and merge from the copies, while the
/// batch with two plans to fetch and the plan past the copies' most fetch
/// once, as every batch does at 0, where the relay counts no batch and no
/// copies take a queue call.
#[test]
fn landings_merge_from_copies_with_flights_alike() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::memory::compare::kit(host).is_none() {
        return;
    }
    let Some(program) = Writer::made(host) else {
        return;
    };
    flights::force(true);
    let without = landed(host, &program, false, 0x5150_0090);
    let with = landed(host, &program, true, 0x5150_0091);
    flights::force(false);
    let (Some((left_without, made_without)), Some((left_with, made_with))) = (without, with) else {
        return;
    };
    assert_eq!(made_without, MADE[0], "at 0 every batch fetches, uncounted");
    assert_eq!(made_with, MADE[1], "with copies, one plan to fetch merges");
    let differing: Vec<(usize, u8, u8)> = left_with
        .iter()
        .zip(&left_without)
        .enumerate()
        .filter(|(_, (with, without))| with != without)
        .map(|(at, (&with, &without))| (at, with, without))
        .collect();
    assert!(
        differing.is_empty(),
        "title memory left alike: {} bytes differ, the first {:x?}",
        differing.len(),
        &differing[..differing.len().min(16)]
    );
    for writes in BATCHES.iter().flat_map(|batch| batch.iter()) {
        for &(_, store) in *writes {
            let (at, bytes) = stored(store);
            assert_eq!(left_with[at..at + bytes.len()], bytes[..]);
            assert_eq!(left_with[at - 1], 0x5A);
            assert_eq!(left_with[at + bytes.len()], 0x5A);
        }
    }
}
