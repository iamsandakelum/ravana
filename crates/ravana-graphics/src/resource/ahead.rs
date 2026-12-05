//! First uploads ahead of the lists, spec 07's uploads on a copy queue of
//! their own (`RAVANA_UPLOAD_AHEAD`, on unless 0): while stand-ins show for
//! textures not filled yet, the first upload the pass over textures picked
//! by index asks for of a game-filled texture no list has used, in the
//! common state and never uploaded, is not left to the list's lead-in: two
//! threads of Ravana's stage it and copy it on a copy queue of their own,
//! up to 16 MiB or 64 textures a batch, and once the copy has run the
//! texture is noted filled, so the slots that showed its stand-in are made
//! again before the next submission's lists, where before every first
//! upload was staged on the submitting thread within the staging budget
//! and the rest carried. Such a first upload that reaches a submission's
//! lead-in still free to wait, turned down for room when it was asked or
//! carried from a submission before, goes ahead from there the same way.
//! At most 96 MiB are on their way; past that uploads go into the lists
//! as before. An upload a list must have in its
//! own submission waits for one on its way first, a second at most, and no
//! list stages one on its way. The copy queue's copies leave the texture
//! in the common state, from which the lists take it.
//!
//! An upload ahead that lands with its copy unfilled, its memory not all
//! there or all zero, keeps its stand-ins and goes again after 4 frames,
//! then 8, 16 and 32, and then every 64, 64 a frame at most, until its
//! copy is filled or let go; once 120 frames have passed since it first
//! landed so, its stand-ins show its copy whatever it holds while it goes
//! on trying, so a texture whose memory never comes is not grey for good.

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

use super::copies::{self, PcTexture, Upload};
use super::formats::ResourceDescription;
use crate::memory::factory;
use crate::residency::Event;

/// Whether first uploads go ahead of the lists: `RAVANA_UPLOAD_AHEAD`, on
/// unless 0.
static AHEAD: Flag = Flag::new("RAVANA_UPLOAD_AHEAD", Rule::OnUnlessZero);

/// Whether an upload ahead that stages nothing for a copy never filled
/// records zeros into it, so its copy holds zeros rather than what its
/// memory held before: `RAVANA_AHEAD_ZEROS`, on unless 0.
static ZEROS: Flag = Flag::new("RAVANA_AHEAD_ZEROS", Rule::OnUnlessZero);

/// The most bytes of title memory on their way.
const MOST: u64 = 96 << 20;

/// The frames the stand-ins of an upload ahead that landed with its copy
/// unfilled wait before they show its copy whatever it holds.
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
    /// Whether its stand-ins show its copy whatever it holds.
    released: bool,
}

/// The uploads ahead that landed with their copies unfilled.
static PARKED: Mutex<Vec<Parked>> = Mutex::new(Vec::new());

/// Uploads that landed unfilled, sent again, and whose stand-ins were let
/// show their copies, since the meter last spoke.
static PARKING: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Copies whose stand-ins were let show them still unfilled, since the
/// start.
static RELEASED_UNFILLED: AtomicU64 = AtomicU64::new(0);

/// The copies whose stand-ins were let show them still unfilled 120
/// frames after their upload ahead first landed so, since the start.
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

/// Takes `upload` ahead of the lists when it may go: stand-ins on, not
/// asked to go now, its texture never filled nor uploaded nor written by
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
    if copy.filled() || copy.uploads() != 0 || copy.is_written() || copy.state() != COMMON {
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
    /// for it, and notes each texture filled; an upload with nothing staged
    /// of a copy never filled is recorded as zeros, as the reference's job
    /// records its staging buffer whatever it read, and lands unfilled,
    /// showing zeros rather than what its memory held before; one the
    /// queue refused lands unfilled too.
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
                        ZEROS
                            .on()
                            .then(|| copies::staged_zeros(host, upload))
                            .flatten()
                            .map(|staged| (staged, false))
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
        for (copy, buffer, held, filled) in recorded {
            if ran && filled {
                copies::note_ahead(&copy, held);
            }
            factory::give_back(buffer);
        }
        land(batch);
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
/// back, counted, and those waiting for them told; the stand-ins of those
/// that filled their copies let show them, the others parked to go again.
fn land(batch: &[Job]) {
    {
        let mut way = ON_WAY.lock().unwrap_or_else(PoisonError::into_inner);
        way.retain(|at| !batch.iter().any(|(upload, _, _)| key(&upload.copy) == *at));
    }
    for (upload, bytes, asked) in batch {
        if upload.copy.filled() {
            crate::descriptor::standin::landed_ahead(&upload.copy);
        } else {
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
/// has passed, 64 at most; lets the stand-ins of those still unfilled 120
/// frames after they first landed show their copies whatever they hold;
/// and forgets those filled or let go.
pub fn retry() {
    let frame = crate::queue::presents();
    let listed = std::mem::take(&mut *PARKED.lock().unwrap_or_else(PoisonError::into_inner));
    if listed.is_empty() {
        return;
    }
    let mut kept = Vec::with_capacity(listed.len());
    let mut sent = 0;
    for mut entry in listed {
        let Some(copy) = entry.copy.upgrade() else {
            continue;
        };
        if copy.filled() {
            continue;
        }
        if !entry.released && frame >= entry.first + KEEP_STANDING {
            crate::descriptor::standin::landed_ahead(&copy);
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
/// how many had their stand-ins show their copies, with those parked.
fn speak(_frames: u64, _long: bool) {
    let [uploads, bytes, micros, longest, turned] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let [unfilled, again, released] = PARKING
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if uploads + turned + unfilled + again + released == 0 {
        return;
    }
    let parked = PARKED.lock().unwrap_or_else(PoisonError::into_inner).len();
    tracing::info!(target: "d3d12", uploads, mb = bytes >> 20, mean_ms = micros / uploads.max(1) / 1000, longest_ms = longest / 1000, turned_down = turned, unfilled, again, released, parked, "textures uploaded ahead of the lists in the last second");
}
