//! Where the game's textures live on the PC. Each of the game's textures
//! has a residence that decides when its PC textures are made, which
//! levels they hold, what its views show meanwhile and when they go. A
//! thread of its own wakes when Windows changes the card's budget, when
//! work arrives, and at least once a second: it lets go of textures the
//! GPU is done with, shows views whose textures became ready, admits the
//! textures waiting for room, the most lately used first, and those
//! waiting to grow in a turn of their own, sweeps out textures the game
//! streamed out or that do not fit the card, gives empty blocks of texture
//! memory back and samples what holds memory.

pub(crate) mod fence;
#[cfg(test)]
mod flips;
mod guard;
mod levels;
mod residence;
mod room;
mod sweep;

use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock, PoisonError, Weak};
use std::time::Duration;

use ravana_core::graphics::TextureDetail;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DESC1, ID3D12Device10, ID3D12Resource,
};
use windows::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::Interface;

pub(crate) use residence::Residence;

use crate::group::Key;
use crate::resource::Held;
use crate::texture::HostTexture;
use crate::timeline::Stamp;

/// Milliseconds the thread waits between rounds while nothing waits.
const IDLE_MS: u32 = 1000;

/// Milliseconds it waits while textures wait for room.
const BUSY_MS: u32 = 100;

/// Milliseconds it waits while views wait for their textures' copies.
const FLIP_MS: u32 = 8;

/// Milliseconds between the rounds that admit textures, sweep and give
/// blocks back.
const ADMIT_MS: u64 = 100;

/// Milliseconds between samples of what holds memory.
const SAMPLE_MS: u64 = 1000;

/// Milliseconds between the thread's own reports of the card and the PC,
/// which come whether or not the game presents.
const REPORT_MS: u64 = 2000;

/// Residences of each queue asked again per round.
const ASKED_PER_ROUND: usize = 2048;

/// Small PC textures made for want of room per round.
const SMALL_PER_ROUND: u32 = 512;

/// How a fill of a PC texture went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Filled {
    /// Its copies were handed to the copy queue, ending in this ticket.
    Copied(u64),
    /// None of its memory could be read.
    Unread,
    /// It could not be filled.
    Failed,
}

/// Things counted, in [`COUNTS`].
#[derive(Debug, Clone, Copy)]
pub(super) enum Counter {
    /// Filled textures whose first PC texture waited for the gate.
    Deferred,
    /// PC textures the gate admitted.
    Admitted,
    /// Their bytes.
    AdmittedBytes,
    /// Of those, bytes their levels below the base would have taken more.
    HeldSavedBytes,
    /// Of those, the ones holding fewer levels than the texture has.
    Held,
    /// PC textures made for work that reads or writes them directly.
    Forced,
    /// Residences made whole at their first view.
    Eager,
    /// PC textures made to hold more levels.
    Grown,
    /// Textures made whole for work writing them, their other PC textures
    /// let go.
    Regrown,
    /// PC textures let go for their memory being unmapped.
    EvictedUnmapped,
    /// PC textures let go to make room.
    EvictedRoom,
    /// Their bytes.
    EvictedBytes,
    /// Textures admitted again after they were let go.
    Returned,
    /// First fills that could not read their memory.
    Unread,
    /// Fills that could not be done, asked for again later.
    Unfilled,
    /// Groups first made showing the guard.
    GuardGroups,
    /// PC textures the card refused.
    Refused,
    /// Textures made whole at their first view: written by the CPU, or not
    /// to be stood in for by the guard.
    WholeFirstView,
    /// Textures made whole for a writable view or a copy into them.
    WholeWritten,
    /// Textures made whole for work that reads them directly.
    WholeSource,
    /// Small PC textures made for want of room.
    Small,
    /// Their bytes.
    SmallBytes,
    /// Textures idle for long that gave up their larger levels.
    Shrunk,
    /// Bytes of the PC textures those let go.
    ShrunkBytes,
}

/// The counts, by [`Counter`].
static COUNTS: [AtomicU64; 24] = [const { AtomicU64::new(0) }; 24];

/// Textures made whole described in the log, by reason.
static DESCRIBED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// How many textures made whole are described in the log for each reason.
const DESCRIBED_EACH: u64 = 12;

/// Residences on the queues of those waiting for room.
static QUEUED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Whether this thread is the residency thread, which needs no waking
    /// for what it queues itself.
    static ON_THREAD: Cell<bool> = const { Cell::new(false) };
}

/// Whether a texture made whole for `why` is described in the log: the
/// first [`DESCRIBED_EACH`] of each reason.
pub(super) fn described(why: Counter) -> bool {
    let at = match why {
        Counter::WholeFirstView => 0,
        Counter::WholeWritten => 1,
        _ => 2,
    };
    DESCRIBED
        .get(at)
        .is_some_and(|count| count.fetch_add(1, Ordering::Relaxed) < DESCRIBED_EACH)
}

/// Adds `amount` to `counter`.
pub(super) fn count(counter: Counter, amount: u64) {
    if let Some(slot) = COUNTS.get(counter as usize) {
        slot.fetch_add(amount, Ordering::Relaxed);
    }
}

/// The count of `counter`.
fn counted(counter: Counter) -> u64 {
    COUNTS
        .get(counter as usize)
        .map_or(0, |slot| slot.load(Ordering::Relaxed))
}

/// Groups of views of filled textures by the first level they show: 0 to
/// 4, then 5 and beyond.
static BY_LEVEL: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Milliseconds from a texture's first view to its first PC texture shown:
/// how many, their sum and the longest.
static FIRST_SHOWN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Residences waiting for room on a first showing or a return.
static WAITING: Mutex<VecDeque<Weak<Residence>>> = Mutex::new(VecDeque::new());

/// Residences waiting for room to hold more levels, oldest first.
static GROWING: Mutex<VecDeque<Weak<Residence>>> = Mutex::new(VecDeque::new());

/// Residences whose groups wait for a filled PC texture to be shown.
static PENDING: Mutex<Vec<Weak<Residence>>> = Mutex::new(Vec::new());

/// What work directly read or wrote, kept until the GPU passes it.
static KEPT: Mutex<Vec<(Vec<Arc<HostTexture>>, Stamp)>> = Mutex::new(Vec::new());

/// What a group of views of a filled texture holding fewer levels would
/// save, as the heartbeat shows it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Forecast {
    /// Groups of views of filled textures by the first level they show: 0
    /// to 4, then 5 and beyond.
    pub(crate) by_level: [u64; 6],
    /// Bytes the filled textures admitted would take whole.
    pub(crate) whole: u64,
    /// Bytes they take.
    pub(crate) held: u64,
}

/// The figures so far.
pub(crate) fn forecast() -> Forecast {
    let held = counted(Counter::AdmittedBytes);
    Forecast {
        by_level: BY_LEVEL
            .each_ref()
            .map(|count| count.load(Ordering::Relaxed)),
        whole: held + counted(Counter::HeldSavedBytes),
        held,
    }
}

/// Milliseconds since the start.
pub(super) fn now_ms() -> u64 {
    crate::budget::now_ms()
}

/// Whether filled textures wait for their memory and the gate: as
/// `RAVANA_TEXTURE_DETAIL` (`[graphics] texture_detail`) says for this
/// card, never with `RAVANA_TEXTURE_GATE=0`.
pub(super) fn gate() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if std::env::var_os("RAVANA_TEXTURE_GATE").is_some_and(|value| value == "0") {
            return false;
        }
        let detail = std::env::var("RAVANA_TEXTURE_DETAIL")
            .ok()
            .and_then(|text| text.parse::<TextureDetail>().ok())
            .unwrap_or_default();
        let card = crate::host::host().map_or(0, crate::host::Host::own_memory);
        let on_demand = detail.on_demand(card);
        tracing::info!(
            target: "d3d12",
            detail = %detail,
            card_mib = card >> 20,
            on_demand,
            "texture detail"
        );
        on_demand
    })
}

/// Counts a group of views of a filled texture made to show from level
/// `first` on.
pub(super) fn group_seen(first: u32) {
    let at = usize::try_from(first).map_or(5, |first| first.min(5));
    if let Some(count) = BY_LEVEL.get(at) {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// Counts a PC texture admitted for a texture described whole as `full`,
/// holding the levels from `base` on in `bytes`.
pub(super) fn admitted(full: &D3D12_RESOURCE_DESC1, base: u32, bytes: u64) {
    count(Counter::Admitted, 1);
    count(Counter::AdmittedBytes, bytes);
    if base == 0 {
        return;
    }
    count(Counter::Held, 1);
    let device = crate::host::host().and_then(|host| host.device().cast::<ID3D12Device10>().ok());
    let whole = device.map_or(bytes, |device| {
        unsafe { device.GetResourceAllocationInfo2(0, 1, full, None) }.SizeInBytes
    });
    count(Counter::HeldSavedBytes, whole.saturating_sub(bytes));
}

/// Notes `ms` from a texture's first view to its first PC texture shown.
pub(super) fn first_shown(ms: u64) {
    FIRST_SHOWN[0].fetch_add(1, Ordering::Relaxed);
    FIRST_SHOWN[1].fetch_add(ms, Ordering::Relaxed);
    FIRST_SHOWN[2].fetch_max(ms, Ordering::Relaxed);
}

/// The event that wakes the thread when work arrives, made the first time.
fn work() -> Option<HANDLE> {
    static WORK: OnceLock<Option<usize>> = OnceLock::new();
    let raw = (*WORK.get_or_init(|| {
        unsafe { CreateEventW(None, false, false, None) }
            .ok()
            .map(|event| event.0.expose_provenance())
    }))?;
    Some(HANDLE(std::ptr::with_exposed_provenance_mut(raw)))
}

/// Wakes the thread, unless this is the thread.
fn wake() {
    if ON_THREAD.with(Cell::get) {
        return;
    }
    if let Some(event) = work() {
        let _ = unsafe { SetEvent(event) };
    }
}

/// Queues `residence` to ask the gate again, among those that grow when
/// `growth`.
pub(super) fn queue(residence: &Arc<Residence>, growth: bool) {
    let queue = if growth { &GROWING } else { &WAITING };
    queue
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back(Arc::downgrade(residence));
    QUEUED.fetch_add(1, Ordering::Relaxed);
    wake();
}

/// A residence left the queues of those waiting for room.
pub(super) fn left_queue() {
    QUEUED.fetch_sub(1, Ordering::Relaxed);
}

/// Residences on the queues of those waiting for room.
pub(super) fn queued() -> u64 {
    QUEUED.load(Ordering::Relaxed)
}

/// Queues `residence` for flips once its textures may be shown.
pub(super) fn pending(residence: &Arc<Residence>) {
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Arc::downgrade(residence));
    wake();
}

/// How work uses a texture directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Use {
    /// It reads console level `.0` and those after it.
    Source(u32),
    /// It writes the texture.
    Destination,
}

/// The PC texture work uses directly, and the console texture's levels.
#[derive(Debug, Clone)]
pub(crate) struct Direct {
    /// The PC texture.
    pub(crate) texture: Arc<HostTexture>,
    /// Levels of the console texture.
    mips: u32,
}

impl Direct {
    /// The PC subresource of console subresource `index`; `None` when the
    /// PC texture does not hold its level.
    pub(crate) fn subresource(&self, index: u32) -> Option<u32> {
        let base = self.texture.base();
        if base == 0 {
            return Some(index);
        }
        let mips = self.mips.max(1);
        let (mip, rest) = (index % mips, index / mips);
        mip.checked_sub(base)
            .map(|level| level + rest * mips.saturating_sub(base))
    }
}

/// The T# of view `desc` of texture `resource`, writable or not, with its
/// group of PC views made the first time; `None` when either cannot be had.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn view(
    resource: *mut c_void,
    desc: &[u32; 10],
    writable: bool,
) -> Option<[u32; 8]> {
    let residence = unsafe { crate::resource::residence(resource) }?;
    residence.view(resource, desc, writable)
}

/// The D3D12 description of all of texture `resource`, made or not.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn full_desc(resource: *mut c_void) -> Option<D3D12_RESOURCE_DESC> {
    Some(unsafe { crate::resource::residence(resource) }?.full())
}

/// The newest PC texture of texture `resource`, if one is made; never
/// makes one.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn current(resource: *mut c_void) -> Option<Arc<HostTexture>> {
    unsafe { crate::resource::residence_made(resource) }?.current()
}

/// The PC texture work uses texture `resource` through for `use_`, made
/// now when none holds what it needs.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn now(resource: *mut c_void, use_: Use) -> Option<Direct> {
    let residence = unsafe { crate::resource::residence(resource) }?;
    let texture = residence.now(use_)?;
    let mips = u32::from(residence.full().MipLevels);
    Some(Direct { texture, mips })
}

/// The PC texture the display is handed for texture `resource`, made now
/// when none holds every level; the texture's PC textures are never let go
/// from then on, as the display reads them on a queue of its own.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn presented(resource: *mut c_void) -> Option<Arc<HostTexture>> {
    let residence = unsafe { crate::resource::residence(resource) }?;
    residence.present();
    residence.now(Use::Source(0))
}

/// What the group of views whose first slot is `first` of texture
/// `resource` shows, with the PC texture its writes land in.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn group_key(resource: *mut c_void, first: u32) -> Option<(Key, ID3D12Resource)> {
    unsafe { crate::resource::residence_made(resource) }?.group_key(first)
}

/// What the slots of the group whose first slot is `first` of texture
/// `resource` show, for traced reads.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn shown_by(resource: *mut c_void, first: u32) -> Option<String> {
    unsafe { crate::resource::residence_made(resource) }?.shown_by(first)
}

/// Memory the texture `held` holds is filled from changed: queues a fill
/// of its PC textures, or asks the gate again for one waiting for its
/// memory. Whether a fill was queued.
pub(crate) fn upload_again(held: Held) -> bool {
    let residence = unsafe { crate::resource::residence_made(held.resource()) };
    residence.is_some_and(|residence| residence.refresh(held))
}

/// The upload thread filled `texture` of the game's texture `resource` as
/// `outcome` says.
///
/// # Safety
///
/// `resource` is a live resource of Ravana's.
pub(crate) unsafe fn uploaded(resource: *mut c_void, texture: &Arc<HostTexture>, outcome: Filled) {
    if let Some(residence) = unsafe { crate::resource::residence_made(resource) } {
        residence.uploaded(texture, outcome);
    }
}

/// Keeps `textures`, which recorded work used directly, until the GPU has
/// passed `stamp`.
pub(crate) fn release_after(textures: Vec<Arc<HostTexture>>, stamp: &Stamp) {
    if textures.is_empty() {
        return;
    }
    if stamp.passed() {
        return;
    }
    KEPT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((textures, *stamp));
}

/// Notes `residence`, of a texture the GPU writes, for the census of how
/// Notes that shaders sampled the view groups starting at heap indices
/// `slots` in a frame the GPU has finished: their textures count as used
/// now, as views written of them do.
pub(crate) fn sampled(slots: &[u32]) {
    residence::sampled(slots);
}

/// those textures share the console's memory.
pub(crate) fn note_written(residence: &Arc<Residence>) {
    sweep::note_written(residence);
}

/// Starts the residency thread, once.
pub(crate) fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        guard::warm();
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana residency"))
            .spawn(run);
        if let Err(error) = spawned {
            tracing::warn!(target: "d3d12", %error, "no thread to follow the card's memory");
        }
    });
}

/// Whether the card and the PC have room for another block of texture
/// memory made now.
pub(crate) fn room_for_block() -> bool {
    room::new_memory(crate::vram::BLOCK)
}

/// The residency thread's rounds: flips as soon as views' textures may be
/// shown, admission, the sweep and blocks every [`ADMIT_MS`] at most.
fn run() {
    ON_THREAD.with(|on| on.set(true));
    let budget = crate::budget::watch();
    let mut sampled = 0;
    let mut reported = 0;
    let mut admitted = 0;
    let mut busy = false;
    let mut flipping = false;
    loop {
        let timeout = if flipping {
            FLIP_MS
        } else if busy {
            BUSY_MS
        } else {
            IDLE_MS
        };
        match (budget, work()) {
            (Some(budget), Some(work)) => {
                let _ = unsafe { WaitForMultipleObjects(&[budget, work], false, timeout) };
            }
            (Some(event), None) | (None, Some(event)) => {
                let _ = unsafe { WaitForSingleObject(event, timeout) };
            }
            (None, None) => std::thread::sleep(Duration::from_millis(u64::from(timeout))),
        }
        let retiring = sweep::retire_passed();
        let kept = drop_kept();
        flipping = flip_pending();
        let now = now_ms();
        if now < admitted + ADMIT_MS {
            continue;
        }
        admitted = now;
        crate::budget::fresh();
        let waiting = admit_waiting();
        let over = sweep::sweep(now);
        let released = crate::vram::tick();
        if released > 0 {
            tracing::debug!(target: "d3d12", mib = released >> 20, "empty blocks of texture memory given back");
        }
        if now >= sampled + SAMPLE_MS {
            sampled = now;
            crate::ledger::sample();
            sweep::sharing(now);
        }
        if now >= reported + REPORT_MS {
            reported = now;
            report();
        }
        busy = retiring || kept || waiting || over;
    }
}

/// Logs the card's use, the PC's memory and what the residences did, from
/// the residency thread, so the log follows them while the game presents
/// nothing.
fn report() {
    let mib = |bytes: u64| bytes >> 20;
    let card = crate::budget::card();
    let figures = room::figures();
    let status = ravana_sys::memory::status().ok();
    let process = ravana_sys::memory::process();
    tracing::debug!(
        target: "d3d12",
        used_mib = mib(card.used),
        budget_mib = mib(card.budget),
        held_mib = mib(figures.held),
        line_mib = mib(figures.line),
        free_ram_mib = status.map_or(0, |status| mib(status.available_physical)),
        free_commit_mib = status.map_or(0, |status| mib(status.commit_available)),
        private_mib = mib(process.private),
        working_set_mib = mib(process.working_set),
        admitted = counted(Counter::Admitted),
        small = counted(Counter::Small),
        waiting = queued(),
        background_mib = mib(figures.backlog),
        whole = counted(Counter::WholeFirstView) + counted(Counter::WholeWritten) + counted(Counter::WholeSource),
        evicted = counted(Counter::EvictedUnmapped) + counted(Counter::EvictedRoom),
        shrunk = counted(Counter::Shrunk),
        "residency"
    );
}

/// Lets go of what work used directly once the GPU has passed it; whether
/// any is still kept.
fn drop_kept() -> bool {
    let passed: Vec<(Vec<Arc<HostTexture>>, Stamp)> = {
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        let (passed, waiting) = std::mem::take(&mut *kept)
            .into_iter()
            .partition(|(_, stamp)| stamp.passed());
        *kept = waiting;
        passed
    };
    drop(passed);
    !KEPT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty()
}

/// Shows the views of the residences whose filled textures were waiting to
/// be shown; whether any still wait.
fn flip_pending() -> bool {
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(PoisonError::into_inner));
    let mut still = Vec::new();
    for weak in pending {
        let Some(residence) = weak.upgrade() else {
            continue;
        };
        if residence.flip_pending() {
            still.push(weak);
        }
    }
    let waiting = !still.is_empty();
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(still);
    waiting
}

/// Asks the gate again for the textures waiting for room, the most lately
/// used first, then in a turn of their own for those waiting to grow,
/// oldest first, each until the allowance, the backlog or the room runs
/// out; whether any still wait.
fn admit_waiting() -> bool {
    let mut figures = room::figures();
    let mut small = SMALL_PER_ROUND;
    let first_shows = take_queue(&WAITING, true);
    ask_queue(&WAITING, first_shows, &mut figures, &mut small);
    let growth = take_queue(&GROWING, false);
    ask_queue(&GROWING, growth, &mut figures, &mut 0);
    queued() > 0
}

/// The residences of `queue`, taken out of it, those gone dropped, the
/// most lately used first when `recent`.
fn take_queue(queue: &Mutex<VecDeque<Weak<Residence>>>, recent: bool) -> Vec<Arc<Residence>> {
    let taken = std::mem::take(&mut *queue.lock().unwrap_or_else(PoisonError::into_inner));
    let mut live: Vec<Arc<Residence>> = taken.iter().filter_map(Weak::upgrade).collect();
    if recent {
        live.sort_by_key(|residence| std::cmp::Reverse(residence.used()));
    }
    live
}

/// Asks the gate for each of `taken`, taken from `queue`, at most
/// [`ASKED_PER_ROUND`], stopping once the allowance or the backlog is
/// spent, or the room and `small` both are; the rest go back first in the
/// queue, before what came meanwhile.
fn ask_queue(
    queue: &Mutex<VecDeque<Weak<Residence>>>,
    taken: Vec<Arc<Residence>>,
    figures: &mut room::Figures,
    small: &mut u32,
) {
    let mut left = VecDeque::new();
    let mut stopped = false;
    for (asked, residence) in taken.into_iter().enumerate() {
        if stopped || asked >= ASKED_PER_ROUND {
            left.push_back(Arc::downgrade(&residence));
            continue;
        }
        residence.dequeued();
        if !residence.waits_for_room() {
            continue;
        }
        if let Some(refusal) = residence.admit(figures, small) {
            stopped = match refusal {
                room::Refusal::Paced | room::Refusal::Backlog => true,
                room::Refusal::Line | room::Refusal::Real | room::Refusal::Commit => *small == 0,
            };
        }
    }
    let mut queue = queue.lock().unwrap_or_else(PoisonError::into_inner);
    let fresh = std::mem::take(&mut *queue);
    *queue = left;
    queue.extend(fresh);
}

/// Logs what the residences did, with the heartbeat, and how the textures
/// the GPU writes share card memory.
pub(crate) fn log() {
    crate::mirror::log();
    let mib = |bytes: u64| bytes >> 20;
    let figures = room::figures();
    let [line, real, commit, paced, backlog, forced] = room::refused();
    let [retired, retired_bytes] = sweep::retired();
    let [shown, shown_ms, slowest] = FIRST_SHOWN
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed));
    let (jobs, bytes) = crate::upload::background();
    let growing = GROWING.lock().unwrap_or_else(PoisonError::into_inner).len();
    tracing::info!(
        target: "d3d12",
        held_mib = mib(figures.held),
        line_mib = mib(figures.line),
        reserve_mib = mib(figures.reserve),
        guard_mib = mib(guard::BYTES),
        deferred = counted(Counter::Deferred),
        admitted = counted(Counter::Admitted),
        admitted_mib = mib(counted(Counter::AdmittedBytes)),
        held = counted(Counter::Held),
        held_saved_mib = mib(counted(Counter::HeldSavedBytes)),
        small = counted(Counter::Small),
        small_mib = mib(counted(Counter::SmallBytes)),
        shrunk = counted(Counter::Shrunk),
        shrunk_mib = mib(counted(Counter::ShrunkBytes)),
        forced = counted(Counter::Forced),
        whole_first_view = counted(Counter::WholeFirstView),
        whole_written = counted(Counter::WholeWritten),
        whole_source = counted(Counter::WholeSource),
        eager = counted(Counter::Eager),
        grown = counted(Counter::Grown),
        regrown_written = counted(Counter::Regrown),
        waiting = queued(),
        growing,
        pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner).len(),
        first_shown = shown,
        first_show_ms_mean = shown_ms.checked_div(shown).unwrap_or(0),
        first_show_ms_max = slowest,
        guard_groups = counted(Counter::GuardGroups),
        unread = counted(Counter::Unread),
        unfilled = counted(Counter::Unfilled),
        evicted_unmapped = counted(Counter::EvictedUnmapped),
        evicted_room = counted(Counter::EvictedRoom),
        sampled_frames = crate::sampled::counts()[0],
        sampled_groups = crate::sampled::counts()[1],
        evicted_mib = mib(counted(Counter::EvictedBytes)),
        returned = counted(Counter::Returned),
        retired,
        retired_mib = mib(retired_bytes),
        refused_line = line,
        refused_real = real,
        refused_commit = commit,
        refused_paced = paced,
        refused_backlog = backlog,
        forced_past_gate = forced,
        refused_by_card = counted(Counter::Refused),
        background = jobs,
        background_mib = mib(bytes),
        "residences"
    );
}
