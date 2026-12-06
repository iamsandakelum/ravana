//! The game's side of streamed buffers read by the card from allotments,
//! behind `RAVANA_STREAMED_BUFFERS=1` with Ravana's arena in the streaming
//! pager's place (`ravana_graphics::memory::allotted`). A range of
//! addresses reserved and never backed names the allotments. The game's
//! making of a buffer whose bytes lie in the arena makes one, and the
//! resource and constant view it makes inside lie at it; once made, the
//! buffer's card address, or its constant view record, names it, while
//! its processor memory stays the arena's. Thirteen loads that give a
//! root view setter a buffer's processor memory are made to give its card
//! address, which is the processor memory's own for every other buffer
//! they meet; a lock of a buffer with no resource, which the game points
//! at its card address, is pointed at the bytes in the arena instead; an
//! unordered-access buffer the game makes over another buffer's bytes
//! shares that buffer's allotment; a lock that may write arena memory
//! sends what it held up again at its end; and a buffer's release ends
//! its own.
//! The arena's releases and the fills of vertex copies are told by their
//! own code (`crate::releases`, `crate::streamed`), which must be heard.
//! Every site is checked against the known build before any is written;
//! while no allotment is made, a buffer's card address is its processor
//! memory's own, so a load rewritten reads what it read before.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ravana_graphics::memory::allotted;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{AllotmentSites, BufferLayout};

/// The bytes of address range reserved for allotments.
const RANGE: usize = 16 << 30;

/// `MEM_RESERVE`.
const MEM_RESERVE: u32 = 0x2000;

/// `PAGE_NOACCESS`.
const PAGE_NOACCESS: u32 = 0x01;

/// `MEM_RELEASE`.
const MEM_RELEASE: u32 = 0x8000;

/// The low 52 bits of a constant view record's first word: its address.
const RECORD_ADDRESS: u64 = (1 << 52) - 1;

/// The build's sites and the write-combined heap's buffer layout, set
/// before anything is written.
static SITES: OnceLock<(AllotmentSites, BufferLayout)> = OnceLock::new();

/// The making of an unordered-access buffer over another's bytes as it
/// was.
static ALIAS: AtomicUsize = AtomicUsize::new(0);

/// Whether allotments are made: every site in place.
static ON: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The buffer object whose bytes an unordered-access buffer being made
    /// on this thread lies over; 0 for none.
    static ALIAS_SOURCE: Cell<usize> = const { Cell::new(0) };
}

/// The `N` bytes at `address`, read through the guarded copy; zeros where
/// they cannot be read.
fn bytes<const N: usize>(address: usize) -> [u8; N] {
    let mut out = [0_u8; N];
    if address == 0 || !ravana_sys::safe::read(address, &mut out) {
        return [0; N];
    }
    out
}

/// The eight bytes at `address` as a number.
fn qword(address: usize) -> u64 {
    u64::from_le_bytes(bytes(address))
}

/// Writes `value` over the eight bytes at `address`, through the guarded
/// copy.
fn put(address: usize, value: u64) {
    let _ = ravana_sys::safe::write(address, &value.to_le_bytes());
}

/// In place of the making of an unordered-access buffer over the bytes of
/// the buffer object `source`: the function as it was, the buffer it makes
/// on this thread meanwhile sharing `source`'s allotment.
extern "system" fn alias_making(slot: usize, key: usize, source: usize, fourth: usize) -> u64 {
    let original = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, usize, usize, usize) -> u64>(
            ALIAS.load(Ordering::Acquire),
        )
    };
    let before = ALIAS_SOURCE.replace(source);
    let made = original(slot, key, source, fourth);
    ALIAS_SOURCE.set(before);
    made
}

/// Before the game makes the buffer object at `buffer` given `initial`:
/// where its bytes lie in the arena and its allotment, made now, or the
/// allotment of the buffer it is made over, when allotments are made and
/// it is given memory in the arena; none otherwise.
pub(crate) fn before_making(buffer: usize, initial: usize) -> Option<(u64, u64)> {
    if !ON.load(Ordering::Acquire) || initial == 0 {
        return None;
    }
    let (_, layout) = SITES.get()?;
    let memory = usize::try_from(qword(initial + layout.initial_memory_at)).ok()?;
    let count = u32::from_le_bytes(bytes(buffer + layout.count_at));
    let stride = u16::from_le_bytes(bytes(buffer + layout.stride_at)) & 0xFFF;
    let used = usize::try_from(count).ok()? * usize::from(stride);
    if memory == 0 || used == 0 || !ravana_platform::xmem::pager::holds(memory, used) {
        return None;
    }
    let source = ALIAS_SOURCE.get();
    let shared = (source != 0)
        .then(|| allotted::of_object(source))
        .flatten()
        .filter(|&at| allotted::share(buffer, at));
    let address = match shared {
        Some(at) => at,
        None => allotted::make(ravana_graphics::host::made()?, buffer, memory, used)?,
    };
    Some((u64::try_from(memory).ok()?, address))
}

/// After the game's making of the buffer object at `buffer`, whose bytes
/// lie at `memory` in the arena with an allotment at `address`: made, its
/// card address names the allotment, or for a constant buffer its view
/// record does where the record holds the arena address itself; not made,
/// its allotment is let go.
pub(crate) fn after_making(buffer: usize, (memory, address): (u64, u64), made: bool) {
    if !made {
        allotted::ended(buffer);
        return;
    }
    let Some((sites, layout)) = SITES.get() else {
        return;
    };
    let bind = u16::from_le_bytes(bytes(buffer + layout.bind_at));
    let card = buffer + sites.card_address_at;
    if bind & 4 == 0 {
        put(card, address);
        return;
    }
    let Ok(record) = usize::try_from(qword(card)) else {
        return;
    };
    let first = qword(record);
    if record != 0 && first & RECORD_ADDRESS == memory {
        put(record, (first & !RECORD_ADDRESS) | address);
    }
}

/// After the game's lock at `lock` pointed it at memory: a pointer at an
/// allotment, which is no memory, is moved to the bytes the allotment was
/// made from in the arena.
pub(crate) fn locked(lock: usize) {
    if !ON.load(Ordering::Acquire) {
        return;
    }
    let Some((_, layout)) = SITES.get() else {
        return;
    };
    let at = lock + layout.lock_pointer_at;
    if let Some(system) = allotted::system(qword(at)) {
        put(at, u64::try_from(system).unwrap_or(0));
    }
}

/// The game is about to end a lock of `size` bytes at `pointer` in mode
/// `mode`: what a lock that may write held of the arena goes up again to
/// the allotments its bytes meet, as the game may have written it.
pub(crate) fn unlocking(pointer: usize, size: usize, mode: u8) {
    if ON.load(Ordering::Acquire)
        && mode != 1
        && size != 0
        && ravana_platform::xmem::pager::holds(pointer, size)
    {
        allotted::filled(pointer, size);
    }
}

/// The game releases the buffer object at `buffer`: its allotment is let
/// go once no other object stands for it.
pub(crate) fn released(buffer: usize) {
    if ON.load(Ordering::Acquire) {
        allotted::ended(buffer);
    }
}

/// Puts the allotments' code in the image at `base`, whose executable
/// hashes to `build`, when they are wanted: with Ravana's arena in the
/// pager's place, its releases and the fills of vertex copies heard, the
/// build known and every site as it has it, the range reserved, the
/// making of a buffer over another's bytes taken over and the thirteen
/// loads rewritten; said either way. Called after the creation of buffers,
/// the releases and the fills are taken over, before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !allotted::wanted() {
        return;
    }
    if !crate::pager::arena_placed() || !crate::releases::heard() || !crate::streamed::telling() {
        tracing::warn!(target: "d3d12", "streamed buffers' allotments want Ravana's arena with its releases and the fills of vertex copies heard; none is made");
        return;
    }
    let Some(hooks) = build.and_then(ravana_title::hooks::hooks) else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; no streamed buffer has an allotment");
        return;
    };
    let sites = hooks.allotment_sites;
    if let Some(offset) = sites.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", offset = format_args!("{offset:#x}"), "a site of the streamed buffers' allotments differs from the known build's; none is made");
        return;
    }
    let placement = ravana_sys::vm::Placement {
        lowest: 1 << 32,
        highest: (1 << 40) - 1,
        alignment: usize::try_from(allotted::SLOT).unwrap_or(0),
        top_down: false,
    };
    let Ok(range) = ravana_sys::vm::allocate(None, RANGE, MEM_RESERVE, PAGE_NOACCESS, placement)
    else {
        tracing::warn!(target: "d3d12", "the streamed buffers' allotments' range could not be reserved; none is made");
        return;
    };
    let _ = SITES.set((sites, hooks.write_combined.layout));
    if let Err(error) = unsafe {
        detour::detour(
            base + sites.alias.offset,
            sites.alias.start,
            sites.alias.moved,
            alias_making as *const () as usize,
            &ALIAS,
        )
    } {
        tracing::warn!(target: "d3d12", %error, "the making of a buffer over another's bytes could not be taken over; no streamed buffer has an allotment");
        let _ = unsafe { ravana_sys::vm::free(range, 0, MEM_RELEASE) };
        return;
    }
    for load in sites.loads {
        if let Err(error) = unsafe { detour::rewrite(base + load.offset, load.old, load.new) } {
            tracing::warn!(target: "d3d12", offset = format_args!("{:#x}", load.offset), %error, "a load of a buffer's address could not be rewritten; no streamed buffer has an allotment, and the loads rewritten before it read the same address as before");
            return;
        }
    }
    allotted::open(range, RANGE);
    ON.store(true, Ordering::Release);
    tracing::info!(target: "d3d12", loads = sites.loads.len(), "streamed buffers are read by the card from allotments of Ravana's own buffers (RAVANA_STREAMED_BUFFERS)");
}

#[cfg(test)]
mod tests {
    use super::{SITES, after_making};

    /// Once made, a buffer's card address names its allotment; a constant
    /// buffer's view record names it where the record held the arena
    /// address itself, its flags kept, and is left as it is otherwise.
    #[test]
    fn made_buffers_name_their_allotments() {
        ravana_sys::safe::install();
        let hooks =
            ravana_title::hooks::hooks(ravana_title::identity::KNOWN_BUILDS[0].blake3).unwrap();
        let _ = SITES.set((hooks.allotment_sites, hooks.write_combined.layout));
        let layout = hooks.write_combined.layout;
        let card = hooks.allotment_sites.card_address_at;
        let (memory, address) = (0x7_0000_u64, 0x60_0000_0100_u64);
        let mut buffer = [0_u8; 0x40];
        buffer[layout.bind_at..layout.bind_at + 2].copy_from_slice(&1_u16.to_le_bytes());
        buffer[card..card + 8].copy_from_slice(&memory.to_le_bytes());
        after_making(
            buffer.as_mut_ptr().expose_provenance(),
            (memory, address),
            true,
        );
        assert_eq!(buffer[card..card + 8], address.to_le_bytes());
        let mut record = [memory | 5 << 52, 0x30];
        let mut constant = [0_u8; 0x40];
        constant[layout.bind_at..layout.bind_at + 2].copy_from_slice(&4_u16.to_le_bytes());
        let at = record.as_mut_ptr().expose_provenance() as u64;
        constant[card..card + 8].copy_from_slice(&at.to_le_bytes());
        after_making(
            constant.as_ptr().expose_provenance(),
            (memory, address),
            true,
        );
        assert_eq!(record, [address | 5 << 52, 0x30]);
        let mut other = [0x1234_u64, 0x30];
        let at = other.as_mut_ptr().expose_provenance() as u64;
        constant[card..card + 8].copy_from_slice(&at.to_le_bytes());
        after_making(
            constant.as_ptr().expose_provenance(),
            (memory, address),
            true,
        );
        assert_eq!(other, [0x1234, 0x30]);
    }
}
