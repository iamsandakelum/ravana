//! Views made once per record and kept, with `RAVANA_KEPT_VIEWS=1`: a
//! record names the same view wherever the title copies it, and the title
//! fills most tables anew for every call, so the PC view of a record is
//! made once, the first time a slot is made from it, into a slot of a heap
//! of Ravana's own the card never reads, and every slot made from the
//! record later copies it from there with the copy it shows, where making
//! it again would look up its copy in the tables of copies the threads
//! recording lists meet on and make it anew. Only a view made whole is
//! kept: one showing its texture's own copy, none held back, and of a
//! record. A kept view goes when what it shows can change: its texture's
//! copy giving way or leaving the registry, which remakes the slots
//! showing it, its copy of title memory leaving its class or another copy
//! answering for its memory, its slot made again or null by an event; and
//! the oldest goes when the heap is full. As a kept view holds what it
//! shows, one no list used for eight frames goes too, and the views of a
//! resource object go with it when the title releases it. With
//! `RAVANA_KEPT_VIEWS_CHECK=1`
//! every kept view used is made again too, the one made used, and a
//! difference in its bytes counted and said.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap,
};

use super::pc::{Held, Shows};
use crate::host::Host;

/// The views kept at most.
const SLOTS: u32 = 1 << 16;

/// The shards of the kept views' index, by record.
const SHARDS: usize = 64;

/// The frames a kept view no list used stands before it goes.
const IDLE_FRAMES: u64 = 8;

/// Whether views are kept per record: `RAVANA_KEPT_VIEWS`, only with 1.
static KEPT: Flag = Flag::new("RAVANA_KEPT_VIEWS", Rule::OnlyIfOne);

/// Whether every kept view used is made again and compared:
/// `RAVANA_KEPT_VIEWS_CHECK`, only with 1.
static CHECK: Flag = Flag::new("RAVANA_KEPT_VIEWS_CHECK", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether views are kept per record: `RAVANA_KEPT_VIEWS=1`, or the tests'
/// say.
pub fn on() -> bool {
    #[cfg(test)]
    if TESTED.get() {
        return true;
    }
    KEPT.on()
}

/// A view kept: its slot in the heap of kept views, what it shows, for a
/// view of title memory the moves of the table's answers it was made at,
/// and the frame a slot was last made from it in.
#[derive(Debug, Clone)]
struct Entry {
    /// Its slot.
    slot: u32,
    /// What it shows.
    held: Option<Held>,
    /// The table's answers' moves it was made at, for a view of title
    /// memory; 0 for any other.
    answers: u64,
    /// The frame a slot was last made from it in.
    used: u64,
}

/// The heap of kept views and its index: by record, in shards, and the
/// record each slot holds, for the oldest to go when the heap is full.
struct Views {
    /// The heap, kept alive with it; the card never reads it.
    _heap: ID3D12DescriptorHeap,
    /// Its first slot's processor handle.
    start: usize,
    /// Bytes between its slots.
    step: usize,
    /// The views by record, in shards by record.
    shards: [Mutex<HashMap<u64, Entry>>; SHARDS],
    /// The record each slot holds, 0 for none, and the next slot to
    /// take, the oldest.
    owners: Mutex<(Vec<u64>, u32)>,
}

unsafe impl Send for Views {}

unsafe impl Sync for Views {}

/// The heap of kept views and its index, once made.
static VIEWS: OnceLock<Option<Views>> = OnceLock::new();

/// The heap of kept views, when it was made.
fn views_made() -> Option<&'static Views> {
    VIEWS.get().and_then(Option::as_ref)
}

/// The heap of kept views, made at its first use on `host`; none where it
/// cannot be made.
fn views(host: &Host) -> Option<&'static Views> {
    VIEWS
        .get_or_init(|| {
            let device = host.device();
            let description = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: SLOTS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                NodeMask: 0,
            };
            let heap: ID3D12DescriptorHeap =
                unsafe { device.CreateDescriptorHeap(&raw const description) }.ok()?;
            let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
            let step = unsafe {
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
            };
            Some(Views {
                _heap: heap,
                start,
                step: usize::try_from(step).ok()?,
                shards: std::array::from_fn(|_| Mutex::new(HashMap::new())),
                owners: Mutex::new((vec![0; usize::try_from(SLOTS).ok()?], 0)),
            })
        })
        .as_ref()
}

impl Views {
    /// The processor handle of slot `slot`.
    fn cpu(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.start + usize::try_from(slot).unwrap_or(0) * self.step,
        }
    }

    /// The shard of record `key`.
    fn shard(&self, key: u64) -> &Mutex<HashMap<u64, Entry>> {
        let mixed = key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58;
        &self.shards[usize::try_from(mixed).unwrap_or(0) % SHARDS]
    }
}

/// Kept views used, views kept, kept views let go, and kept views a check
/// found to differ, by [`USED`], [`MADE`], [`GONE`] and [`DIFFERED`].
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The place in [`COUNTS`] of kept views used.
const USED: usize = 0;

/// The place in [`COUNTS`] of views kept.
const MADE: usize = 1;

/// The place in [`COUNTS`] of kept views let go.
const GONE: usize = 2;

/// The place in [`COUNTS`] of kept views a check found to differ.
const DIFFERED: usize = 3;

thread_local! {
    /// This thread's counts not yet added to [`COUNTS`].
    static HELD: crate::output::tally::Held<4> = const { std::cell::Cell::new(([0; 4], 0)) };
}

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Differences said so far.
static SAID: AtomicU64 = AtomicU64::new(0);

/// The most differences said.
const MOST_SAID: u64 = 16;

/// Counts one at `which` of [`COUNTS`].
fn count(which: usize) {
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    crate::output::tally::add(&HELD, &COUNTS, which);
}

/// The line each meter second: kept views used, views kept and kept views
/// let go a frame, and kept views a check found to differ.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    sweep_idle();
    let frames = frames.max(1) as f64;
    let [used, made, gone, differed] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if used + made == 0 {
        return;
    }
    tracing::info!(target: "d3d12", used = format_args!("{:.1}", used as f64 / frames), made = format_args!("{:.1}", made as f64 / frames), gone = format_args!("{:.1}", gone as f64 / frames), differed, "views kept per record, used, made and let go a frame (RAVANA_KEPT_VIEWS)");
}

/// Whether what a kept view shows, `held`, stands no longer: a texture's
/// copy taken out of its texture's slot, or a registry texture whose last
/// entry left the registry.
pub(super) fn gone_from(held: Option<&Held>) -> bool {
    match held {
        Some(Held::Texture(copy)) => copy.is_taken_out(),
        Some(Held::Registry(hosted)) => hosted.has_left(),
        Some(Held::Memory(_)) | None => false,
    }
}

/// What a view shows, `held`, told in a few words for the check's line:
/// a texture's copy by its serial, whether it was filled and taken out; a
/// copy of title memory by its serial; a registry texture, whether it
/// left; or nothing.
fn told(held: Option<&Held>) -> String {
    match held {
        Some(Held::Texture(copy)) => format!(
            "texture copy {} filled={} taken_out={}",
            copy.serial(),
            copy.filled(),
            copy.is_taken_out()
        ),
        Some(Held::Memory(copy)) => format!("memory copy {}", copy.serial()),
        Some(Held::Registry(hosted)) => format!("registry texture left={}", hosted.has_left()),
        None => "nothing held".to_owned(),
    }
}

/// What the record words of `key` name, told for the check's line.
fn named(key: u64) -> String {
    let (i, g) = (
        u32::try_from(key & u64::from(u32::MAX)).unwrap_or(0),
        u32::try_from(key >> 32).unwrap_or(0),
    );
    match crate::descriptor::record::named(i, g) {
        crate::descriptor::record::Named::Entry { index, generation } => {
            format!("entry {index} at generation {generation}")
        }
        crate::descriptor::record::Named::Placed { address, pattern } => {
            format!("placed view at {address:#x}, pattern {pattern}")
        }
        crate::descriptor::record::Named::Token { bits, pattern } => {
            format!("token {bits:#x}, pattern {pattern}")
        }
        crate::descriptor::record::Named::Constant { address, size } => {
            format!("constant view at {address:#x}, {size} bytes")
        }
        crate::descriptor::record::Named::Nothing => "nothing".to_owned(),
    }
}

/// The table's answers' moves a view showing `held` depends on: those of
/// now for a copy of title memory, else 0.
fn answers_of(held: Option<&Held>) -> u64 {
    match held {
        Some(Held::Memory(_)) => crate::memory::table::answers(),
        _ => 0,
    }
}

/// Makes at `at` the view of the record `key`, as `make` makes it on
/// `host`: the kept one copied there with what it shows, where views are
/// kept and one of the record stands; else made by `make` and kept where
/// it shows its own copy whole, none held back, the thread's notes of
/// both left as `make` left them for the slot's maker. A record of 0 is
/// made and never kept.
pub(super) fn make(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    key: u64,
    make: impl Fn(D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<Shows>,
) -> Option<Shows> {
    let Some(views) = views(host).filter(|_| key != 0 && on()) else {
        return make(at);
    };
    if let Some(shows) = copied(host, views, key, at) {
        if CHECK.on() {
            return checked((key, at), (shows, &make));
        }
        return Some(shows);
    }
    crate::resource::levels::take_interim();
    let _ = crate::descriptor::standin::take_noted();
    let shows = make(at);
    let interim = crate::resource::levels::take_interim();
    let standing = crate::descriptor::standin::take_noted();
    if let Some(shows) = shows.as_ref().filter(|_| !interim && standing.is_none()) {
        keep(host, views, (key, at), shows);
    }
    crate::resource::levels::note_interim(interim);
    if let Some(copy) = standing.as_ref().and_then(std::sync::Weak::upgrade) {
        crate::descriptor::standin::note(&copy);
    }
    shows
}

/// Copies the kept view of record `key` to `at` on `host`, under its
/// shard's lock so its slot is not taken for another meanwhile: what it
/// shows; none where no view of the record stands, where what it shows
/// stands no longer, which lets it go ([`gone_from`]), or where its slot
/// waits for its copy to be on the card now, which the record's maker
/// holds back and never keeps.
fn copied(host: &Host, views: &Views, key: u64, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<Shows> {
    let mut shard = views
        .shard(key)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let entry = shard.get_mut(&key)?;
    if entry.answers != answers_of(entry.held.as_ref()) || gone_from(entry.held.as_ref()) {
        shard.remove(&key);
        count(GONE);
        return None;
    }
    if matches!(&entry.held, Some(Held::Texture(copy)) if crate::descriptor::standin::holds_back(copy, super::pc::readied()))
    {
        return None;
    }
    entry.used = crate::queue::presents();
    let device = host.device();
    unsafe {
        device.CopyDescriptorsSimple(
            1,
            at,
            views.cpu(entry.slot),
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        );
    }
    count(USED);
    Some(Shows {
        held: entry.held.clone(),
    })
}

/// Keeps the view of record `key` made at `at` on `host`, showing as
/// `shows` says: copied into the oldest slot of the heap of kept views,
/// whose record lets it go.
fn keep(host: &Host, views: &Views, (key, at): (u64, D3D12_CPU_DESCRIPTOR_HANDLE), shows: &Shows) {
    let answers = answers_of(shows.held.as_ref());
    let slot = {
        let mut owners = views.owners.lock().unwrap_or_else(PoisonError::into_inner);
        let (owned, next) = &mut *owners;
        let slot = *next;
        *next = (slot + 1) % SLOTS;
        let before = std::mem::replace(&mut owned[usize::try_from(slot).unwrap_or(0)], key);
        drop(owners);
        if before != 0 {
            let mut shard = views
                .shard(before)
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if shard.get(&before).is_some_and(|entry| entry.slot == slot) {
                shard.remove(&before);
                count(GONE);
            }
        }
        slot
    };
    let mut shard = views
        .shard(key)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let device = host.device();
    unsafe {
        device.CopyDescriptorsSimple(
            1,
            views.cpu(slot),
            at,
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        );
    }
    shard.insert(
        key,
        Entry {
            slot,
            held: shows.held.clone(),
            answers,
            used: crate::queue::presents(),
        },
    );
    count(MADE);
}

/// The bytes of the view at `at`, on the processor.
fn bytes_at(at: D3D12_CPU_DESCRIPTOR_HANDLE) -> [u8; 32] {
    unsafe { std::ptr::with_exposed_provenance::<[u8; 32]>(at.ptr).read_unaligned() }
}

/// The kept view of record `key` just copied to `at`, showing as
/// `shows` says, checked: the view made again by `make` there, a
/// difference in its bytes counted and said; what the made one shows.
fn checked(
    (key, at): (u64, D3D12_CPU_DESCRIPTOR_HANDLE),
    (shows, make): (Shows, &dyn Fn(D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<Shows>),
) -> Option<Shows> {
    let kept = bytes_at(at);
    let again = make(at);
    let differs = again.is_none() || bytes_at(at) != kept;
    if differs {
        count(DIFFERED);
        if SAID.fetch_add(1, Ordering::Relaxed) < MOST_SAID {
            let kept_shows = told(shows.held.as_ref());
            let made_shows = again
                .as_ref()
                .map_or_else(|| "no view".to_owned(), |made| told(made.held.as_ref()));
            tracing::warn!(target: "d3d12", key = format_args!("{key:#x}"), record = %named(key), made = again.is_some(), kept = %kept_shows, now = %made_shows, "a kept view differs from the one its record makes now: let go");
        }
        forget(key);
    }
    again
}

/// Lets go of the kept view of record `key`, when one stands, and ends its
/// staged views: as an event made a slot showing it again, or null.
pub fn forget(key: u64) {
    super::staged::end_key_everywhere(key);
    let Some(views) = views_made().filter(|_| key != 0) else {
        return;
    };
    let gone = views
        .shard(key)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&key)
        .is_some();
    if gone {
        count(GONE);
    }
}

/// Lets go of every kept view showing what `picked` picks, and ends the
/// staged views that do: a texture's copy giving way, a copy of title
/// memory leaving its class, a host texture leaving the registry.
pub fn forget_holding(picked: impl Fn(&Held) -> bool) {
    super::staged::end_holding_everywhere(&picked);
    let Some(views) = views_made() else {
        return;
    };
    for shard in &views.shards {
        let mut shard = shard.lock().unwrap_or_else(PoisonError::into_inner);
        let before = shard.len();
        shard.retain(|_, entry| !entry.held.as_ref().is_some_and(&picked));
        for _ in shard.len()..before {
            count(GONE);
        }
    }
}

/// Lets go of the kept views no list used for [`IDLE_FRAMES`] frames, as
/// each holds what it shows.
fn sweep_idle() {
    let Some(views) = views_made() else {
        return;
    };
    let now = crate::queue::presents();
    for shard in &views.shards {
        let mut shard = shard.lock().unwrap_or_else(PoisonError::into_inner);
        let before = shard.len();
        shard.retain(|_, entry| now.saturating_sub(entry.used) <= IDLE_FRAMES);
        for _ in shard.len()..before {
            count(GONE);
        }
    }
}
