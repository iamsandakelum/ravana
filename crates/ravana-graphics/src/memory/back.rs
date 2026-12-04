//! Writing back what shaders wrote, at stage 0. A copy without a card
//! side keeps, before the lists, a snapshot of the bytes of its declared
//! ranges; after them, each 64 KiB piece where the copy differs from its
//! snapshot is merged: a byte the shader changed while title memory still
//! holds what the snapshot does is the shader's, every other the title's,
//! and the runs that differ from title memory are put there. For copies
//! with card sides: before a submission's lists, what changed on the PC sides goes
//! across and the pieces sent are hashed anew, so the stored hashes tell
//! what the lists start from; a copy declared written for the first time
//! gets its hashes and is hashed whole. After the lists, the declared
//! ranges are compared, the pieces whose hashes changed come down, and
//! each is merged: bytes the card changed are the card's, every other
//! byte the title's, the PC side takes them all, the runs that differ from
//! title memory are put there, and the stretch goes up again with the
//! next send.

use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::card::Ranges;
use super::compare::{self, Pass};
use super::copy::Copy;
use super::factory::{self, Buffer, Kind};
use super::pieces;
use crate::host::Host;
use crate::list::host::HostList;
use crate::output::costs::{self, Cost, Part};

/// The bytes of the results area: one word per piece compared.
const RESULTS: u64 = 1 << 20;

/// The step the fetch buffer grows by.
const FETCH_STEP: u64 = 16 << 20;

/// The ranges declared written for the next submission: copy, from, to,
/// as offsets of the copy.
static DECLARED: Mutex<Vec<(Arc<Copy>, u64, u64)>> = Mutex::new(Vec::new());

/// The buffers the compare and the fetch use.
#[derive(Debug, Default)]
struct Area {
    /// The results on the card and their read-back twin.
    results: Option<(Buffer, Buffer)>,
    /// Where fetched pieces come down.
    fetch: Option<Buffer>,
}

/// The process's area.
static AREA: LazyLock<Mutex<Area>> = LazyLock::new(|| Mutex::new(Area::default()));

/// Declares `[address, address + length)` of `copy` written by shaders of
/// the next submission; nothing for a range outside it.
pub fn declare(copy: &Arc<Copy>, address: u64, length: u64) {
    if let Some((from, to)) = copy.declare(address, length) {
        DECLARED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((Arc::clone(copy), from, to));
    }
}

/// What a submission's lists must have compared after them: the declared
/// ranges, each copy's joined.
#[derive(Debug, Default)]
pub struct Plan {
    /// Each declared copy with a card side and its ranges, as offsets.
    declared: Vec<Ranges>,
    /// Each declared range of a copy without one, from its offset, with
    /// the bytes it held before the lists.
    snapshots: Vec<(Arc<Copy>, u64, Vec<u8>)>,
}

/// Runs `record` on a fresh PC list on the card and waits for it; false
/// when no list could be had or the run was not waited for.
fn run_on_card(host: &Host, record: impl FnOnce(&HostList)) -> bool {
    let Ok(mut list) = HostList::fresh(host) else {
        tracing::warn!(target: "d3d12", "no PC list for the copies' work on the card");
        return false;
    };
    record(&list);
    if let Err(error) = list.close() {
        crate::failure::fail(&format!(
            "the copies' work on the card was refused: {error}"
        ));
    }
    let ran = host.run_now(&[list.command_list()]);
    list.recycle();
    if let Err(error) = &ran {
        tracing::warn!(target: "d3d12", %error, "the copies' work on the card was not waited for");
    }
    ran.is_ok()
}

/// The pass over pieces `first` to `first + count` of `copy` in `mode`,
/// its results from word `result` on.
fn pass(copy: &Copy, mode: u32, (first, count): (u64, u64), result: u64) -> Pass {
    let (start, length) = copy.range();
    let narrow = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    Pass {
        mode,
        first: narrow(first),
        count: narrow(count),
        skew: narrow(pieces::skew(start)),
        size: narrow(length.div_ceil(16) * 16),
        result: narrow(result * 4),
    }
}

/// Before a submission's lists: the touched copies' changes sent, their
/// pieces hashed anew, and the copies first declared written given
/// hashes and hashed whole; the plan of what to compare after the lists.
/// The send, the hashing and the snapshots are each counted as their
/// part of preparing.
pub fn before(host: &Host) -> Plan {
    let declared = std::mem::take(&mut *DECLARED.lock().unwrap_or_else(PoisonError::into_inner));
    let hashing = Instant::now();
    let mut whole = Vec::new();
    for (copy, _, _) in declared.iter().filter(|(copy, _, _)| copy.card().is_some()) {
        if let Some((_, true)) = copy.hash_buffer(host)
            && !whole
                .iter()
                .any(|known: &Arc<Copy>| Arc::ptr_eq(known, copy))
        {
            whole.push(Arc::clone(copy));
        }
    }
    costs::add_part(Part::Rehash, hashing.elapsed());
    let sending = Instant::now();
    let sent = super::card::send(host);
    costs::add(Cost::Copies, sending.elapsed(), 0);
    costs::add_part(Part::Send, sending.elapsed());
    let rehashing = Instant::now();
    let mut rehash: Vec<Ranges> = Vec::new();
    for (copy, runs) in sent {
        if copy.hash_buffer_made().is_some() && !whole.iter().any(|known| Arc::ptr_eq(known, &copy))
        {
            let (start, length) = copy.range();
            rehash.push((Arc::clone(&copy), pieces::piece_runs(start, length, &runs)));
        }
    }
    for copy in whole {
        let (start, length) = copy.range();
        rehash.push((copy, vec![(0, pieces::count(start, length))]));
    }
    if let Some(kit) = compare::kit(host)
        && !rehash.is_empty()
    {
        run_on_card(host, |list| {
            for (copy, runs) in &rehash {
                let (Some(card), Some(hashes)) = (copy.card(), copy.hash_buffer_made()) else {
                    continue;
                };
                for &run in runs {
                    let addresses = (card.card.gpu, hashes, hashes);
                    unsafe { compare::record(kit, list.list(), pass(copy, 0, run, 0), addresses) };
                }
            }
        });
    }
    costs::add_part(Part::Rehash, rehashing.elapsed());
    let mut plan = Plan::default();
    let (sided, alone): (Vec<_>, Vec<_>) = declared
        .into_iter()
        .partition(|(copy, _, _)| copy.card().is_some());
    let snapping = Instant::now();
    for (copy, from, to) in alone {
        let held = copy.held(from, to);
        plan.snapshots.push((copy, from, held));
    }
    costs::add_part(Part::Snapshots, snapping.elapsed());
    for (copy, from, to) in sided {
        match plan
            .declared
            .iter_mut()
            .find(|(known, _)| Arc::ptr_eq(known, &copy))
        {
            Some((_, ranges)) => ranges.push((from, to)),
            None => plan.declared.push((copy, vec![(from, to)])),
        }
    }
    for (_, ranges) in &mut plan.declared {
        *ranges = pieces::join_ranges(ranges);
    }
    plan
}

/// The results buffers and the fetch buffer of at least `fetch` bytes,
/// made or grown as asked.
fn area(host: &Host, fetch: u64) -> Option<(Buffer, Buffer, Buffer)> {
    let mut area = AREA.lock().unwrap_or_else(PoisonError::into_inner);
    if area.results.is_none() {
        let card = factory::make(host, Kind::Unordered, RESULTS)?;
        let back = factory::make(host, Kind::ReadBack, RESULTS)?;
        area.results = Some((card, back));
    }
    if area.fetch.as_ref().is_none_or(|buffer| buffer.size < fetch) {
        area.fetch = Some(factory::make(
            host,
            Kind::ReadBack,
            fetch.next_multiple_of(FETCH_STEP),
        )?);
    }
    let (card, back) = area.results.clone()?;
    Some((card, back, area.fetch.clone()?))
}

/// After a submission's lists: the declared ranges compared, the pieces
/// whose hashes changed fetched and merged, and the copies done with
/// their ranges.
pub fn after(host: &Host, plan: &Plan) {
    for (copy, from, before) in &plan.snapshots {
        let (start, length) = copy.range();
        let to = from + before.len() as u64;
        if *from >= to {
            continue;
        }
        let (first, last) = pieces::holding(start, *from, to);
        for piece in first..=last {
            let (low, high) = pieces::span(start, length, piece);
            let (low, high) = (low.max(*from), high.min(to));
            let range =
                usize::try_from(low - from).unwrap_or(0)..usize::try_from(high - from).unwrap_or(0);
            costs::add(Cost::CopyBack, Duration::ZERO, high.saturating_sub(low));
            copy.merge_snapshot(low, &before[range]);
        }
        copy.done(&[(*from, to)]);
    }
    if plan.declared.is_empty() {
        return;
    }
    let Some(kit) = compare::kit(host) else {
        return;
    };
    let mut jobs: Vec<(Arc<Copy>, (u64, u64), u64)> = Vec::new();
    let mut words = 0_u64;
    for (copy, ranges) in &plan.declared {
        let (start, length) = copy.range();
        for run in pieces::piece_runs(start, length, ranges) {
            if (words + run.1) * 4 > RESULTS {
                break;
            }
            jobs.push((Arc::clone(copy), run, words));
            words += run.1;
        }
    }
    let Some((results, back, _)) = area(host, FETCH_STEP) else {
        return;
    };
    run_on_card(host, |list| {
        for (copy, run, word) in &jobs {
            let (Some(card), Some(hashes)) = (copy.card(), copy.hash_buffer_made()) else {
                continue;
            };
            let addresses = (card.card.gpu, hashes, results.gpu);
            unsafe { compare::record(kit, list.list(), pass(copy, 1, *run, *word), addresses) };
        }
    });
    run_on_card(host, |list| unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &results.resource, 0, words * 4);
    });
    let flags = std::ptr::with_exposed_provenance::<u32>(back.cpu);
    let mut flagged: Vec<(Arc<Copy>, u64)> = Vec::new();
    for (copy, (first, count), word) in &jobs {
        for index in 0..*count {
            let at = usize::try_from(word + index).unwrap_or(usize::MAX);
            let word = flags.wrapping_add(at);
            if unsafe { word.read() } & 1 != 0 {
                flagged.push((Arc::clone(copy), first + index));
            }
        }
    }
    fetch_and_merge(host, &flagged);
    for (copy, ranges) in &plan.declared {
        copy.done(ranges);
    }
}

/// Brings the `flagged` pieces down from their card sides and merges each
/// into its copy and title memory.
fn fetch_and_merge(host: &Host, flagged: &[(Arc<Copy>, u64)]) {
    if flagged.is_empty() {
        return;
    }
    let spans: Vec<(u64, u64)> = flagged
        .iter()
        .map(|(copy, piece)| {
            let (start, length) = copy.range();
            pieces::span(start, length, *piece)
        })
        .collect();
    let bytes: u64 = spans.iter().map(|(from, to)| to - from).sum();
    costs::add(Cost::CopyBack, Duration::ZERO, bytes);
    let Some((_, _, fetch)) = area(host, bytes) else {
        return;
    };
    let mut places = Vec::with_capacity(spans.len());
    let mut at = 0_u64;
    for &(from, to) in &spans {
        places.push(at);
        at += to - from;
    }
    run_on_card(host, |list| {
        for ((copy, _), (&(from, to), &place)) in flagged.iter().zip(spans.iter().zip(&places)) {
            if let Some(card) = copy.card() {
                let (target, source, length) = (&fetch.resource, &card.card.resource, to - from);
                let commands = list.list();
                unsafe { commands.CopyBufferRegion(target, place, source, from, length) };
            }
        }
    });
    for ((copy, _), (&(from, to), &place)) in flagged.iter().zip(spans.iter().zip(&places)) {
        let length = usize::try_from(to - from).unwrap_or(0);
        let start = fetch.cpu + usize::try_from(place).unwrap_or(0);
        let fetched = unsafe {
            std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(start), length)
        };
        copy.merge(from, fetched);
    }
}
