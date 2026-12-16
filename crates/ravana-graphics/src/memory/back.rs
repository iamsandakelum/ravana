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
//! next send. With flights a landing's fetched pieces are cut where 64 KiB
//! blocks of title memory end, put in order of their blocks, those of one
//! block in the order given, and merged in jobs of about 256 KiB that end
//! where a block ends, on the relay and its landing helpers, as the spec
//! lands, `RAVANA_LAND`; a block is one job's alone, so the pieces two
//! copies hold of the same title memory still go in in order.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12GraphicsCommandList};

use super::card::Ranges;
use super::compare::{self, Pass};
use super::copy::Copy;
use super::factory::{self, Buffer, Kind};
use super::pieces;
use crate::host::Host;
use crate::list::host::HostList;
use crate::output::costs::{self, Cost, Part};

/// Whether a landing's fetched pieces are merged in jobs on the landing
/// helpers: `RAVANA_LAND`, on unless 0.
static LAND: Flag = Flag::new("RAVANA_LAND", Rule::OnUnlessZero);

/// The unit pieces are landed in: 64 KiB of title memory, a block of the
/// guards.
const LAND_BLOCK: u64 = 64 << 10;

/// About this many bytes to a landing job.
const LAND_JOB: u64 = 256 << 10;

/// Landing jobs since the meter last spoke.
static LAND_JOBS: AtomicU64 = AtomicU64::new(0);

/// A part of a fetched piece to land: its place among the flagged
/// pieces, its first byte and its end as offsets in its copy, and where
/// its bytes lie in the fetch.
pub type LandPart = (usize, u64, u64, u64);

/// A fetched piece as a landing orders it: its copy's first title
/// address, and its first byte and its end as offsets in the copy.
pub type Spot = (u64, u64, u64);

/// The bytes of the results area: one word per piece compared.
const RESULTS: u64 = 1 << 20;

/// The step the fetch buffer grows by.
const FETCH_STEP: u64 = 16 << 20;

/// The most MiB the snapshot buffers kept for the next submissions hold,
/// spec 01 3.18: `RAVANA_SNAPSHOTS_KEPT_MB`, the PC's memory tier's unless
/// set.
static SNAPSHOTS_KEPT_MB: Number = Number::new("RAVANA_SNAPSHOTS_KEPT_MB");

/// The most bytes the snapshot buffers kept hold on a PC of `tier`, `asked`
/// MiB when set: 512 MiB, or 64 MiB with 16 GiB of memory or less.
fn snapshots_most_for(tier: ravana_sys::memory::Tier, asked: Option<i64>) -> usize {
    let mib = asked
        .and_then(|mib| u64::try_from(mib).ok())
        .unwrap_or(ravana_sys::memory::Tiered::of(tier).snapshots_kept.0);
    usize::try_from(mib)
        .unwrap_or(usize::MAX)
        .saturating_mul(1 << 20)
}

/// Whether a buffer of `adding` bytes is kept beside kept ones `holding`
/// bytes, `most` kept at most.
const fn keeps(holding: usize, adding: usize, most: usize) -> bool {
    holding.saturating_add(adding) <= most
}

/// Whether the snapshots of what copies without a card side hold under
/// their declared ranges are taken, and compared once the lists have run,
/// on the helper threads in pieces of about [`WIDE_PIECE`] bytes:
/// `RAVANA_WIDE_BACK`, on unless 0. One thread took and compared them range
/// by range, bound by one core's memory speed, where the ranges left with
/// the processor are many and small.
static WIDE_BACK: Flag = Flag::new("RAVANA_WIDE_BACK", Rule::OnUnlessZero);

/// The bytes of one piece of wide snapshot or compare work.
const WIDE_PIECE: usize = 1 << 20;

/// Snapshot buffers given back, for the next snapshots.
static SNAPSHOTS: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());

/// Bytes snapshotted on the processor since the last line.
static SNAPSHOTTED: AtomicU64 = AtomicU64::new(0);

/// Bytes of snapshots compared on the processor since the last line.
static COMPARED: AtomicU64 = AtomicU64::new(0);

/// Bytes of snapshots that differed and were merged since the last line.
static MERGED: AtomicU64 = AtomicU64::new(0);

/// Pieces compared on the card since the last line.
static CARD_PIECES: AtomicU64 = AtomicU64::new(0);

/// Pieces fetched from the card since the last line.
static FETCHED: AtomicU64 = AtomicU64::new(0);

/// Bytes fetched from the card since the last line.
static FETCHED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Fetches made, each one list bringing pieces down, since the last meter
/// second and in all.
static FETCHES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Since the last line: blocks landed in through Ravana's own views, and
/// those the copy that alone landed there was noted up to date with.
static LANDED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Pieces landed through own views and at the game's address, at the last
/// line, for its differences.
static LANDINGS_SEEN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether what shaders write into write-combined memory stays on the
/// card, spec 01 3.11: `RAVANA_WC_NO_BACK`, on unless 0.
static WC_NO_BACK: Flag = Flag::new("RAVANA_WC_NO_BACK", Rule::OnUnlessZero);

/// The least size, in KiB, of a copy whose shaders' writes stay on the
/// card: `RAVANA_WC_NO_BACK_MIN_KB`, else 1,024.
static WC_NO_BACK_MIN_KB: Number = Number::new("RAVANA_WC_NO_BACK_MIN_KB");

/// The least size of such a copy when the switch is unset.
const WC_NO_BACK_LEAST: u64 = 1 << 20;

/// Whether a copy whose shaders' writes stay on the card keeps stores from
/// then on: `RAVANA_WC_KEEP_STORES=1`; off, its refreshes take whole runs.
static WC_KEEP_STORES: Flag = Flag::new("RAVANA_WC_KEEP_STORES", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, that copies whose writes
    /// stay on the card keep stores, whatever the switch says.
    static KEEP_FORCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Has copies whose writes stay on the card keep stores for the calling
/// test's thread, whatever the switch says; false goes back to it.
#[cfg(test)]
pub fn force_keep_stores(on: bool) {
    KEEP_FORCED.set(on);
}

/// Whether copies whose shaders' writes stay on the card keep stores.
fn keeps_left_stores() -> bool {
    #[cfg(test)]
    if KEEP_FORCED.get() {
        return true;
    }
    WC_KEEP_STORES.on()
}

/// Whether the compare after a submission's lists also stores the hashes
/// it finds, spec 03 3.8's mode 2: `RAVANA_COMPARE_STORES`, on unless 0.
static COMPARE_STORES: Flag = Flag::new("RAVANA_COMPARE_STORES", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on whether compares store
    /// their hashes: 0 as the switch says, 1 not, 2 they do.
    static STORES_FORCED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// Has the compares of the calling test's thread store their hashes or
/// not, whatever the switch says; none goes back to it.
#[cfg(test)]
pub fn force_compare_stores(stores: Option<bool>) {
    STORES_FORCED.set(stores.map_or(0, |stores| 1 + u8::from(stores)));
}

/// The compare's mode after a submission's lists, spec 03 3.8: 2,
/// flagging the pieces that changed and storing their hashes, so that each
/// compare flags exactly what changed since the one before it, however
/// late its pieces are fetched, and a landing that leaves the card side
/// as it is sends nothing back up; 1, flagging alone, with
/// `RAVANA_COMPARE_STORES=0`.
fn after_mode() -> u32 {
    #[cfg(test)]
    if let Some(forced) = STORES_FORCED.get().checked_sub(1) {
        return if forced == 1 { 2 } else { 1 };
    }
    if COMPARE_STORES.on() { 2 } else { 1 }
}

/// Bytes declared written in write-combined memory and left on the card
/// since the last line.
static LEFT_ON_CARD: AtomicU64 = AtomicU64::new(0);

/// Bytes declared written in write-combined memory and left on the card
/// in all.
static LEFT_ON_CARD_TOTAL: AtomicU64 = AtomicU64::new(0);

/// Whether the lines are said each meter second.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// A buffer for a snapshot of `len` bytes: a kept one large enough when
/// there is one, else a new one.
fn snapshot_buffer(len: usize) -> Vec<u8> {
    let mut kept = SNAPSHOTS.lock().unwrap_or_else(PoisonError::into_inner);
    let found = kept.iter().position(|buffer| buffer.capacity() >= len);
    found.map_or_else(|| Vec::with_capacity(len), |at| kept.swap_remove(at))
}

/// Keeps `buffer` for the next snapshots while the kept ones stay within
/// what the switch or the PC's memory tier keeps, 512 MiB or 64 MiB; else
/// it goes.
fn give_back_snapshot(buffer: Vec<u8>) {
    let most = snapshots_most_for(ravana_sys::memory::tier(), SNAPSHOTS_KEPT_MB.get());
    let mut kept = SNAPSHOTS.lock().unwrap_or_else(PoisonError::into_inner);
    let holding: usize = kept.iter().map(Vec::capacity).sum();
    if keeps(holding, buffer.capacity(), most) {
        kept.push(buffer);
    }
}

/// Lets go of the snapshot buffers kept while the PC is `short` of memory,
/// on a PC whose memory tier asks for it, 16 GiB or less: the bytes let
/// go.
pub fn drain_snapshots(short: bool) -> usize {
    if !short || !ravana_sys::memory::tiered().snapshots_kept.1 {
        return 0;
    }
    give_snapshots()
}

/// Lets go of every snapshot buffer kept, whatever the PC's memory, as
/// Windows refused the game a commit: the bytes let go.
pub(crate) fn give_snapshots() -> usize {
    let gone = std::mem::take(&mut *SNAPSHOTS.lock().unwrap_or_else(PoisonError::into_inner));
    gone.iter().map(Vec::capacity).sum()
}

/// `bytes` in megabytes.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's bytes are far below 2^52"
)]
fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1_u32 << 20)
}

/// Says once a meter second what looking for shaders' writes took, when
/// it took anything: on the processor, the bytes snapshotted, compared
/// and merged; on the card, the pieces compared and those fetched; the
/// milliseconds a frame of `frames` the landings' copying back spent in
/// its parts; and what landings took from copies made with their flights.
fn speak(frames: u64, _long: bool) {
    with_flight::speak(frames);
    let take = |counter: &AtomicU64| counter.swap(0, Ordering::Relaxed);
    let (snapshotted, compared, merged) = (take(&SNAPSHOTTED), take(&COMPARED), take(&MERGED));
    if snapshotted + compared > 0 {
        tracing::info!(target: "d3d12", snapshotted_mb = format_args!("{:.1}", megabytes(snapshotted)), compared_mb = format_args!("{:.1}", megabytes(compared)), merged_mb = format_args!("{:.1}", megabytes(merged)), "shader writes looked for on the processor");
    }
    let left = take(&LEFT_ON_CARD);
    if left > 0 {
        tracing::info!(target: "d3d12", left_mb = format_args!("{:.1}", megabytes(left)), "shader writes declared in write-combined memory left on the card");
    }
    let (pieces, fetched, bytes) = (take(&CARD_PIECES), take(&FETCHED), take(&FETCHED_BYTES));
    let lists = take(&FETCHES[0]);
    let jobs = take(&LAND_JOBS);
    if pieces > 0 {
        tracing::info!(target: "d3d12", pieces, fetched, fetch_lists = lists, fetched_mb = format_args!("{:.1}", megabytes(bytes)), land_jobs = jobs, "pieces compared on the card");
    }
    let [fetching, merging, snapshots] = BACK_PARTS
        .each_ref()
        .map(|total| total.swap(0, Ordering::Relaxed));
    if fetching + merging + snapshots > 0 {
        let ms = |micros: u64| format!("{:.1}", millis_a_frame(micros, frames));
        tracing::info!(target: "d3d12", fetching_ms = ms(fetching), merging_ms = ms(merging), snapshots_ms = ms(snapshots), "the copying back of landings, a frame: fetching pieces from the card and waiting for them, merging them, and merging copies without a card side from their snapshots");
    }
    let (own, direct) = ravana_watch::merge::counts();
    let own_pieces = own.saturating_sub(LANDINGS_SEEN[0].swap(own, Ordering::Relaxed));
    let direct_pieces = direct.saturating_sub(LANDINGS_SEEN[1].swap(direct, Ordering::Relaxed));
    let (beside, held) = (take(&LANDED[0]), take(&LANDED[1]));
    if own_pieces + direct_pieces > 0 {
        tracing::info!(target: "d3d12", own_view = own_pieces, at_the_title = direct_pieces, blocks_beside = beside, blocks_held = held, "pieces landed through Ravana's own views and at the title's address, and blocks landed beside the guards, held by the copy that landed them");
    }
}

/// A range of a copy that shaders of a list write: the copy, and the
/// range as offsets of it.
pub type Declared = (Arc<Copy>, u64, u64);

/// The most results buffers kept for compares to come.
const SPARE_RESULTS: usize = 8;

/// Since the line: the microseconds a landing's copying back spent
/// fetching pieces from the card, waited for, merging what was fetched,
/// and merging the copies without a card side from their snapshots.
static BACK_PARTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// `micros` microseconds as milliseconds a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's microseconds are far below 2^52"
)]
fn millis_a_frame(micros: u64, frames: u64) -> f64 {
    micros as f64 / frames.max(1) as f64 / 1000.0
}

/// Adds the microseconds since `since` to [`BACK_PARTS`] at `part`.
fn spent_since(part: usize, since: Instant) {
    if let Some(total) = BACK_PARTS.get(part) {
        total.fetch_add(
            u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }
}

/// The buffers the compares and the fetch use.
#[derive(Debug, Default)]
struct Area {
    /// Results buffers kept for compares to come; a submission's compare
    /// holds one of its own until its results are read, as with flights the
    /// next one's may run before.
    spare: Vec<Buffer>,
    /// Where fetched pieces come down; only the landing reads it.
    fetch: Option<Buffer>,
}

/// The process's area.
static AREA: LazyLock<Mutex<Area>> = LazyLock::new(|| Mutex::new(Area::default()));

/// Whether what shaders write into `copy` stays on the card, spec 01
/// 3.11: a copy with a card side of 1 MiB or more, or the switch's size,
/// that write-combined memory holds all of, which the game's processor
/// writes and its card reads and never the other way; unless
/// `RAVANA_WC_NO_BACK` is 0.
fn left_on_card(copy: &Copy) -> bool {
    let least = WC_NO_BACK_MIN_KB
        .get()
        .and_then(|kib| u64::try_from(kib).ok())
        .map_or(WC_NO_BACK_LEAST, |kib| kib << 10);
    WC_NO_BACK.on() && copy.combined() && copy.card().is_some() && copy.range().1 >= least
}

/// The bytes declared written in write-combined memory and left on the
/// card so far.
pub fn left_total() -> u64 {
    LEFT_ON_CARD_TOTAL.load(Ordering::Relaxed)
}

/// `[address, address + length)` of `copy` declared written by shaders, as
/// offsets; none for a range outside the copy, and none for a copy whose
/// shaders' writes stay on the card, its bytes counted as left there. With
/// `RAVANA_WC_KEEP_STORES=1` such a copy keeps stores from then on: what
/// its shaders wrote is in its card side alone, title memory and the PC
/// side holding older bytes, so a refresh may send up only the dwords
/// title memory changed, where a whole run taken from title memory put
/// those older bytes over the shaders'. The copy keeps it pending only
/// once the submission that runs it declares it, after its refreshes
/// (`before`). Either way the copy is noted as one shaders write.
pub fn declared(copy: &Arc<Copy>, address: u64, length: u64) -> Option<Declared> {
    copy.note_written();
    if left_on_card(copy) {
        if keeps_left_stores() {
            copy.keep_left();
        }
        let (start, size) = copy.range();
        let from = address.max(start);
        let to = address.saturating_add(length).min(start + size);
        let bytes = to.saturating_sub(from);
        LEFT_ON_CARD.fetch_add(bytes, Ordering::Relaxed);
        LEFT_ON_CARD_TOTAL.fetch_add(bytes, Ordering::Relaxed);
        super::late::watch_left(from, to);
        return None;
    }
    let declared = copy
        .cut(address, length)
        .map(|(from, to)| (Arc::clone(copy), from, to));
    if declared.is_some() {
        super::census::count(copy.class(), super::census::Work::Declared, 1);
    }
    declared
}

/// Submissions that declared writes so far, numbering them.
static SUBMISSIONS: AtomicU64 = AtomicU64::new(0);

/// What a submission's lists must have compared after them: the declared
/// ranges, each copy's joined.
#[derive(Debug, Default)]
pub struct Plan {
    /// Each declared copy with a card side and its ranges, as offsets.
    declared: Vec<Ranges>,
    /// Each declared copy and the ranges declared of it, as declared, once
    /// each: what the copy is done with once the submission has landed.
    exact: Vec<Ranges>,
    /// Each joined range declared of a copy without one, from its offset,
    /// with the bytes it held before the lists.
    snapshots: Vec<(Arc<Copy>, u64, Vec<u8>)>,
    /// The lists put on the queue around the submission's, the sends and
    /// the hashing anew ahead of them and the compare in the call of its
    /// last lists, kept until the card has run them.
    ahead: Vec<HostList>,
    /// The compare's passes queued after the lists: each copy, its run of
    /// pieces and the first result word; empty when none was queued.
    passes: Vec<(Arc<Copy>, (u64, u64), u64)>,
    /// The result words the passes fill.
    words: u64,
    /// The declared pieces no pass compares, of a copy without hashes or
    /// past the results' room or with no compare at all, each fetched
    /// whole after the lists.
    uncompared: Vec<(Arc<Copy>, u64)>,
    /// The results buffer the compare fills, held until its results are
    /// read after the lists.
    results: Option<Buffer>,
    /// The last send put on the queue before the lists, which a fetch after
    /// them ran behind.
    behind: u64,
    /// What a list of its own behind the lists copied of the ranges
    /// declared, for the landing, `RAVANA_FETCH_WITH_FLIGHT`; none when
    /// nothing was copied.
    copied: Option<with_flight::Copied>,
}

impl Plan {
    /// The snapshots taken: one for each joined range of a copy without a
    /// card side.
    pub fn snapshots(&self) -> usize {
        self.snapshots.len()
    }

    /// The lists put on the queue around the submission's so far.
    pub fn lists(&self) -> usize {
        self.ahead.len()
    }

    /// Notes on the lists put on the queue around the submission's the
    /// value of the submit fence the submission was given, for their
    /// resets.
    pub fn sent_under(&mut self, value: u64) {
        for list in &mut self.ahead {
            list.sent_under(value);
        }
    }

    /// The copies declared written.
    pub fn copies_written(&self) -> Vec<Arc<Copy>> {
        self.exact
            .iter()
            .map(|(copy, _)| Arc::clone(copy))
            .collect()
    }

    /// Each copy declared written, by serial, with each title range
    /// declared of it.
    pub fn writes_through(&self) -> Vec<crate::list::flights::Through> {
        self.exact
            .iter()
            .flat_map(|(copy, ranges)| {
                let start = copy.range().0;
                ranges
                    .iter()
                    .map(move |&(from, to)| (copy.serial(), (start + from, start + to)))
            })
            .collect()
    }
}

/// Records `record` on a fresh PC list and puts it on the queue without
/// waiting for it, ahead of what is run after it: the list, kept until the
/// card has run it; none when no list could be had.
fn queue_on_card(host: &Host, record: impl FnOnce(&HostList)) -> Option<HostList> {
    let list = closed_on_card(host, record)?;
    host.queue_lists(&[list.command_list()]);
    Some(list)
}

/// Records `record` on a fresh PC list and closes it, for the caller to
/// put on the queue: the list, kept until the card has run it; none when
/// no list could be had.
fn closed_on_card(host: &Host, record: impl FnOnce(&HostList)) -> Option<HostList> {
    let Ok(mut list) = HostList::fresh(host) else {
        tracing::warn!(target: "d3d12", "no PC list for the copies' work on the card");
        return None;
    };
    list.time_work(
        host,
        crate::output::card_times::Program::Own("write-back copies"),
    );
    record(&list);
    if let Err(error) = list.close() {
        crate::failure::fail(&format!(
            "the copies' work on the card was refused: {error}"
        ));
    }
    Some(list)
}

/// The runs of pieces the copies `whole` hash anew whole: every piece of
/// each.
fn whole_runs(whole: &[Arc<Copy>]) -> Vec<Ranges> {
    whole
        .iter()
        .map(|copy| {
            let (start, length) = copy.range();
            (Arc::clone(copy), vec![(0, pieces::count(start, length))])
        })
        .collect()
}

/// Records on `list` the store passes that hash anew the runs of pieces
/// of `rehash`, each copy's card side and hashes in states their uses
/// take.
fn record_rehash(kit: &compare::Kit, list: &HostList, rehash: &[Ranges]) {
    for (copy, runs) in rehash {
        let (Some(card), Some(hashes)) = (copy.card(), copy.hash_buffer_made()) else {
            continue;
        };
        for &run in runs {
            let addresses = (card.card.gpu, hashes, hashes);
            unsafe { compare::record(kit, list.list(), pass(copy, 0, run, 0), addresses) };
        }
    }
}

/// Records on the send's `list`, behind its sends, the hashing anew of the
/// copies `sent` with hashes over the pieces their runs touch, and of
/// those of `whole` over every piece, as the spec's list of sends does:
/// each sent card side to be hashed first moved from the state its send
/// left it in, in `states`, to a shader read's, which a list holding both
/// needs where the card sides start common.
fn rehash_behind_send(
    kit: &compare::Kit,
    list: &HostList,
    (sent, states): (&[Ranges], &[u32]),
    whole: &[Arc<Copy>],
) {
    let mut rehash = whole_runs(whole);
    for ((copy, runs), &state) in sent.iter().zip(states) {
        let Some(card) = copy.card() else {
            continue;
        };
        if copy.hash_buffer_made().is_none() {
            continue;
        }
        if state != 0 {
            crate::resource::copies::transition(
                list.list(),
                &card.card.resource,
                state,
                SHADER_READ,
            );
        }
        if !whole.iter().any(|known| Arc::ptr_eq(known, copy)) {
            let (start, length) = copy.range();
            rehash.push((Arc::clone(copy), pieces::piece_runs(start, length, runs)));
        }
    }
    record_rehash(kit, list, &rehash);
}

/// The state a card side a store pass reads is in: a shader read's
/// outside pixel shaders.
const SHADER_READ: u32 = 0x40;

/// Bytes a title copy done on the card at its place in a submission's
/// lists put into title memory as the submission was prepared: the
/// destination's copy of title memory, the title address and the bytes.
pub type Handed = (Arc<Copy>, u64, Vec<u8>);

/// Gives each of `handed` to what its copy is compared with after the
/// lists, once `plan`'s sends and snapshots are taken, spec 04 3.4 at
/// submission, step 4: a copy with a card side takes the bytes into its
/// PC side, unsent; one without has them written into the snapshot of its
/// declared range. After the lists only what the card did to them after
/// the copy then counts as the card's: a counter copied to zero and
/// counted up, a source a shader wrote in between.
pub fn hand_on(plan: &mut Plan, handed: Vec<Handed>) {
    for (copy, address, bytes) in handed {
        if copy.card().is_some() {
            copy.take_placed(address, &bytes);
            continue;
        }
        let Some(offset) = address.checked_sub(copy.range().0) else {
            continue;
        };
        let end = offset + bytes.len() as u64;
        for (held, from, before) in &mut plan.snapshots {
            if !Arc::ptr_eq(held, &copy) {
                continue;
            }
            let (low, high) = (offset.max(*from), end.min(*from + before.len() as u64));
            let (Ok(into), Ok(out), Ok(count)) = (
                usize::try_from(low - *from),
                usize::try_from(low - offset),
                usize::try_from(high.saturating_sub(low)),
            ) else {
                continue;
            };
            if count == 0 {
                continue;
            }
            if let (Some(target), Some(source)) = (
                before.get_mut(into..into + count),
                bytes.get(out..out + count),
            ) {
                target.copy_from_slice(source);
            }
        }
    }
}

/// Runs `record` on a fresh PC list on the card and waits for it; false
/// when no list could be had or the run was not waited for.
fn run_on_card(host: &Host, record: impl FnOnce(&HostList)) -> bool {
    let Ok(mut list) = HostList::fresh(host) else {
        tracing::warn!(target: "d3d12", "no PC list for the copies' work on the card");
        return false;
    };
    list.time_work(
        host,
        crate::output::card_times::Program::Own("write-back copies"),
    );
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

/// Before a submission's lists, with the ranges `declared` written by
/// those lists and no others: the touched copies' changes sent, their
/// pieces hashed anew, and the copies first declared written given
/// hashes and hashed whole, each put on the queue ahead of the lists and
/// not waited for, spec 01 3.8 step 13; the plan of what to compare after
/// the lists, which keeps those lists until the card has run them. The
/// send, the hashing and the snapshots are each counted as their part of
/// preparing.
pub fn before(host: &Host, declared: Vec<Declared>) -> Plan {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    let submission = SUBMISSIONS.fetch_add(1, Ordering::Relaxed) + 1;
    for (copy, from, to) in &declared {
        copy.declare((*from, *to), submission);
    }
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
    let kit = compare::kit(host);
    let mut rehashed = false;
    let mut rehash_took = Duration::ZERO;
    let (_, sends) = super::card::send_then(host, |list, sent, states| {
        let rehashing = Instant::now();
        if let Some(kit) = kit {
            rehash_behind_send(kit, list, (sent, states), &whole);
            rehashed = true;
        }
        rehash_took = rehashing.elapsed();
    });
    let mut ahead: Vec<HostList> = sends.into_iter().collect();
    costs::add(
        Cost::Copies,
        sending.elapsed().saturating_sub(rehash_took),
        0,
    );
    costs::add_part(Part::Send, sending.elapsed().saturating_sub(rehash_took));
    let rehashing = Instant::now();
    if let Some(kit) = kit
        && !rehashed
        && !whole.is_empty()
    {
        ahead.extend(queue_on_card(host, |list| {
            record_rehash(kit, list, &whole_runs(&whole));
        }));
    }
    costs::add_part(Part::Rehash, rehashing.elapsed() + rehash_took);
    let mut plan = Plan {
        ahead,
        exact: exact_ranges(&declared),
        behind: super::card::sends(),
        ..Plan::default()
    };
    let (sided, alone): (Vec<_>, Vec<_>) = declared
        .into_iter()
        .partition(|(copy, _, _)| copy.card().is_some());
    let snapping = Instant::now();
    plan.snapshots = snapshots_of(alone);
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

/// Each copy of `declared` with the ranges declared of it, as declared,
/// once each, spec 01 3.12: what the copy is done with once the
/// submission has landed.
fn exact_ranges(declared: &[Declared]) -> Vec<Ranges> {
    let mut exact: Vec<Ranges> = Vec::new();
    for (copy, from, to) in declared {
        match exact.iter_mut().find(|(known, _)| Arc::ptr_eq(known, copy)) {
            Some((_, ranges)) if !ranges.contains(&(*from, *to)) => ranges.push((*from, *to)),
            Some(_) => {}
            None => exact.push((Arc::clone(copy), vec![(*from, *to)])),
        }
    }
    exact
}

/// The results buffers and the fetch buffer of at least `fetch` bytes,
/// made or grown as asked.
fn fetch_area(host: &Host, fetch: u64) -> Option<Buffer> {
    let mut area = AREA.lock().unwrap_or_else(PoisonError::into_inner);
    if area.fetch.as_ref().is_none_or(|buffer| buffer.size < fetch) {
        area.fetch = Some(factory::make(
            host,
            Kind::ReadBack,
            fetch.next_multiple_of(FETCH_STEP),
        )?);
    }
    area.fetch.clone()
}

/// A results buffer for a compare, in the PC's memory, which the compare
/// writes and the processor reads once the card has run it, as the spec's
/// compare writes its flags: one kept, or made; none when it cannot be
/// made.
fn results_buffer(host: &Host) -> Option<Buffer> {
    let kept = AREA
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .spare
        .pop();
    if kept.is_some() {
        return kept;
    }
    factory::make(host, Kind::Shared, RESULTS)
}

/// Keeps `results` for a compare to come, at most [`SPARE_RESULTS`] kept.
fn keep_results(results: Buffer) {
    let mut area = AREA.lock().unwrap_or_else(PoisonError::into_inner);
    if area.spare.len() < SPARE_RESULTS {
        area.spare.push(results);
    }
}

/// The compare on the card of the ranges a submission's lists declared
/// with card sides, storing the hashes it finds for a flight unless
/// `RAVANA_COMPARE_STORES=0`, its flags written straight into a buffer
/// the processor reads, spec 01 3.8 step 13: a list behind every
/// unordered write before it, which the plan keeps with the passes, for
/// the caller to put on the queue in the same call as the submission's
/// last lists, as the spec sends its compare with them. The pieces no pass
/// compares, of a copy whose hashes could not be had, past the results'
/// room, or all of them when there is no compare, are fetched whole after
/// the lists instead, as the spec's fetch takes every piece of a range not
/// compared.
pub fn compare_list(host: &Host, plan: &mut Plan) -> Option<ID3D12CommandList> {
    if plan.declared.is_empty() {
        return None;
    }
    let mut passes: Vec<(Arc<Copy>, (u64, u64), u64)> = Vec::new();
    let mut words = 0_u64;
    for (copy, ranges) in &plan.declared {
        let (start, length) = copy.range();
        let hashed = copy.hash_buffer_made().is_some();
        for run in pieces::piece_runs(start, length, ranges) {
            if !hashed || (words + run.1) * 4 > RESULTS {
                plan.uncompared.extend(whole_run(copy, run));
                continue;
            }
            passes.push((Arc::clone(copy), run, words));
            words += run.1;
        }
    }
    let ready = compare::kit(host).and_then(|kit| Some((kit, results_buffer(host)?)));
    let Some((kit, results)) = ready else {
        for (copy, run, _) in &passes {
            plan.uncompared.extend(whole_run(copy, *run));
        }
        return None;
    };
    let mode = after_mode();
    let compared = closed_on_card(host, |list| {
        let barrier = [crate::draw::clamp::all_written()];
        unsafe { list.list().ResourceBarrier(&barrier) };
        for (copy, run, word) in &passes {
            let (Some(card), Some(hashes)) = (copy.card(), copy.hash_buffer_made()) else {
                continue;
            };
            let addresses = (card.card.gpu, hashes, results.gpu);
            unsafe { compare::record(kit, list.list(), pass(copy, mode, *run, *word), addresses) };
        }
    });
    let Some(compared) = compared else {
        keep_results(results);
        for (copy, run, _) in &passes {
            plan.uncompared.extend(whole_run(copy, *run));
        }
        return None;
    };
    let command = compared.command_list();
    plan.ahead.push(compared);
    plan.passes = passes;
    plan.words = words;
    plan.results = Some(results);
    command
}

/// With `RAVANA_FETCH_WITH_FLIGHT`, the list copying every range a
/// submission's lists declared written of a copy with a card side into
/// memory the processor reads, for the landing to take the pieces its
/// compare flags from there rather than fetch them (`with_flight`): a list
/// behind every unordered write before it, which the plan keeps, for the
/// caller to put on the queue in a call of its own behind the call of the
/// submission's last lists, as the read-back objects' copies go, so the
/// card sides have left the state of their writes; a copy made in the
/// compare's own list ran ahead of those writes. Only once `compare_list`
/// gave every declared piece a pass of a compare that keeps its hashes,
/// so the compare of each later flight finds whatever it changed after
/// this one; none otherwise, or when nothing is copied.
pub fn copies_list(host: &Host, plan: &mut Plan) -> Option<ID3D12CommandList> {
    if plan.passes.is_empty() || !plan.uncompared.is_empty() || after_mode() != 2 {
        return None;
    }
    let copied = with_flight::Copied::of(host, &plan.declared)?;
    let copying = closed_on_card(host, |list| {
        let barrier = [crate::draw::clamp::all_written()];
        unsafe { list.list().ResourceBarrier(&barrier) };
        copied.record(list.list());
    })?;
    let command = copying.command_list();
    plan.ahead.push(copying);
    plan.copied = Some(copied);
    command
}

/// Counts the queue call carrying a submission's copies with its flight,
/// `RAVANA_FETCH_WITH_FLIGHT`: `alone`, a call of their own, one more on
/// the queue and one more point where the card finishes the submission's
/// lists before it goes on, as no read-back objects' copies go behind
/// them; else the call those copies make anyway.
pub fn copies_queued(alone: bool) {
    with_flight::queued(alone);
}

/// Each piece of `run`, a first piece and a count, of `copy`.
fn whole_run(
    copy: &Arc<Copy>,
    (first, count): (u64, u64),
) -> impl Iterator<Item = (Arc<Copy>, u64)> {
    (first..first + count).map(move |piece| (Arc::clone(copy), piece))
}

/// After a submission's lists, the card having run them: the lists put on
/// the queue around them recycled; each snapshot compared piece by piece
/// with what its copy holds now, only the pieces that differ merged and
/// counted as copied back, the snapshot kept for the next; the results of
/// the compare queued after them read, the pieces whose hashes changed
/// fetched and merged; and the copies done with their ranges. With
/// flights on the merges follow spec 01 3.13, and every fetch still to be
/// merged is then known to have come after the plan's last send.
pub fn after(host: &Host, plan: Plan) {
    land_plans(
        host,
        vec![plan],
        (crate::list::flights::on(), false),
        &mut |_| {},
    );
}

/// After the lists of a batch of flights, the card having run them all,
/// spec 03 3.10: each plan's lists recycled; the compare results of every
/// plan read and the pieces flagged under any of them fetched once, in one
/// list, behind the newest plan's last send, and merged by spec 01 3.13's
/// rules, or with `RAVANA_FETCH_WITH_FLIGHT`, where the batch's one plan
/// with pieces to fetch copied them with its flight, merged from there
/// behind that plan's last send; then the snapshots of copies without a
/// card side merged, in order, as a landing's copies on the card come
/// before its others; then every plan's copies done with their ranges.
/// `meanwhile` is given the wait for a fetch on the copy queue, before it
/// waits, with word of whether the queue is still copying.
pub fn after_all(host: &Host, plans: Vec<Plan>, meanwhile: super::fetch::Meanwhile<'_>) {
    land_plans(host, plans, (true, true), meanwhile);
}

/// Lands `plans` as [`after`] and [`after_all`] say, by spec 01 3.13's
/// rules when `flying`, the first of the pair: one fetch for the pieces
/// any plan's compare flagged, each piece once, behind the last send of
/// the newest plan, as the card ran every plan's lists before it; or, for
/// a batch the relay lands, `relayed`, the second, those pieces merged
/// from its one plan to fetch's copies with its flight where it made them;
/// a fetch on the copy queue gives `meanwhile` its wait.
fn land_plans(
    host: &Host,
    plans: Vec<Plan>,
    (flying, relayed): (bool, bool),
    meanwhile: super::fetch::Meanwhile<'_>,
) {
    let behind = plans.iter().map(|plan| plan.behind).max().unwrap_or(0);
    let several = plans.len() > 1;
    let count = plans.len();
    let mut cut: Vec<(Arc<Copy>, u64, u64)> = Vec::new();
    let mut pieces_flagged = 0_u64;
    let mut done = Vec::with_capacity(plans.len());
    let mut held = Vec::new();
    let mut fetching = Vec::new();
    for plan in plans {
        let Plan {
            declared,
            exact,
            snapshots,
            ahead,
            passes,
            words,
            uncompared,
            results,
            behind: own,
            copied,
        } = plan;
        if !passes.is_empty() || !uncompared.is_empty() {
            fetching.push((copied, own));
        }
        for list in ahead {
            list.recycle();
        }
        held.extend(snapshots);
        if let Some(results) = results {
            if !passes.is_empty() {
                let flagged = flags(&passes, words, &results);
                pieces_flagged += flagged.len() as u64;
                cut_to_declared(&flagged, &declared, &mut cut);
            }
            keep_results(results);
        }
        if !uncompared.is_empty() {
            pieces_flagged += uncompared.len() as u64;
            cut_to_declared(&uncompared, &declared, &mut cut);
        }
        done.push(exact);
    }
    if several {
        cut.sort_unstable_by_key(|(copy, from, to)| (copy.serial(), *from, *to));
        cut.dedup_by(|next, kept| {
            Arc::ptr_eq(&next.0, &kept.0) && (next.1, next.2) == (kept.1, kept.2)
        });
    }
    FETCHED.fetch_add(pieces_flagged, Ordering::Relaxed);
    if !with_flight::land(relayed && flying, count, &fetching, &cut) {
        fetch_and_merge(host, &cut, flying.then_some(behind), meanwhile);
    }
    drop(fetching);
    let snapping = Instant::now();
    if WIDE_BACK.on() {
        let changed = changed_wide(&held);
        if LAND.on() {
            merge_snapshots_in_jobs(held, &changed, flying);
        } else {
            for ((copy, from, before), pieces) in held.into_iter().zip(changed) {
                merge_pieces(&copy, from, &before, &pieces, flying);
                give_back_snapshot(before);
            }
        }
    } else {
        for (copy, from, before) in held {
            merge_snapshot(&copy, from, &before, flying);
            give_back_snapshot(before);
        }
    }
    spent_since(2, snapping);
    for declared in &done {
        for (copy, ranges) in declared {
            copy.done(ranges);
        }
    }
    if flying {
        super::card::landed_behind(behind);
    }
}

/// The pieces whose hashes changed, as the compare queued after the lists
/// left them in `back` for `passes`, `words` result words.
fn flags(
    passes: &[(Arc<Copy>, (u64, u64), u64)],
    words: u64,
    back: &Buffer,
) -> Vec<(Arc<Copy>, u64)> {
    let flags = std::ptr::with_exposed_provenance::<u32>(back.cpu);
    let mut flagged: Vec<(Arc<Copy>, u64)> = Vec::new();
    for (copy, (first, count), word) in passes {
        super::census::count(copy.class(), super::census::Work::Compared, *count);
        for index in 0..*count {
            let at = usize::try_from(word + index).unwrap_or(usize::MAX);
            let word = flags.wrapping_add(at);
            if unsafe { word.read() } & 1 != 0 {
                flagged.push((Arc::clone(copy), first + index));
            }
        }
    }
    CARD_PIECES.fetch_add(words, Ordering::Relaxed);
    for (copy, _) in &flagged {
        super::census::count(copy.class(), super::census::Work::Fetched, 1);
    }
    flagged
}

/// Appends to `cut` the parts of the `flagged` pieces that lie in the
/// ranges `declared` for their copies, as (copy, from, to) offsets, spec 03
/// 3.10: of a piece the compare found changed, only what a list declared
/// written is fetched and merged, as the bytes beside it the card may hold
/// for other reasons, older than title memory's.
fn cut_to_declared(
    flagged: &[(Arc<Copy>, u64)],
    declared: &[Ranges],
    cut: &mut Vec<(Arc<Copy>, u64, u64)>,
) {
    for (copy, piece) in flagged {
        let Some((_, ranges)) = declared.iter().find(|(known, _)| Arc::ptr_eq(known, copy)) else {
            continue;
        };
        let (start, length) = copy.range();
        let (low, high) = pieces::span(start, length, *piece);
        for &(from, to) in ranges {
            let (cut_from, cut_to) = (low.max(from), high.min(to));
            if cut_from < cut_to {
                cut.push((Arc::clone(copy), cut_from, cut_to));
            }
        }
    }
}

/// Fetches made so far, each one list bringing pieces down.
pub fn fetches() -> u64 {
    FETCHES[1].load(Ordering::Relaxed)
}

/// Landings so far that merged the pieces they brought back from copies
/// made with their flight, `RAVANA_FETCH_WITH_FLIGHT`, with no fetch.
pub fn from_flights() -> u64 {
    with_flight::merged()
}

/// Has compare lists copy what their submissions declared written with the
/// flight, and the relay land from those copies, or neither, on every
/// thread, whatever `RAVANA_FETCH_WITH_FLIGHT` says; none goes back to it.
#[cfg(test)]
pub fn force_with_flight(on: Option<bool>) {
    with_flight::force(on);
}

/// Since the last meter second: the batches the relay landed with plans
/// while copies with flights were on, and the queue calls those copies
/// took of their own.
#[cfg(test)]
pub fn with_flight_counted() -> (u64, u64) {
    with_flight::counted()
}

/// Merges into title memory what shaders changed in the range of `copy`
/// from offset `from` that `before` held before the lists: each piece of
/// it compared whole with what the copy holds now and merged only where
/// it differs, counted as copied back by those pieces' bytes, the copy
/// left as it is when `flying`.
fn merge_snapshot(copy: &Copy, from: u64, before: &[u8], flying: bool) {
    let (start, length) = copy.range();
    let to = from + before.len() as u64;
    if from >= to {
        return;
    }
    let (first, last) = pieces::holding(start, from, to);
    let mut merged = 0;
    for piece in first..=last {
        let (low, high) = pieces::span(start, length, piece);
        let (low, high) = (low.max(from), high.min(to));
        if low >= high {
            continue;
        }
        let range =
            usize::try_from(low - from).unwrap_or(0)..usize::try_from(high - from).unwrap_or(0);
        COMPARED.fetch_add(high - low, Ordering::Relaxed);
        if copy.unchanged(low, &before[range.clone()]) {
            continue;
        }
        merged += high - low;
        copy.merge_snapshot(low, &before[range], flying);
    }
    MERGED.fetch_add(merged, Ordering::Relaxed);
    costs::add(Cost::CopyBack, Duration::ZERO, merged);
}

/// The snapshots of the ranges `alone` declares of copies without a card
/// side, one for each joined range of a copy, its offset and the bytes its
/// PC side holds there now; with `RAVANA_WIDE_BACK` taken on the helper
/// threads together, each counted as snapshotted.
fn snapshots_of(alone: Vec<Declared>) -> Vec<(Arc<Copy>, u64, Vec<u8>)> {
    let mut lone: Vec<Ranges> = Vec::new();
    for (copy, from, to) in alone {
        match lone.iter_mut().find(|(known, _)| Arc::ptr_eq(known, &copy)) {
            Some((_, ranges)) => ranges.push((from, to)),
            None => lone.push((copy, vec![(from, to)])),
        }
    }
    let mut snapshots: Vec<(Arc<Copy>, u64, Vec<u8>)> = Vec::new();
    let mut moves: Vec<(usize, usize, usize)> = Vec::new();
    let mut wide: Vec<(usize, usize)> = Vec::new();
    for (copy, ranges) in lone {
        for (from, to) in pieces::join_ranges(&ranges) {
            let bytes = usize::try_from(to - from).unwrap_or(0);
            let mut held = snapshot_buffer(bytes);
            match copy.pc_at(from).filter(|_| WIDE_BACK.on()) {
                Some(source) => {
                    held.clear();
                    held.reserve(bytes);
                    moves.push((source, held.as_mut_ptr().expose_provenance(), bytes));
                    wide.push((snapshots.len(), bytes));
                }
                None => copy.hold_into(from, to, &mut held),
            }
            SNAPSHOTTED.fetch_add(to - from, Ordering::Relaxed);
            super::census::count(copy.class(), super::census::Work::Snapshots, to - from);
            snapshots.push((Arc::clone(&copy), from, held));
        }
    }
    move_wide(moves);
    for (at, bytes) in wide {
        if let Some((_, _, held)) = snapshots.get_mut(at) {
            unsafe { held.set_len(bytes) };
        }
    }
    snapshots
}

/// Copies each of `moves`, a source address, a destination address and
/// bytes, on the helper threads, in jobs of about [`WIDE_PIECE`] bytes:
/// long moves cut, short ones together; returns once all are done.
fn move_wide(moves: Vec<(usize, usize, usize)>) {
    let mut jobs: Vec<super::wide::Job> = Vec::new();
    let mut group: Vec<(usize, usize, usize)> = Vec::new();
    let mut grouped = 0;
    for (source, target, bytes) in moves {
        let mut at = 0;
        while at < bytes {
            let take = (WIDE_PIECE - grouped).min(bytes - at);
            group.push((source + at, target + at, take));
            at += take;
            grouped += take;
            if grouped >= WIDE_PIECE {
                jobs.push(move_job(std::mem::take(&mut group)));
                grouped = 0;
            }
        }
    }
    if !group.is_empty() {
        jobs.push(move_job(group));
    }
    super::wide::run(jobs);
}

/// A job copying each of `moves`, a source address, a destination address
/// and bytes.
fn move_job(moves: Vec<(usize, usize, usize)>) -> super::wide::Job {
    Box::new(move || {
        for (source, target, bytes) in moves {
            let from = std::ptr::with_exposed_provenance::<u8>(source);
            let into = std::ptr::with_exposed_provenance_mut::<u8>(target);
            unsafe { into.copy_from_nonoverlapping(from, bytes) };
        }
    })
}

/// The pieces of `range` of a copy at `start` of `length` bytes, as
/// offsets `(low, high)`, each cut to the range.
fn pieces_of_range(start: u64, length: u64, (from, to): (u64, u64)) -> Vec<(u64, u64)> {
    if from >= to {
        return Vec::new();
    }
    let (first, last) = pieces::holding(start, from, to);
    (first..=last)
        .filter_map(|piece| {
            let (low, high) = pieces::span(start, length, piece);
            let (low, high) = (low.max(from), high.min(to));
            (low < high).then_some((low, high))
        })
        .collect()
}

/// For each snapshot of `held`, a copy, the offset it starts at and the
/// bytes it kept, the pieces whose bytes the copy changed since, compared
/// on the helper threads in jobs of about [`WIDE_PIECE`] bytes, each
/// counted as compared; none for a copy without a PC mapping.
fn changed_wide(held: &[(Arc<Copy>, u64, Vec<u8>)]) -> Vec<Vec<(u64, u64)>> {
    let mut found: Vec<Vec<(u64, u64)>> = vec![Vec::new(); held.len()];
    let mut work: Vec<(usize, u64, u64, usize, usize)> = Vec::new();
    for (index, (copy, from, before)) in held.iter().enumerate() {
        let (start, length) = copy.range();
        let to = from + before.len() as u64;
        for (low, high) in pieces_of_range(start, length, (*from, to)) {
            let (Some(now), Ok(offset)) = (copy.pc_at(low), usize::try_from(low - from)) else {
                continue;
            };
            let then = before.as_ptr().expose_provenance() + offset;
            COMPARED.fetch_add(high - low, Ordering::Relaxed);
            work.push((index, low, high, now, then));
        }
    }
    let flags: Arc<Vec<AtomicBool>> =
        Arc::new(work.iter().map(|_| AtomicBool::new(false)).collect());
    let shared = Arc::new(work);
    let chunk = (WIDE_PIECE / usize::try_from(pieces::PIECE).unwrap_or(WIDE_PIECE)).max(1);
    {
        let (shared, flags) = (Arc::clone(&shared), Arc::clone(&flags));
        super::wide::in_chunks(shared.len(), chunk, move |range| {
            for at in range {
                let (_, low, high, now, then) = shared[at];
                let bytes = usize::try_from(high - low).unwrap_or(0);
                let now = std::ptr::with_exposed_provenance::<u8>(now);
                let then = std::ptr::with_exposed_provenance::<u8>(then);
                let now = unsafe { std::slice::from_raw_parts(now, bytes) };
                let then = unsafe { std::slice::from_raw_parts(then, bytes) };
                if now != then {
                    flags[at].store(true, Ordering::Relaxed);
                }
            }
        });
    }
    for (at, &(index, low, high, _, _)) in shared.iter().enumerate() {
        if flags[at].load(Ordering::Relaxed) {
            found[index].push((low, high));
        }
    }
    found
}

/// Merges into title memory the `pieces` of the range of `copy` from offset
/// `from` that `before` held, those the copy changed since, as
/// [`merge_snapshot`] merges each piece it finds changed, counted as
/// copied back by their bytes, the copy left as it is when `flying`.
fn merge_pieces(copy: &Copy, from: u64, before: &[u8], pieces: &[(u64, u64)], flying: bool) {
    let mut merged = 0;
    for &(low, high) in pieces {
        let range =
            usize::try_from(low - from).unwrap_or(0)..usize::try_from(high - from).unwrap_or(0);
        merged += high - low;
        copy.merge_snapshot(low, &before[range], flying);
    }
    MERGED.fetch_add(merged, Ordering::Relaxed);
    costs::add(Cost::CopyBack, Duration::ZERO, merged);
}

/// Merges the pieces `changed` finds of each of `held`'s snapshots, a
/// copy without a card side, the offset its snapshot starts at and the
/// snapshot, as [`merge_pieces`] does, in landing jobs on the relay and
/// its helpers, as the spec lands what it compared on the processor:
/// cut where 64 KiB blocks of title memory end and ordered by them, the
/// given order kept within one, so the pieces two copies hold of the
/// same memory go in in order; the copies left as they are when `flying`.
/// The snapshots go back for others once all are in.
fn merge_snapshots_in_jobs(
    held: Vec<(Arc<Copy>, u64, Vec<u8>)>,
    changed: &[Vec<(u64, u64)>],
    flying: bool,
) {
    let mut spots: Vec<Spot> = Vec::new();
    let mut places: Vec<u64> = Vec::new();
    let mut owners: Vec<usize> = Vec::new();
    for (owner, ((copy, from, _), pieces)) in held.iter().zip(changed).enumerate() {
        let start = copy.range().0;
        for &(low, high) in pieces {
            spots.push((start, low, high));
            places.push(low - from);
            owners.push(owner);
        }
    }
    let parts = landing_order(&spots, &places);
    let jobs = landing_jobs(&spots, &parts);
    LAND_JOBS.fetch_add(jobs.len() as u64, Ordering::Relaxed);
    let shared = Arc::new((held, owners, parts));
    let work: Vec<super::wide::Job> = jobs
        .into_iter()
        .map(|range| {
            let shared = Arc::clone(&shared);
            Box::new(move || {
                let (held, owners, parts) = &*shared;
                if let Some(parts) = parts.get(range) {
                    merge_snapshot_parts(held, owners, parts, flying);
                }
            }) as super::wide::Job
        })
        .collect();
    super::wide::run_landing(work);
    if let Ok((held, ..)) = Arc::try_unwrap(shared) {
        for (_, _, before) in held {
            give_back_snapshot(before);
        }
    }
}

/// Merges `parts` of the snapshots `held`, whose owners `owners` gives by
/// part, one job of a landing, counted as copied back by their bytes.
fn merge_snapshot_parts(
    held: &[(Arc<Copy>, u64, Vec<u8>)],
    owners: &[usize],
    parts: &[LandPart],
    flying: bool,
) {
    let mut merged = 0;
    for &(spot, from, to, place) in parts {
        let Some((copy, _, before)) = owners.get(spot).and_then(|&owner| held.get(owner)) else {
            continue;
        };
        let (Ok(place), Ok(length)) = (usize::try_from(place), usize::try_from(to - from)) else {
            continue;
        };
        let Some(bytes) = before.get(place..place + length) else {
            continue;
        };
        merged += to - from;
        copy.merge_snapshot(from, bytes, flying);
    }
    MERGED.fetch_add(merged, Ordering::Relaxed);
    costs::add(Cost::CopyBack, Duration::ZERO, merged);
}

/// Brings the `flagged` parts of pieces, (copy, from, to) offsets, down
/// from their card sides and merges each into its copy and title memory,
/// by spec 01 3.13's rules for a fetch behind send `flying` when flights
/// are on; what went in through Ravana's own views of the game's pages is
/// noted in the log together once all are in, and a copy that alone
/// landed in a block is noted up to date with it, as the spec's landing
/// leaves it. Each card side read is noted as fetched. A fetch on the copy
/// queue gives `meanwhile` its wait.
fn fetch_and_merge(
    host: &Host,
    flagged: &[(Arc<Copy>, u64, u64)],
    flying: Option<u64>,
    meanwhile: super::fetch::Meanwhile<'_>,
) {
    if flagged.is_empty() {
        return;
    }
    let spans: Vec<(u64, u64)> = flagged.iter().map(|&(_, from, to)| (from, to)).collect();
    let bytes: u64 = spans.iter().map(|(from, to)| to - from).sum();
    costs::add(Cost::CopyBack, Duration::ZERO, bytes);
    FETCHED_BYTES.fetch_add(bytes, Ordering::Relaxed);
    let Some(fetch) = fetch_area(host, bytes) else {
        return;
    };
    let mut places = Vec::with_capacity(spans.len());
    let mut at = 0_u64;
    for &(from, to) in &spans {
        places.push(at);
        at += to - from;
    }
    let record = |commands: &ID3D12GraphicsCommandList| {
        for ((copy, ..), (&(from, to), &place)) in flagged.iter().zip(spans.iter().zip(&places)) {
            if let Some(card) = copy.card() {
                let (target, source, length) = (&fetch.resource, &card.card.resource, to - from);
                unsafe { commands.CopyBufferRegion(target, place, source, from, length) };
            }
        }
    };
    let fetching = Instant::now();
    let aside = flying.is_some() && super::fetch::run(host, record, meanwhile);
    if !aside {
        run_on_card(host, |list| record(list.list()));
    }
    spent_since(0, fetching);
    for count in &FETCHES {
        count.fetch_add(1, Ordering::Relaxed);
    }
    for (copy, ..) in flagged {
        if let Some(card) = copy.card() {
            card.note_fetched();
        }
    }
    let merging = Instant::now();
    if LAND.on() {
        land_in_jobs(flagged, &places, fetch.cpu, flying);
        spent_since(1, merging);
        return;
    }
    merge_each(flagged, &places, fetch.cpu, flying);
}

/// Merges `flagged`, brought down to `places` of the memory at `cpu`, by
/// spec 01 3.13's rules for a fetch behind send `flying` when flights are
/// on: in landing jobs with `RAVANA_LAND`, else one by one here.
fn merge_fetched(
    flagged: &[(Arc<Copy>, u64, u64)],
    places: &[u64],
    cpu: usize,
    flying: Option<u64>,
) {
    if LAND.on() {
        land_in_jobs(flagged, places, cpu, flying);
        return;
    }
    merge_each(flagged, places, cpu, flying);
}

/// Merges `flagged`, brought down to `places` of the memory at `cpu`, one
/// by one by spec 01 3.13's rules for a fetch behind send `flying` when
/// flights are on, what went in through Ravana's own views noted once all
/// are in.
fn merge_each(flagged: &[(Arc<Copy>, u64, u64)], places: &[u64], cpu: usize, flying: Option<u64>) {
    let mut landings = ravana_watch::merge::Landings::default();
    for ((copy, from, to), &place) in flagged.iter().zip(places) {
        let length = usize::try_from(to - from).unwrap_or(0);
        let start = cpu + usize::try_from(place).unwrap_or(0);
        let fetched = unsafe {
            std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(start), length)
        };
        match flying {
            Some(behind) => copy.merge_in_flight(*from, fetched, behind, &mut landings),
            None => copy.merge(*from, fetched, &mut landings),
        }
    }
    hold_landed(flagged, &mut landings);
}

/// Merges `flagged`, fetched at `places` of the fetch memory at `cpu`, in
/// landing jobs on the relay and its helpers, by spec 01 3.13's rules for
/// a fetch behind send `flying` when flights are on, and returns once all
/// are in.
fn land_in_jobs(
    flagged: &[(Arc<Copy>, u64, u64)],
    places: &[u64],
    cpu: usize,
    flying: Option<u64>,
) {
    let spots: Vec<Spot> = flagged
        .iter()
        .map(|(copy, from, to)| (copy.range().0, *from, *to))
        .collect();
    let parts = landing_order(&spots, places);
    let jobs = landing_jobs(&spots, &parts);
    LAND_JOBS.fetch_add(jobs.len() as u64, Ordering::Relaxed);
    if jobs.len() < 2 {
        land_parts(flagged, &parts, cpu, flying);
        return;
    }
    let shared = Arc::new((flagged.to_vec(), parts));
    let work = jobs
        .into_iter()
        .map(|range| {
            let shared = Arc::clone(&shared);
            Box::new(move || {
                let (flagged, parts) = &*shared;
                if let Some(parts) = parts.get(range) {
                    land_parts(flagged, parts, cpu, flying);
                }
            }) as super::wide::Job
        })
        .collect();
    super::wide::run_landing(work);
}

/// The parts of the pieces `spots`, fetched at `places`, cut where 64 KiB
/// blocks of title memory end, in landing order: by the block each lies
/// in, those of one block in the order given.
pub fn landing_order(spots: &[Spot], places: &[u64]) -> Vec<LandPart> {
    let mut parts = Vec::new();
    for (index, (&(start, from, to), &place)) in spots.iter().zip(places).enumerate() {
        let mut at = from;
        while at < to {
            let end = (((start + at) / LAND_BLOCK + 1) * LAND_BLOCK - start).min(to);
            parts.push((index, at, end, place + (at - from)));
            at = end;
        }
    }
    parts.sort_by_key(|&(index, at, ..)| block_of(spots, index, at));
    parts
}

/// The 64 KiB block of title memory offset `at` of piece `index` of
/// `spots` lies in.
fn block_of(spots: &[Spot], index: usize, at: u64) -> u64 {
    spots
        .get(index)
        .map_or(0, |&(start, ..)| (start + at) / LAND_BLOCK)
}

/// `parts` of the pieces `spots` in landing order as jobs: runs of about
/// 256 KiB that end where a block ends.
pub fn landing_jobs(spots: &[Spot], parts: &[LandPart]) -> Vec<std::ops::Range<usize>> {
    let mut jobs = Vec::new();
    let (mut first, mut bytes) = (0, 0_u64);
    let mut last_block = None;
    for (index, &(piece, from, to, _)) in parts.iter().enumerate() {
        let block = block_of(spots, piece, from);
        if bytes >= LAND_JOB && last_block != Some(block) {
            jobs.push(first..index);
            (first, bytes) = (index, 0);
        }
        bytes += to - from;
        last_block = Some(block);
    }
    if first < parts.len() {
        jobs.push(first..parts.len());
    }
    jobs
}

/// Lands `parts` of `flagged`, fetched into the memory at `cpu`, one job
/// of a landing: each merged by spec 01 3.13's rules for a fetch behind
/// send `flying` when flights are on, what went in through Ravana's own
/// views noted at the job's end.
fn land_parts(
    flagged: &[(Arc<Copy>, u64, u64)],
    parts: &[LandPart],
    cpu: usize,
    flying: Option<u64>,
) {
    let mut landings = ravana_watch::merge::Landings::default();
    for &(index, from, to, place) in parts {
        let Some((copy, ..)) = flagged.get(index) else {
            continue;
        };
        let (Ok(length), Ok(place)) = (usize::try_from(to - from), usize::try_from(place)) else {
            continue;
        };
        let start = std::ptr::with_exposed_provenance::<u8>(cpu + place);
        let fetched = unsafe { std::slice::from_raw_parts(start, length) };
        match flying {
            Some(behind) => copy.merge_in_flight(from, fetched, behind, &mut landings),
            None => copy.merge(from, fetched, &mut landings),
        }
    }
    hold_landed(flagged, &mut landings);
}

/// Notes in the log what `landings` put in through Ravana's own views, and
/// notes each copy of `flagged` that alone landed in a block up to date
/// with it, counted for the line.
fn hold_landed(flagged: &[(Arc<Copy>, u64, u64)], landings: &mut ravana_watch::merge::Landings) {
    let noted = landings.flush(crate::queue::presents());
    LANDED[0].fetch_add(noted.blocks.len() as u64, Ordering::Relaxed);
    for (block, before, alone) in noted.blocks {
        let Some(serial) = alone else {
            continue;
        };
        let held = flagged
            .iter()
            .find(|(copy, ..)| copy.serial() == serial)
            .is_some_and(|(copy, ..)| copy.held_after_landing(block, before, noted.stamp));
        if held {
            LANDED[1].fetch_add(1, Ordering::Relaxed);
        }
    }
}

mod with_flight;

#[cfg(test)]
mod tests;
