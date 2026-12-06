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
//! yet and none are made.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::hosted::Hosted;
use super::reads::{self, Late};
use super::registry::{Entry, Kind, Registry, next_serial};
use super::shape::{first_level, shape};
use crate::descriptor::view::TitleView;
use crate::memory::factory;

/// Whether placed views are taken as the registry's events, in shadow:
/// `RAVANA_TEXTURE_REGISTRY`, on only when 1.
static REGISTRY_ON: Flag = Flag::new("RAVANA_TEXTURE_REGISTRY", Rule::OnlyIfOne);

/// Whether the tests take events whatever the switch says.
#[cfg(test)]
pub(crate) static TESTED: AtomicBool = AtomicBool::new(false);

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
/// footprints, and uploads the drains let go in shadow with their bytes.
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// Where [`COUNTS`] counts views of address 0.
const NO_MEMORY: usize = 4;
/// Where it counts descriptions with no shape.
const NO_LAYOUT: usize = 5;
/// Where it counts textures with no footprints.
const REFUSED: usize = 6;
/// Where it counts uploads let go in shadow.
const LET_GO: usize = 7;
/// Where it counts their bytes.
const LET_GO_BYTES: usize = 8;

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Whether placed views are taken as the registry's events: the switch, or
/// a test that turned them on.
pub fn on() -> bool {
    #[cfg(test)]
    if TESTED.load(Ordering::Relaxed) {
        return true;
    }
    REGISTRY_ON.on()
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
/// no memory yet, is counted; a description with no shape, or a texture
/// with no footprints, takes any entry at the address out. Else the entry
/// at the address is put in or refreshed, its host texture described, or
/// the entry's own for the same description and first level, and the
/// upload queued and handed to the texture thread.
pub fn event(view: &TitleView) {
    let TitleView::Placed {
        unordered: false,
        resource,
        view,
    } = view
    else {
        return;
    };
    if !on() || resource[0] == BUFFER {
        return;
    }
    tell();
    let address = address_of(view);
    if address == 0 {
        COUNTS[NO_MEMORY].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let (_, key) = crate::resource::placed::key_of(address, resource);
    let first = first_level(view);
    let _one = EVENT.lock().unwrap_or_else(PoisonError::into_inner);
    let serial = next_serial();
    let Some(shape) = shape(&key, first) else {
        COUNTS[NO_LAYOUT].fetch_add(1, Ordering::Relaxed);
        take_out(address);
        return;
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
        return;
    }
    let mut registry = registry();
    if kind == Kind::Again {
        registry.refresh(address, serial);
    } else {
        hosted.enter();
        let entry = Entry {
            key,
            first,
            serial,
            kind,
            shape,
            hosted: Arc::clone(&hosted),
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
}

/// Takes the entry at `address` out of the registry, its host texture left
/// by it.
fn take_out(address: u64) {
    if let Some(old) = registry().remove(address) {
        old.hosted.leave();
    }
}

/// Ahead of a submission, in shadow: the uploads queued so far taken,
/// those the texture thread has not read read now and the one it reads
/// waited for, and their bytes let go, counted, as nothing shows the
/// registry's textures yet.
pub fn drain_in_shadow() {
    if !on() {
        return;
    }
    let taken = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(PoisonError::into_inner));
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
/// uploads let go in shadow and their megabytes; the entries now.
fn speak(_frames: u64, _long: bool) {
    let events: [u64; 9] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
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
        no_memory = events[NO_MEMORY],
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
        entries = entries(),
        "texture registry events in the last second, in shadow"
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
