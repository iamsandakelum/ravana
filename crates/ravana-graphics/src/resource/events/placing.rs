//! The registry's events, as the reference takes them: a placed shader view
//! of a texture the game writes with device slot 0x230 is an event, taken
//! inside the game's call before the record is written, so a copy of the
//! record finds its entry. The event finds the registry at its address:
//! new, the same description at other levels, another description, or
//! the same description and first level again, which fills the entry's
//! own host texture again; it describes the host texture for the levels
//! its view shows, makes nothing inside the call, and queues the upload in
//! event order for the texture thread. `RAVANA_TEXTURE_REGISTRY=1` takes
//! the events in shadow: entries and reads happen and each submission lets
//! the bytes read go, counted, while nothing shows the registry's textures
//! and none are made. At 2 the registry serves them: ahead of each
//! submission's lists one list on the graphics queue copies the uploads
//! queued into their host textures, made then if no one needed them
//! before, and leaves them in the shader-read state; the slots the events
//! wrote are made again after it, and a placed view whose entry's texture
//! has had a drain shows that texture, its levels moved to the texture's,
//! with no upload asked of any list. An entry no slot shows, idle for a
//! while, is let go.

use std::any::Any;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ravana_core::switches::Number;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12GraphicsCommandList, ID3D12Resource,
};

use super::hosted::Hosted;
use super::reads::{self, Late};
use super::registry::{Entry, Kind, Registry, next_serial};
use super::shape::{Footprints, first_level, from_level, shape};
use crate::descriptor::pc::SHADER_READ;
use crate::descriptor::view::TitleView;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory;
use crate::resource::copies::transition;
use crate::resource::locks::{ObjectAt, object_at};

/// How placed views are taken as the registry's events:
/// `RAVANA_TEXTURE_REGISTRY`, 1 in shadow and 2 serving their slots from
/// the registry's host textures; not at all unless set.
static MODE: Number = Number::new("RAVANA_TEXTURE_REGISTRY");

/// The mode the tests take events in whatever the switch says: 0 as the
/// switch says, 1 in shadow, 2 serving.
#[cfg(test)]
pub(crate) static TESTED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// The host state of a texture its copies write.
const COPY_DEST: u32 = 0x400;

/// The frames an entry no slot shows and no view looked up stays before
/// it is let go.
const IDLE_FRAMES: u64 = 600;

/// The same while the card has no room for more copies.
const SHORT_IDLE_FRAMES: u64 = 120;

/// The slots the events wrote, to make again after the next drain.
static MIRRORS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The slots drains took, each with the submission the drain went ahead
/// of, made again once every submission before that one has finished, so
/// no list sent before the copy reads the texture it shows.
static PENDING: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

/// A buffer's dimension in a resource description's first word.
const BUFFER: u32 = 1;

/// The entries by start address.
static REGISTRY: Mutex<Registry> = Mutex::new(Registry::new());

/// One event at a time: its registry decision, host texture and upload.
static EVENT: Mutex<()> = Mutex::new(());

/// The uploads queued, in event order.
static QUEUE: Mutex<Vec<Arc<Late>>> = Mutex::new(Vec::new());

/// Events since the meter last spoke, by kind as [`Kind`] orders them,
/// then views of address 0, descriptions with no shape, textures with no
/// footprints, uploads the drains let go in shadow with their bytes, drain
/// lists recorded with the textures they filled, the game's releases with
/// the entries they took out, slots made null once a released texture's
/// linger was over, and views left to a texture the card writes or to a
/// texture object the title made at their address.
static COUNTS: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];

/// Where it counts slots made null after a released texture's linger.
const NULLED: usize = 13;

/// Where it counts views left to a texture the card writes at their
/// address.
const LEFT_WRITTEN: usize = 14;

/// Where it counts views left to a texture object the title made at their
/// address.
const LEFT_MADE: usize = 15;

/// The frames a slot keeps showing a released texture: the title's own
/// wait between a range's last view and its free.
const LINGER_FRAMES: u64 = 2;

/// The textures whose memory the title released, lingering in the slots
/// showing them: each with the submission whose finish, every one before
/// it finished too, ends its linger, and the frame it was released in.
static LINGER: Mutex<Vec<(Arc<Hosted>, u64, u64)>> = Mutex::new(Vec::new());

/// The frame a test has the registry in, read in place of the frames
/// presented when not 0.
#[cfg(test)]
pub(crate) static FRAME_TESTED: AtomicU64 = AtomicU64::new(0);

/// The frames presented, or a test's.
fn frame() -> u64 {
    #[cfg(test)]
    {
        let tested = FRAME_TESTED.load(Ordering::Relaxed);
        if tested != 0 {
            return tested;
        }
    }
    crate::queue::presents()
}

/// Where [`COUNTS`] counts views of address 0.
const NO_ADDRESS: usize = 4;
/// Where it counts descriptions with no shape.
const NO_LAYOUT: usize = 5;
/// Where it counts textures with no footprints.
const REFUSED: usize = 6;
/// Where it counts uploads let go in shadow.
const LET_GO: usize = 7;
/// Where it counts their bytes.
const LET_GO_BYTES: usize = 8;
/// Where it counts drain lists recorded.
const DRAINED: usize = 9;
/// Where it counts the textures they filled.
const COPIED: usize = 10;
/// Where it counts the game's releases told.
const RELEASES: usize = 11;
/// Where it counts the entries they took out.
const RELEASED: usize = 12;

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// The mode placed views are taken in: 0 not at all, 1 in shadow, 2
/// serving; the switch's, or a test's.
fn mode() -> i64 {
    #[cfg(test)]
    {
        let tested = TESTED.load(Ordering::Relaxed);
        if tested != 0 {
            return tested;
        }
    }
    MODE.get().unwrap_or(0)
}

/// Whether placed views are taken as the registry's events.
pub fn on() -> bool {
    mode() >= 1
}

/// Whether the registry serves the slots of the placed views it takes.
pub fn serving() -> bool {
    mode() >= 2
}

/// The registry, locked.
fn registry() -> MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The address a placed view's description names, its words 10 and 11.
const fn address_of(view: &[u32; 16]) -> u64 {
    (view[11] as u64) << 32 | view[10] as u64
}

/// The title wrote `view`, inside its call and before the record is
/// written: an event of the registry when it takes events and the view is
/// a shader view of a placed texture. A view of address 0, a texture with
/// no memory yet, is counted, as is one of memory where a texture the card
/// writes or a texture object the title made lies, left to that texture as
/// the reference leaves it; a description with no shape, or a texture with
/// no footprints, takes any entry at the address out. Else the entry at the
/// address is put in or refreshed, its host texture described, or the
/// entry's own for the same description and first level, and the upload
/// queued and handed to the texture thread. Whether it was taken.
pub fn event(view: &TitleView) -> bool {
    let TitleView::Placed {
        unordered: false,
        resource,
        view,
    } = view
    else {
        return false;
    };
    if !on() || resource[0] == BUFFER {
        return false;
    }
    tell();
    let address = address_of(view);
    if address == 0 {
        COUNTS[NO_ADDRESS].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    if let Some(at) = object_at(address) {
        let left = match at {
            ObjectAt::Written => LEFT_WRITTEN,
            ObjectAt::Made => LEFT_MADE,
        };
        COUNTS[left].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let (_, key) = crate::resource::placed::key_of(address, resource);
    let first = first_level(view);
    let _one = EVENT.lock().unwrap_or_else(PoisonError::into_inner);
    let serial = next_serial();
    let Some(shape) = shape(&key, first) else {
        COUNTS[NO_LAYOUT].fetch_add(1, Ordering::Relaxed);
        take_out(address);
        return false;
    };
    let (kind, refill) = {
        let registry = registry();
        let kind = registry.kind_at(address, &key, first);
        let refill = registry
            .get(address)
            .filter(|_| kind == Kind::Again)
            .map(|entry| Arc::clone(&entry.hosted));
        (kind, refill)
    };
    COUNTS[kind as usize].fetch_add(1, Ordering::Relaxed);
    let hosted = refill.unwrap_or_else(|| Arc::new(Hosted::describe(&shape)));
    let footprints = crate::host::made().and_then(|host| shape.footprints(host.device()));
    if footprints.is_none() {
        COUNTS[REFUSED].fetch_add(1, Ordering::Relaxed);
        take_out(address);
        return false;
    }
    let frame = crate::queue::presents();
    let mut registry = registry();
    if kind == Kind::Again {
        registry.refresh(address, serial, frame);
    } else {
        hosted.enter();
        let entry = Entry {
            key,
            first,
            serial,
            kind,
            shape,
            hosted: Arc::clone(&hosted),
            used: frame,
        };
        if let Some(old) = registry.place(address, entry) {
            old.hosted.leave();
        }
    }
    hosted.queue();
    let late = Late::new(hosted, address);
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Arc::clone(&late));
    reads::send(&late);
    drop(registry);
    true
}

/// The slot at title handle `handle` was written with the record of an
/// event the registry took: made again after the next drain, its copy then
/// ahead of the lists, when the registry serves slots.
pub fn written(handle: usize) {
    if serving() {
        MIRRORS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(handle);
    }
}

/// The game gave back title memory `[start, start + len)`, told before the
/// memory goes, as it may be handed out again at once: the entries starting
/// in it leave the registry, and their queued uploads are dropped, a read
/// in progress thrown away when it ends; the slots showing their textures
/// keep them, holding them, until they are made again or, while the
/// registry serves, their linger is over, when the next drain makes them
/// null, as `null_lingered` says.
pub fn released(start: u64, len: u64) {
    if !on() {
        return;
    }
    tell();
    COUNTS[RELEASES].fetch_add(1, Ordering::Relaxed);
    let end = start.saturating_add(len.max(1));
    let gone = registry().take_range(start, end);
    if gone.is_empty() {
        return;
    }
    COUNTS[RELEASED].fetch_add(
        u64::try_from(gone.len()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    if serving() {
        let (sent, at) = (crate::host::signalled() + 1, frame());
        LINGER
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(gone.into_iter().map(|hosted| (hosted, sent, at)));
    }
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|late| {
            let inside = (start..end).contains(&late.address());
            if inside {
                late.drop_before_release();
                late.hosted().drained();
            }
            !inside
        });
}

/// Makes null, on `host`, the slots of every visible view heap still
/// showing a texture whose memory the title released, once its linger is
/// over: every submission sent before the release's next has finished and
/// two frames have gone by, as the console's slot names that memory until
/// the title writes it again and the title waits so long before it frees
/// a range; a slot made again from a record since shows what that record
/// names and is left as it is. The image handles showing such a texture
/// show their kinds' nulls alike.
fn null_lingered(host: &Host) {
    let (finished, now) = (host.finished(), frame());
    let over: Vec<Arc<Hosted>> = {
        let mut linger = LINGER.lock().unwrap_or_else(PoisonError::into_inner);
        let all = std::mem::take(&mut *linger);
        let (over, still): (Vec<_>, Vec<_>) = all
            .into_iter()
            .partition(|&(_, sent, released)| sent <= finished && released + LINGER_FRAMES <= now);
        *linger = still;
        over.into_iter().map(|(hosted, _, _)| hosted).collect()
    };
    if over.is_empty() {
        return;
    }
    crate::descriptor::kept::forget_holding(
        |held| matches!(held, crate::descriptor::pc::Held::Registry(shown) if over.iter().any(|gone| Arc::ptr_eq(shown, gone))),
    );
    crate::descriptor::heap::each_visible(|heap| {
        let Some(pc) = heap.made_card_side() else {
            return;
        };
        for slot in pc.holding_registry(|shown| over.iter().any(|gone| Arc::ptr_eq(shown, gone))) {
            crate::descriptor::pc::null_slot(host, &pc, slot, None, pc.built_key(slot));
            COUNTS[NULLED].fetch_add(1, Ordering::Relaxed);
        }
    });
    crate::descriptor::image_handles::null_showing(
        |held| matches!(held, crate::descriptor::pc::Held::Registry(shown) if over.iter().any(|gone| Arc::ptr_eq(shown, gone))),
    );
}

/// Takes the entry at `address` out of the registry, its host texture left
/// by it.
fn take_out(address: u64) {
    if let Some(old) = registry().remove(address) {
        old.hosted.leave();
    }
}

/// Ahead of a submission's lists on `host`: the uploads queued so far
/// taken, those the texture thread has not read read now and the one it
/// reads waited for. In shadow their bytes are let go, counted. Serving,
/// a list on the graphics queue copies each into its host texture, as
/// `record_drain` records it, and the slots the events wrote since are
/// made again from their records once every submission sent before this
/// one has finished, as a list sent before the copy must not read the
/// texture, those of earlier drains whose time has come with them, the
/// image handles they name with them. The list, when it copies anything,
/// to go ahead of the submission's lists.
pub fn drain(host: &Host) -> Option<HostList> {
    if !on() {
        return None;
    }
    let taken = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(PoisonError::into_inner));
    if !serving() {
        let_go(taken);
        return None;
    }
    null_lingered(host);
    let sent = crate::host::signalled() + 1;
    let list = record_drain(host, &taken, sent);
    let mirrors = std::mem::take(&mut *MIRRORS.lock().unwrap_or_else(PoisonError::into_inner));
    let finished = host.finished();
    let due: Vec<usize> = {
        let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
        pending.extend(mirrors.into_iter().map(|handle| (handle, sent)));
        let mut due = Vec::new();
        pending.retain(|&(handle, after)| {
            let waits = finished + 1 < after;
            if !waits {
                due.push(handle);
            }
            waits
        });
        due
    };
    for handle in due {
        crate::descriptor::heap::holding(handle, |heap, slot| {
            if let Some(card) = heap.made_card_side() {
                crate::descriptor::pc::remake_slot(host, &card, heap, slot, true);
            }
        });
        crate::descriptor::image_handles::remake_named(host, handle);
    }
    list
}

/// A list on `host` copying the uploads `taken`, each read first, into
/// their host textures: each made now if no one needed it before, cut from
/// a block whose piece takes its first use; moved from the shader-read
/// state to copy-dest where a drain moved it before; every subresource
/// copied from its upload memory, which the list holds until it has run;
/// moved to the shader-read state; and noted sent ahead of submission
/// `sent` once the list is closed. An upload with no bytes copies nothing
/// and leaves its texture as it was. None when nothing is copied.
fn record_drain(host: &Host, taken: &[Arc<Late>], sent: u64) -> Option<HostList> {
    if taken.is_empty() {
        return None;
    }
    let mut list = HostList::fresh(host).ok()?;
    list.time_work(
        host,
        crate::output::card_times::Program::Own("placed uploads"),
    );
    let mut filled = Vec::new();
    for late in taken {
        reads::read(late, true);
        let hosted = late.hosted();
        hosted.drained();
        let Some(buffer) = late.take() else {
            continue;
        };
        let made = hosted
            .texture(host)
            .cloned()
            .zip(hosted.shape().footprints(host.device()));
        let Some((texture, footprints)) = made else {
            factory::give_back(buffer);
            continue;
        };
        if hosted.ready() {
            transition(list.list(), &texture, SHADER_READ, COPY_DEST);
        } else if crate::resource::pool::in_card_block(&texture) {
            crate::resource::pool::begin_use(list.list(), &texture);
        }
        copy_parts(list.list(), &texture, &buffer.resource, footprints);
        transition(list.list(), &texture, COPY_DEST, SHADER_READ);
        list.hold_pooled(buffer);
        filled.push(Arc::clone(hosted));
    }
    if filled.is_empty() || list.close().is_err() {
        list.recycle();
        return None;
    }
    for hosted in &filled {
        hosted.set_sent(sent);
    }
    COUNTS[DRAINED].fetch_add(1, Ordering::Relaxed);
    COUNTS[COPIED].fetch_add(
        u64::try_from(filled.len()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    Some(list)
}

/// Records into `list` the copy of every part of `footprints` from the
/// upload memory `from` into its subresource of `texture`, which is in
/// copy-dest.
fn copy_parts(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    from: &ID3D12Resource,
    footprints: &Footprints,
) {
    for (part, &subresource) in footprints.parts.iter().zip(&footprints.subresources) {
        let target = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(texture.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: subresource,
            },
        };
        let source = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(from.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: part.footprint,
            },
        };
        unsafe { list.CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None) };
        drop(ManuallyDrop::into_inner(target.pResource));
        drop(ManuallyDrop::into_inner(source.pResource));
    }
}

/// In shadow, the uploads `taken`: each read now unless the thread did,
/// and its bytes let go, counted.
fn let_go(taken: Vec<Arc<Late>>) {
    for late in taken {
        reads::read(&late, true);
        late.hosted().drained();
        if let Some(buffer) = late.take() {
            COUNTS[LET_GO].fetch_add(1, Ordering::Relaxed);
            COUNTS[LET_GO_BYTES].fetch_add(buffer.size, Ordering::Relaxed);
            factory::give_back(buffer);
        }
    }
}

/// The host texture and the view's ten words for the placed view of
/// `resource` over `view` when the registry serves it: the entry at the
/// view's address with the view's description key, its texture made and
/// filled by a drain every submission sent before which has finished, so
/// no list that may read the slot runs before the copy, the view's levels
/// moved to the texture's and clamped to those filled, the entry noted
/// used; none otherwise, nor where a texture the card writes or a texture
/// object the title made lies at the view's address, as [`event`] leaves
/// such views.
pub fn lookup(resource: &[u32; 14], view: &[u32; 16]) -> Option<(Arc<Hosted>, [u32; 10])> {
    if !serving() || resource[0] == BUFFER {
        return None;
    }
    let address = address_of(view);
    if object_at(address).is_some() {
        return None;
    }
    let (_, key) = crate::resource::placed::key_of(address, resource);
    let baking = crate::resource::copies::baking();
    let waiting = if baking {
        entry_hosted(address, &key).and_then(|hosted| copied_next(&hosted).then_some(hosted))
    } else {
        None
    };
    let mut registry = registry();
    let entry = registry.get(address).filter(|entry| entry.key == key)?;
    let hosted = Arc::clone(&entry.hosted);
    let finished = crate::host::made().map_or(0, Host::finished);
    let ahead = waiting.is_some_and(|waiting| Arc::ptr_eq(&waiting, &hosted));
    if !ahead && (!hosted.ready() || hosted.made().is_none() || finished + 1 < hosted.sent()) {
        return None;
    }
    let shape = Arc::clone(&entry.shape);
    let mut words = [0_u32; 10];
    words.copy_from_slice(&view[..10]);
    if shape.held() > 0 && !from_level(&mut words, shape.base(), shape.held(), shape.levels()) {
        return None;
    }
    registry.touch(address, crate::queue::presents());
    Some((hosted, words))
}

/// The host texture of the entry at `address` with the description key
/// `key`; none where there is none.
fn entry_hosted(address: u64, key: &[u32; 14]) -> Option<Arc<Hosted>> {
    registry()
        .get(address)
        .filter(|entry| entry.key == *key)
        .map(|entry| Arc::clone(&entry.hosted))
}

/// Whether the next drain copies into `hosted`, its texture made now: an
/// upload of it waits with its bytes read, the read made now where the
/// texture thread has not, as a bake's list runs after the drain of its
/// own submission, the reference's order for a bake's sources; never for
/// an upload whose read found its memory not all there, which takes zeros
/// where pages are missing.
fn copied_next(hosted: &Arc<Hosted>) -> bool {
    let late = QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .rev()
        .find(|late| Arc::ptr_eq(late.hosted(), hosted))
        .cloned();
    let Some(late) = late else {
        return false;
    };
    reads::read(&late, true);
    let filled = matches!(*late.state(), reads::Bytes::Read(Some(_))) && late.whole();
    filled && crate::host::made().is_some_and(|host| hosted.texture(host).is_some())
}

/// Whether the registry serves the placed view of `resource` over `view`
/// or will once its upload is drained: an entry at the view's address with
/// its description key whose host texture the card did not refuse, when it
/// serves slots; one the card had no room for is served from title memory
/// as before, so a slot of it never shows nothing for want of the card's
/// memory; never one at an address [`event`] leaves.
pub fn takes(resource: &[u32; 14], view: &[u32; 16]) -> bool {
    if !serving() || resource[0] == BUFFER {
        return false;
    }
    let address = address_of(view);
    if object_at(address).is_some() {
        return false;
    }
    let (_, key) = crate::resource::placed::key_of(address, resource);
    registry()
        .get(address)
        .is_some_and(|entry| entry.key == key && !entry.hosted.unmade())
}

/// Keeps `hosted` alive for `list`, which may read it, until the list has
/// run.
pub fn hold_for(list: &mut HostList, hosted: Arc<Hosted>) {
    let kept: Arc<dyn Any + Send + Sync> = hosted;
    list.keep_alive(kept);
}

/// Lets go of the entries no slot shows and no list holds whose views were
/// not looked up for 600 frames, 120 while the card has no room for more
/// copies, their host textures with them, as the registry has no word of
/// the game's releases yet. The entries let go.
pub fn sweep() -> usize {
    if !on() {
        return 0;
    }
    let frame = crate::queue::presents();
    let idle = if crate::resource::room::has_room() {
        IDLE_FRAMES
    } else {
        SHORT_IDLE_FRAMES
    };
    registry().let_go(|entry| {
        Arc::strong_count(&entry.hosted) == 1
            && entry.hosted.queued() == 0
            && frame > entry.used.saturating_add(idle)
    })
}

/// The entries of the registry now.
pub fn entries() -> usize {
    registry().len()
}

/// Gives the line to the meter, once.
fn tell() {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// Tells what the registry did in the last second, when it took events:
/// events by kind, views of address 0, descriptions with no shape and
/// textures with no footprints; megabytes read by the texture thread and
/// its milliseconds, megabytes read by drains, reads thrown away, reads
/// that found pages not there, reads with no upload memory;
/// uploads let go in shadow and their megabytes; drain lists recorded
/// and the textures they filled; the game's releases and the entries
/// they took out; slots made null after a released texture's linger;
/// views left to a texture the card writes or a texture object the title
/// made at their address; the entries now.
fn speak(_frames: u64, _long: bool) {
    let events: [u64; 16] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let read = reads::take_counts();
    if events.iter().chain(&read).all(|&count| count == 0) {
        return;
    }
    tracing::info!(
        target: "d3d12",
        new = events[Kind::New as usize],
        levels = events[Kind::Levels as usize],
        other = events[Kind::Other as usize],
        again = events[Kind::Again as usize],
        address_zero = events[NO_ADDRESS],
        no_layout = events[NO_LAYOUT],
        refused = events[REFUSED],
        thread_mb = read[0] >> 20,
        thread_ms = read[1] / 1000,
        drain_mb = read[2] >> 20,
        thrown = read[3],
        not_there = read[4],
        no_upload_memory = read[5],
        let_go = events[LET_GO],
        let_go_mb = events[LET_GO_BYTES] >> 20,
        drains = events[DRAINED],
        filled = events[COPIED],
        releases = events[RELEASES],
        released = events[RELEASED],
        nulled = events[NULLED],
        left_written = events[LEFT_WRITTEN],
        left_made = events[LEFT_MADE],
        serving = serving(),
        entries = entries(),
        "texture registry events in the last second"
    );
}

/// The host texture of the entry at `address`, if there is one.
pub fn hosted_at(address: u64) -> Option<Arc<Hosted>> {
    registry()
        .get(address)
        .map(|entry| Arc::clone(&entry.hosted))
}

#[cfg(test)]
mod tests;
