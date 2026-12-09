//! First uploads ahead of the lists, spec 07's uploads on a copy queue of
//! their own (`RAVANA_UPLOAD_AHEAD`, on unless 0): while slots wait for
//! their copies to be on the card, the first upload the pass over textures
//! picked by index asks for of a game-filled texture no list has used, in
//! the common state and never uploaded, is not left to the list's
//! lead-in: two threads of Ravana's stage it and copy it on a copy queue
//! of their own, up to 16 MiB or 64 textures a batch, and once the copy
//! has run the texture is noted filled and on the card, so the slots that
//! kept what they showed for it are made again at once by the thread that
//! saw the copy land, where before every first upload was staged on the
//! submitting thread within the staging budget and the rest carried. Such a first upload that reaches a submission's
//! lead-in still free to wait, turned down for room when it was asked or
//! carried from a submission before, goes ahead from there the same way.
//! At most 96 MiB are on their way; past that uploads go into the lists
//! as before. An upload a list must have in its
//! own submission waits for one on its way first, a second at most, and no
//! list stages one on its way. The copy queue's copies leave the texture
//! in the common state, from which the lists take it.
//!
//! An upload ahead that lands with its copy unfilled, its memory not all
//! there or all zero, keeps its slots waiting and goes again after 4
//! frames, then 8, 16 and 32, and then every 64, 64 a frame at most, until
//! its copy is filled, let go, or taken out for a coarser one whose memory
//! is there. With `RAVANA_PARTIAL_UPLOADS` set, as before, such an upload
//! records zeros into its copy, and once 120 frames have passed since it
//! first landed so its copy is taken as on the card whatever it holds, so
//! its slots show it.
//!
//! With `RAVANA_REUPLOAD_AHEAD`, on unless 0, a re-upload the pass finds,
//! the memory of a filled copy changed, is read ahead too, and so is the
//! upload of a filled copy a submission's lists must have in it, handed as
//! the submission goes into the line, where the write log saw its memory
//! written since the copy's last upload: a thread of its own stamps each
//! with the write log's answer for the texture's memory, then reads and
//! detiles it as a lead-in would while the lists are recorded and the
//! line works, up to 64 MiB, and the lead-in of the submission that asked
//! it takes that staging rather than read the texture itself, but only
//! where the write log answers for that memory and noted no write there
//! since the read's stamp; else it reads the texture as before, the
//! refusal counted. The copy is still made in the lead-in, on the lists'
//! own queue, so no list ever reads the copy while it is written or shows
//! what memory held before. A staging no lead-in took within 8 frames is
//! let go.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence,
    ID3D12GraphicsCommandList,
};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::core::Interface;

use super::copies::{self, PcTexture, Staged, Upload};
use super::formats::ResourceDescription;
use crate::memory::factory;
use crate::residency::Event;

/// Whether first uploads go ahead of the lists: `RAVANA_UPLOAD_AHEAD`, on
/// unless 0.
static AHEAD: Flag = Flag::new("RAVANA_UPLOAD_AHEAD", Rule::OnUnlessZero);

/// The most bytes of title memory on their way.
const MOST: u64 = 96 << 20;

/// The frames the slots of an upload ahead that landed with its copy
/// unfilled wait, with `RAVANA_PARTIAL_UPLOADS` set, before they show its
/// copy whatever it holds.
const KEEP_STANDING: u64 = 120;

/// The longest gap, in frames, between two goes of an upload that landed
/// with its copy unfilled.
const MOST_GAP: u64 = 64;

/// The most uploads that landed unfilled one frame sends again.
const MOST_AGAIN: usize = 64;

/// The most bytes and textures one batch takes.
const BATCH: (u64, usize) = (16 << 20, 64);

/// The longest an upload a list must have waits for one on its way.
const WAIT: Duration = Duration::from_secs(1);

/// The tracked state a texture must be in to go ahead: common.
const COMMON: u32 = 0;

/// An upload on its way: the upload, its bytes and when it was asked.
type Job = (Upload, u64, Instant);

/// The uploads waiting for a thread, oldest first.
static QUEUE: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());

/// Told when an upload waits for a thread.
static QUEUED: Condvar = Condvar::new();

/// The copies whose upload is on its way, by address.
static ON_WAY: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Told when uploads on their way have landed.
static LANDED: Condvar = Condvar::new();

/// The bytes on their way.
static BYTES: AtomicU64 = AtomicU64::new(0);

/// Since the meter last spoke: uploads landed, their bytes, microseconds
/// from their asking until they landed, the longest, and askings turned
/// down for want of room.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Whether the line of uploads ahead was given to the meter.
static SPEAKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// An upload ahead that landed with its copy unfilled, kept to go again.
#[derive(Debug)]
struct Parked {
    /// The copy, let go of when nothing else holds it.
    copy: Weak<PcTexture>,
    /// Where the texture's memory starts.
    address: u64,
    /// The title's description of the texture.
    description: ResourceDescription,
    /// The frame it first landed unfilled in.
    first: u64,
    /// The frame it may go again from.
    next: u64,
    /// The goes it had since.
    tries: u32,
    /// Whether its slots show its copy whatever it holds.
    released: bool,
}

/// The uploads ahead that landed with their copies unfilled.
static PARKED: Mutex<Vec<Parked>> = Mutex::new(Vec::new());

/// Whether re-uploads are read ahead of the lists: `RAVANA_REUPLOAD_AHEAD`,
/// on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests read ahead only where they say so")
)]
static REUPLOAD_AHEAD: Flag = Flag::new("RAVANA_REUPLOAD_AHEAD", Rule::OnUnlessZero);

/// Whether a test has re-uploads read ahead whatever the switch says.
#[cfg(test)]
pub(crate) static REREAD_TESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether re-uploads are read ahead, as `RAVANA_REUPLOAD_AHEAD` says; in
/// tests only where a test has them, so no other test's uploads race a
/// read ahead.
fn rereads_on() -> bool {
    #[cfg(test)]
    {
        REREAD_TESTED.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        REUPLOAD_AHEAD.on()
    }
}

/// The most bytes of re-uploads being read, or read and not taken.
const MOST_REREAD: u64 = 64 << 20;

/// The frames a re-upload read ahead waits for a lead-in to take it.
const REREAD_FRAMES: u64 = 8;

/// A re-upload read ahead: its copy, what was staged, the write log's
/// stamp taken before the read, its bytes and the frame it was read in.
#[derive(Debug)]
struct Reread {
    /// The copy, let go of when nothing else holds it.
    copy: Weak<PcTexture>,
    /// The staging read and detiled.
    staged: Staged,
    /// The write log's stamp of its memory taken before the read: a write
    /// noted there after it is one the bytes read may lack.
    stamp: u64,
    /// The bytes of title memory read.
    bytes: u64,
    /// The frame it was read in.
    frame: u64,
}

/// Re-uploads waiting for the reading thread, with whether the write log
/// is to be asked first whether their memory was written since their
/// copy's last upload.
static REREAD_QUEUE: Mutex<VecDeque<(Upload, bool)>> = Mutex::new(VecDeque::new());

/// The most copies whose re-upload waits for the reading thread or is
/// read at once.
const MOST_WAITING: usize = 256;

/// Told when a re-upload waits for the reading thread.
static REREAD_QUEUED: Condvar = Condvar::new();

/// The copies whose re-upload waits for the reading thread or is read.
static REREADING: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The re-uploads read ahead and not taken, by copy.
static REREAD: Mutex<Vec<(usize, Reread)>> = Mutex::new(Vec::new());

/// The bytes of re-uploads being read, or read and not taken.
static REREAD_BYTES: AtomicU64 = AtomicU64::new(0);

/// Since the meter last spoke: re-uploads handed to the reading thread,
/// read, taken by lead-ins, found changed since their read, let go
/// untaken, turned down for want of room, refused at their take as the
/// write log could not answer for their memory, not read as it could not
/// stamp it, and asked by a lead-in while still being read.
static REREADS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// Where [`REREADS`] counts a refusal at the take for want of the write
/// log's answer.
const UNTOLD: usize = 6;

/// Where [`REREADS`] counts a re-upload not read for want of a stamp.
const UNSTAMPED: usize = 7;

/// Where [`REREADS`] counts a lead-in that asked while the read went on.
const LATE: usize = 8;

thread_local! {
    /// Whether this thread is the one reading ahead, whose own staging
    /// never takes what it read.
    static READER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Re-uploads read, taken by lead-ins and found changed since their read,
/// since the start.
static REREAD_TOTALS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The re-uploads read ahead, taken by lead-ins and found changed since
/// their read, since the start.
pub fn reread_totals() -> [u64; 3] {
    REREAD_TOTALS
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed))
}

/// Hands `upload`, the re-upload of a filled copy whose memory the pass
/// found changed, to the thread that reads and detiles it ahead of the
/// lists, so the lead-in of its submission takes the staging rather than
/// read the texture: not when it is asked to go now, nor as `hand`
/// says.
pub fn reread(upload: &Upload) {
    if upload.now {
        return;
    }
    hand(upload, false);
}

/// Hands `upload`, one a submission's lists ask of a filled copy, to the
/// thread that reads ahead, which asks the write log whether its memory
/// was written since the copy's last upload and reads it only then: not
/// for a video plane or an upload treated as a bake's source, nor as
/// `hand` says.
pub fn read_asked(upload: &Upload) {
    if upload.description.is_plane() || upload.for_bake() {
        return;
    }
    hand(upload, true);
}

/// Hands `upload` to the thread that reads ahead, the write log asked
/// there first when `asked`: not when re-uploads are not read ahead, its
/// copy is unfilled or written by the card, or its re-upload waits or was
/// read already; turned down, counted, while 256 copies' wait or are read.
/// Its bytes are reckoned by the thread, so a submission handing its
/// uploads works out no layout.
fn hand(upload: &Upload, asked: bool) {
    let copy = &upload.copy;
    if !rereads_on() || !copy.filled() || copy.is_written() {
        return;
    }
    let at = key(copy);
    {
        let mut reading = REREADING.lock().unwrap_or_else(PoisonError::into_inner);
        let read = REREAD
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(known, _)| *known == at);
        if read || reading.contains(&at) {
            return;
        }
        if reading.len() >= MOST_WAITING {
            REREADS[5].fetch_add(1, Ordering::Relaxed);
            return;
        }
        if !reader() {
            return;
        }
        reading.push(at);
    }
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    REREADS[0].fetch_add(1, Ordering::Relaxed);
    REREAD_QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back((upload.clone(), asked));
    REREAD_QUEUED.notify_one();
}

/// The bytes of title memory `upload` reads, taken from what may be read
/// ahead at once; none, turned down and counted, when 64 MiB would be
/// passed, or when its texture has no layout.
fn reserve(upload: &Upload) -> Option<u64> {
    let (from, to) = copies::upload_span(upload)?;
    let bytes = to - from;
    let reserved = REREAD_BYTES.try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
        (held + bytes <= MOST_REREAD).then_some(held + bytes)
    });
    if reserved.is_err() {
        REREADS[5].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    Some(bytes)
}

/// Whether the thread that reads re-uploads ahead runs, started the first
/// time.
fn reader() -> bool {
    static READER: OnceLock<bool> = OnceLock::new();
    *READER.get_or_init(|| {
        std::thread::Builder::new()
            .name(String::from("ravana-reread"))
            .spawn(read_rereads)
            .is_ok()
    })
}

/// Reads the re-uploads handed to it, for ever, each within the bytes
/// that may be read ahead at once, [`reserve`], staged as a lead-in
/// stages it under the write log's stamp taken before, [`read_ahead`],
/// and kept for the lead-in that takes it when it staged bytes with their
/// fingerprint, else let go.
fn read_rereads() {
    READER.with(|reader| reader.set(true));
    loop {
        let (upload, asked) = {
            let mut queue = REREAD_QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if let Some(job) = queue.pop_front() {
                    break job;
                }
                queue = REREAD_QUEUED
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let at = key(&upload.copy);
        let Some(bytes) = reserve(&upload) else {
            REREADING
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|&known| known != at);
            continue;
        };
        let staged = crate::host::made().and_then(|host| read_ahead(host, &upload, asked));
        match staged {
            Some((staged, stamp)) if staged.digest() != 0 => {
                REREADS[1].fetch_add(1, Ordering::Relaxed);
                REREAD_TOTALS[0].fetch_add(1, Ordering::Relaxed);
                let reread = Reread {
                    copy: Arc::downgrade(&upload.copy),
                    staged,
                    stamp,
                    bytes,
                    frame: crate::queue::presents(),
                };
                REREAD
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((at, reread));
            }
            other => {
                if let Some((staged, _)) = other {
                    factory::give_back(staged.buffer);
                }
                REREAD_BYTES.fetch_sub(bytes, Ordering::Relaxed);
            }
        }
        REREADING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|&known| known != at);
    }
}

/// The staging of `upload`, read on `host` as a lead-in stages it, with
/// the write log's stamp of the texture's memory taken before the read,
/// the kernel asked where it watches that memory and the log otherwise,
/// the stamp the staging notes lifted to it: none where the log answers
/// nothing for that memory, counted; where `asked` and the log noted no
/// write there since the copy's last upload, which its lead-in then
/// decides as before; or where the staging stages nothing.
fn read_ahead(host: &crate::host::Host, upload: &Upload, asked: bool) -> Option<(Staged, u64)> {
    let (from, to) = copies::upload_span(upload)?;
    let (from, to) = (usize::try_from(from).ok()?, usize::try_from(to).ok()?);
    let _caller = ravana_watch::ask::asking_for("ahead read");
    let mut written = Vec::new();
    let Some(stamp) = ravana_watch::ask::query_now(from, to, &mut written)
        .or_else(|| ravana_watch::ask::query(from, to, true, &mut written))
    else {
        REREADS[UNSTAMPED].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    let taken = upload.copy.taken_stamp();
    if asked && taken != 0 && !written.iter().any(|&(_, at)| at > taken) {
        return None;
    }
    let mut staged = copies::staged(host, upload)?;
    staged.lift_stamp(stamp);
    Some((staged, stamp))
}

/// The staging of `upload`'s re-upload read ahead, for the lead-in about
/// to stage it: taken when the reading thread read it for the same copy
/// and the write log, asked about title memory `(from, size)`, noted no
/// write there since the read's stamp, as `untouched` says; let go and
/// counted when it noted one, or when it answers nothing for that memory;
/// none when there is none, counted when the thread still reads it, and
/// never on the reading thread itself.
pub fn take_reread(upload: &Upload, (from, size): (usize, usize)) -> Option<Staged> {
    if READER.with(std::cell::Cell::get) {
        return None;
    }
    let at = key(&upload.copy);
    let found = {
        let mut read = REREAD.lock().unwrap_or_else(PoisonError::into_inner);
        read.iter()
            .position(|(known, _)| *known == at)
            .map(|place| read.swap_remove(place).1)
    };
    let Some(reread) = found else {
        if REREADING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&at)
        {
            REREADS[LATE].fetch_add(1, Ordering::Relaxed);
        }
        return None;
    };
    REREAD_BYTES.fetch_sub(reread.bytes, Ordering::Relaxed);
    let same = reread
        .copy
        .upgrade()
        .is_some_and(|copy| Arc::ptr_eq(&copy, &upload.copy));
    match same.then(|| untouched(reread.stamp, (from, size))) {
        Some(Some(true)) => {
            REREADS[2].fetch_add(1, Ordering::Relaxed);
            REREAD_TOTALS[1].fetch_add(1, Ordering::Relaxed);
            return Some(reread.staged);
        }
        Some(None) => {
            REREADS[UNTOLD].fetch_add(1, Ordering::Relaxed);
        }
        _ => {
            REREADS[3].fetch_add(1, Ordering::Relaxed);
            REREAD_TOTALS[2].fetch_add(1, Ordering::Relaxed);
        }
    }
    factory::give_back(reread.staged.buffer);
    None
}

/// Whether the write log, asked about title memory `(from, size)`, noted
/// no write there since `stamp`; none where it answers nothing for that
/// memory.
fn untouched(stamp: u64, (from, size): (usize, usize)) -> Option<bool> {
    let _caller = ravana_watch::ask::asking_for("ahead check");
    let mut written = Vec::new();
    ravana_watch::ask::query(from, from.saturating_add(size), true, &mut written)?;
    Some(!written.iter().any(|&(_, at)| at > stamp))
}

/// Lets go of the re-uploads read ahead that no lead-in took within 8
/// frames of frame `frame`, or whose copy is gone.
fn sweep_rereads(frame: u64) {
    let gone: Vec<(usize, Reread)> = {
        let mut read = REREAD.lock().unwrap_or_else(PoisonError::into_inner);
        let all = std::mem::take(&mut *read);
        let (gone, kept) = all.into_iter().partition(|(_, reread)| {
            frame >= reread.frame + REREAD_FRAMES || reread.copy.strong_count() == 0
        });
        *read = kept;
        gone
    };
    for (_, reread) in gone {
        REREAD_BYTES.fetch_sub(reread.bytes, Ordering::Relaxed);
        REREADS[4].fetch_add(1, Ordering::Relaxed);
        factory::give_back(reread.staged.buffer);
    }
}

/// Uploads that landed unfilled, sent again, and whose slots were let
/// show their copies, since the meter last spoke.
static PARKING: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Copies whose slots were let show them still unfilled, since the
/// start.
static RELEASED_UNFILLED: AtomicU64 = AtomicU64::new(0);

/// The copies whose slots were let show them still unfilled 120 frames
/// after their upload ahead first landed so, since the start.
pub fn released_unfilled() -> u64 {
    RELEASED_UNFILLED.load(Ordering::Relaxed)
}

/// Where `copy` is, the key it is on its way under.
fn key(copy: &PcTexture) -> usize {
    std::ptr::from_ref(copy).addr()
}

/// Whether the upload of `copy` is on its way, so no list stages it.
pub fn on_way(copy: &PcTexture) -> bool {
    ON_WAY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&key(copy))
}

/// Takes `upload` ahead of the lists when it may go: slots waiting for
/// their copies, as `RAVANA_SHOW_AFTER` has them, not asked to go now, its texture never filled nor uploaded nor written by
/// the card, in the common state, with room on the way and the threads
/// started; true too when it is on its way already. False leaves it to the
/// list.
pub fn take(upload: &Upload) -> bool {
    if !AHEAD.on() || upload.now || !crate::descriptor::standin::on() {
        return false;
    }
    let copy = &upload.copy;
    if on_way(copy) {
        return true;
    }
    if copy.filled()
        || copy.uploads() != 0
        || copy.is_written()
        || copy.state() != COMMON
        || copy.laid().is_some()
    {
        return false;
    }
    let Some((from, to)) = copies::upload_span(upload) else {
        return false;
    };
    let bytes = to - from;
    if BYTES.load(Ordering::Relaxed) + bytes > MOST {
        COUNTS[4].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    if workers().is_none() {
        return false;
    }
    {
        let mut way = ON_WAY.lock().unwrap_or_else(PoisonError::into_inner);
        if way.contains(&key(copy)) {
            return true;
        }
        way.push(key(copy));
    }
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    BYTES.fetch_add(bytes, Ordering::Relaxed);
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back((upload.clone(), bytes, Instant::now()));
    QUEUED.notify_one();
    true
}

/// Waits, a second at most, for the upload of `copy` on its way, when one
/// is: a list about to take its upload in its own submission.
pub fn wait_for(copy: &PcTexture) {
    let started = Instant::now();
    let mut way = ON_WAY.lock().unwrap_or_else(PoisonError::into_inner);
    while way.contains(&key(copy)) {
        let Some(left) = WAIT.checked_sub(started.elapsed()) else {
            return;
        };
        way = LANDED
            .wait_timeout(way, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

/// The copy queue the threads copy on, made with them the first time;
/// none where the device makes no queue or no thread starts.
fn workers() -> Option<&'static ID3D12CommandQueue> {
    static WORKERS: OnceLock<Option<ID3D12CommandQueue>> = OnceLock::new();
    WORKERS
        .get_or_init(|| {
            let host = crate::host::made()?;
            let device = host.device();
            let description = D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COPY,
                ..Default::default()
            };
            let queue: ID3D12CommandQueue =
                unsafe { device.CreateCommandQueue(&raw const description) }.ok()?;
            crate::removal::name(&queue, || String::from("the uploads-ahead copy queue"));
            for number in 0..2 {
                let worker = Worker::new(device, queue.clone())?;
                std::thread::Builder::new()
                    .name(format!("ravana-ahead-{number}"))
                    .spawn(move || worker.work())
                    .ok()?;
            }
            Some(queue)
        })
        .as_ref()
}

/// A thread's copy list, with the queue, fence and event it runs it with.
#[derive(Debug)]
struct Worker {
    /// The copy queue.
    queue: ID3D12CommandQueue,
    /// The list's allocator.
    allocator: ID3D12CommandAllocator,
    /// The copy list.
    list: ID3D12GraphicsCommandList,
    /// The fence its batches signal.
    fence: ID3D12Fence,
    /// The event it waits for them on.
    event: Event,
}

impl Worker {
    /// A worker on `device` copying on `queue`; none where the device
    /// makes no list, fence or event.
    fn new(device: &ID3D12Device, queue: ID3D12CommandQueue) -> Option<Self> {
        let allocator: ID3D12CommandAllocator =
            unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY) }.ok()?;
        let list: ID3D12GraphicsCommandList =
            unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None) }
                .ok()?;
        crate::removal::name(&list, || String::from("an uploads-ahead list"));
        unsafe { list.Close() }.ok()?;
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        Some(Self {
            queue,
            allocator,
            list,
            fence,
            event: Event::new().ok()?,
        })
    }

    /// Takes batches as they come, for ever: each staged, copied, waited
    /// for and its textures noted filled.
    fn work(self) {
        let mut value = 0;
        loop {
            let batch = next_batch();
            value += 1;
            self.run(&batch, value);
        }
    }

    /// Stages `batch`, copies it on the queue as the fence's `value`, waits
    /// for it, a card lost by then reported as met on this queue, and notes
    /// each texture filled; an upload with nothing staged of a copy never
    /// filled records the copy's blank, a neutral surface, or zeros with
    /// `RAVANA_PARTIAL_UPLOADS` set, as before, and lands unfilled, as does
    /// one the queue refused. Once the batch has landed and those waiting
    /// for it were told, the slots held for the copies it filled are made
    /// again here, so they show the copies the moment they are on the card.
    fn run(&self, batch: &[Job], value: u64) {
        let Some(host) = crate::host::made() else {
            land(batch);
            return;
        };
        let opened = unsafe { self.allocator.Reset() }.is_ok()
            && unsafe { self.list.Reset(&self.allocator, None) }.is_ok();
        let mut recorded = Vec::new();
        if opened {
            for (upload, _, _) in batch {
                let staged = copies::staged(host, upload)
                    .map(|staged| (staged, true))
                    .or_else(|| {
                        let neutral = !copies::partial_uploads();
                        copies::staged_blank(host, upload, neutral).map(|staged| (staged, false))
                    });
                if let Some((staged, filled)) = staged {
                    let (buffer, held) = copies::record_ahead(&self.list, &upload.copy, staged);
                    recorded.push((Arc::clone(&upload.copy), buffer, held, filled));
                }
            }
        }
        let ran = opened
            && unsafe { self.list.Close() }.is_ok()
            && self.list.cast::<ID3D12CommandList>().is_ok_and(|list| {
                unsafe { self.queue.ExecuteCommandLists(&[Some(list)]) };
                crate::failure::if_lost(|| String::from("an uploads-ahead list"));
                unsafe { self.queue.Signal(&self.fence, value) }.is_ok()
            })
            && unsafe { self.fence.SetEventOnCompletion(value, self.event.0) }.is_ok();
        if ran {
            let _ = unsafe { WaitForSingleObject(self.event.0, INFINITE) };
        }
        crate::failure::if_lost(|| String::from("an uploads-ahead list, waited for"));
        let mut noted = false;
        for (copy, buffer, held, filled) in recorded {
            if ran && filled {
                copies::note_ahead(&copy, held);
                noted = true;
            }
            factory::give_back(buffer);
        }
        land(batch);
        if noted {
            crate::descriptor::standin::swap(host);
        }
    }
}

/// The next batch: the uploads waiting, oldest first, up to 16 MiB or 64
/// textures, waited for while there are none.
fn next_batch() -> Vec<Job> {
    let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    while queue.is_empty() {
        queue = QUEUED.wait(queue).unwrap_or_else(PoisonError::into_inner);
    }
    let mut batch = Vec::new();
    let mut bytes = 0;
    while bytes < BATCH.0
        && batch.len() < BATCH.1
        && let Some(job) = queue.pop_front()
    {
        bytes += job.1;
        batch.push(job);
    }
    batch
}

/// The uploads of `batch` have landed: off the way, their bytes given
/// back, counted, and those waiting for them told; those that did not fill
/// their copies parked to go again, the slots of the others made again by
/// the caller, their copies now on the card.
fn land(batch: &[Job]) {
    {
        let mut way = ON_WAY.lock().unwrap_or_else(PoisonError::into_inner);
        way.retain(|at| !batch.iter().any(|(upload, _, _)| key(&upload.copy) == *at));
    }
    for (upload, bytes, asked) in batch {
        if !upload.copy.filled() {
            park(upload);
        }
        let micros = u64::try_from(asked.elapsed().as_micros()).unwrap_or(u64::MAX);
        BYTES.fetch_sub(*bytes, Ordering::Relaxed);
        COUNTS[0].fetch_add(1, Ordering::Relaxed);
        COUNTS[1].fetch_add(*bytes, Ordering::Relaxed);
        COUNTS[2].fetch_add(micros, Ordering::Relaxed);
        COUNTS[3].fetch_max(micros, Ordering::Relaxed);
    }
    LANDED.notify_all();
}

/// The frames before an upload that landed unfilled after `tries` goes
/// goes again: 4, doubled each go, 64 at most.
const fn gap(tries: u32) -> u64 {
    let gap = 4_u64 << if tries < 4 { tries } else { 4 };
    if gap < MOST_GAP { gap } else { MOST_GAP }
}

/// Parks `upload`, which landed with its copy unfilled, to go again after
/// its gap: once for each copy, its goes counted.
fn park(upload: &Upload) {
    PARKING[0].fetch_add(1, Ordering::Relaxed);
    let frame = crate::queue::presents();
    let at = key(&upload.copy);
    let mut parked = PARKED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = parked
        .iter_mut()
        .find(|known| known.copy.as_ptr().addr() == at)
    {
        known.tries += 1;
        known.next = frame + gap(known.tries);
        return;
    }
    parked.push(Parked {
        copy: Arc::downgrade(&upload.copy),
        address: upload.address,
        description: upload.description,
        first: frame,
        next: frame + gap(0),
        tries: 0,
        released: false,
    });
}

/// Sends again, ahead of this frame's passes, the parked uploads whose gap
/// has passed, 64 at most; with `RAVANA_PARTIAL_UPLOADS` set, takes the
/// copies of those still unfilled 120 frames after they first landed as on
/// the card whatever they hold, so their slots show them; and forgets those filled, let go
/// or due to be taken out for coarser copies. The re-uploads read ahead
/// that no lead-in took in time are let go first.
pub fn retry() {
    let frame = crate::queue::presents();
    sweep_rereads(frame);
    let listed = std::mem::take(&mut *PARKED.lock().unwrap_or_else(PoisonError::into_inner));
    if listed.is_empty() {
        return;
    }
    let partial = copies::partial_uploads();
    let mut kept = Vec::with_capacity(listed.len());
    let mut sent = 0;
    for mut entry in listed {
        let Some(copy) = entry.copy.upgrade() else {
            continue;
        };
        if copy.filled() || copy.coarser().is_some() {
            continue;
        }
        if partial && !entry.released && frame >= entry.first + KEEP_STANDING {
            copy.note_uploaded(crate::host::made().map_or(1, crate::host::Host::finished));
            entry.released = true;
            PARKING[2].fetch_add(1, Ordering::Relaxed);
            RELEASED_UNFILLED.fetch_add(1, Ordering::Relaxed);
        }
        if sent < MOST_AGAIN && frame >= entry.next && !on_way(&copy) {
            let upload = Upload {
                copy: Arc::clone(&copy),
                address: entry.address,
                description: entry.description,
                now: false,
                source: false,
                kept: false,
                changed: false,
            };
            if take(&upload) {
                sent += 1;
                entry.next = frame + gap(entry.tries + 1);
                PARKING[1].fetch_add(1, Ordering::Relaxed);
            }
        }
        kept.push(entry);
    }
    PARKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(kept);
}

/// Tells what the uploads ahead did in the last second, when they did
/// anything: uploads landed, their megabytes, the mean and longest
/// milliseconds from asking to landing, askings turned down for want of
/// room, and of those landed unfilled, how many, how many went again and
/// how many had their slots show their copies, with those parked; and
/// of the re-uploads read ahead, those handed, read, taken, found changed,
/// let go untaken, turned down for room, refused for want of the write
/// log's answer, not read for want of a stamp, and asked while still read,
/// with the refusals at the take, the changed and the unanswered,
/// together.
fn speak(_frames: u64, _long: bool) {
    let [uploads, bytes, micros, longest, turned] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let [unfilled, again, released] = PARKING
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let [
        handed,
        read,
        taken,
        changed,
        dropped,
        refused,
        untold,
        unstamped,
        late,
    ] = REREADS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if uploads + turned + unfilled + again + released + handed + refused == 0 {
        return;
    }
    let parked = PARKED.lock().unwrap_or_else(PoisonError::into_inner).len();
    tracing::info!(target: "d3d12", uploads, mb = bytes >> 20, mean_ms = micros / uploads.max(1) / 1000, longest_ms = longest / 1000, turned_down = turned, unfilled, again, released, parked, rereads = handed, reread = read, reread_taken = taken, reread_changed = changed, reread_dropped = dropped, reread_turned_down = refused, reread_untold = untold, reread_unstamped = unstamped, reread_late = late, guard_refused = changed + untold, "textures uploaded ahead of the lists in the last second, and the re-uploads read ahead (RAVANA_REUPLOAD_AHEAD)");
}
