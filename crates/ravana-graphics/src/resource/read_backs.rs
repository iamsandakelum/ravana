//! Textures the card writes and the game reads on the processor, behind
//! `RAVANA_TEXTURE_READBACKS=1`: a reader the runtime serves asks here for
//! a texture's buffer by the texture's resource object, and gets a
//! read-back buffer of the copy's first level, its rows at the pitch a
//! copy into a buffer gives them, on 256 bytes as the console's plain
//! layout has them, zeros until its first copy. Behind each submission
//! whose lists wrote the texture, and behind the next one for a texture
//! that held a picture before its buffer was asked for, the level is
//! copied into the buffer in the list read-back objects are copied in
//! (`crate::memory::readbacks`), in a queue call of its own after the
//! submission's lists. Nothing lands in title memory: the buffer is what
//! the readers read, and a read never waits. A buffer goes with its
//! texture's copy, and with its resource object, let go first as the
//! object is released, and a copy made again for the same texture is
//! copied from from then on while its first level keeps its size and
//! format. A texture of several samples, or whose copy does not start at
//! its first level, has no buffer. The textures copied behind a
//! submission stay held until it has run. Once the runtime knows where
//! the build running keeps a texture lock's texture and mode, a Map the
//! game's lock of a texture makes for reading, of a texture the card
//! writes or wrote, from its start, is answered with the texture's buffer
//! in place of its memory, [`read_map`]: the game's own processor readers
//! of such textures read what the card wrote. A line a frame counts the
//! textures kept, the copies and their kibibytes, and the Maps answered
//! and those left with title memory, by why.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock, Weak};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12GraphicsCommandList, ID3D12Resource,
};

use super::copies::{self, Ask, PcTexture};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// Whether textures the game reads on the processor are copied back into
/// buffers of their own: `RAVANA_TEXTURE_READBACKS`, only with 1.
static TEXTURE_READBACKS: Flag = Flag::new("RAVANA_TEXTURE_READBACKS", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread reads textures back whatever the
    /// switch says.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// The states a list writes a texture in: render target, unordered access,
/// depth write, copy destination and resolve destination.
pub const WRITE_STATES: u32 = 0x4 | 0x8 | 0x10 | 0x400 | 0x1000;

/// A texture kept with its read-back buffer.
#[derive(Debug)]
struct Kept {
    /// The copy its level is copied from, as last seen.
    copy: Mutex<Weak<PcTexture>>,
    /// The copy's first level's width, height and DXGI format, which a
    /// copy made again must have to be copied from.
    shape: (u64, u32, i32),
    /// The buffer.
    buffer: Buffer,
    /// The level's place in the buffer.
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    /// Whether it is to be copied behind the next submission whatever its
    /// lists do.
    pending: AtomicBool,
}

/// The textures kept, by their resource objects.
static KEPT: RwLock<BTreeMap<usize, Arc<Kept>>> = RwLock::new(BTreeMap::new());

/// Whether any texture is kept, asked first at every submission.
static ANY: AtomicBool = AtomicBool::new(false);

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Buffers made.
    Made = 0,
    /// Copies behind submissions.
    Copies = 1,
    /// Their bytes.
    Bytes = 2,
    /// Textures let go with their copies.
    Gone = 3,
    /// Read Maps answered with a texture's buffer.
    MapsAnswered = 4,
    /// Read Maps of a texture the game fills, the card never wrote.
    MapsFilled = 5,
    /// Maps of a lock that may write.
    MapsWriting = 6,
    /// Maps whose out pointer is no lock of the texture's.
    MapsUnlocked = 7,
    /// Read Maps from past a texture's start.
    MapsOffset = 8,
    /// Read Maps of a texture that has no buffer.
    MapsRefused = 9,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 10;

/// Where the game's lock of a texture keeps what a Map of it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockLayout {
    /// The game's texture, in the lock.
    pub texture: usize,
    /// The texture's resource object, in the game's texture.
    pub resource: usize,
    /// The lock's mode, a byte: 1 read, 2 write, 3 read and write, 4
    /// discard, 5 no overwrite.
    pub mode: usize,
}

/// The lock layout of the build running, once the runtime has told it.
static LOCKS: OnceLock<LockLayout> = OnceLock::new();

/// A lock's mode that only reads.
const READ_LOCK: u8 = 1;

/// The flags of a texture the card writes: render target, depth target and
/// unordered access.
const CARD_WRITES: u32 = 0x1 | 0x2 | 0x4;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts `amount` of `what`.
fn tally(what: Counted, amount: u64) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[what as usize].fetch_add(amount, Ordering::Relaxed);
}

/// Whether textures read on the processor are copied back:
/// `RAVANA_TEXTURE_READBACKS`, or a test on this thread that turned it on.
pub fn wanted() -> bool {
    #[cfg(test)]
    if TESTED.get() {
        return true;
    }
    TEXTURE_READBACKS.on()
}

/// Lets the buffer of the texture whose resource object is at `resource`
/// go, as the object is released, before its memory goes, so no copy of it
/// is asked for after.
pub fn forget(resource: usize) {
    if !ANY.load(Ordering::Acquire)
        || !KEPT
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&resource)
    {
        return;
    }
    if KEPT
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&resource)
        .is_some()
    {
        tally(Counted::Gone, 1);
    }
}

/// The processor address of the read-back buffer of the texture whose
/// resource object is at `resource`, made on `host` at the first ask with
/// the texture's copy; none for no copy, a copy of several samples or one
/// not starting at the texture's first level, no buffer, or with the
/// switch off.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn buffer_of(host: &Host, resource: usize) -> Option<usize> {
    if !wanted() || resource == 0 {
        return None;
    }
    if let Some(kept) = KEPT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&resource)
    {
        return Some(kept.buffer.cpu);
    }
    let (copy, _) = unsafe { copies::copy_of(resource, Ask::Make) }?;
    let description = unsafe { copy.texture().GetDesc() };
    let title = unsafe { super::objects::description_at(resource) }?;
    if description.SampleDesc.Count > 1
        || description.Width != title.width
        || description.Height != title.height
    {
        return None;
    }
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0_u64;
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const description,
            0,
            1,
            0,
            Some(&raw mut footprint),
            None,
            None,
            Some(&raw mut total),
        );
    }
    let buffer = factory::make(host, Kind::ReadBack, total.max(1))?;
    crate::removal::name(&buffer.resource, || {
        format!("the read-back of the texture at {resource:#x}, {total} bytes")
    });
    let cpu = buffer.cpu;
    let kept = Arc::new(Kept {
        copy: Mutex::new(Arc::downgrade(&copy)),
        shape: shape_of(&copy),
        buffer,
        footprint,
        pending: AtomicBool::new(copy.is_written()),
    });
    KEPT.write()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(resource)
        .or_insert(kept);
    ANY.store(true, Ordering::Release);
    tally(Counted::Made, 1);
    Some(cpu)
}

/// Takes `layout` as where the build running keeps a texture lock's
/// texture and mode, for [`read_map`]; the first told stands.
pub fn read_maps(layout: LockLayout) {
    let _ = LOCKS.set(layout);
}

/// The address a Map of the texture whose resource object is at `resource`,
/// reading the range at `range` into `out`, is answered with in place of
/// its memory: the texture's read-back buffer for a lock of the game's
/// that only reads, `out` being the lock and its texture this one's, of a
/// texture the card writes or wrote, read from its start, the buffer made
/// at the first such Map, and copied into behind the next submission that
/// writes the texture, or behind the next one for a texture that held a
/// picture already. None for anything else, which keeps the texture's
/// memory, counted by why, and none with read-backs off or the build's
/// lock layout not told.
///
/// # Safety
///
/// `resource` is a live resource; `range` is null or a range; `out` is
/// null or room for a pointer.
pub unsafe fn read_map(
    resource: usize,
    range: *const c_void,
    out: *mut *mut c_void,
) -> Option<usize> {
    let layout = LOCKS.get().filter(|_| wanted())?;
    let lock = out.addr();
    let (mut texture, mut mode, mut named) = ([0_u8; 8], [0_u8; 1], [0_u8; 8]);
    let read = lock != 0
        && ravana_sys::safe::read(lock + layout.texture, &mut texture)
        && ravana_sys::safe::read(lock + layout.mode, &mut mode);
    let texture = usize::from_le_bytes(texture);
    let locked = read
        && texture != 0
        && ravana_sys::safe::read(texture + layout.resource, &mut named)
        && usize::from_le_bytes(named) == resource;
    if !locked {
        tally(Counted::MapsUnlocked, 1);
        return None;
    }
    if mode[0] != READ_LOCK {
        tally(Counted::MapsWriting, 1);
        return None;
    }
    let writes = unsafe { super::objects::description_at(resource) }
        .is_some_and(|description| description.flags & CARD_WRITES != 0);
    let wrote =
        unsafe { copies::copy_of(resource, Ask::Peek) }.is_some_and(|(copy, _)| copy.is_written());
    if !writes && !wrote {
        tally(Counted::MapsFilled, 1);
        return None;
    }
    let mut begin = [0_u8; 8];
    let from_start = range.is_null()
        || !ravana_sys::safe::read(range.addr(), &mut begin)
        || u64::from_le_bytes(begin) == 0;
    if !from_start {
        tally(Counted::MapsOffset, 1);
        return None;
    }
    let answer = crate::host::host().and_then(|host| unsafe { buffer_of(host, resource) });
    tally(
        if answer.is_some() {
            Counted::MapsAnswered
        } else {
            Counted::MapsRefused
        },
        1,
    );
    answer
}

/// The first level's width, height and DXGI format of `copy`.
fn shape_of(copy: &PcTexture) -> (u64, u32, i32) {
    let description = unsafe { copy.texture().GetDesc() };
    (description.Width, description.Height, description.Format.0)
}

/// A texture to copy behind a submission: the copy, its buffer and the
/// level's place in it.
#[derive(Debug)]
pub struct Behind {
    /// The copy.
    copy: Arc<PcTexture>,
    /// The kept texture.
    kept: Arc<Kept>,
}

/// The kept textures to copy behind a submission whose lists are `lists`:
/// those a list wrote, and those pending; the copies of textures whose
/// copies went are let go, and a texture's copy made again is copied from.
/// The textures' objects are asked for under the lock their release takes
/// to let them go, so none is asked for once released.
pub fn written(lists: &[&HostList]) -> Vec<Behind> {
    if !ANY.load(Ordering::Acquire) {
        return Vec::new();
    }
    let mut behind = Vec::new();
    let mut gone = Vec::new();
    let map = KEPT.read().unwrap_or_else(PoisonError::into_inner);
    for (&resource, kept) in map.iter() {
        let kept = Arc::clone(kept);
        let current = unsafe { copies::copy_of(resource, Ask::Peek) }.map(|(copy, _)| copy);
        let copy = {
            let mut seen = kept.copy.lock().unwrap_or_else(PoisonError::into_inner);
            match (current, seen.upgrade()) {
                (Some(now), Some(was)) if Arc::ptr_eq(&now, &was) => now,
                (Some(now), _) if shape_of(&now) == kept.shape => {
                    *seen = Arc::downgrade(&now);
                    kept.pending.store(true, Ordering::Release);
                    now
                }
                _ => {
                    gone.push(resource);
                    continue;
                }
            }
        };
        let wrote = lists.iter().any(|list| {
            list.noted()
                .iter()
                .any(|noted| noted.written && Arc::ptr_eq(&noted.copy, &copy))
                || list
                    .laid()
                    .iter()
                    .any(|lay| lay.written && Arc::ptr_eq(&lay.copy, &copy))
        });
        if wrote || kept.pending.swap(false, Ordering::AcqRel) {
            behind.push(Behind { copy, kept });
        }
    }
    drop(map);
    if !gone.is_empty() {
        let mut map = KEPT.write().unwrap_or_else(PoisonError::into_inner);
        for resource in &gone {
            map.remove(resource);
        }
        tally(Counted::Gone, u64::try_from(gone.len()).unwrap_or(0));
    }
    behind
}

/// The location of subresource 0 of `texture`, or of `footprint` in
/// `resource` when given; it holds no reference of its own.
fn location(
    resource: &ID3D12Resource,
    footprint: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
) -> D3D12_TEXTURE_COPY_LOCATION {
    let held = unsafe {
        std::mem::transmute_copy::<ID3D12Resource, std::mem::ManuallyDrop<Option<ID3D12Resource>>>(
            resource,
        )
    };
    match footprint {
        Some(footprint) => D3D12_TEXTURE_COPY_LOCATION {
            pResource: held,
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        },
        None => D3D12_TEXTURE_COPY_LOCATION {
            pResource: held,
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        },
    }
}

/// Records into `list` the copy of each of `behind`'s level into its
/// buffer, the texture moved from the state the submission's lists leave
/// it in to copy source and back around it; a copy the title's barriers
/// lay out taken from their layouts to one holding the copy's read and
/// back, one in the common layout left there.
pub fn record(list: &ID3D12GraphicsCommandList, behind: &[Behind]) {
    use crate::list::barrier::laid;
    for texture in behind {
        let (copy, kept) = (&texture.copy, &texture.kept);
        let (there, back) = laid::bracket(copy, laid::ACCESS_COPY_SOURCE);
        let state = copy.state();
        let moves = !copy.by_title() && state != COPY_SOURCE;
        laid::record_textures(list, &there);
        if moves {
            copies::transition(list, copy.texture(), state, COPY_SOURCE);
        }
        let destination = location(&kept.buffer.resource, Some(kept.footprint));
        let source = location(copy.texture(), None);
        unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
        if moves {
            copies::transition(list, copy.texture(), COPY_SOURCE, state);
        }
        laid::record_textures(list, &back);
        tally(Counted::Copies, 1);
        tally(Counted::Bytes, kept.buffer.size);
    }
}

/// Tells the textures read back of the last second, when any are kept.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let kept = KEPT.read().unwrap_or_else(PoisonError::into_inner).len();
    if kept == 0 && counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let frames = frames.max(1) as f64;
    tracing::info!(
        target: "host",
        kept,
        made = counts[Counted::Made as usize],
        copies = format_args!("{:.1}", counts[Counted::Copies as usize] as f64 / frames),
        kib = format_args!("{:.1}", counts[Counted::Bytes as usize] as f64 / frames / 1024.0),
        gone = counts[Counted::Gone as usize],
        maps = counts[Counted::MapsAnswered as usize],
        maps_filled = counts[Counted::MapsFilled as usize],
        maps_writing = counts[Counted::MapsWriting as usize],
        maps_unlocked = counts[Counted::MapsUnlocked as usize],
        maps_offset = counts[Counted::MapsOffset as usize],
        maps_refused = counts[Counted::MapsRefused as usize],
        "textures read back per frame (RAVANA_TEXTURE_READBACKS)"
    );
}

#[cfg(test)]
mod tests;
