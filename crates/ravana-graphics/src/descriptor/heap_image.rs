//! The heap image: the bytes of each of the game's shader-visible view
//! heaps on the card, for programs that read its records themselves, kept
//! current ahead of every submission that may read them
//! (`RAVANA_HEAP_IMAGE`, on unless 0, with the fed graphics heap fed).
//!
//! A heap placed in the fed heap's memory has the fed heap's card buffer
//! for its image; any other heap gets a card buffer of its own. A slot
//! written is marked with no lock, a bit of its image's, and every send of
//! the fed heap's copies takes the marks before it takes the copies cut:
//! the runs of marked slots of an image in the fed heap are announced to
//! it there, their bytes taken then, so they are cut before the send's
//! cut and go up in order with every other copy of the heap; those of an
//! image of its own are read, each slot kept whose bytes differ from what
//! went up last, and put in the same send. So the pass a submission's lists
//! wait for carries every mark made before the submission took it, and a
//! slot written many times between two sends goes up once.
//!
//! Who marks what:
//!
//! - the device methods a slot whose bytes they changed;
//! - descriptor copies the slots they changed;
//! - the game's table fills their whole table in a heap of its own; rounds
//!   find what a fill changed in a placed heap;
//! - rounds, over the whole of a placed heap with an image, each slot whose
//!   record changed, and the tables they leave whole with
//!   `RAVANA_TABLE_FILLS_SEEN=0`;
//! - an image of its own every slot as it is made.
//!
//! A round may run after the submission that asked for it took its copies'
//! pass, so a round that marked anything has the fed heap's next pass
//! promised for its marks, and the submission, once its round is done,
//! waits for that pass too where a round marked since it took its own, or
//! sends again where passes are not promised ([`after_round`]).
//!
//! [`placement`] is where a heap's image lies, for a draw to bind as its
//! root view `t246` of space 1. A line a second tells the slots each writer
//! marked, the slots and bytes sent, the time spent marking and sending,
//! and the submissions that waited for a round's marks.
//! `RAVANA_HEAP_IMAGE_CHECK=1` reads a window of every image back each
//! second and compares it with the slots' bytes ([`check`]).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::heap::{DescriptorHeap, Marked};
use crate::host::Host;
use crate::memory::arena::Piece;
use crate::memory::copy_queue::{self, Lane, Up};
use crate::memory::factory::{self, Buffer, Kind};
use crate::memory::feed;
use crate::output::tally;

/// Whether the view heaps get images: `RAVANA_HEAP_IMAGE`, on unless 0.
static IMAGE: Flag = Flag::new("RAVANA_HEAP_IMAGE", Rule::OnUnlessZero);

/// Whether the images are read back and compared once a second:
/// `RAVANA_HEAP_IMAGE_CHECK`, only at 1.
static CHECK: Flag = Flag::new("RAVANA_HEAP_IMAGE_CHECK", Rule::OnlyIfOne);

/// Whether a test of this process gives the heaps images: off in tests
/// unless one turns it on, as an image's marks go up with every send.
#[cfg(test)]
pub(crate) static TESTED: AtomicBool = AtomicBool::new(false);

/// The bytes of a view slot.
pub const SLOT: u64 = 32;

/// The register, in the root views' space, a program reads a view heap's
/// image at.
pub const IMAGE_REGISTER: u32 = 246;

/// Whether the view heaps get images: `RAVANA_HEAP_IMAGE`, with the fed
/// heap's switch on, as an image's sends go with the fed heap's, where
/// anything reads the records on the card ([`super::records_read`]); in
/// tests only where one turned them on.
pub fn on() -> bool {
    #[cfg(test)]
    if !TESTED.load(Ordering::Relaxed) {
        return false;
    }
    IMAGE.on() && feed::wanted() && super::records_read()
}

/// Where an image lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In the fed heap's card buffer, at the heap's own address.
    Fed,
    /// In a card buffer of its own.
    Own,
}

/// What marked an image's slots, for the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writer {
    /// A device method that wrote a view.
    Device = 0,
    /// A descriptor copy.
    Copies = 1,
    /// One of the game's table fills.
    Fills = 2,
    /// A round that found a slot's record new.
    Rounds = 3,
    /// A round that left the tables the fills told whole.
    Tables = 4,
    /// The image's making.
    Made = 5,
}

/// How many kinds of [`Writer`] there are.
const WRITERS: usize = 6;

/// A view heap's image.
#[derive(Debug)]
pub struct Image {
    /// The address of the heap's slot 0.
    start: usize,
    /// Its slots.
    count: u32,
    /// Where it lies.
    place: Place,
    /// The slots marked since a send last took them.
    marked: Marked,
    /// Each slot's bytes as they last went up, an image of its own's.
    sent: Mutex<Box<[u8]>>,
    /// Its card buffer, an image of its own's, once made; none where it
    /// could not be.
    buffer: OnceLock<Option<Buffer>>,
    /// The slot the check reads from next.
    checked: AtomicU32,
    /// Whether its heap went.
    gone: AtomicBool,
}

/// Every image, for the sends and the check; an image leaves it as its
/// heap goes, under its lock, which every read of a heap's memory holds.
static IMAGES: Mutex<Vec<Arc<Image>>> = Mutex::new(Vec::new());

/// Whether an image was ever made.
static ANY: AtomicBool = AtomicBool::new(false);

/// Whether an image of its own was ever made, which the game's fills mark.
static ANY_OWN: AtomicBool = AtomicBool::new(false);

/// Whether an image may hold slots marked since a send last took them:
/// set after a mark, cleared by a send before it takes them.
static PENDING: AtomicBool = AtomicBool::new(false);

/// Whether the first image made was said.
static SAID: AtomicBool = AtomicBool::new(false);

/// Every image, locked.
fn images() -> MutexGuard<'static, Vec<Arc<Image>>> {
    IMAGES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The image of a shader-visible view heap of `count` slots at `start`,
/// placed in title memory where `placed`: the fed heap's where its memory
/// lies in the fed heap's reservations, whose first fill carries its bytes;
/// else one of its own with every slot marked, its card buffer made where
/// the host is. None with the images off or no slots.
pub fn made(start: usize, count: u32, placed: bool) -> Option<Arc<Image>> {
    if !on() || count == 0 {
        return None;
    }
    let bytes = usize::try_from(u64::from(count) * SLOT).ok()?;
    let end = start.checked_add(bytes)?;
    let place = if placed && feed::heap_holding(start, end).is_some() {
        Place::Fed
    } else {
        Place::Own
    };
    let own = place == Place::Own;
    let image = Arc::new(Image {
        start,
        count,
        place,
        marked: Marked::new(count),
        sent: Mutex::new(if own {
            vec![0_u8; bytes].into_boxed_slice()
        } else {
            Box::default()
        }),
        buffer: OnceLock::new(),
        checked: AtomicU32::new(0),
        gone: AtomicBool::new(false),
    });
    if own && let Some(host) = crate::host::made() {
        let _ = image.card_buffer(host);
    }
    images().push(Arc::clone(&image));
    ANY.store(true, Ordering::SeqCst);
    if own {
        ANY_OWN.store(true, Ordering::SeqCst);
        image.written(0, count, Writer::Made);
    }
    begin_speaking();
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", start = format_args!("{start:#x}"), count, ?place, "the game's shader-visible view heaps have images on the card, sent ahead of the submissions that read them (RAVANA_HEAP_IMAGE)");
    }
    if CHECK.on() {
        start_checking();
    }
    Some(image)
}

/// Lets `image` go as its heap goes, before the heap's memory does: no send
/// or check reads that memory again.
pub fn forget(image: &Arc<Image>) {
    let mut images = images();
    image.gone.store(true, Ordering::SeqCst);
    images.retain(|held| !Arc::ptr_eq(held, image));
}

impl Image {
    /// Where it lies.
    pub const fn place(&self) -> Place {
        self.place
    }

    /// Its bytes.
    pub fn bytes(&self) -> u64 {
        u64::from(self.count) * SLOT
    }

    /// The card address of its slot 0 and its bytes: in the fed heap's
    /// buffer where it is made and holds the heap, else in its own buffer
    /// once made; none before.
    pub fn placement(&self) -> Option<(u64, u64)> {
        let bytes = self.bytes();
        let start = u64::try_from(self.start).ok()?;
        match self.place {
            Place::Fed => feed::copy_holding(start, bytes)?
                .gpu_at(start)
                .map(|gpu| (gpu, bytes)),
            Place::Own => self
                .buffer
                .get()?
                .as_ref()
                .map(|buffer| (buffer.gpu, bytes)),
        }
    }

    /// Its own card buffer, made on `host` the first time, said where it
    /// cannot be; none for an image in the fed heap.
    fn card_buffer(&self, host: &Host) -> Option<&Buffer> {
        if self.place != Place::Own {
            return None;
        }
        self.buffer
            .get_or_init(|| {
                let made = factory::make(host, Kind::Unordered, self.bytes());
                match &made {
                    Some(buffer) => crate::removal::name(&buffer.resource, || {
                        format!(
                            "the image of the view heap at {:#x}, {} slots",
                            self.start, self.count
                        )
                    }),
                    None => {
                        tracing::warn!(target: "d3d12", start = format_args!("{:#x}", self.start), count = self.count, "a view heap's image could not be made on the card: it has none");
                    }
                }
                made
            })
            .as_ref()
    }

    /// Slots `first` on, `count` of them at most to its end, were written
    /// by `writer`: marked for the next send, after their bytes, the feed
    /// told something waits.
    pub fn written(&self, first: u32, count: u32, writer: Writer) {
        let end = first.saturating_add(count).min(self.count);
        if first >= end {
            return;
        }
        self.marked.mark(first, end);
        fence(Ordering::SeqCst);
        if !PENDING.load(Ordering::SeqCst) {
            PENDING.store(true, Ordering::SeqCst);
        }
        feed::wake();
        tally::add_many(&HELD, &COUNTS, writer as usize, u64::from(end - first));
    }

    /// Takes its marked slots for a send, an image in the fed heap's: the
    /// runs of them as title memory, in `flushed`, to be announced to the
    /// fed heap before the send's cut. Its marks are left while the fed
    /// heap's card buffer is not made or does not hold the heap, its first
    /// fill carrying the bytes.
    fn flush_fed(&self, flushed: &mut Flushed) {
        let holds = u64::try_from(self.start).is_ok_and(|start| feed::holds(start, self.bytes()));
        if !holds {
            return;
        }
        let slots = self.marked.take_marked();
        let mut sent = 0;
        for (first, count) in runs_of(slots.iter().copied()) {
            flushed
                .fed
                .push((self.start + slot_offset(first), slot_offset(count)));
            sent += u64::from(count);
        }
        COUNTS[FED_SLOTS].fetch_add(sent, Ordering::Relaxed);
    }

    /// Marks the runs of `changed`'s slots, sorted, a round found a new
    /// record in: whether there was any.
    pub fn changed(&self, changed: &[(u32, u64)]) -> bool {
        let began = Instant::now();
        let mut runs = 0;
        for (first, count) in runs_of(changed.iter().map(|&(slot, _)| slot)) {
            self.written(first, count, Writer::Rounds);
            runs += 1;
        }
        if runs > 0 {
            spent(ROUND_MICROS, began);
        }
        runs > 0
    }

    /// Marks whole the tables `tables`, by address and slot count, that lie
    /// in its slots: those a round leaves to the draws uncompared. Whether
    /// there was any.
    pub fn tables(&self, tables: &[(u64, u32)]) -> bool {
        let Ok(start) = u64::try_from(self.start) else {
            return false;
        };
        let end = start + self.bytes();
        let mut any = false;
        for &(at, count) in tables {
            let to = at.saturating_add(u64::from(count) * SLOT);
            if to <= start || at >= end || at < start {
                continue;
            }
            let first = u32::try_from((at - start) / SLOT).unwrap_or(u32::MAX);
            self.written(first, count, Writer::Tables);
            any = true;
        }
        any
    }

    /// Takes its marked slots for a send: each kept whose bytes in the heap
    /// now differ from those last sent, laid out in `flushed` for its card
    /// buffer, the bytes sent noted. Called under the lock of every image.
    fn flush_into(self: &Arc<Self>, flushed: &mut Flushed) {
        let slots = self.marked.take_marked();
        if slots.is_empty() {
            return;
        }
        let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
        let step = usize::try_from(SLOT).unwrap_or(32);
        let (mut kept, mut same) = (0_u64, 0_u64);
        for (first, count) in runs_of(slots.iter().copied()) {
            let from = slot_offset(first);
            let length = slot_offset(count);
            flushed.scratch.resize(length, 0);
            let _ = crate::memory::copy::read_whole(self.start + from, &mut flushed.scratch);
            let mut open: Option<usize> = None;
            for index in 0..=usize::try_from(count).unwrap_or(0) {
                let at = index * step;
                let differs = flushed
                    .scratch
                    .get(at..at + step)
                    .zip(sent.get(from + at..from + at + step))
                    .is_some_and(|(now, last)| now != last);
                if differs {
                    open.get_or_insert(at);
                    continue;
                }
                if index < usize::try_from(count).unwrap_or(0) {
                    same += 1;
                }
                let Some(begun) = open.take() else {
                    continue;
                };
                let bytes = flushed.scratch.get(begun..at).unwrap_or_default();
                if let Some(last) = sent.get_mut(from + begun..from + at) {
                    last.copy_from_slice(bytes);
                }
                flushed.copies.push(Flush {
                    image: Arc::clone(self),
                    at: u64::try_from(from + begun).unwrap_or(0),
                    offset: flushed.bytes.len(),
                    length: u64::try_from(at - begun).unwrap_or(0),
                });
                flushed.bytes.extend_from_slice(bytes);
                kept += u64::try_from((at - begun) / step).unwrap_or(0);
            }
        }
        COUNTS[OWN_SLOTS].fetch_add(kept, Ordering::Relaxed);
        COUNTS[OWN_SAME].fetch_add(same, Ordering::Relaxed);
    }

    /// Its slots a send took and could not send, `copies` of them: marked
    /// again, their bytes last sent spoiled so the next send keeps them.
    fn unsent(&self, copies: &[Flush]) {
        let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
        for copy in copies {
            let (Ok(at), Ok(length)) = (usize::try_from(copy.at), usize::try_from(copy.length))
            else {
                continue;
            };
            if let Some(last) = sent.get_mut(at..at + length) {
                for slot in last.chunks_mut(usize::try_from(SLOT).unwrap_or(32)) {
                    if let Some(byte) = slot.first_mut() {
                        *byte = !*byte;
                    }
                }
            }
            let first = u32::try_from(copy.at / SLOT).unwrap_or(u32::MAX);
            let count = u32::try_from(copy.length / SLOT).unwrap_or(0);
            self.written(first, count, Writer::Made);
        }
    }
}

/// The byte offset of slot `slot`, or of that many slots.
fn slot_offset(slot: u32) -> usize {
    usize::try_from(u64::from(slot) * SLOT).unwrap_or(usize::MAX)
}

/// The runs of consecutive slots in `slots`, sorted: the first of each and
/// how many.
fn runs_of(slots: impl Iterator<Item = u32>) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for slot in slots {
        match runs.last_mut() {
            Some((first, count)) if first.saturating_add(*count) == slot => *count += 1,
            Some((first, count)) if slot >= *first && slot < first.saturating_add(*count) => {}
            _ => runs.push((slot, 1)),
        }
    }
    runs
}

/// One copy into an image of its own a send makes: the image, where in it,
/// where its bytes start in the send's bytes, and how many.
#[derive(Debug)]
struct Flush {
    /// The image.
    image: Arc<Image>,
    /// Where in its buffer.
    at: u64,
    /// Where its bytes start among the send's.
    offset: usize,
    /// How many.
    length: u64,
}

/// What a send takes of the images: the runs of marked slots of images in
/// the fed heap, as title memory; and of images of their own the bytes of
/// the slots that changed, back to back, and the copies out of them.
#[derive(Debug, Default)]
pub struct Flushed {
    /// The runs in the fed heap: the title address of each and its bytes.
    fed: Vec<(usize, usize)>,
    /// The bytes.
    bytes: Vec<u8>,
    /// The copies.
    copies: Vec<Flush>,
    /// A run's bytes as read, before they are compared.
    scratch: Vec<u8>,
}

impl Flushed {
    /// The runs of marked slots in the fed heap, as title memory: each's
    /// address and bytes, for the send to announce before its cut.
    pub fn fed(&self) -> &[(usize, usize)] {
        &self.fed
    }

    /// Whether it holds no copy into an image of its own.
    pub fn is_empty(&self) -> bool {
        self.copies.is_empty()
    }

    /// The bytes of its copies together.
    pub fn length(&self) -> u64 {
        u64::try_from(self.bytes.len()).unwrap_or(u64::MAX)
    }

    /// Its bytes, laid into `piece`, which was cut at least that long.
    pub fn lay(&self, piece: &Piece) {
        piece.fill(&self.bytes);
    }

    /// Its copies as the copy queue makes them, out of `piece`, which holds
    /// its bytes.
    pub fn ups<'a>(&'a self, piece: &'a Piece) -> impl Iterator<Item = Up<'a>> + 'a {
        self.copies.iter().filter_map(move |copy| {
            let buffer = copy.image.buffer.get()?.as_ref()?;
            Some(Up {
                to: &buffer.resource,
                at: buffer.at + copy.at,
                from: &piece.buffer.resource,
                offset: piece.offset + u64::try_from(copy.offset).ok()?,
                length: copy.length,
            })
        })
    }

    /// Its copies could not be sent: each image's slots marked again and
    /// their bytes last sent spoiled, so the next send takes them.
    pub fn unsent(&self) {
        for copies in self
            .copies
            .chunk_by(|one, other| Arc::ptr_eq(&one.image, &other.image))
        {
            if let Some(first) = copies.first() {
                first.image.unsent(copies);
            }
        }
    }
}

/// Whether a send must look at the images: one may hold slots marked since
/// a send last took them.
pub fn pending() -> bool {
    ANY.load(Ordering::SeqCst) && PENDING.load(Ordering::SeqCst)
}

/// Whether there is an image, whose marks, which carry no number, a send
/// that finds nothing cut to send may still have to take.
pub fn any() -> bool {
    ANY.load(Ordering::SeqCst)
}

/// What a send of the fed heap's copies takes of the images, in the turn
/// of sends, before it takes the copies cut: the runs of slots marked in
/// the fed heap since the last send, to be announced to it; and every slot
/// marked in an image of its own whose bytes differ from those last sent,
/// read now, for the copies it makes into their card buffers. An image of
/// its own whose card buffer is not made yet has it made on the host, its
/// marks left where it cannot be.
pub fn flush() -> Flushed {
    let mut flushed = Flushed::default();
    if !ANY.load(Ordering::SeqCst) || !PENDING.swap(false, Ordering::SeqCst) {
        return flushed;
    }
    fence(Ordering::SeqCst);
    let began = Instant::now();
    let host = crate::host::made();
    let images = images();
    for image in images.iter() {
        if image.place == Place::Fed {
            image.flush_fed(&mut flushed);
            continue;
        }
        if host.and_then(|host| image.card_buffer(host)).is_none() {
            continue;
        }
        image.flush_into(&mut flushed);
    }
    drop(images);
    flushed.scratch = Vec::new();
    COUNTS[FLUSHES].fetch_add(1, Ordering::Relaxed);
    spent(FLUSH_MICROS, began);
    flushed
}

/// Where `heap`'s image lies on the card, for a draw to bind as its root
/// view at [`IMAGE_REGISTER`] of space 1: the card address of slot 0 and
/// the image's bytes; none while it has none.
pub fn placement(heap: &DescriptorHeap) -> Option<(u64, u64)> {
    heap.image()?.placement()
}

/// [`placement`] of the title heap whose object is at `object`, as a list
/// names the heaps the game bound.
///
/// # Safety
///
/// `object` is a live title descriptor heap.
pub unsafe fn placement_of(object: usize) -> Option<(u64, u64)> {
    placement(unsafe { super::heap::held(object) })
}

/// The slot at `handle` was written by a device method, its bytes `before`
/// as they were: its image marked where they changed, one mark in 64 on
/// each thread timed.
///
/// # Safety
///
/// `handle` is a view slot: 32 readable bytes.
pub unsafe fn device_wrote(handle: usize, before: [u8; 32]) {
    let timed = sampled();
    let after = unsafe { slot_bytes(handle) };
    if after != before {
        super::heap::image_written(handle, 1, 32, Writer::Device);
    }
    if let Some(began) = timed {
        let nanos = u64::try_from(began.elapsed().as_nanos()).unwrap_or(u64::MAX);
        tally::add_many(&HELD, &COUNTS, MARK_NANOS, nanos);
        tally::add_many(&HELD, &COUNTS, MARK_TIMED, 1);
    }
}

/// The 32 bytes of the view slot at `handle`.
///
/// # Safety
///
/// `handle` is a view slot: 32 readable bytes.
pub unsafe fn slot_bytes(handle: usize) -> [u8; 32] {
    unsafe { std::ptr::with_exposed_provenance::<[u8; 32]>(handle).read_unaligned() }
}

/// One mark in this many on each thread is timed.
const TIMED_ONE_IN: u32 = 64;

thread_local! {
    /// The marks this thread made since it last timed one.
    static SINCE_TIMED: Cell<u32> = const { Cell::new(0) };

    /// This thread's counts of [`COUNTS`] not yet added to them.
    static HELD: tally::Held<COUNTED> = const { tally::Held::new() };
}

/// The time now, where this thread times this mark: one in
/// [`TIMED_ONE_IN`].
fn sampled() -> Option<Instant> {
    SINCE_TIMED.with(|since| {
        let now = since.get() + 1;
        if now < TIMED_ONE_IN {
            since.set(now);
            return None;
        }
        since.set(0);
        Some(Instant::now())
    })
}

/// The game's table fill of the table at `table`, laid out by the layout at
/// `layout`, wrote its whole table: marked in an image of its own; one in
/// the fed heap is left to the rounds, which find what changed.
pub fn table_filled(table: u64, layout: u64) {
    if !ANY_OWN.load(Ordering::Relaxed) || feed::holds(table, SLOT) {
        return;
    }
    let (Ok(at), Some(count)) = (usize::try_from(table), super::fills::slots(layout)) else {
        return;
    };
    super::heap::image_written(at, count, 32, Writer::Fills);
}

/// Rounds that marked image slots so far.
static ROUNDS: AtomicU64 = AtomicU64::new(0);

/// The highest value of the fed heap's lane promised for rounds' marks.
static ROUND_PASS: AtomicU64 = AtomicU64::new(0);

/// The rounds that marked image slots so far, which a submission notes as
/// it takes its copies' pass, to tell after its round whether one marked
/// since.
pub fn rounds() -> u64 {
    ROUNDS.load(Ordering::SeqCst)
}

/// A round on `host` marked image slots: where the fed heap's passes are
/// promised, its next pass promised for the marks, then counted.
pub fn round_marked(host: &Host) {
    if crate::memory::sender::promised() {
        ROUND_PASS.fetch_max(feed::promised_for(host), Ordering::SeqCst);
    }
    ROUNDS.fetch_add(1, Ordering::SeqCst);
}

/// After a submission's round, on `host`: where a round marked image slots
/// since the submission noted [`rounds`] as `noted`, the marks go before
/// its lists. Lists promised the fed heap's pass `need` wait for the pass
/// promised for the rounds' marks as well, the higher value given; else
/// the next pass is promised where the sender does all of the sending, or
/// the copies cut so far are sent, by `here`, the thread that prepared the
/// submission, or else by the thread that sends it apart. What the lists
/// wait for of the fed heap's lane.
pub fn after_round(host: &Host, noted: u64, need: Option<u64>, here: bool) -> Option<u64> {
    if ROUNDS.load(Ordering::SeqCst) == noted {
        return need;
    }
    if let Some(need) = need {
        COUNTS[RAISED].fetch_add(1, Ordering::Relaxed);
        return Some(need.max(ROUND_PASS.load(Ordering::SeqCst)));
    }
    COUNTS[SENT_AFTER].fetch_add(1, Ordering::Relaxed);
    if crate::memory::sender::aside() {
        let _ = crate::memory::sender::promise(host);
    } else if here {
        feed::send(host);
    } else {
        feed::send_through(host, feed::cut_until().max(1));
    }
    None
}

/// Where [`COUNTS`] counts, past the writers' marks, the slots sent into the
/// fed heap.
const FED_SLOTS: usize = WRITERS;

/// Where it counts slots sent into images of their own.
const OWN_SLOTS: usize = WRITERS + 1;

/// Where it counts marked slots of images of their own found as they went
/// up last.
const OWN_SAME: usize = WRITERS + 2;

/// Where it counts the sends that took marks.
const FLUSHES: usize = WRITERS + 3;

/// Where it counts their microseconds.
const FLUSH_MICROS: usize = WRITERS + 4;

/// Where it counts the nanoseconds of the device methods' marks timed.
const MARK_NANOS: usize = WRITERS + 5;

/// Where it counts the marks timed.
const MARK_TIMED: usize = WRITERS + 6;

/// Where it counts the microseconds rounds spent marking.
const ROUND_MICROS: usize = WRITERS + 7;

/// Where it counts submissions whose lists waited for a round's pass.
const RAISED: usize = WRITERS + 8;

/// Where it counts submissions that sent again after their round.
const SENT_AFTER: usize = WRITERS + 9;

/// How many counts [`COUNTS`] holds.
const COUNTED: usize = WRITERS + 10;

/// Since the line last spoke: the slots each [`Writer`] marked, then the
/// rest as the constants after [`WRITERS`] name them.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Adds the microseconds since `began` at `at` of [`COUNTS`].
fn spent(at: usize, began: Instant) {
    let micros = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
    COUNTS[at].fetch_add(micros, Ordering::Relaxed);
}

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Gives the line to the meter, once.
fn begin_speaking() {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// Tells what the images took in the last second, when anything was
/// marked or sent: the nanoseconds a device method's write spent on its
/// image are those of the look at its bytes after the write and the mark.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&count| count == 0) {
        return;
    }
    let kib = |slots: u64| (slots * SLOT) >> 10;
    let marking_ns = counts[MARK_NANOS]
        .checked_div(counts[MARK_TIMED])
        .unwrap_or(0);
    tracing::info!(
        target: "d3d12",
        device = counts[Writer::Device as usize],
        copies = counts[Writer::Copies as usize],
        fills = counts[Writer::Fills as usize],
        rounds = counts[Writer::Rounds as usize],
        tables = counts[Writer::Tables as usize],
        made = counts[Writer::Made as usize],
        fed_slots = counts[FED_SLOTS],
        fed_kib = kib(counts[FED_SLOTS]),
        own_slots = counts[OWN_SLOTS],
        own_kib = kib(counts[OWN_SLOTS]),
        own_same = counts[OWN_SAME],
        sends = counts[FLUSHES],
        sends_us = counts[FLUSH_MICROS],
        marking_ns,
        rounds_us = counts[ROUND_MICROS],
        waited_for_rounds = counts[RAISED],
        sent_after_rounds = counts[SENT_AFTER],
        "the view heaps' images in the last second (RAVANA_HEAP_IMAGE): slots marked by the device methods, descriptor copies, the game's table fills, rounds, tables rounds left whole and images made; slots and KiB sent into the fed heap and into images of their own, marked slots of those found as they went up last, the sends that took marks and their microseconds; the nanoseconds a device method's write spent on its image, one in 64 timed, and the microseconds rounds spent marking; and the submissions whose lists waited for a round's pass or that sent again after their round"
    );
}

/// The slots of an image the check reads back at a time.
const WINDOW: u32 = 16_384;

/// How long the check lets writes made before it reach their marks.
const SETTLE: Duration = Duration::from_millis(2);

/// The longest the check waits for its read-back on the card.
const READ_WAIT: Duration = Duration::from_secs(5);

/// What a check found: the slots compared, those whose bytes moved while
/// it read, those that stood still and differ on the card, and of those
/// the ones that hold a record in memory, rather than the game's link of a
/// free slot or nothing; the first that differs, one holding a record
/// first, with its heap's slot 0 address, its slot and its words in memory
/// and on the card.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Checked {
    /// Slots compared.
    pub compared: u64,
    /// Slots whose bytes moved while the check read.
    pub moved: u64,
    /// Slots that stood still and differ on the card.
    pub differ: u64,
    /// Of those, the ones that hold a record in memory.
    pub records: u64,
    /// The first that differs, one holding a record first: its heap's slot
    /// 0 address, its slot, and its words in memory and on the card.
    pub first: Option<(usize, u32, [u32; 8], [u32; 8])>,
}

/// A window of one image a check reads: the image, its first slot, how
/// many, and their bytes as the check began.
type Window = (Arc<Image>, u32, u32, Vec<u8>);

/// Reads a window of the slots of each image whose card side is there in
/// memory, the next window of each in turn; none where it has gone.
fn windows() -> Vec<Window> {
    let images = images();
    let mut windows = Vec::new();
    for image in images.iter() {
        if image.gone.load(Ordering::SeqCst) || image.placement().is_none() {
            continue;
        }
        let first = image.checked.load(Ordering::Relaxed) % image.count;
        let count = WINDOW.min(image.count - first);
        image
            .checked
            .store((first + count) % image.count, Ordering::Relaxed);
        let mut bytes = vec![0_u8; slot_offset(count)];
        let _ = crate::memory::copy::read_whole(image.start + slot_offset(first), &mut bytes);
        windows.push((Arc::clone(image), first, count, bytes));
    }
    windows
}

/// The bytes of `count` slots from `first` of `image` in memory now; none
/// where its heap has gone.
fn read_again(image: &Image, first: u32, count: u32) -> Option<Vec<u8>> {
    let _images = images();
    if image.gone.load(Ordering::SeqCst) {
        return None;
    }
    let mut bytes = vec![0_u8; slot_offset(count)];
    let _ = crate::memory::copy::read_whole(image.start + slot_offset(first), &mut bytes);
    Some(bytes)
}

/// The card buffer holding `image` and where its slot 0 lies in it.
pub(crate) fn card_of(image: &Image) -> Option<(&ID3D12Resource, u64)> {
    match image.place {
        Place::Fed => {
            let start = u64::try_from(image.start).ok()?;
            let copy = feed::copy_holding(start, image.bytes())?;
            let buffer = copy.shader_buffer();
            let (copy_start, _) = copy.range();
            Some((&buffer.resource, buffer.at + (start - copy_start)))
        }
        Place::Own => {
            let buffer = image.buffer.get()?.as_ref()?;
            Some((&buffer.resource, buffer.at))
        }
    }
}

/// Checks the images against memory on `host`: a window of each read, the
/// writes made before it given time to be marked, a round asked and waited
/// for where `round` and rounds run aside, every copy cut so far and every
/// mark sent, then the windows copied back from the card behind them and
/// read again from memory; a slot whose bytes stood still while it read and
/// differ on the card is counted. None where the sender does all of the
/// sending, as the check's own copy would go outside its passes, or where
/// the copy back could not be made or did not run.
pub fn check(host: &Host, round: bool) -> Option<Checked> {
    if crate::memory::sender::aside() {
        return None;
    }
    let windows = windows();
    std::thread::sleep(SETTLE);
    if round && let Some(ticket) = super::aside::ask_early() {
        ticket.wait();
    }
    feed::send_through(host, feed::cut_until().max(1));
    let total: usize = windows.iter().map(|(_, _, _, bytes)| bytes.len()).sum();
    let mut checked = Checked::default();
    if total == 0 {
        return Some(checked);
    }
    let back = factory::make(host, Kind::ReadBack, u64::try_from(total).ok()?)?;
    let mut ups = Vec::with_capacity(windows.len());
    let mut offset = 0_u64;
    for (image, first, _, bytes) in &windows {
        let length = u64::try_from(bytes.len()).ok()?;
        if let Some((resource, at)) = card_of(image) {
            ups.push(Up {
                to: &back.resource,
                at: back.at + offset,
                from: resource,
                offset: at + u64::from(*first) * SLOT,
                length,
            });
        }
        offset += length;
    }
    let value = copy_queue::send(host, &ups, Vec::new())?;
    let began = Instant::now();
    while copy_queue::finished_on(Lane::Shared) < value {
        if began.elapsed() > READ_WAIT || host.removed().is_some() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let card = unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), total)
    };
    let mut at = 0;
    for (image, first, count, before) in &windows {
        let on_card = card.get(at..at + before.len()).unwrap_or_default();
        at += before.len();
        let Some(after) = read_again(image, *first, *count) else {
            continue;
        };
        compare(image, *first, (before, &after, on_card), &mut checked);
    }
    Some(checked)
}

/// Compares the slots from `first` of `image`: their bytes `before` and
/// `after` the check's sends and `on_card`, counted in `checked`.
fn compare(
    image: &Image,
    first: u32,
    (before, after, on_card): (&[u8], &[u8], &[u8]),
    checked: &mut Checked,
) {
    let step = usize::try_from(SLOT).unwrap_or(32);
    let words = |bytes: &[u8]| -> [u32; 8] {
        std::array::from_fn(|at| {
            bytes
                .get(at * 4..at * 4 + 4)
                .and_then(|word| <[u8; 4]>::try_from(word).ok())
                .map_or(0, u32::from_le_bytes)
        })
    };
    for (index, ((was, now), card)) in (0_u32..).zip(
        before
            .chunks_exact(step)
            .zip(after.chunks_exact(step))
            .zip(on_card.chunks_exact(step)),
    ) {
        checked.compared += 1;
        if was != now {
            checked.moved += 1;
            continue;
        }
        if was == card {
            continue;
        }
        checked.differ += 1;
        let record = was
            .first_chunk::<4>()
            .is_some_and(|tag| u32::from_le_bytes(*tag) == super::record::VIEW_TAG);
        let first_record = checked.records == 0;
        if record {
            checked.records += 1;
        }
        if checked.first.is_none() || (record && first_record) {
            checked.first = Some((image.start, first + index, words(was), words(card)));
        }
    }
}

/// Whether the check's thread was started.
static CHECKING: AtomicBool = AtomicBool::new(false);

/// Starts the check's thread, once.
fn start_checking() {
    if CHECKING.swap(true, Ordering::Relaxed) {
        return;
    }
    let started = std::thread::Builder::new()
        .name(String::from("ravana-image-check"))
        .spawn(keep_checking)
        .is_ok();
    tracing::info!(target: "d3d12", started, "the view heaps' images are read back and compared with memory once a second (RAVANA_HEAP_IMAGE_CHECK)");
}

/// The check's thread: a check a second while the host is there, each
/// told, until its device is lost.
fn keep_checking() {
    let mut said_aside = false;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let Some(host) = crate::host::made() else {
            continue;
        };
        if host.removed().is_some() {
            return;
        }
        let Some(checked) = check(host, true) else {
            if crate::memory::sender::aside() && !said_aside {
                said_aside = true;
                tracing::info!(target: "d3d12", "the view heaps' images are not checked while the sender does all of the sending (RAVANA_SENDS_ASIDE)");
            }
            continue;
        };
        told(&checked);
    }
}

/// Tells what a check found: a warning naming the first slot that differs
/// where any did.
fn told(checked: &Checked) {
    match checked.first {
        Some((start, slot, memory, card)) => {
            tracing::warn!(target: "d3d12", compared = checked.compared, moved = checked.moved, differ = checked.differ, records = checked.records, heap = format_args!("{start:#x}"), slot, memory = format_args!("{memory:08x?}"), card = format_args!("{card:08x?}"), "the view heaps' images checked against memory (RAVANA_HEAP_IMAGE_CHECK): slots compared, those that moved meanwhile, those that stood still and differ on the card, of them those holding a record in memory, and the first that differs");
        }
        None => {
            tracing::info!(target: "d3d12", compared = checked.compared, moved = checked.moved, differ = 0, "the view heaps' images checked against memory (RAVANA_HEAP_IMAGE_CHECK): slots compared, those that moved meanwhile, and those that differ on the card");
        }
    }
}
