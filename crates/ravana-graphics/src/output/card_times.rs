//! The card's time by program, `RAVANA_CARD_TIMES=1`. Each PC list the
//! title's lists are recorded into stamps the card's clock whenever the
//! program its work runs changes, once ahead of the first piece of work
//! and once more as it closes, and resolves the stamps into a read-back
//! buffer of its own; once the card has run the list and it is reset, a
//! frame or two later, each stretch between two stamps is counted for
//! the program that ran in it, with its calls. A line a second tells the
//! forty programs the card spent longest on, each with its milliseconds
//! and calls a frame and its share of the card time measured. Besides the
//! title's programs and Ravana's passes, a list stamps its start, the
//! clamps ahead of its indirect executions and the upscaler's evaluation,
//! so the card's time between calls is told too; a lead-in list stamps
//! itself as such, apart from the start of the title's lists, and the
//! title's barriers before a list's first work stand as a stretch of their
//! own, so a list's start tells only what is left. The line counts the
//! lists started and the lead-ins a frame. Off, a call of work costs one
//! load of the switch.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP,
    ID3D12GraphicsCommandList, ID3D12QueryHeap,
};

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};
use crate::pipeline::host_build::HostPipeline;

/// Whether lists stamp the card's clock by program: `RAVANA_CARD_TIMES`,
/// only when 1.
static TIMES: Flag = Flag::new("RAVANA_CARD_TIMES", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread stamps the card's clock whatever the
    /// switch says.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The stamps a list takes at most; work past them counts with the last
/// stretch.
const MOST: u32 = 4096;

/// The bytes of one stamp.
const STAMP: u64 = 8;

/// The programs the line tells.
const TOLD: usize = 40;

/// A query heap and the read-back buffer its stamps are resolved into,
/// kept for the lists to come once one is done with them.
#[derive(Debug)]
struct Slab {
    /// The heap, [`MOST`] stamps.
    heap: ID3D12QueryHeap,
    /// The read-back buffer, a stamp's bytes each.
    back: Buffer,
}

/// What a stretch of a list's work runs: one of the title's programs, or
/// a pass of Ravana's own.
#[derive(Debug, Clone)]
pub enum Program {
    /// A title program, as the host pipeline made of it.
    Title(Arc<HostPipeline>),
    /// A pass of Ravana's own, by name.
    Own(&'static str),
    /// What a list records before its first work, by name: a stretch of
    /// its own while nothing but the list's start ran before it, nothing
    /// once the list's work began.
    Leading(&'static str),
}

/// The stretch a list's start runs, from its reset to what it records
/// first.
pub const LIST_START: &str = "list start";

/// The stretch a lead-in list runs: its uploads and the moves of the
/// copies its list names.
pub const LEAD_IN: &str = "lead-in";

/// The stretch of the title's barriers before a list's first work.
pub const FIRST_BARRIERS: &str = "title barriers before work";

/// The stretch of the title's barriers after a list's first work, up to
/// the work after them.
pub const BETWEEN_BARRIERS: &str = "title barriers between work";

impl Program {
    /// Whether it is `other`.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Title(this), Self::Title(that)) => Arc::ptr_eq(this, that),
            (Self::Own(this), Self::Own(that)) | (Self::Leading(this), Self::Leading(that)) => {
                this == that
            }
            _ => false,
        }
    }

    /// Its name in the line: the title program's stages and short hashes,
    /// or the pass's name.
    fn name(&self) -> String {
        match self {
            Self::Title(pipeline) => pipeline.name.clone(),
            Self::Own(name) | Self::Leading(name) => (*name).to_owned(),
        }
    }
}

/// Lists started and lead-ins stamped since the line last spoke.
static STARTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A list's stamps: its slab, the stamps taken so far and, for each
/// stretch from one stamp to the next, the program that ran in it and its
/// calls.
#[derive(Debug)]
pub struct Stamps {
    /// The slab.
    slab: Slab,
    /// Stamps taken.
    taken: u32,
    /// The stretches, the program of each and its calls.
    stretches: Vec<(Program, u64)>,
    /// The game's render phase of each stretch, `crate::phase::NONE` while
    /// phases are not told apart.
    phases: Vec<u16>,
    /// Whether the stamps were resolved as the list closed.
    resolved: bool,
}

/// Slabs given back.
static SLABS: Mutex<Vec<Slab>> = Mutex::new(Vec::new());

/// Ticks and calls by program since the last line.
static TOTALS: Mutex<Option<HashMap<String, (u64, u64)>>> = Mutex::new(None);

/// The longest list and the longest stretch of one program the card ran
/// since the last line, as [`Longest`] keeps them.
static LONGEST: Mutex<Longest> = Mutex::new(Longest::new());

/// The card's longest work since the last line: a list's ticks from its
/// first stamp to its last, and one stretch's ticks with its program and
/// calls, the items Windows asks the card to break off within its two
/// seconds once the game's window leaves the front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Longest {
    /// The longest list's ticks.
    pub list: u64,
    /// The longest stretch's ticks, program and calls.
    pub stretch: (u64, String, u64),
}

impl Default for Longest {
    fn default() -> Self {
        Self::new()
    }
}

impl Longest {
    /// Nothing measured yet.
    pub const fn new() -> Self {
        Self {
            list: 0,
            stretch: (0, String::new(), 0),
        }
    }

    /// Takes in a list of stamps `ticks` with its `stretches`, each with
    /// its program's name, ticks and calls.
    pub fn take_in(&mut self, ticks: &[u64], stretches: &[(String, u64, u64)]) {
        let first = ticks.iter().copied().find(|&tick| tick != 0);
        if let (Some(first), Some(&last)) = (first, ticks.last()) {
            self.list = self.list.max(last.saturating_sub(first));
        }
        if let Some((name, spent, calls)) = stretches.iter().max_by_key(|(_, spent, _)| *spent)
            && *spent > self.stretch.0
        {
            self.stretch = (*spent, name.clone(), *calls);
        }
    }
}

/// The card's ticks a millisecond, once read.
static TICKS: OnceLock<f64> = OnceLock::new();

/// Whether the line was given to the meter.
static TELLING: AtomicBool = AtomicBool::new(false);

/// Whether lists stamp the card's clock by program.
pub fn on() -> bool {
    #[cfg(test)]
    if TESTED.get() {
        return true;
    }
    TIMES.on()
}

/// A slab, one given back when there is, else made on `host`: none when
/// the device refuses one.
fn slab(host: &Host) -> Option<Slab> {
    if let Some(slab) = SLABS.lock().unwrap_or_else(PoisonError::into_inner).pop() {
        return Some(slab);
    }
    let description = D3D12_QUERY_HEAP_DESC {
        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
        Count: MOST,
        NodeMask: 0,
    };
    let mut heap: Option<ID3D12QueryHeap> = None;
    unsafe {
        host.device()
            .CreateQueryHeap(&raw const description, &raw mut heap)
    }
    .ok()?;
    let back = factory::make(host, Kind::ReadBack, u64::from(MOST) * STAMP)?;
    (back.cpu != 0).then_some(Slab { heap: heap?, back })
}

/// Whether `program` is stamped, the list's running stretch being
/// `running`: anything that is not [`Program::Leading`]; that while the
/// list's start or the same program runs, or nothing does.
fn leads(running: Option<&Program>, program: &Program) -> bool {
    if !matches!(program, Program::Leading(_)) {
        return true;
    }
    running.is_none_or(|running| running.same(&Program::Own(LIST_START)) || running.same(program))
}

/// What a barrier of the title's about to be recorded into a list whose
/// running stretch is `running` is stamped as: the barriers before the
/// list's first work while nothing but its start or such barriers ran in
/// it, else the barriers between work, so their time stands apart from
/// the work before and after them.
fn barrier_program(running: Option<&Program>) -> Program {
    let leading = Program::Leading(FIRST_BARRIERS);
    if leads(running, &leading) {
        leading
    } else {
        Program::Own(BETWEEN_BARRIERS)
    }
}

/// Before a barrier of the title's recorded into `list` on `host`, the
/// list's stamps `stamps`: stamped as [`barrier_program`] says.
pub fn barrier(host: &Host, list: &ID3D12GraphicsCommandList, stamps: &mut Option<Stamps>) {
    if !on() {
        return;
    }
    let running = stamps
        .as_ref()
        .and_then(|stamps| stamps.stretches.last())
        .map(|(running, _)| running);
    let program = barrier_program(running);
    work(host, list, stamps, program);
}

/// Before a piece of work of `program` recorded into `list` on `host`, the
/// list's stamps `stamps`: a stamp taken when the program changes, else
/// the call counted with the stretch running; a [`Program::Leading`] past
/// the list's first work left out. A lead-in's stamp is counted.
pub fn work(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    stamps: &mut Option<Stamps>,
    program: Program,
) {
    if !on() {
        return;
    }
    let running = stamps
        .as_ref()
        .and_then(|stamps| stamps.stretches.last())
        .map(|(running, _)| running);
    if !leads(running, &program) {
        return;
    }
    if program.same(&Program::Own(LEAD_IN)) {
        STARTS[1].fetch_add(1, Ordering::Relaxed);
    }
    if stamps.is_none() {
        let Some(slab) = slab(host) else {
            return;
        };
        *stamps = Some(Stamps {
            slab,
            taken: 0,
            stretches: Vec::new(),
            phases: Vec::new(),
            resolved: false,
        });
        if !TELLING.swap(true, Ordering::Relaxed) {
            crate::output::meter::add_speaker(speak);
        }
    }
    let Some(stamps) = stamps.as_mut() else {
        return;
    };
    let phase = stamp_phase();
    let same_phase = stamps.phases.last().is_none_or(|&last| last == phase);
    if let Some((running, calls)) = stamps.stretches.last_mut()
        && ((running.same(&program) && same_phase) || stamps.taken + 1 >= MOST)
    {
        *calls += 1;
        return;
    }
    unsafe { list.EndQuery(&stamps.slab.heap, D3D12_QUERY_TYPE_TIMESTAMP, stamps.taken) };
    stamps.taken += 1;
    stamps.stretches.push((program, 1));
    stamps.phases.push(phase);
}

/// As `list`, on `host`, opens for recording, its stamps `stamps`: the
/// start stamped as Ravana's own [`LIST_START`], so the card's time from
/// the list's start to its first call is told, and counted; nothing with
/// card times off.
pub fn begun(host: &Host, list: &ID3D12GraphicsCommandList, stamps: &mut Option<Stamps>) {
    if !on() {
        return;
    }
    STARTS[0].fetch_add(1, Ordering::Relaxed);
    work(host, list, stamps, Program::Own(LIST_START));
}

/// As `list` closes, its stamps `stamps`: a last stamp ending the last
/// stretch, and every stamp resolved into the read-back buffer.
pub fn close(list: &ID3D12GraphicsCommandList, stamps: &mut Option<Stamps>) {
    let Some(stamps) = stamps
        .as_mut()
        .filter(|stamps| stamps.taken > 0 && !stamps.resolved)
    else {
        return;
    };
    unsafe { list.EndQuery(&stamps.slab.heap, D3D12_QUERY_TYPE_TIMESTAMP, stamps.taken) };
    stamps.taken += 1;
    unsafe {
        list.ResolveQueryData(
            &stamps.slab.heap,
            D3D12_QUERY_TYPE_TIMESTAMP,
            0,
            stamps.taken,
            &stamps.slab.back.resource,
            0,
        );
    }
    stamps.resolved = true;
}

/// The ticks of each stretch between the stamps `ticks`, the stretch's
/// program and calls from `stretches`: a stretch whose stamps were never
/// written or run backwards counts nothing.
pub fn stretches(ticks: &[u64], stretches: &[(String, u64)]) -> Vec<(String, u64, u64)> {
    stretches
        .iter()
        .zip(ticks.windows(2))
        .filter(|(_, pair)| pair[0] != 0 && pair[1] >= pair[0])
        .map(|((name, calls), pair)| (name.clone(), pair[1] - pair[0], *calls))
        .collect()
}

/// Once the card has run the list whose stamps are `stamps`, as it is
/// reset: each stretch counted for its program, the slab kept for the
/// lists to come.
pub fn landed(stamps: Stamps) {
    if stamps.resolved && stamps.taken > 1 {
        let count = usize::try_from(stamps.taken).unwrap_or(0);
        let at = std::ptr::with_exposed_provenance::<u64>(stamps.slab.back.cpu);
        let ticks: Vec<u64> = (0..count)
            .map(|index| unsafe { at.wrapping_add(index).read_volatile() })
            .collect();
        let named: Vec<(String, u64)> = stamps
            .stretches
            .iter()
            .map(|(program, calls)| (program.name(), *calls))
            .collect();
        let spans = stretches(&ticks, &named);
        LONGEST
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take_in(&ticks, &spans);
        let mut totals = TOTALS.lock().unwrap_or_else(PoisonError::into_inner);
        let totals = totals.get_or_insert_with(HashMap::new);
        for (name, spent, calls) in spans {
            let total = totals.entry(name).or_default();
            total.0 += spent;
            total.1 += calls;
        }
        phase_ticks(&ticks, &stamps.phases);
    }
    let mut slabs = SLABS.lock().unwrap_or_else(PoisonError::into_inner);
    slabs.push(stamps.slab);
}

/// Gives the slab of `stamps`, a list's let go before the card ran what
/// they stamp, back for the lists to come, counting nothing: its query
/// heap stays, as a list recorded with it may still name it.
pub fn give_back(stamps: Stamps) {
    SLABS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(stamps.slab);
}

/// The query heap of `stamps`, by its address, for the tests.
#[cfg(test)]
pub fn heap_of(stamps: &Stamps) -> usize {
    windows::core::Interface::as_raw(&stamps.slab.heap).addr()
}

/// The slabs kept for the lists to come, for the tests.
#[cfg(test)]
pub fn kept() -> usize {
    SLABS.lock().unwrap_or_else(PoisonError::into_inner).len()
}

/// The `told` programs of `totals` the card spent longest on, longest first.
pub fn top<S: std::hash::BuildHasher>(
    totals: &HashMap<String, (u64, u64), S>,
    told: usize,
) -> Vec<(&str, u64, u64)> {
    let mut all: Vec<(&str, u64, u64)> = totals
        .iter()
        .map(|(name, &(ticks, calls))| (name.as_str(), ticks, calls))
        .collect();
    all.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    all.truncate(told);
    all
}

/// Says, a frame over the second's `frames`, the forty programs the card
/// spent longest on with their milliseconds, calls and share of the card
/// time measured, and the lists started and lead-ins stamped; nothing in a
/// second with none.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's ticks, calls and frames are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counted = STARTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let Some(totals) = TOTALS.lock().unwrap_or_else(PoisonError::into_inner).take() else {
        return;
    };
    let all: u64 = totals.values().map(|&(ticks, _)| ticks).sum();
    if all == 0 {
        return;
    }
    let ticks_in_a_ms = ticks_in_a_ms();
    let frames = frames.max(1) as f64;
    let [starts, lead_ins] = counted.map(|count| count as f64 / frames);
    let rows: Vec<String> = top(&totals, TOLD)
        .into_iter()
        .map(|(name, ticks, calls)| {
            format!(
                "{name}: {:.2} ms {:.1} calls {:.1}%",
                ticks as f64 / ticks_in_a_ms / frames,
                calls as f64 / frames,
                ticks as f64 * 100.0 / all as f64
            )
        })
        .collect();
    tracing::info!(target: "d3d12", card_ms = format_args!("{:.1}", all as f64 / ticks_in_a_ms / frames), programs = totals.len(), starts = format_args!("{starts:.1}"), lead_ins = format_args!("{lead_ins:.1}"), top = %rows.join("; "), "the card's time by program, a frame (RAVANA_CARD_TIMES)");
    let longest = std::mem::take(&mut *LONGEST.lock().unwrap_or_else(PoisonError::into_inner));
    let (stretch, program, calls) = longest.stretch;
    tracing::info!(target: "d3d12", list_ms = format_args!("{:.1}", longest.list as f64 / ticks_in_a_ms), stretch_ms = format_args!("{:.1}", stretch as f64 / ticks_in_a_ms), program = %program, calls, "the card's longest list and longest stretch of one program in the second (RAVANA_CARD_TIMES)");
}

/// The card's clock ticks in a millisecond, read from the host's queue
/// once it answers; 1, kept for no later asking, while there is no host to
/// ask or it does not answer.
#[expect(
    clippy::cast_precision_loss,
    reason = "a clock's frequency is far below 2^52"
)]
pub fn ticks_in_a_ms() -> f64 {
    if let Some(&ticks) = TICKS.get() {
        return ticks;
    }
    let Some(frequency) =
        crate::host::made().and_then(|host| unsafe { host.queue().GetTimestampFrequency() }.ok())
    else {
        return 1.0;
    };
    *TICKS.get_or_init(|| frequency as f64 / 1_000.0)
}

/// The phase a stamp taken now belongs to: that of the call this thread
/// applies while phases are told apart, else none.
fn stamp_phase() -> u16 {
    if crate::phase::on() {
        crate::phase::applied()
    } else {
        crate::phase::NONE
    }
}

/// Adds each stretch's ticks between the stamps `ticks` to the phase
/// `phases` names for it; a stretch whose stamps were never written or
/// run backwards adds nothing.
fn phase_ticks(ticks: &[u64], phases: &[u16]) {
    for (pair, &phase) in ticks.windows(2).zip(phases) {
        if pair[0] != 0 && pair[1] >= pair[0] {
            crate::phase::card(phase, pair[1] - pair[0]);
        }
    }
}

#[cfg(test)]
mod tests;
