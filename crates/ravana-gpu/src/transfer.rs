//! The copy queue texture uploads run on. Workers describe their copies,
//! from upload memory they filled, from title memory where an open arena
//! holds it, or from zeros; a flusher thread records what has gathered
//! into one list, runs it and signals the queue's timeline, so no thread
//! waits for a copy to finish. An upload is done once the batch holding
//! its last copy is signalled, or at once when it copies nothing. A
//! submission of the game's work waits on the CPU only until every upload
//! queued before it is done so, and then on the GPU with one wait on the
//! copy queue's timeline, which the game's queues share: memory retired
//! while a copy may still read it waits for the copy too. A list that will
//! not close is never run or reset; it is recorded once more from the
//! copies' descriptions after idle upload memory is let go, and its
//! uploads are taken as lost after that.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_SYNC_COPY, D3D12_COMMAND_LIST_TYPE_COPY,
    D3D12_COMMAND_QUEUE_DESC, D3D12_COMMAND_QUEUE_PRIORITY_HIGH, D3D12_FENCE_FLAG_NONE,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Fence,
    ID3D12GraphicsCommandList7, ID3D12Resource,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

use crate::pool::{self, Kind};
use crate::staging::Piece;
use crate::texture::HostTexture;
use crate::timeline::{self, Stamp, Timeline};

/// Copies a batch holds before it is run whatever else waits.
const MOST_COPIES: usize = 512;

/// Bytes of upload memory a batch fills before it is run whatever else
/// waits.
const MOST_STAGED: u64 = 32 << 20;

/// How long the first copy of a batch waits for others to join it.
const GATHER: Duration = Duration::from_millis(1);

/// How long a worker waits at a time for a batch to pass when upload
/// memory is all in use.
const ROOM_WAIT: Duration = Duration::from_millis(50);

/// How long the flusher sleeps while nothing is gathered or in flight.
const IDLE_WAIT: Duration = Duration::from_millis(250);

/// How often idle upload memory is looked at.
const TRIM_EVERY: Duration = Duration::from_millis(250);

/// One copy into a subresource of a PC texture from a buffer.
#[derive(Debug)]
pub(crate) struct Copy {
    /// The texture.
    pub(crate) texture: ID3D12Resource,
    /// The subresource.
    pub(crate) subresource: u32,
    /// Where in it the copy lands: across, down and deep, in texels.
    pub(crate) at: [u32; 3],
    /// The buffer read.
    pub(crate) source: ID3D12Resource,
    /// How the bytes lie in the buffer.
    pub(crate) footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    /// The section of the arena whose buffer it reads, if it reads one.
    pub(crate) arena: Option<u64>,
}

/// What one upload adds to a batch.
#[derive(Debug, Default)]
pub(crate) struct Work {
    /// Its copies, in order.
    pub(crate) copies: Vec<Copy>,
    /// The upload memory they read.
    pub(crate) pieces: Vec<Piece>,
    /// Bytes copied straight from title memory.
    pub(crate) arena_bytes: u64,
    /// Bytes the CPU wrote into upload memory.
    pub(crate) staged_bytes: u64,
    /// Bytes of zeros copied.
    pub(crate) zero_bytes: u64,
}

impl Work {
    /// Bytes it copies in all.
    pub(crate) const fn bytes(&self) -> u64 {
        self.arena_bytes + self.staged_bytes + self.zero_bytes
    }
}

/// The batch being gathered.
#[derive(Debug, Default)]
struct Open {
    /// Its copies, in order.
    copies: Vec<Copy>,
    /// The upload memory they read.
    pieces: Vec<Piece>,
    /// The textures they write, kept until the batch has run.
    textures: Vec<Arc<HostTexture>>,
    /// The uploads done once it is signalled.
    seqs: Vec<u64>,
    /// The ticket of the last work added to it.
    ticket: u64,
    /// When its first copy came.
    since: Option<Instant>,
    /// Bytes of upload memory it fills.
    staged: u64,
    /// Bytes it copies.
    bytes: u64,
    /// Whether it is to be run at once.
    now: bool,
}

impl Open {
    /// Whether it is to be run now: asked for, or its first copy waited
    /// long enough, or it is large. A batch of no copies that uploads wait
    /// for is run only to signal its value.
    fn due(&self) -> bool {
        (!self.copies.is_empty() || !self.seqs.is_empty())
            && (self.now
                || self.since.is_some_and(|since| since.elapsed() >= GATHER)
                || self.copies.len() >= MOST_COPIES
                || self.staged >= MOST_STAGED)
    }
}

/// A batch the copy queue runs.
#[derive(Debug)]
struct Flight {
    /// Its timeline value.
    value: u64,
    /// The textures it writes, kept until it has run.
    _textures: Vec<Arc<HostTexture>>,
    /// When it was run.
    sent: Instant,
    /// Bytes it copies.
    bytes: u64,
    /// The ticket of the last work added to it.
    ticket: u64,
}

/// The copy queue and the batches on it.
#[derive(Debug)]
struct Transfer {
    /// The queue.
    queue: ID3D12CommandQueue,
    /// Its timeline's index.
    index: usize,
    /// Its timeline.
    timeline: &'static Timeline,
    /// The batch being gathered.
    open: Mutex<Open>,
    /// Woken when the batch may be due.
    gathered: Condvar,
    /// Batches run and not yet seen done, oldest first.
    flight: Mutex<VecDeque<Flight>>,
}

/// Which uploads are done and the highest batch value among them.
#[derive(Debug, Default)]
struct Frontier {
    /// Every upload up to this one is done.
    through: u64,
    /// Uploads done past `through`, with their batch values.
    done: BTreeMap<u64, u64>,
    /// The highest batch value of the uploads through `through`.
    value: u64,
}

impl Frontier {
    /// Marks uploads `seqs` done with their copies in the batch of `value`
    /// (0 for none); whether every upload up to a later one is now done.
    fn finish(&mut self, seqs: &[u64], value: u64) -> bool {
        for &seq in seqs {
            if seq > self.through {
                let entry = self.done.entry(seq).or_insert(0);
                *entry = (*entry).max(value);
            }
        }
        let before = self.through;
        while let Some(done) = self.done.remove(&(self.through + 1)) {
            self.through += 1;
            self.value = self.value.max(done);
        }
        self.through != before
    }
}

/// Every upload up to this one is done.
static THROUGH: AtomicU64 = AtomicU64::new(0);

/// Tickets handed to work added to batches, in the order the batches run.
static TICKETS: AtomicU64 = AtomicU64::new(0);

/// Every ticket up to this one is in a batch the copy queue has passed.
static PASSED_TICKETS: AtomicU64 = AtomicU64::new(0);

/// The highest batch value of the uploads done through [`THROUGH`].
static VALUE: AtomicU64 = AtomicU64::new(0);

/// The uploads done.
static FRONTIER: Mutex<Frontier> = Mutex::new(Frontier {
    through: 0,
    done: BTreeMap::new(),
    value: 0,
});

/// Whether the device is lost, or the copy queue would not signal: copies
/// are then left out and nothing waits for them.
static LOST: AtomicBool = AtomicBool::new(false);

/// What the copy queue did since it was last counted.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Counts {
    /// Batches run.
    pub(crate) batches: u64,
    /// Copies run.
    pub(crate) copies: u64,
    /// Bytes copied straight from title memory.
    pub(crate) arena_bytes: u64,
    /// Bytes the CPU wrote into upload memory.
    pub(crate) staged_bytes: u64,
    /// Bytes of zeros copied.
    pub(crate) zero_bytes: u64,
    /// Bytes of the batches seen done.
    pub(crate) done_bytes: u64,
    /// Microseconds from running those batches to seeing them done.
    pub(crate) done_micros: u64,
    /// Times a worker waited for upload memory.
    pub(crate) room_waits: u64,
    /// Microseconds workers waited for upload memory.
    pub(crate) room_micros: u64,
    /// Waits on the GPU a queue of the game's made for copies.
    pub(crate) gpu_waits: u64,
    /// Batches lost: their list would not close.
    pub(crate) lost: u64,
}

/// Counters behind [`Counts`], in its order.
mod counter {
    /// Batches run.
    pub(super) const BATCHES: usize = 0;
    /// Copies run.
    pub(super) const COPIES: usize = 1;
    /// Bytes copied straight from title memory.
    pub(super) const ARENA: usize = 2;
    /// Bytes the CPU wrote into upload memory.
    pub(super) const STAGED: usize = 3;
    /// Bytes of zeros copied.
    pub(super) const ZEROS: usize = 4;
    /// Bytes of the batches seen done.
    pub(super) const DONE_BYTES: usize = 5;
    /// Microseconds from running batches to seeing them done.
    pub(super) const DONE_MICROS: usize = 6;
    /// Times a worker waited for upload memory.
    pub(super) const ROOM_WAITS: usize = 7;
    /// Microseconds workers waited for upload memory.
    pub(super) const ROOM_MICROS: usize = 8;
    /// Waits on the GPU queues made for copies.
    pub(super) const GPU_WAITS: usize = 9;
    /// Batches lost.
    pub(super) const LOST: usize = 10;
}

/// The counters behind [`Counts`], by the indices of [`counter`].
static COUNTS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];

/// Adds `value` to counter `index` of [`COUNTS`].
fn count(index: usize, value: u64) {
    if let Some(counter) = COUNTS.get(index) {
        counter.fetch_add(value, Ordering::Relaxed);
    }
}

/// Microseconds since `started`.
fn micros_since(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The copy queue, made with its flusher the first time; `None` without a
/// device.
fn transfer() -> Option<&'static Transfer> {
    static TRANSFER: OnceLock<Option<&'static Transfer>> = OnceLock::new();
    *TRANSFER.get_or_init(|| {
        let made = Transfer::new()
            .inspect_err(|error| {
                tracing::error!(target: "d3d12", %error, "no copy queue for texture uploads");
            })
            .ok()?;
        let made: &'static Transfer = Box::leak(Box::new(made));
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana transfer"))
            .spawn(move || made.flush_forever());
        if let Err(error) = spawned {
            tracing::error!(target: "d3d12", %error, "no thread to run texture copies");
            return None;
        }
        Some(made)
    })
}

impl Transfer {
    /// The copy queue, at high priority as the game's work waits on it,
    /// with its timeline registered beside the game's queues'.
    fn new() -> windows::core::Result<Self> {
        let device = crate::host::host()
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?
            .device();
        let desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_COPY,
            Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0,
            ..Default::default()
        };
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&raw const desc) }?;
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }?;
        let index = timeline::register(fence)
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        let timeline = timeline::get(index)
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        Ok(Self {
            queue,
            index,
            timeline,
            open: Mutex::new(Open::default()),
            gathered: Condvar::new(),
            flight: Mutex::new(VecDeque::new()),
        })
    }

    /// The flusher: runs each batch when it is due, sees batches done and
    /// lets idle upload memory go, for ever.
    fn flush_forever(&self) {
        crate::host::keep_on_fast_cores("texture copies");
        let mut trimmed = Instant::now();
        loop {
            let batch = {
                let open = lock(&self.open);
                let wait = if !open.copies.is_empty() || !open.seqs.is_empty() {
                    GATHER
                        .saturating_sub(open.since.map_or(Duration::ZERO, |since| since.elapsed()))
                } else if lock(&self.flight).is_empty() {
                    IDLE_WAIT
                } else {
                    Duration::from_millis(1)
                };
                let (mut open, _) = self
                    .gathered
                    .wait_timeout_while(open, wait, |open| !open.due())
                    .unwrap_or_else(PoisonError::into_inner);
                open.due().then(|| std::mem::take(&mut *open))
            };
            if let Some(batch) = batch {
                self.run(batch);
            }
            self.retire();
            if trimmed.elapsed() >= TRIM_EVERY {
                trimmed = Instant::now();
                crate::staging::trim();
            }
        }
    }

    /// Records `batch`, runs it and signals its value, then marks its
    /// uploads done. Arenas its copies read are kept for it; copies of an
    /// arena already freed are left out. The value is signalled even when
    /// nothing ran, so nothing waits on it for ever.
    fn run(&self, batch: Open) {
        let Open {
            copies,
            mut pieces,
            textures,
            seqs,
            bytes,
            ticket,
            ..
        } = batch;
        let value = self.timeline.next();
        let title = crate::title::title();
        let mut gone = Vec::new();
        let mut kept = Vec::new();
        for id in copies.iter().filter_map(|copy| copy.arena) {
            if gone.contains(&id) || kept.contains(&id) {
                continue;
            }
            if title.keep(id, self.index, value) {
                kept.push(id);
            } else {
                gone.push(id);
            }
        }
        let live: Vec<&Copy> = copies
            .iter()
            .filter(|copy| copy.arena.is_none_or(|id| !gone.contains(&id)))
            .collect();
        let recorded = if live.is_empty() || LOST.load(Ordering::Acquire) {
            None
        } else {
            record(&live).or_else(|| {
                crate::staging::trim();
                record(&live)
            })
        };
        let lost = !live.is_empty() && recorded.is_none();
        if let Some((_, list)) = &recorded {
            let base: &ID3D12CommandList = list;
            unsafe { self.queue.ExecuteCommandLists(&[Some(base.clone())]) };
        }
        let signalled = self.signal(value);
        for piece in &mut pieces {
            piece.seal(value);
        }
        drop(pieces);
        if let Some((allocator, list)) = recorded {
            let mut stamp = Stamp::default();
            stamp.mark(self.index, value);
            pool::give_list(Kind::Copy, list, &stamp);
            pool::give_allocator(Kind::Copy, allocator, &stamp);
        }
        if lost || !gone.is_empty() {
            for texture in &textures {
                texture.uploads().lose();
            }
        }
        if lost {
            count(counter::LOST, 1);
            tracing::warn!(
                target: "d3d12",
                copies = live.len(),
                memory = crate::pressure::figures(),
                "a batch of texture copies would not record; its textures are uploaded again"
            );
        }
        count(counter::BATCHES, 1);
        count(counter::COPIES, live.len() as u64);
        lock(&self.flight).push_back(Flight {
            value,
            _textures: textures,
            sent: Instant::now(),
            bytes,
            ticket,
        });
        finish_all(&seqs, if signalled { value } else { 0 });
    }

    /// Signals `value` on the copy queue's timeline, once more when the
    /// first is refused; when both are, copies are given up, the fence is
    /// set from the CPU so memory kept for them goes back, and no queue
    /// waits on them again. Whether the queue signalled.
    fn signal(&self, value: u64) -> bool {
        for _ in 0..2 {
            match unsafe { self.queue.Signal(self.timeline.fence(), value) } {
                Ok(()) => return true,
                Err(error) => {
                    tracing::error!(target: "d3d12", %error, value, "the copy queue would not signal");
                }
            }
        }
        LOST.store(true, Ordering::Release);
        let _ = unsafe { self.timeline.fence().Signal(value) };
        false
    }

    /// Lets go of what the batches the copy queue has passed held.
    fn retire(&self) {
        let mut done = Vec::new();
        {
            let mut flight = lock(&self.flight);
            while flight.front().is_some_and(|batch| {
                LOST.load(Ordering::Acquire) || self.timeline.passed(batch.value)
            }) {
                if let Some(batch) = flight.pop_front() {
                    done.push(batch);
                }
            }
        }
        for batch in done {
            PASSED_TICKETS.fetch_max(batch.ticket, Ordering::AcqRel);
            count(counter::DONE_BYTES, batch.bytes);
            count(counter::DONE_MICROS, micros_since(batch.sent));
            drop(batch);
        }
    }

    /// The value of the oldest batch in flight, or of the batch last run
    /// when none is.
    fn oldest(&self) -> u64 {
        lock(&self.flight)
            .front()
            .map_or_else(|| self.timeline.submitted(), |batch| batch.value)
    }
}

/// Records `copies` into a copy list of the pool: a copy into a
/// subresource an earlier copy of the list wrote waits for it. The
/// allocator and the closed list; `None`, both let go and never reset or
/// run again, when the list will not reset or close.
fn record(copies: &[&Copy]) -> Option<(ID3D12CommandAllocator, ID3D12GraphicsCommandList7)> {
    let allocator = pool::allocator(Kind::Copy)?;
    let list = pool::list(Kind::Copy)?;
    if let Err(error) = unsafe { list.Reset(&allocator, None) } {
        tracing::warn!(target: "d3d12", %error, "a list of texture copies would not reset");
        return None;
    }
    let mut written = HashSet::with_capacity(copies.len());
    for copy in copies {
        if !written.insert((copy.texture.as_raw().addr(), copy.subresource)) {
            crate::barrier::global(
                &list,
                (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_COPY),
                (
                    D3D12_BARRIER_ACCESS_COPY_DEST,
                    D3D12_BARRIER_ACCESS_COPY_DEST,
                ),
            );
            written.clear();
            written.insert((copy.texture.as_raw().addr(), copy.subresource));
        }
        record_one(&list, copy);
    }
    match unsafe { list.Close() } {
        Ok(()) => Some((allocator, list)),
        Err(error) => {
            let memory = if crate::pressure::out_of_memory(&error) {
                crate::staging::refused_memory();
                crate::pressure::figures()
            } else {
                String::new()
            };
            tracing::warn!(target: "d3d12", %error, memory, "a list of texture copies would not close");
            None
        }
    }
}

/// Records `copy` into `list`.
fn record_one(list: &ID3D12GraphicsCommandList7, copy: &Copy) {
    let destination = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(copy.texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: copy.subresource,
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(copy.source.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: copy.footprint,
        },
    };
    let [x, y, z] = copy.at;
    unsafe { list.CopyTextureRegion(&raw const destination, x, y, z, &raw const source, None) };
    drop(std::mem::ManuallyDrop::into_inner(destination.pResource));
    drop(std::mem::ManuallyDrop::into_inner(source.pResource));
}

/// Marks uploads `seqs` done with their copies in the batch of `value`
/// (0 for none), and wakes held queues when that moved the frontier.
fn finish_all(seqs: &[u64], value: u64) {
    if seqs.is_empty() {
        return;
    }
    let moved = {
        let mut frontier = lock(&FRONTIER);
        let moved = frontier.finish(seqs, value);
        VALUE.store(frontier.value, Ordering::Release);
        THROUGH.store(frontier.through, Ordering::Release);
        moved
    };
    if moved {
        crate::gate::wake_if_held();
    }
}

/// Upload `seq`, which copies nothing, is done.
pub(crate) fn finish(seq: u64) {
    finish_all(&[seq], 0);
}

/// Adds `work`, which writes `texture`, to the batch being gathered; upload
/// `seq`, when given, is done once that batch is signalled. Without a copy
/// queue the work is dropped and the upload done at once. What the calling
/// thread wrote to upload memory leaves its core's write-combining buffers
/// first, as only it can make them. The ticket [`ticket_passed`] takes to
/// tell when the copies have run: the latest handed out, 0 when nothing
/// was added.
pub(crate) fn add(work: Work, texture: &Arc<HostTexture>, seq: Option<u64>) -> u64 {
    if work.staged_bytes > 0 {
        crate::directory::publish();
    }
    let Some(transfer) = transfer().filter(|_| !LOST.load(Ordering::Acquire)) else {
        if let Some(seq) = seq {
            finish(seq);
        }
        return 0;
    };
    if work.copies.is_empty() {
        if let Some(seq) = seq {
            finish(seq);
        }
        return 0;
    }
    count(counter::ARENA, work.arena_bytes);
    count(counter::STAGED, work.staged_bytes);
    count(counter::ZEROS, work.zero_bytes);
    let mut open = lock(&transfer.open);
    open.since.get_or_insert_with(Instant::now);
    open.staged += work.staged_bytes;
    open.bytes += work.bytes();
    open.copies.extend(work.copies);
    open.pieces.extend(work.pieces);
    open.textures.push(Arc::clone(texture));
    open.seqs.extend(seq);
    let ticket = TICKETS.fetch_add(1, Ordering::AcqRel) + 1;
    open.ticket = ticket;
    let due = open.due();
    drop(open);
    if due {
        transfer.gathered.notify_one();
    }
    ticket
}

/// The latest ticket handed out, which every copy added so far is covered
/// by.
pub(crate) fn latest() -> u64 {
    TICKETS.load(Ordering::Acquire)
}

/// Whether the copies of the work given `ticket`, and of all work added
/// before it, have run: always for 0, without a queue, and once copies are
/// given up.
pub(crate) fn ticket_passed(ticket: u64) -> bool {
    ticket == 0
        || LOST.load(Ordering::Acquire)
        || transfer().is_none()
        || PASSED_TICKETS.load(Ordering::Acquire) >= ticket
}

/// Upload `seq`, some of whose copies went out before with no number, is
/// done once the batch being gathered is signalled, which is run soon: its
/// value is past theirs.
pub(crate) fn finish_after(seq: u64) {
    let Some(transfer) = transfer().filter(|_| !LOST.load(Ordering::Acquire)) else {
        finish(seq);
        return;
    };
    let mut open = lock(&transfer.open);
    open.since.get_or_insert_with(Instant::now);
    open.seqs.push(seq);
    open.now = true;
    drop(open);
    transfer.gathered.notify_one();
}

/// Runs the batch being gathered now: no worker has more to add.
pub(crate) fn idle() {
    let Some(transfer) = transfer() else {
        return;
    };
    let mut open = lock(&transfer.open);
    if open.copies.is_empty() && open.seqs.is_empty() {
        return;
    }
    open.now = true;
    drop(open);
    transfer.gathered.notify_one();
}

/// Waits for room in upload memory: runs the batch being gathered and
/// waits up to [`ROOM_WAIT`] for the oldest batch in flight to pass. False
/// when there is no copy queue.
pub(crate) fn room() -> bool {
    let Some(transfer) = transfer() else {
        return false;
    };
    let started = Instant::now();
    idle();
    let oldest = transfer.oldest();
    if oldest > 0 && !transfer.timeline.passed(oldest) {
        wait_for(transfer.timeline.fence(), oldest, ROOM_WAIT);
    } else {
        std::thread::sleep(Duration::from_millis(1));
    }
    transfer.retire();
    count(counter::ROOM_WAITS, 1);
    count(counter::ROOM_MICROS, micros_since(started));
    true
}

/// Waits up to `limit` for `fence` to reach `value`, on an event of the
/// calling thread's own.
fn wait_for(fence: &ID3D12Fence, value: u64, limit: Duration) {
    thread_local! {
        static EVENT: HANDLE =
            unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.unwrap_or_default();
    }
    let event = EVENT.with(|event| *event);
    if event.is_invalid() || unsafe { fence.SetEventOnCompletion(value, event) }.is_err() {
        std::thread::sleep(Duration::from_millis(1));
        return;
    }
    let millis = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX);
    let _ = unsafe { WaitForSingleObject(event, millis) };
}

/// Whether the copy queue has passed batch value `value`: always for 0,
/// without a queue, and once the device is lost.
pub(crate) fn passed(value: u64) -> bool {
    value == 0
        || LOST.load(Ordering::Acquire)
        || transfer().is_none_or(|transfer| transfer.timeline.passed(value))
}

/// Whether every upload up to the `generation`th is done: its copies are
/// on the copy queue, or it had none.
pub(crate) fn done_through(generation: u64) -> bool {
    THROUGH.load(Ordering::Acquire) >= generation
}

/// How many uploads are done, every one up to the last.
pub(crate) fn through() -> u64 {
    THROUGH.load(Ordering::Acquire)
}

/// Whether work submitted now must wait for uploads up to the
/// `generation`th: some is not done, or the copies of those done have not
/// all run.
pub(crate) fn outstanding(generation: u64) -> bool {
    !done_through(generation) || !passed(VALUE.load(Ordering::Acquire))
}

/// Has `queue` wait on the GPU for the copies of every upload done so far
/// that the copy queue has not been seen to pass; their signals are all
/// submitted. Whether it waits.
pub(crate) fn wait_on(queue: &ID3D12CommandQueue) -> bool {
    let value = VALUE.load(Ordering::Acquire);
    if passed(value) {
        return false;
    }
    let Some(transfer) = transfer() else {
        return false;
    };
    crate::waits::waited_on(transfer.timeline.fence());
    match unsafe { queue.Wait(transfer.timeline.fence(), value) } {
        Ok(()) => {
            count(counter::GPU_WAITS, 1);
            true
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "a PC queue would not wait for texture copies");
            false
        }
    }
}

/// Whether copies are given up for good.
pub(crate) fn lost() -> bool {
    LOST.load(Ordering::Acquire)
}

/// What the copy queue did since this was last asked.
pub(crate) fn counts() -> Counts {
    let [
        batches,
        copies,
        arena_bytes,
        staged_bytes,
        zero_bytes,
        done_bytes,
        done_micros,
        room_waits,
        room_micros,
        gpu_waits,
        lost,
    ] = COUNTS
        .each_ref()
        .map(|counter| counter.swap(0, Ordering::Relaxed));
    Counts {
        batches,
        copies,
        arena_bytes,
        staged_bytes,
        zero_bytes,
        done_bytes,
        done_micros,
        room_waits,
        room_micros,
        gpu_waits,
        lost,
    }
}

/// Logs what the copy queue did over the last `frames` frames, when it did
/// anything.
pub(crate) fn log(frames: u32) {
    let counts = counts();
    let refused = crate::staging::refused();
    if counts.batches + counts.room_waits + counts.gpu_waits + refused == 0 || frames == 0 {
        return;
    }
    let (held, cap) = crate::staging::held();
    let rate = u128::from(counts.done_bytes) * 1_000_000
        / u128::from(counts.done_micros.max(1))
        / (1 << 20);
    tracing::info!(
        target: "d3d12",
        batches = counts.batches,
        copies = counts.copies,
        arena_mib = counts.arena_bytes >> 20,
        staged_mib = counts.staged_bytes >> 20,
        zeros_mib = counts.zero_bytes >> 20,
        staging_mib = format_args!("{}/{}", held >> 20, cap >> 20),
        copy_mib_per_s = rate,
        staging_waits = counts.room_waits,
        wait_ms = counts.room_micros / 1000,
        gpu_waits = counts.gpu_waits,
        lost = counts.lost,
        refused,
        level = ?crate::staging::level(),
        "texture copies"
    );
}

/// Waits until every batch gathered so far has run and passed.
#[cfg(test)]
pub(crate) fn drain() {
    let Some(transfer) = transfer() else {
        return;
    };
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) {
        idle();
        let gathered = {
            let open = lock(&transfer.open);
            !open.copies.is_empty() || !open.seqs.is_empty()
        };
        transfer.retire();
        if !gathered && lock(&transfer.flight).is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::Frontier;

    /// Uploads count as done only once every one before them is, and the
    /// value to wait for is the highest batch of those.
    #[test]
    fn frontier_moves_in_order() {
        let mut frontier = Frontier::default();
        assert!(!frontier.finish(&[2, 3], 7));
        assert_eq!((frontier.through, frontier.value), (0, 0));
        assert!(frontier.finish(&[1], 0));
        assert_eq!((frontier.through, frontier.value), (3, 7));
        assert!(!frontier.finish(&[5], 9));
        assert!(frontier.finish(&[4], 8));
        assert_eq!((frontier.through, frontier.value), (5, 9));
        assert!(!frontier.finish(&[3], 20));
        assert_eq!(frontier.value, 9);
        assert!(frontier.done.is_empty());
    }
}
