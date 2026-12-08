//! Keeps the card's clocks up between the title's submissions,
//! `RAVANA_CARD_AWAKE`: on unless 0, as the spec's launcher runs it;
//! `turns` keeps it on and off by turns of 20 seconds, said at each change,
//! so one run can compare the two. The card stands idle between
//! submissions while the processor makes the next, some fifty times a frame
//! for a few milliseconds each, and the driver takes that for a light load
//! and lowers the clocks, so what comes next starts slow. One group of 64
//! threads counting on a compute queue of its own, about 2 ms a dispatch at
//! full clocks and at most two in flight, takes one or two of the card's
//! wave slots and leaves it never idle. Nothing is sent once no submission
//! has gone for a quarter of a second, a title standing still, nor, with
//! host ray-tracing structures and unless `RAVANA_CARD_AWAKE_ASIDE=0`,
//! while structure work sent to the card has not landed, as work waiting on
//! a queue of Ravana's beside a long build has Windows ask the card to give
//! way, which a build may not do in time.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule, Text};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_QUEUE_DESC, D3D12_COMMAND_QUEUE_PRIORITY_NORMAL,
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_FENCE_FLAG_NONE, D3D12_SHADER_BYTECODE,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12RootSignature,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// How the card is kept awake: `RAVANA_CARD_AWAKE`, on unless 0, by turns
/// with `turns`.
static AWAKE: Text = Text::new("RAVANA_CARD_AWAKE");

/// Whether nothing is sent while ray-tracing structure work is in flight:
/// `RAVANA_CARD_AWAKE_ASIDE`, on unless 0.
static ASIDE: Flag = Flag::new("RAVANA_CARD_AWAKE_ASIDE", Rule::OnUnlessZero);

/// The counting program: each of 64 threads steps a number 400,000 times
/// and stores it, about 2 ms at full clocks.
const SOURCE: &str = r#"
#define ROOT "UAV(u0)"
RWByteAddressBuffer tally : register(u0);
[RootSignature(ROOT)]
[numthreads(64, 1, 1)]
void main(uint3 thread : SV_DispatchThreadID)
{
    uint number = thread.x;
    [loop] for (uint step = 0; step < 400000u; step++)
    {
        number = number * 1664525u + 1013904223u;
    }
    tally.Store(thread.x * 4u, number);
}
"#;

/// The bytes of the buffer the threads store into.
const TALLY_BYTES: u64 = 256;

/// How long after the last submission the card is still kept busy.
const IDLE_AFTER_MS: u64 = 250;

/// How long a turn lasts with `turns`.
const SWITCH_EVERY_MS: u64 = 20_000;

/// The dispatches in flight at most.
const IN_FLIGHT: u64 = 2;

/// How long the thread sleeps while the card is not to be kept busy.
const IDLE: Duration = Duration::from_millis(2);

/// The longest wait for a dispatch in flight, after which the device is
/// asked whether it is still there.
const LONGEST_WAIT_MS: u32 = 1000;

/// How the card is kept awake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keeping {
    /// Never.
    Never,
    /// While the title submits.
    Always,
    /// While the title submits, in every other turn.
    ByTurns,
}

/// How the switch's text `text` keeps the card awake: never at `0`, by
/// turns at `turns`, else always.
fn keeping_of(text: Option<&str>) -> Keeping {
    match text.map(str::trim) {
        Some("0") => Keeping::Never,
        Some("turns") => Keeping::ByTurns,
        _ => Keeping::Always,
    }
}

/// How the card is kept awake, as [`AWAKE`] says.
fn keeping() -> Keeping {
    keeping_of(AWAKE.get())
}

/// The milliseconds since the first time they were asked.
fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let start = START.get_or_init(Instant::now);
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// When the title last submitted, in [`now_ms`] plus one; 0 for never.
static LAST: AtomicU64 = AtomicU64::new(0);

/// The start of the thread that keeps the card busy, once.
static STARTED: Once = Once::new();

/// Whether the card is to be kept busy now: a submission went within the
/// last quarter second, by turns the turn is an odd one, and nothing
/// stands it aside ([`aside`]).
fn wanted() -> bool {
    let (last, now) = (LAST.load(Ordering::Relaxed), now_ms());
    last != 0
        && now + 1 < last + IDLE_AFTER_MS
        && (keeping() != Keeping::ByTurns || now / SWITCH_EVERY_MS % 2 == 1)
        && !aside()
}

/// Whether the keep-awake work stands aside now: with
/// `RAVANA_CARD_AWAKE_ASIDE` and host ray-tracing structures, while
/// structure work sent to the card has not landed.
fn aside() -> bool {
    aside_for(
        ASIDE.on(),
        crate::structures::on(),
        crate::list::flights::structure,
    )
}

/// Whether the keep-awake work stands aside with the switch `on`, host
/// structures `built` and `flying` telling the structure work in flight:
/// while some is, where both hold; `flying` asked only then.
fn aside_for(on: bool, built: bool, flying: impl FnOnce() -> u64) -> bool {
    on && built && flying() > 0
}

/// Notes that a submission of the title's went to the card: the thread
/// that keeps the card busy starts the first time, and by turns each
/// change of turn is said.
pub fn submitted() {
    let keeping = keeping();
    if keeping == Keeping::Never {
        return;
    }
    let now = now_ms();
    let before = LAST.swap(now + 1, Ordering::Relaxed);
    if keeping == Keeping::ByTurns
        && before.saturating_sub(1) / SWITCH_EVERY_MS != now / SWITCH_EVERY_MS
    {
        tracing::info!(target: "d3d12", on = now / SWITCH_EVERY_MS % 2 == 1, "the card is kept awake by turns (RAVANA_CARD_AWAKE=turns)");
    }
    STARTED.call_once(start);
}

/// Starts the thread that keeps the host device's card busy for the run;
/// none for a software device, which has no clocks to keep up.
fn start() {
    static NEVER: AtomicBool = AtomicBool::new(false);
    let Some(host) = crate::host::made().filter(|host| !host.software()) else {
        return;
    };
    let started = std::thread::Builder::new()
        .name(String::from("ravana-card-awake"))
        .spawn(move || {
            if let Err(error) = keep(host, &wanted, &NEVER) {
                tracing::warn!(target: "d3d12", %error, "the keep-alive could not start, so the card may slow between submissions");
            }
        });
    match started {
        Ok(_) => {
            tracing::info!(target: "d3d12", turns = keeping() == Keeping::ByTurns, "the card is kept awake between the title's submissions (RAVANA_CARD_AWAKE)");
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the thread keeping the card awake could not start");
        }
    }
}

/// What keeps the card busy: the counting program on a compute queue of
/// its own, two lists that each dispatch it once, the fence counting the
/// dispatches, and what the lists name, kept while they may run.
struct Counting {
    /// The queue.
    queue: ID3D12CommandQueue,
    /// The two lists, sent by turns.
    lists: [Option<ID3D12CommandList>; 2],
    /// The fence each dispatch signals.
    fence: ID3D12Fence,
    /// The allocator the lists were recorded from.
    _allocator: ID3D12CommandAllocator,
    /// The program's pipeline.
    _pipeline: ID3D12PipelineState,
    /// The program's root signature.
    _root: ID3D12RootSignature,
    /// The buffer the threads store into.
    _tally: Buffer,
}

/// The counting program's bytecode, compiled the first time it is asked
/// for; why it did not compile.
fn program() -> Result<&'static [u8], String> {
    static CODE: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();
    CODE.get_or_init(|| {
        ravana_d3d::compile_hlsl(SOURCE, "main", "cs_5_1").map_err(|error| error.to_string())
    })
    .as_deref()
    .map_err(Clone::clone)
}

/// The counting program, its lists and its queue on the device of `host`.
fn counting(host: &Host) -> Result<Counting, String> {
    let device = host.device();
    let code = program()?;
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, code) }.map_err(|error| error.message())?;
    let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    let made: windows::core::Result<ID3D12PipelineState> =
        unsafe { device.CreateComputePipelineState(&raw const description) };
    drop(std::mem::ManuallyDrop::into_inner(
        description.pRootSignature,
    ));
    let pipeline = made.map_err(|error| error.message())?;
    let queue_description = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
        Priority: D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0,
        ..Default::default()
    };
    let queue: ID3D12CommandQueue =
        unsafe { device.CreateCommandQueue(&raw const queue_description) }
            .map_err(|error| error.message())?;
    crate::removal::name(&queue, || String::from("the keep-awake queue"));
    let tally = factory::make(host, Kind::Unordered, TALLY_BYTES)
        .ok_or_else(|| String::from("no card buffer for the counting program"))?;
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COMPUTE) }
            .map_err(|error| error.message())?;
    let list = || -> windows::core::Result<Option<ID3D12CommandList>> {
        let list: ID3D12GraphicsCommandList = unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &allocator, &pipeline)
        }?;
        crate::removal::name(&list, || String::from("a keep-awake list"));
        unsafe { list.SetComputeRootSignature(&root) };
        unsafe { list.SetComputeRootUnorderedAccessView(0, tally.gpu) };
        unsafe { list.Dispatch(1, 1, 1) };
        unsafe { list.Close() }?;
        Ok(Some(list.cast::<ID3D12CommandList>()?))
    };
    let lists = [
        list().map_err(|error| error.message())?,
        list().map_err(|error| error.message())?,
    ];
    let fence: ID3D12Fence =
        unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.map_err(|error| error.message())?;
    Ok(Counting {
        queue,
        lists,
        fence,
        _allocator: allocator,
        _pipeline: pipeline,
        _root: root,
        _tally: tally,
    })
}

/// Keeps the card of `host` busy while `wanted` says so, until `stop`:
/// the counting program sent again as soon as fewer than two are in
/// flight, and, at the stop, what was sent waited for; the dispatches
/// sent, or why the card could not be kept busy.
fn keep(host: &Host, wanted: &dyn Fn() -> bool, stop: &AtomicBool) -> Result<u64, String> {
    let counting = counting(host)?;
    let event =
        unsafe { CreateEventW(None, false, false, None) }.map_err(|error| error.message())?;
    let mut sent = 0_u64;
    let mut failed = None;
    while !stop.load(Ordering::Relaxed) {
        if !wanted() {
            std::thread::sleep(IDLE);
            continue;
        }
        if sent >= IN_FLIGHT && unsafe { counting.fence.GetCompletedValue() } + IN_FLIGHT <= sent {
            let resumed = unsafe { counting.fence.SetEventOnCompletion(sent - 1, event) }
                .map(|()| unsafe { WaitForSingleObject(event, LONGEST_WAIT_MS) })
                .and_then(|_| unsafe { host.device().GetDeviceRemovedReason() });
            if let Err(error) = resumed {
                failed = Some(error.message());
                break;
            }
            continue;
        }
        let turn = usize::from(sent % 2 == 1);
        unsafe {
            counting
                .queue
                .ExecuteCommandLists(&counting.lists[turn..=turn]);
        }
        sent += 1;
        if let Err(error) = unsafe { counting.queue.Signal(&counting.fence, sent) } {
            failed = Some(error.message());
            break;
        }
    }
    if unsafe { counting.fence.GetCompletedValue() } < sent
        && unsafe { counting.fence.SetEventOnCompletion(sent, event) }.is_ok()
    {
        let _ = unsafe { WaitForSingleObject(event, LONGEST_WAIT_MS * 5) };
    }
    let _ = unsafe { CloseHandle(event) };
    failed.map_or(Ok(sent), Err)
}

#[cfg(test)]
mod tests;
