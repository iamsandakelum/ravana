//! Texture uploads. A texture the game fills from the CPU or from storage
//! has its console layout in title memory; workers of their own read it
//! there and hand its copies to the copy queue
//! ([`crate::transfer`]), so the game's threads never wait for them. Of
//! the oldest jobs a worker takes the largest, so the work a submission
//! waits for ends together. A texture is in one job at a time: a job for a
//! texture a worker has in hand waits for it and runs on that worker next,
//! in the order queued.
//!
//! A texture the CPU writes is read and digested at most once a presented
//! frame ([`crate::cadence`]); the frame's later jobs for it leave it as
//! that look found or made it, so a write after the look reaches the card a
//! frame later. Its digest is taken before its copy is recorded, so a copy
//! that reads title memory when it runs never gets older bytes than the
//! digest says it has. A large one whose sample shows its changes is
//! looked at by the sample alone.
//!
//! A PC texture holds the console's levels from its first held level on,
//! and only the bytes of those levels are read. Submissions wait for the
//! uploads of textures a view shows or work uses; the first fill of a
//! texture nothing shows yet runs after them, waited for by nothing, and is
//! left out once the texture is shown, as an upload that is waited for
//! then takes its place. The residency module is told how each fill went.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use ravana_formats::TextureDesc;
use windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue;

use crate::cadence::Plan;
use crate::copies::{Mapped, Room, Sent};
use crate::residency::Filled;
use crate::texture::HostTexture;

/// Workers at most, whatever the cores.
const MOST_WORKERS: usize = 6;

/// The oldest jobs a worker picks the largest of.
const LOOK: usize = 64;

/// Workers at least, whatever the cores.
const LEAST_WORKERS: usize = 2;

/// Bytes from which a texture the CPU writes is also sampled at each look.
const SAMPLED_FROM: u64 = 1 << 20;

/// Textures uploaded since they were last counted.
static UPLOADED: AtomicU64 = AtomicU64::new(0);

/// Bytes of texture data uploaded since they were last counted.
static UPLOADED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Uploads queued and not yet done.
static PENDING: AtomicU64 = AtomicU64::new(0);

/// Uploads queued so far; each takes the next number.
static QUEUED: AtomicU64 = AtomicU64::new(0);

/// Uploads queued that no submission waits for and not yet started, and
/// their bytes.
static BACKGROUND: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Uploads nothing waited for left out because their texture came to be
/// shown, since they were last counted.
static OUTRUN: AtomicU64 = AtomicU64::new(0);

/// Textures none of whose memory is mapped, since they were last counted.
static UNREADABLE: AtomicU64 = AtomicU64::new(0);

/// Textures uploaded with some of their memory unmapped, since they were
/// last counted.
static PARTIAL: AtomicU64 = AtomicU64::new(0);

/// Textures the CPU writes left as they were because their bytes had not
/// changed since their last upload, since they were last counted.
static UNCHANGED: AtomicU64 = AtomicU64::new(0);

/// Jobs for textures the CPU writes left out because a look earlier in
/// their frame had found them unchanged or uploaded them, since they were
/// last counted.
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// Looks at large textures the CPU writes that went by a sample alone,
/// since they were last counted.
static SAMPLED: AtomicU64 = AtomicU64::new(0);

/// Microseconds workers spent on uploads since they were last counted.
static UPLOAD_MICROS: AtomicU64 = AtomicU64::new(0);

/// What uploads did since they were last counted.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Uploaded {
    /// Textures uploaded.
    pub(crate) textures: u64,
    /// Bytes uploaded.
    pub(crate) bytes: u64,
    /// Textures none of whose memory is mapped.
    pub(crate) unreadable: u64,
    /// Textures uploaded with some memory unmapped.
    pub(crate) partial: u64,
    /// Textures the CPU writes left as they were, their bytes unchanged.
    pub(crate) unchanged: u64,
    /// Jobs left out as their frame's look had served them.
    pub(crate) skipped: u64,
    /// Looks that went by a sample alone.
    pub(crate) sampled: u64,
    /// Uploads nothing waited for, left out as their texture came to be
    /// shown.
    pub(crate) outrun: u64,
    /// Microseconds the workers spent, together.
    pub(crate) micros: u64,
}

/// A texture waiting for its upload.
#[derive(Debug)]
struct Job {
    /// The PC texture filled.
    texture: Arc<HostTexture>,
    /// The console texture's description.
    desc: TextureDesc,
    /// Its first byte in title memory.
    address: u64,
    /// The game's texture, held until its memory has been read; `None` for
    /// memory that is not a game's resource.
    held: Option<crate::resource::Held>,
    /// Frames presented when it was queued: the frame its work belongs to.
    frame: u64,
    /// Its number in the order uploads were queued; 0 for one no
    /// submission waits for.
    seq: u64,
    /// Texels of its first level in all its slices, which orders the work.
    size: u64,
    /// Times work had used the texture directly when it was queued: one
    /// nothing waits for is left out once work uses it again, which queues
    /// one waited for in its place.
    promotions: u64,
}

impl Job {
    /// The key of the texture it fills, which no other job may fill at the
    /// same time.
    fn key(&self) -> usize {
        Arc::as_ptr(&self.texture).addr()
    }

    /// Whether a submission waits for it.
    const fn awaited(&self) -> bool {
        self.seq != 0
    }

    /// Whether it is one nothing waits for whose texture work used
    /// directly since it was queued.
    fn outrun(&self) -> bool {
        !self.awaited() && self.texture.promotions() != self.promotions
    }
}

/// The jobs waiting, and the textures workers have in hand.
#[derive(Debug, Default)]
struct Line {
    /// The jobs submissions wait for, oldest first.
    queue: VecDeque<Job>,
    /// The jobs nothing waits for, oldest first, taken only when no other
    /// waits.
    background: VecDeque<Job>,
    /// Each texture a worker has in hand, with the jobs for it that wait
    /// for that worker, oldest first.
    busy: HashMap<usize, VecDeque<Job>>,
}

impl Line {
    /// The largest of the [`LOOK`] oldest jobs submissions wait for, else
    /// of those nothing waits for, whose texture no worker has in hand, the
    /// oldest of equals; a job for a texture in hand joins those waiting
    /// for it.
    fn pick(&mut self) -> Option<Job> {
        loop {
            let queue = if self.queue.is_empty() {
                &mut self.background
            } else {
                &mut self.queue
            };
            let (at, _) = queue
                .iter()
                .take(LOOK)
                .enumerate()
                .max_by_key(|&(at, job)| (job.size, std::cmp::Reverse(at)))?;
            let job = queue.remove(at)?;
            if !job.awaited() {
                BACKGROUND[0].fetch_sub(1, Ordering::Relaxed);
                BACKGROUND[1].fetch_sub(job.texture.bytes(), Ordering::Relaxed);
            }
            match self.busy.entry(job.key()) {
                Entry::Occupied(mut parked) => parked.get_mut().push_back(job),
                Entry::Vacant(free) => {
                    free.insert(VecDeque::new());
                    return Some(job);
                }
            }
        }
    }
}

/// The uploads waiting, and woken as they arrive.
#[derive(Debug, Default)]
struct Waiting {
    /// The jobs.
    line: Mutex<Line>,
    /// Woken when a job arrives.
    arrived: Condvar,
}

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many workers upload: a third as many as the efficiency cores,
/// else an eighth of the processor's threads, from [`LEAST_WORKERS`] to
/// [`MOST_WORKERS`]. They run on any core: the work a submission waits for
/// went at less than half the speed on the efficiency cores alone.
fn workers(efficiency: usize) -> usize {
    let cores = if efficiency > 0 {
        efficiency / 3
    } else {
        std::thread::available_parallelism().map_or(0, |threads| threads.get() / 8)
    };
    cores.clamp(LEAST_WORKERS, MOST_WORKERS)
}

/// The waiting uploads, with the workers started the first time.
fn waiting() -> &'static Waiting {
    static WAITING: OnceLock<Waiting> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    let waiting = WAITING.get_or_init(Waiting::default);
    STARTED.call_once(|| {
        let count = workers(ravana_sys::cpu::efficiency_sets().map_or(0, |sets| sets.len()));
        for worker in 1..=count {
            let spawned = std::thread::Builder::new()
                .name(format!("ravana upload {worker}"))
                .spawn(serve);
            if let Err(error) = spawned {
                tracing::error!(target: "d3d12", %error, worker, "no thread to upload textures");
            }
        }
    });
    waiting
}

/// Queues the upload of `texture` from the console layout `desc` at
/// `address`, keeping the game's texture `held` until it is read: waited
/// for by the work submitted after it when the texture is shown, else run
/// after every upload that is.
pub(crate) fn enqueue(
    texture: Arc<HostTexture>,
    desc: TextureDesc,
    address: u64,
    held: Option<crate::resource::Held>,
) {
    let waiting = waiting();
    PENDING.fetch_add(1, Ordering::AcqRel);
    let awaited = texture.shown();
    if !awaited {
        texture.background_fill(true);
    }
    let promotions = texture.promotions();
    let bytes = texture.bytes();
    let mut line = lock(&waiting.line);
    let seq = if awaited {
        QUEUED.fetch_add(1, Ordering::AcqRel) + 1
    } else {
        0
    };
    let job = Job {
        texture,
        desc,
        address,
        held,
        frame: crate::vram::frames(),
        seq,
        size: u64::from(desc.width)
            * u64::from(desc.height)
            * u64::from(desc.depth_or_array.max(1)),
        promotions,
    };
    if awaited {
        line.queue.push_back(job);
    } else {
        BACKGROUND[0].fetch_add(1, Ordering::Relaxed);
        BACKGROUND[1].fetch_add(bytes, Ordering::Relaxed);
        line.background.push_back(job);
    }
    drop(line);
    waiting.arrived.notify_one();
}

/// Uploads queued and not yet done.
pub(crate) fn pending() -> u64 {
    PENDING.load(Ordering::Relaxed)
}

/// Uploads nothing waits for, queued and not yet started, and their bytes.
pub(crate) fn background() -> (u64, u64) {
    (
        BACKGROUND[0].load(Ordering::Relaxed),
        BACKGROUND[1].load(Ordering::Relaxed),
    )
}

/// How many uploads have been queued: work submitted now reads what the
/// first that many upload.
pub(crate) fn generation() -> u64 {
    QUEUED.load(Ordering::Acquire)
}

/// Whether the first `generation` uploads queued are done: their copies
/// are on the copy queue, or they had none.
pub(crate) fn done_through(generation: u64) -> bool {
    crate::transfer::done_through(generation)
}

/// Whether work submitted now must wait for the first `generation` uploads
/// queued: some are not done, or their copies have not all run.
pub(crate) fn outstanding(generation: u64) -> bool {
    crate::transfer::outstanding(generation)
}

/// Has `queue` wait on the GPU for the copies of the uploads done so far.
pub(crate) fn wait_for(queue: &ID3D12CommandQueue) {
    crate::transfer::wait_on(queue);
}

/// What uploads did since this was last asked.
pub(crate) fn uploaded() -> Uploaded {
    Uploaded {
        textures: UPLOADED.swap(0, Ordering::Relaxed),
        bytes: UPLOADED_BYTES.swap(0, Ordering::Relaxed),
        unreadable: UNREADABLE.swap(0, Ordering::Relaxed),
        partial: PARTIAL.swap(0, Ordering::Relaxed),
        unchanged: UNCHANGED.swap(0, Ordering::Relaxed),
        skipped: SKIPPED.swap(0, Ordering::Relaxed),
        sampled: SAMPLED.swap(0, Ordering::Relaxed),
        outrun: OUTRUN.swap(0, Ordering::Relaxed),
        micros: UPLOAD_MICROS.swap(0, Ordering::Relaxed),
    }
}

/// Reads `job`'s texture where `room` finds it and works out its copies,
/// unless the CPU writes it and its bytes are those last uploaded to it,
/// or a look earlier in the job's frame served it; what the upload came
/// to.
fn carry_out(room: &mut Room, job: &Job) -> Option<Sent> {
    let watched = job
        .held
        .as_ref()
        .map(crate::resource::Held::resource)
        .filter(|&resource| crate::refresh::cpu_written(resource));
    let kept = job.texture.uploads();
    let last = watched
        .and_then(crate::refresh::uploaded)
        .filter(|_| kept.uploaded());
    if let Some(resource) = watched
        && crate::cadence::plan(resource, job.frame, last.is_some()) == Plan::Skip
    {
        SKIPPED.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let made;
    let console = if watched.is_some() {
        kept.layout(&job.desc)?
    } else {
        made = ravana_formats::Texture::new(&job.desc, crate::pipes()).ok()?;
        &made
    };
    let plane = console.planes.first()?;
    let start = job.address + plane.offset;
    let key = job.held.as_ref().map(|held| held.resource().addr());
    if let Some(key) = key {
        kept.note(key, start);
    }
    let end = start + plane.layout.size;
    room.read(start, plane.layout.size);
    let sample = watched
        .filter(|_| plane.layout.size >= SAMPLED_FROM)
        .map(|_| room.sample(start, end));
    if let (Some(resource), Some(sample)) = (watched, sample)
        && last.is_some()
        && !kept.lost()
    {
        let trust = crate::cadence::trust(resource, job.frame);
        if trust.sampled {
            return by_sample(room, job, resource, plane, key, sample, trust);
        }
    }
    let digest = watched.map(|_| room.digest(start, end));
    let changed = last != digest || kept.lost();
    if let (Some(resource), Some(sample)) = (watched, sample) {
        crate::cadence::looked(resource, job.frame, sample, digest, changed);
    }
    if let Some(resource) = watched
        && !changed
    {
        UNCHANGED.fetch_add(1, Ordering::Relaxed);
        crate::cadence::note(resource, job.frame, false);
        return None;
    }
    let sent = crate::copies::send(room, &job.texture, plane, start, watched.is_some(), key);
    count_mapped(&sent);
    if let (Some(resource), Some(digest)) = (watched, digest) {
        if !sent.failed {
            crate::refresh::set_uploaded(resource, digest);
        }
        crate::cadence::note(resource, job.frame, last.is_none());
    }
    Some(sent)
}

/// A look at the large texture `job` fills, of game resource `resource`,
/// that goes by its sample `sample` ([`crate::cadence`]): the sample of the
/// look before leaves the texture as it is, and when a whole read is due
/// the job is done before it, as no submission waits for that; another
/// sample uploads the texture at once and stands for its digest.
fn by_sample(
    room: &mut Room,
    job: &Job,
    resource: *mut std::ffi::c_void,
    plane: &ravana_formats::Plane,
    key: Option<usize>,
    sample: u64,
    trust: crate::cadence::Trust,
) -> Option<Sent> {
    SAMPLED.fetch_add(1, Ordering::Relaxed);
    crate::cadence::note(resource, job.frame, false);
    let start = job.address + plane.offset;
    if trust.sample == Some(sample) {
        let whole = trust.recheck.then(|| {
            crate::transfer::finish(job.seq);
            room.digest(start, start + plane.layout.size)
        });
        crate::cadence::looked(resource, job.frame, sample, whole, false);
        UNCHANGED.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let sent = crate::copies::send(room, &job.texture, plane, start, true, key);
    count_mapped(&sent);
    if !sent.failed {
        crate::refresh::set_uploaded(resource, sample);
    }
    crate::cadence::looked(resource, job.frame, sample, None, true);
    Some(sent)
}

/// Counts what an upload found of its texture's memory.
fn count_mapped(sent: &Sent) {
    match sent.mapped {
        Mapped::Nothing => {
            UNREADABLE.fetch_add(1, Ordering::Relaxed);
        }
        Mapped::Part => {
            PARTIAL.fetch_add(1, Ordering::Relaxed);
        }
        Mapped::All => {}
    }
}

/// The next job ([`Line::pick`]); a job for a texture in hand waits for
/// the worker holding it. Runs the copies gathered before it sleeps.
fn take(waiting: &Waiting) -> Job {
    let mut line = lock(&waiting.line);
    loop {
        if let Some(job) = line.pick() {
            return job;
        }
        drop(line);
        crate::transfer::idle();
        line = lock(&waiting.line);
        if line.queue.is_empty() && line.background.is_empty() {
            line = waiting
                .arrived
                .wait(line)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// `job` is done: the next job for its texture, which the same worker
/// runs, or `None` once its texture is no longer in hand.
fn release(waiting: &Waiting, job: &Job) -> Option<Job> {
    let mut line = lock(&waiting.line);
    let key = job.key();
    let next = line.busy.get_mut(&key).and_then(VecDeque::pop_front);
    if next.is_none() {
        line.busy.remove(&key);
    }
    next
}

/// Carries `job` out and hands its copies to the copy queue: how its fill
/// went, a fill that copied naming the batch ticket its copies end in.
fn upload(room: &mut Room, job: &Job) -> Filled {
    let uploaded = job.texture.uploads().uploaded();
    let Some(sent) = carry_out(room, job) else {
        if job.awaited() {
            crate::transfer::finish(job.seq);
        }
        return if uploaded {
            Filled::Copied(0)
        } else {
            Filled::Failed
        };
    };
    if sent.bytes > 0 {
        UPLOADED.fetch_add(1, Ordering::Relaxed);
        UPLOADED_BYTES.fetch_add(sent.bytes, Ordering::Relaxed);
        ravana_core::vitals::uploaded(sent.bytes);
    }
    let failed = sent.failed;
    let unread = sent.mapped == Mapped::Nothing;
    let ticket = if sent.handed && sent.work.copies.is_empty() {
        if job.awaited() {
            crate::transfer::finish_after(job.seq);
        }
        crate::transfer::latest()
    } else {
        crate::transfer::add(sent.work, &job.texture, job.awaited().then_some(job.seq))
    };
    if failed {
        Filled::Failed
    } else if unread {
        Filled::Unread
    } else {
        Filled::Copied(ticket)
    }
}

/// A worker: each texture in turn, its copies handed to the copy queue,
/// done once they are there, the residency module told how each fill of a
/// game's texture went. A job nothing waits for whose texture was shown
/// since it was queued is left out.
fn serve() {
    let waiting = waiting();
    let mut room = Room::default();
    let mut next = None;
    loop {
        let job = next.take().unwrap_or_else(|| take(waiting));
        let started = Instant::now();
        if let Some(held) = &job.held {
            crate::refresh::started(held.resource());
        }
        if job.outrun() {
            OUTRUN.fetch_add(1, Ordering::Relaxed);
        } else {
            job.texture.start_fill();
            let outcome = upload(&mut room, &job);
            if let Some(held) = &job.held {
                unsafe { crate::residency::uploaded(held.resource(), &job.texture, outcome) };
            }
        }
        if !job.awaited() {
            job.texture.background_fill(false);
        }
        let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        UPLOAD_MICROS.fetch_add(micros, Ordering::Relaxed);
        next = release(waiting, &job);
        drop(job);
        PENDING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Waits until every queued upload is done and its copies have run.
#[cfg(test)]
pub(crate) fn drain() {
    let started = Instant::now();
    while PENDING.load(Ordering::Acquire) > 0
        && started.elapsed() < std::time::Duration::from_secs(30)
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    crate::transfer::drain();
}

#[cfg(test)]
#[path = "upload_tests.rs"]
pub(crate) mod tests;
