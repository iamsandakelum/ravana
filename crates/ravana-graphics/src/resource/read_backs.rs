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
//! of such textures read what the card wrote.
//!
//! A read-back item the game makes over a texture the card writes, which
//! on the console read the texture's memory in place two or three frames
//! after its copy was asked for, gets a block of its own, [`item_block`]:
//! a read-back buffer of the item's subresource, rows in order at the
//! item's pitch, which the item's copy, recorded in the game's list where
//! the game records it, fills from the texture's copy, [`item_copy`], and
//! which goes with the item, [`item_free`].
//!
//! With `RAVANA_READBACKS_WHOLE` the runs of a submission of the game's
//! that the line cuts at its waits are taken as one for the textures read
//! back, [`Held`]: those an earlier part wrote are copied behind the last
//! part, with the last part's own. Copied behind an earlier part, a
//! texture could be one the later parts had still to write, half written
//! or not at all, and a laid texture the last part wrote with no barrier
//! into a layout that writes was not copied again, so its buffer held the
//! unwritten texture until the next write. A laid texture also counts as
//! written by a list whose calls write it, as one Ravana moves does, and
//! not only by one whose barrier takes it into a layout that writes.
//!
//! A line a frame counts the textures kept, the copies and their
//! kibibytes, the Maps answered and those left with title memory, by why,
//! the items' blocks, their copies and those that found no copy, and the
//! textures held for a submission's last part, taken there, and copied as
//! the game's calls wrote them.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, Weak};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12GraphicsCommandList, ID3D12Resource,
};

use super::copies::{self, Ask, PcTexture};
use super::formats::ResourceDescription;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// Whether textures the game reads on the processor are copied back into
/// buffers of their own: `RAVANA_TEXTURE_READBACKS`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests read textures back only as they set it")
)]
static TEXTURE_READBACKS: Flag = Flag::new("RAVANA_TEXTURE_READBACKS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread reads textures back whatever the
    /// switch says.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// A test's word on [`whole`], for its own thread alone; none as the
    /// switch says.
    pub(crate) static WHOLE_TESTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether a submission of the game's cut at its waits copies the textures
/// read back behind its last part alone, and a laid texture counts as
/// written by the lists whose calls write it: `RAVANA_READBACKS_WHOLE`, on
/// unless 0.
static READBACKS_WHOLE: Flag = Flag::new("RAVANA_READBACKS_WHOLE", Rule::OnUnlessZero);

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

/// A read-back item's block: a buffer of the game's item over a texture
/// the card writes, which the item's copy fills with one subresource of
/// the texture's copy, rows at the item's pitch.
#[derive(Debug)]
struct ItemBlock {
    /// The texture's resource object; 0 once it is released.
    resource: AtomicUsize,
    /// The subresource of the texture's copy the item reads.
    subresource: u32,
    /// The copy's width, height, DXGI format, levels and depth or slices,
    /// which a copy made again must have to be copied from.
    shape: (u64, u32, i32, u16, u16),
    /// The subresource's place in the block.
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    /// The block.
    buffer: Buffer,
}

/// The items' blocks, by the processor address of each, which the item
/// holds as its copy's destination and its source.
static ITEMS: Mutex<BTreeMap<usize, Arc<ItemBlock>>> = Mutex::new(BTreeMap::new());

/// Whether any item was given a block, asked first as a resource is
/// released.
static ANY_ITEM: AtomicBool = AtomicBool::new(false);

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
    /// Items given a block.
    ItemsMade = 10,
    /// Items left with the texture's memory, as no block could be made.
    ItemsRefused = 11,
    /// Items' copies recorded into their blocks.
    ItemCopies = 12,
    /// Items' copies that found no copy of their texture as it was.
    ItemsUncopied = 13,
    /// Items' blocks given back.
    ItemsFreed = 14,
    /// Items whose pitch a copy cannot write, their blocks' rows at the
    /// card's.
    ItemPitches = 15,
    /// Textures an earlier part of a cut submission wrote, held for its
    /// last part.
    HeldForLast = 16,
    /// Held textures a last part copied that its own lists did not write.
    TakenAtLast = 17,
    /// Laid textures copied as the game's calls wrote them, where no
    /// barrier of the run took them into a layout that writes.
    CallWrites = 18,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 19;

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

/// The depth target flag.
const DEPTH_TARGET: u32 = 0x2;

/// `D3D12_RESOURCE_DIMENSION_TEXTURE3D`.
const TEXTURE_3D: u32 = 4;

/// The alignment a copy into a buffer asks of a row pitch.
const PITCH_ALIGNMENT: u32 = 256;

/// The render target state, restored after an item's copy reads a texture
/// a list was drawing into.
const RENDER_TARGET: u32 = 0x4;

/// The unordered access state, restored as [`RENDER_TARGET`] is.
const UNORDERED_ACCESS: u32 = 0x8;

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
/// `RAVANA_TEXTURE_READBACKS`, on unless 0; in tests, only as the test on
/// this thread set it.
pub fn wanted() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        TEXTURE_READBACKS.on()
    }
}

/// Whether a submission cut at its waits copies the textures read back
/// behind its last part alone, and a laid texture counts as written by the
/// lists whose calls write it: `RAVANA_READBACKS_WHOLE`, a test's word
/// first.
pub fn whole() -> bool {
    #[cfg(test)]
    if let Some(whole) = WHOLE_TESTED.get() {
        return whole;
    }
    READBACKS_WHOLE.on()
}

/// Lets the buffer of the texture whose resource object is at `resource`
/// go, as the object is released, before its memory goes, so no copy of it
/// is asked for after; the blocks of items over it stay with their items,
/// copied into no more.
pub fn forget(resource: usize) {
    if ANY_ITEM.load(Ordering::Acquire) {
        for item in items().values() {
            let _ =
                item.resource
                    .compare_exchange(resource, 0, Ordering::AcqRel, Ordering::Relaxed);
        }
    }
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
    copy.mark_read_back();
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

/// Whether `lists` write `copy`: one took it in a state that writes it, or
/// a barrier of the game's into a layout that writes it; and, with
/// [`whole`], whether only the game's calls in one wrote it, the copy laid
/// out by the game's barriers.
fn wrote_by(lists: &[&HostList], copy: &Arc<PcTexture>) -> (bool, bool) {
    let by_states = lists.iter().any(|list| {
        list.noted()
            .iter()
            .any(|noted| noted.written && Arc::ptr_eq(&noted.copy, copy))
            || list
                .laid()
                .iter()
                .any(|lay| lay.written && Arc::ptr_eq(&lay.copy, copy))
    });
    let by_calls = !by_states
        && whole()
        && lists.iter().any(|list| {
            list.title_wrote()
                .iter()
                .any(|written| Arc::ptr_eq(written, copy))
        });
    (by_states, by_calls)
}

/// The kept textures to copy behind a submission whose lists are `lists`:
/// those a list wrote, as `wrote_by` says, and those pending; the copies
/// of textures whose copies went are let go, and a texture's copy made
/// again is copied from. The textures' objects are asked for under the
/// lock their release takes to let them go, so none is asked for once
/// released.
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
                    now.mark_read_back();
                    now
                }
                _ => {
                    gone.push(resource);
                    continue;
                }
            }
        };
        let (by_states, by_calls) = wrote_by(lists, &copy);
        if by_calls {
            tally(Counted::CallWrites, 1);
        }
        if by_states || by_calls || kept.pending.swap(false, Ordering::AcqRel) {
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

/// The textures read back that the parts of a game submission cut at its
/// waits wrote before its last part, held for that part to copy behind
/// it, with `RAVANA_READBACKS_WHOLE`.
#[derive(Debug, Default)]
pub struct Held {
    /// The textures, each kept texture once, with its newest copy.
    behind: Mutex<Vec<Behind>>,
}

impl Held {
    /// The textures held, locked.
    fn behind(&self) -> MutexGuard<'_, Vec<Behind>> {
        self.behind.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a run holding parts of game submissions cut at their waits copies
/// behind it of `textures`, those its own lists wrote, `parts` naming each
/// such submission's held textures, once, and whether the run holds its
/// last part: with a submission whose last part is still to come, nothing,
/// every texture held for that part, each kept texture once with its
/// newest copy; else `textures` and the held textures of each submission
/// whose last part it holds that its own lists did not write. Counted.
pub fn through(parts: &[(Arc<Held>, bool)], mut textures: Vec<Behind>) -> Vec<Behind> {
    for (held, _) in parts.iter().filter(|(_, last)| *last) {
        let taken = std::mem::take(&mut *held.behind());
        for texture in taken {
            if !textures
                .iter()
                .any(|own| Arc::ptr_eq(&own.kept, &texture.kept))
            {
                tally(Counted::TakenAtLast, 1);
                textures.push(texture);
            }
        }
    }
    let later = parts.iter().find(|(held, last)| {
        !*last
            && !parts
                .iter()
                .any(|(other, done)| *done && Arc::ptr_eq(other, held))
    });
    let Some((held, _)) = later else {
        return textures;
    };
    let mut kept = held.behind();
    for texture in textures {
        tally(Counted::HeldForLast, 1);
        match kept
            .iter()
            .position(|known| Arc::ptr_eq(&known.kept, &texture.kept))
        {
            Some(at) => kept[at] = texture,
            None => kept.push(texture),
        }
    }
    Vec::new()
}

/// Where a copy location names: a subresource of a texture, by index, or
/// a placed footprint in a buffer.
#[derive(Debug, Clone, Copy)]
enum Place {
    /// A texture's subresource.
    Subresource(u32),
    /// A footprint in a buffer.
    Placed(D3D12_PLACED_SUBRESOURCE_FOOTPRINT),
}

/// The location of `place` in `resource`; it holds no reference of its
/// own.
fn location(resource: &ID3D12Resource, place: Place) -> D3D12_TEXTURE_COPY_LOCATION {
    let held = unsafe {
        std::mem::transmute_copy::<ID3D12Resource, std::mem::ManuallyDrop<Option<ID3D12Resource>>>(
            resource,
        )
    };
    match place {
        Place::Placed(footprint) => D3D12_TEXTURE_COPY_LOCATION {
            pResource: held,
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        },
        Place::Subresource(index) => D3D12_TEXTURE_COPY_LOCATION {
            pResource: held,
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: index,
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
        if super::shared::refuses(copy, super::shared::Refusal::ReadBack) {
            continue;
        }
        let (there, back) = laid::bracket(copy, laid::ACCESS_COPY_SOURCE);
        let state = copy.state();
        let moves = !copy.by_title() && state != COPY_SOURCE;
        laid::record_textures(list, &there);
        if moves {
            copies::transition(list, copy.texture(), state, COPY_SOURCE);
        }
        let destination = location(&kept.buffer.resource, Place::Placed(kept.footprint));
        let source = location(copy.texture(), Place::Subresource(0));
        unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
        if moves {
            copies::transition(list, copy.texture(), COPY_SOURCE, state);
        }
        laid::record_textures(list, &back);
        tally(Counted::Copies, 1);
        tally(Counted::Bytes, kept.buffer.size);
    }
}

/// The items' blocks.
fn items() -> MutexGuard<'static, BTreeMap<usize, Arc<ItemBlock>>> {
    ITEMS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The levels of a title texture of `description`: those it gives, the
/// whole chain for 0.
fn title_levels(description: &ResourceDescription) -> u32 {
    if description.mips > 0 {
        return u32::from(description.mips);
    }
    let side = description.width.max(u64::from(description.height)).max(1);
    64 - side.leading_zeros()
}

/// The width, height, DXGI format, levels and depth or slices of `copy`.
fn item_shape(copy: &PcTexture) -> (u64, u32, i32, u16, u16) {
    let description = unsafe { copy.texture().GetDesc() };
    (
        description.Width,
        description.Height,
        description.Format.0,
        description.MipLevels,
        description.DepthOrArraySize,
    )
}

/// Whether the texture whose resource object is at `resource` is one the
/// card writes, as a read-back item's block needs it: of one sample and no
/// depth target, a render target or unordered access texture, or one whose
/// copy the card wrote; none with read-backs off.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn card_written(resource: usize) -> bool {
    if !wanted() || resource == 0 {
        return false;
    }
    let Some(description) = (unsafe { super::objects::description_at(resource) }) else {
        return false;
    };
    if description.flags & DEPTH_TARGET != 0 || description.samples > 1 {
        return false;
    }
    description.flags & CARD_WRITES != 0
        || unsafe { copies::copy_of(resource, Ask::Peek) }
            .is_some_and(|(copy, _)| copy.is_written())
}

/// A block, made on `host`, for a read-back item of the game's over the
/// texture whose resource object is at `resource`, one the card writes:
/// the item's title `level` and `slice` of the texture's copy, its rows at
/// the item's `pitch` when a copy can write them there, else at the card's,
/// counted, and at least `size` bytes, what the item says it reads. Its
/// processor address, which the item takes as its copy's destination and
/// its source; none for a level the copy has not, no copy, no buffer, or
/// with read-backs off, counted.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn item_block(
    host: &Host,
    resource: usize,
    (level, slice): (u32, u32),
    pitch: u32,
    size: u32,
) -> Option<usize> {
    if !wanted() {
        return None;
    }
    let made = unsafe { make_item_block(host, resource, (level, slice), pitch, size) };
    tally(
        if made.is_some() {
            Counted::ItemsMade
        } else {
            Counted::ItemsRefused
        },
        1,
    );
    made
}

/// [`item_block`] once read-backs are on.
///
/// # Safety
///
/// As [`item_block`].
unsafe fn make_item_block(
    host: &Host,
    resource: usize,
    (level, slice): (u32, u32),
    pitch: u32,
    size: u32,
) -> Option<usize> {
    let (copy, _) = unsafe { copies::copy_of(resource, Ask::Make) }?;
    let title = unsafe { super::objects::description_at(resource) }?;
    let levels = title_levels(&title);
    let volume = title.dimension == TEXTURE_3D;
    if level >= levels || (!volume && slice >= u32::from(title.depth_or_array.max(1))) {
        return None;
    }
    let index = if volume {
        level
    } else {
        level.checked_add(slice.checked_mul(levels)?)?
    };
    let subresource = crate::list::copy::host_index(index, levels, copy.base())?;
    let description = unsafe { copy.texture().GetDesc() };
    let slices = if description.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        1
    } else {
        u32::from(description.DepthOrArraySize.max(1))
    };
    if subresource >= u32::from(description.MipLevels.max(1)) * slices {
        return None;
    }
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut rows = 0_u32;
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const description,
            subresource,
            1,
            0,
            Some(&raw mut footprint),
            Some(&raw mut rows),
            None,
            None,
        );
    }
    if footprint.Footprint.RowPitch == 0 || rows == 0 {
        return None;
    }
    if pitch >= footprint.Footprint.RowPitch && pitch.is_multiple_of(PITCH_ALIGNMENT) {
        footprint.Footprint.RowPitch = pitch;
    } else {
        tally(Counted::ItemPitches, 1);
    }
    let bytes = u64::from(footprint.Footprint.RowPitch)
        * u64::from(rows)
        * u64::from(footprint.Footprint.Depth.max(1));
    let buffer = factory::make(host, Kind::ReadBack, bytes.max(u64::from(size)))?;
    crate::removal::name(&buffer.resource, || {
        format!(
            "the block of a read-back item of the texture at {resource:#x}, level {level}, slice {slice}"
        )
    });
    let cpu = buffer.cpu;
    let block = Arc::new(ItemBlock {
        resource: AtomicUsize::new(resource),
        subresource,
        shape: item_shape(&copy),
        footprint,
        buffer,
    });
    items().insert(cpu, block);
    ANY_ITEM.store(true, Ordering::Release);
    Some(cpu)
}

/// Whether `block` is a read-back item's block of Ravana's.
pub fn is_item_block(block: usize) -> bool {
    ANY_ITEM.load(Ordering::Acquire) && items().contains_key(&block)
}

/// The game's copy of a read-back item into its destination `block`, in
/// the game's list at `list`: the copy of the item's subresource of its
/// texture's copy into the block, recorded in the list where the game
/// records its copy, the texture as the list has it then. False, recording
/// nothing, when `block` is no item's block of Ravana's; an item whose
/// texture was released, or whose copy was made again otherwise, is
/// counted and copied into no more. The texture's copy is asked for under
/// the lock its object's release takes to let the items go, so none is
/// asked for once released.
///
/// # Safety
///
/// `list` is a live list of the game's.
pub unsafe fn item_copy(list: *mut c_void, block: usize) -> bool {
    let (item, copy) = {
        let items = items();
        let Some(item) = items.get(&block).cloned() else {
            return false;
        };
        let resource = item.resource.load(Ordering::Acquire);
        let copy = (resource != 0)
            .then(|| unsafe { copies::copy_of(resource, Ask::Peek) })
            .flatten()
            .map(|(copy, _)| copy)
            .filter(|copy| item_shape(copy) == item.shape);
        (item, copy)
    };
    let Some(copy) = copy else {
        tally(Counted::ItemsUncopied, 1);
        return true;
    };
    unsafe { crate::list::copy::recording(list, move |host| copy_item(host, &copy, item)) };
    true
}

/// Records into `host` the copy of `item`'s subresource of `copy` into its
/// block: the texture taken to copy source, by the title's layouts for a
/// copy they lay out, and back to the render target or unordered access
/// state the list had it in; the block kept until the list has run.
fn copy_item(host: &mut HostList, copy: &Arc<PcTexture>, item: Arc<ItemBlock>) {
    use crate::list::barrier::laid;
    let before = host.state_of(copy).unwrap_or_else(|| copy.state());
    host.want(copy, COPY_SOURCE);
    host.use_laid(copy, laid::ACCESS_COPY_SOURCE, laid::own::Own::Item);
    let destination = location(&item.buffer.resource, Place::Placed(item.footprint));
    let source = location(copy.texture(), Place::Subresource(item.subresource));
    unsafe {
        host.list()
            .CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None);
    }
    host.hand_back();
    if before & (RENDER_TARGET | UNORDERED_ACCESS) != 0 {
        host.want(copy, before);
    }
    tally(Counted::ItemCopies, 1);
    host.keep_alive(item);
}

/// The game frees a read-back item's destination `block`: a block of
/// Ravana's goes, once the lists that copy into it have run. False when
/// `block` is none of Ravana's.
pub fn item_free(block: usize) -> bool {
    if !ANY_ITEM.load(Ordering::Acquire) || items().remove(&block).is_none() {
        return false;
    }
    tally(Counted::ItemsFreed, 1);
    true
}

/// Tells the textures read back of the last second, when any are kept,
/// the read-back items' blocks, and the textures held for a cut
/// submission's last part, taken there and copied as the game's calls
/// wrote them.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let kept = KEPT.read().unwrap_or_else(PoisonError::into_inner).len();
    let item_blocks = items().len();
    if kept == 0 && item_blocks == 0 && counts.iter().all(|&amount| amount == 0) {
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
        item_blocks,
        items_made = counts[Counted::ItemsMade as usize],
        items_refused = counts[Counted::ItemsRefused as usize],
        item_copies = counts[Counted::ItemCopies as usize],
        items_uncopied = counts[Counted::ItemsUncopied as usize],
        items_freed = counts[Counted::ItemsFreed as usize],
        item_pitches = counts[Counted::ItemPitches as usize],
        held_for_last = counts[Counted::HeldForLast as usize],
        taken_at_last = counts[Counted::TakenAtLast as usize],
        call_writes = counts[Counted::CallWrites as usize],
        "textures read back per frame (RAVANA_TEXTURE_READBACKS); a cut submission's held for its last part and taken there, and laid ones written by the game's calls alone (RAVANA_READBACKS_WHOLE)"
    );
}

#[cfg(test)]
mod tests;
