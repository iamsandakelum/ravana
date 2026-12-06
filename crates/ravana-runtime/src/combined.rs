//! The game's writes into its write-combined heap, heard for final ranges
//! of title memory, `ravana_graphics::memory::finals`, for the buffer
//! objects its processor writes and the card reads,
//! `ravana_graphics::memory::uploaded`, for the buffers the card writes,
//! taken as the card's, `ravana_graphics::memory::taken`, and for those the
//! card writes and the processor reads back,
//! `ravana_graphics::memory::readbacks`: code put in the
//! place of the buffer lock, its unlock, a buffer's creation, the release
//! of a buffer's memory and a buffer's release reads the game's lock and
//! buffer and tells each module that follows them, in a fixed order, then
//! runs the function as it was; with buffer objects or taken buffers on,
//! the ring fill and the making of the ring of buffer objects are taken
//! over too, to tell which buffers are ring members, with taken buffers the
//! four makings of rings whose members the card writes, and a creation
//! tells what it is asked before it runs, so the device's resource made
//! inside it finds the object or the take already. Streamed buffers' pieces
//! would come first in that order, then read-back objects, taken buffers
//! and buffer objects, which take a lock or an unlock on one of theirs for
//! themselves, then final ranges. Every read goes through the guarded copy.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_graphics::memory::finals::{self, Buffer, Lock};
use ravana_graphics::memory::uploaded::{self, Creating};
use ravana_graphics::memory::{readbacks, taken};
use ravana_title::hooks::{BufferLayout, WriteCombinedWrites};

/// The build's table and the image's base, set before any function is
/// taken over.
static TABLE: OnceLock<(WriteCombinedWrites, usize)> = OnceLock::new();

/// The functions as they were: the lock, the creation, the unlock, the
/// release of a buffer's memory, a buffer's release, the ring fill, the
/// making of the ring of buffer objects and the four makings of rings
/// whose members the card writes.
static ORIGINALS: [AtomicUsize; 11] = [const { AtomicUsize::new(0) }; 11];

/// Where [`ORIGINALS`] keeps the lock.
const LOCK: usize = 0;

/// Where it keeps the creation.
const CREATE: usize = 1;

/// Where it keeps the unlock.
const UNLOCK: usize = 2;

/// Where it keeps the release of a buffer's memory.
const RELEASE: usize = 3;

/// Where it keeps a buffer's release.
const BUFFER_RELEASE: usize = 4;

/// Where it keeps the ring fill.
const RING_FILL: usize = 5;

/// Where it keeps the making of the ring of buffer objects.
const OBJECT_RING: usize = 6;

/// Where it keeps the first of the makings of rings the card writes.
const CARD_RING: usize = 7;

thread_local! {
    /// The ring fills open on this thread: the buffers made meanwhile are
    /// ring members.
    static RING_DEPTH: Cell<u32> = const { Cell::new(0) };

    /// The makings of the ring of buffer objects open on this thread.
    static OBJECT_RING_DEPTH: Cell<u32> = const { Cell::new(0) };

    /// The makings of rings whose members the card writes open on this
    /// thread.
    static CARD_RING_DEPTH: Cell<u32> = const { Cell::new(0) };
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

/// The address stored at `address`.
fn pointer(address: usize) -> usize {
    usize::try_from(u64::from_le_bytes(bytes(address))).unwrap_or(0)
}

/// The four-byte word at `address`.
fn dword(address: usize) -> u32 {
    u32::from_le_bytes(bytes(address))
}

/// The two-byte word at `address`.
fn word(address: usize) -> u16 {
    u16::from_le_bytes(bytes(address))
}

/// The game's buffer at `buffer` as `layout` places what it holds.
pub(crate) fn buffer_at(layout: &BufferLayout, buffer: usize) -> Buffer {
    let count = usize::try_from(dword(buffer + layout.count_at)).unwrap_or(0);
    let stride = usize::from(word(buffer + layout.stride_at) & 0xFFF);
    Buffer {
        flags: word(buffer + layout.flags_at),
        memory: pointer(buffer + layout.memory_at),
        length: count * stride,
    }
}

/// The game's lock at `lock` as it stands, as `layout` places what it
/// holds.
fn lock_at(layout: &BufferLayout, lock: usize) -> Lock {
    let buffer = pointer(lock + layout.lock_buffer_at);
    Lock {
        pointer: pointer(lock + layout.lock_pointer_at),
        size: usize::try_from(dword(lock + layout.lock_size_at)).unwrap_or(0),
        mode: bytes::<1>(lock + layout.lock_mode_at)[0],
        buffer: (buffer != 0).then(|| buffer_at(layout, buffer)),
    }
}

/// Calls the function kept at `place` of [`ORIGINALS`] with `first`.
fn call1(place: usize, first: usize) -> u64 {
    let at = ORIGINALS[place].load(Ordering::Acquire);
    let function = unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> u64>(at) };
    function(first)
}

/// In place of the lock: the function, then, when it pointed the lock at
/// memory, a pointer at a streamed buffer's allotment moved to its bytes in
/// the arena (`crate::allotted`), and the lock as it stands told to
/// read-back objects, taken buffers and buffer objects in turn, and to
/// final ranges when it is on none of theirs.
extern "system" fn locking(lock: usize) -> u64 {
    let result = call1(LOCK, lock);
    if result & 0xFF != 0 {
        crate::allotted::locked(lock);
    }
    if result & 0xFF != 0
        && let Some((table, _)) = TABLE.get()
    {
        let held = lock_at(&table.layout, lock);
        if !readbacks::locked(&held)
            && !taken::locked(&held)
            && !uploaded::locked(&held)
            && finals::wanted()
        {
            finals::locked(held);
        }
    }
    result
}

/// What a creation of the buffer at `buffer` given `initial` is asked, as
/// `layout` places it, on a thread `ring` fills a ring on, `object_ring` of
/// buffer objects, `card_ring` one whose members the card writes: its bind
/// and memory flags as they stand, whether it allocates its memory (given
/// nothing, or no memory to use) and whether it is given initial data.
fn asked_of(
    layout: &BufferLayout,
    (buffer, initial): (usize, usize),
    (ring, object_ring, card_ring): (bool, bool, bool),
) -> Creating {
    Creating {
        bind: word(buffer + layout.bind_at),
        flags: word(buffer + layout.flags_at),
        allocates: initial == 0 || pointer(initial + layout.initial_memory_at) == 0,
        initial_data: initial != 0 && pointer(initial + layout.init_source_at) != 0,
        ring,
        object_ring: ring && object_ring,
        taken_ring: ring && card_ring,
    }
}

/// In place of a buffer's creation: what it is asked told to buffer
/// objects first, as the device's resource made inside it decides it, and
/// a streamed buffer's allotment made (`crate::allotted`); then the
/// function, the resource and constant view it makes lying at the
/// allotment, and, when it made the buffer, the allotment named by its
/// card address, the buffer told to buffer objects and then to final
/// ranges, which make no final range of an object's; the creation's end
/// told whatever it came to.
extern "system" fn creating(buffer: usize, initial: usize) -> u64 {
    let at = ORIGINALS[CREATE].load(Ordering::Acquire);
    let function =
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize) -> u64>(at) };
    let asked = TABLE.get().map(|(table, _)| {
        asked_of(
            &table.layout,
            (buffer, initial),
            (
                RING_DEPTH.get() > 0,
                OBJECT_RING_DEPTH.get() > 0,
                CARD_RING_DEPTH.get() > 0,
            ),
        )
    });
    if let Some(asked) = asked {
        uploaded::creating(asked);
    }
    let allotment = crate::allotted::before_making(buffer, initial);
    let result = match allotment {
        Some((memory, address)) => {
            ravana_graphics::memory::allotted::making(memory, address, || function(buffer, initial))
        }
        None => function(buffer, initial),
    };
    if let Some(allotment) = allotment {
        crate::allotted::after_making(buffer, allotment, result & 0xFF != 0);
    }
    if result & 0xFF != 0
        && let (Some((table, _)), Some(asked)) = (TABLE.get(), asked)
    {
        let made = buffer_at(&table.layout, buffer);
        let object = uploaded::created(made);
        if finals::wanted() {
            finals::created(made, asked.initial_data && !object);
        }
    }
    uploaded::create_ended();
    result
}

/// Calls the function kept at `place` of [`ORIGINALS`] with the four
/// argument registers as they came, for a function of three arguments or
/// fewer, `depth` counting it open on this thread meanwhile.
fn call_counted(
    place: usize,
    depth: &'static std::thread::LocalKey<Cell<u32>>,
    arguments: (usize, usize, usize, usize),
) -> u64 {
    let at = ORIGINALS[place].load(Ordering::Acquire);
    let function = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, usize, usize, usize) -> u64>(at)
    };
    depth.set(depth.get() + 1);
    let result = function(arguments.0, arguments.1, arguments.2, arguments.3);
    depth.set(depth.get().saturating_sub(1));
    result
}

/// In place of the ring fill: the buffers made while it runs on this
/// thread are ring members.
extern "system" fn ring_filling(first: usize, second: usize, third: usize, fourth: usize) -> u64 {
    call_counted(RING_FILL, &RING_DEPTH, (first, second, third, fourth))
}

/// In place of the `N`th making of rings whose members the card writes:
/// the ring members bound for the card's writes made while it runs on this
/// thread are taken as the card's.
extern "system" fn card_ring_making<const N: usize>(
    first: usize,
    second: usize,
    third: usize,
    fourth: usize,
) -> u64 {
    call_counted(
        CARD_RING + N,
        &CARD_RING_DEPTH,
        (first, second, third, fourth),
    )
}

/// In place of the making of the ring of buffer objects: the ring members
/// made while it runs on this thread are judged without their
/// copy-destination bit.
extern "system" fn object_ring_making(
    first: usize,
    second: usize,
    third: usize,
    fourth: usize,
) -> u64 {
    call_counted(
        OBJECT_RING,
        &OBJECT_RING_DEPTH,
        (first, second, third, fourth),
    )
}

/// In place of the unlock: the end of the window told to the streamed
/// buffers' allotments (`crate::allotted`), then to read-back objects,
/// taken buffers and buffer objects in turn with the lock as it stands,
/// and to final ranges when it is on none of theirs, then the function,
/// the lock's mode left meanwhile for the Unmap it makes
/// (`ravana_graphics::resource::locks`).
extern "system" fn unlocking(lock: usize) -> u64 {
    let mut mode = None;
    if let Some((table, _)) = TABLE.get() {
        let held = lock_at(&table.layout, lock);
        mode = Some(held.mode);
        crate::allotted::unlocking(held.pointer, held.size, held.mode);
        if !readbacks::unlocking(&held)
            && !taken::unlocking(&held)
            && !uploaded::unlocking(&held)
            && finals::wanted()
        {
            finals::unlocking(held);
        }
    }
    ravana_graphics::resource::locks::unlocking(mode);
    let answer = call1(UNLOCK, lock);
    ravana_graphics::resource::locks::unlocking(None);
    answer
}

/// In place of the release of a buffer's memory: the memory told to
/// read-back objects, taken buffers and buffer objects, and with the
/// buffer's processor kind to final ranges, then the function.
extern "system" fn releasing(parts: usize) -> u64 {
    if let Some((table, _)) = TABLE.get() {
        let layout = &table.layout;
        let memory = pointer(parts + layout.parts_memory_at);
        readbacks::released(memory);
        taken::released(memory);
        uploaded::released(memory);
        if finals::wanted() {
            finals::released(memory, bytes::<1>(parts + layout.parts_kind_at)[0]);
        }
    }
    call1(RELEASE, parts)
}

/// In place of a buffer's release: the buffer told to buffer objects and
/// to final ranges, as its memory may be borrowed and never given back,
/// and its allotment let go (`crate::allotted`), then the function.
extern "system" fn buffer_releasing(buffer: usize) -> u64 {
    crate::allotted::released(buffer);
    if let Some((table, _)) = TABLE.get() {
        let released = buffer_at(&table.layout, buffer);
        uploaded::buffer_released(released);
        if finals::wanted() {
            finals::buffer_released(released);
        }
    }
    call1(BUFFER_RELEASE, buffer)
}

/// Takes over `function` of the image at `base` for `hook`, the function
/// as it was kept at `place` of [`ORIGINALS`]: whether it was placed, a
/// refusal said with `name`.
fn place(
    base: usize,
    (name, function): (&str, ravana_title::hooks::Function),
    hook: usize,
    place: usize,
) -> bool {
    let placed = unsafe {
        ravana_sys::patch::detour::detour(
            base + function.offset,
            function.start,
            function.moved,
            hook,
            &ORIGINALS[place],
        )
    };
    if let Err(error) = &placed {
        tracing::warn!(target: "d3d12", name, offset = format_args!("{:#x}", function.offset), %error, "a function of the write-combined heap's writes could not be taken over");
    }
    placed.is_ok()
}

/// Puts code in the place of the write-combined heap's lock, unlock,
/// creation and releases, in the image at `base` whose executable hashes to
/// `build`, when Ravana knows the build and final ranges, buffer objects,
/// taken buffers or read-back objects are on. Every function's start is
/// checked first, and none is taken over when one differs. The ends go in
/// first, the release of a
/// buffer's memory and the unlock, then, with buffer objects or taken
/// buffers, the ring fill and the making of the ring of buffer objects, and
/// with taken buffers the four makings of rings the card writes, whose
/// refusal only leaves ring members judged as any buffer, then the lock and
/// the creation; one of those that cannot be placed leaves the rest out,
/// said. A buffer's release goes in last whatever came before it, and only
/// once it is in are objects made on memory handed to their making. Called
/// before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !finals::wanted() && !uploaded::wanted() && !taken::wanted() && !readbacks::wanted() {
        tracing::info!(target: "d3d12", "the write-combined heap has no final ranges, buffer objects, taken buffers or read-back objects (RAVANA_FINALS=0; RAVANA_BUFFER_OBJECTS, RAVANA_TAKEN_BUFFERS and RAVANA_READBACKS not 1)");
        return;
    }
    let Some(table) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.write_combined)
    else {
        tracing::info!(target: "d3d12", "the write-combined heap's writes are unknown for this build; it has no final ranges");
        return;
    };
    let _ = TABLE.set((table, base));
    if let Some(offset) = table.verify(base, |at, expected| {
        let mut found = vec![0_u8; expected.len()];
        ravana_sys::safe::read(at, &mut found) && found == expected
    }) {
        tracing::warn!(target: "d3d12", offset = format_args!("{offset:#x}"), "a function of the write-combined heap's writes is not as this build has it; it has no final ranges");
        return;
    }
    let objects = uploaded::wanted();
    let takes = taken::wanted();
    let required = [
        (
            ("release of a buffer's memory", table.release),
            releasing as *const () as usize,
            RELEASE,
        ),
        (
            ("unlock", table.unlock),
            unlocking as *const () as usize,
            UNLOCK,
        ),
    ];
    let rings = [
        (
            ("ring fill", table.ring_fill),
            ring_filling as *const () as usize,
            RING_FILL,
        ),
        (
            ("ring of buffer objects", table.object_rings[0]),
            object_ring_making as *const () as usize,
            OBJECT_RING,
        ),
    ];
    let card_rings: [(usize, usize); 4] = [
        (card_ring_making::<0> as *const () as usize, 0),
        (card_ring_making::<1> as *const () as usize, 1),
        (card_ring_making::<2> as *const () as usize, 2),
        (card_ring_making::<3> as *const () as usize, 3),
    ];
    let then = [
        (("lock", table.lock), locking as *const () as usize, LOCK),
        (
            ("creation of a buffer", table.create),
            creating as *const () as usize,
            CREATE,
        ),
    ];
    let mut whole = true;
    for (named, hook, at) in required {
        whole = whole && place(base, named, hook, at);
    }
    if whole && (objects || takes) {
        for (named, hook, at) in rings {
            let _ = place(base, named, hook, at);
        }
    }
    if whole && takes {
        for (hook, number) in card_rings {
            let named = ("ring the card writes", table.card_rings[number]);
            let _ = place(base, named, hook, CARD_RING + number);
        }
    }
    for (named, hook, at) in then {
        whole = whole && place(base, named, hook, at);
    }
    if place(
        base,
        ("buffer release", table.buffer_release),
        buffer_releasing as *const () as usize,
        BUFFER_RELEASE,
    ) && objects
    {
        uploaded::hear_borrowed_releases();
    }
    if !whole {
        tracing::warn!(target: "d3d12", "the write-combined heap's writes are heard only in part; the functions after the one refused are left as they are");
        return;
    }
    tracing::info!(target: "d3d12", objects, takes, "the write-combined heap's locks, unlocks, creations and releases are heard: its buffers are final from the end of a write to the next, its buffer objects go up whole at their events (RAVANA_BUFFER_OBJECTS), and the buffers the card writes are the card's (RAVANA_TAKEN_BUFFERS)");
}

#[cfg(test)]
mod tests {
    use super::{asked_of, buffer_at, lock_at};

    /// A lock and its buffer are read where the build's layout places what
    /// they hold, the stride's low 12 bits alone.
    #[test]
    fn locks_and_buffers_are_read_by_the_layout() {
        let layout = ravana_title::hooks::hooks(ravana_title::identity::KNOWN_BUILDS[0].blake3)
            .map(|hooks| hooks.write_combined.layout)
            .unwrap();
        let mut buffer = [0_u8; 0x20];
        buffer[8..12].copy_from_slice(&100_u32.to_le_bytes());
        buffer[0xC..0xE].copy_from_slice(&0xF010_u16.to_le_bytes());
        buffer[0x10..0x12].copy_from_slice(&5_u16.to_le_bytes());
        buffer[0x18..0x20].copy_from_slice(&0x7_0000_u64.to_le_bytes());
        let at = buffer.as_ptr().expose_provenance();
        let read = buffer_at(&layout, at);
        assert_eq!((read.flags, read.memory, read.length), (5, 0x7_0000, 1600));
        let mut lock = [0_u8; 0x40];
        lock[..8].copy_from_slice(&0x7_0100_u64.to_le_bytes());
        lock[0x18..0x1C].copy_from_slice(&0x200_u32.to_le_bytes());
        lock[0x30..0x38].copy_from_slice(&(at as u64).to_le_bytes());
        lock[0x3C] = 2;
        let held = lock_at(&layout, lock.as_ptr().expose_provenance());
        assert_eq!((held.pointer, held.size, held.mode), (0x7_0100, 0x200, 2));
        assert_eq!(held.buffer, Some(read));
    }

    /// What a creation is asked is read where the build's layout places it:
    /// its bind and memory flags, whether it allocates (given nothing, or
    /// no memory to use) and whether it has initial data, its ring
    /// membership, of the ring of buffer objects and of rings the card
    /// writes as the thread's depths say.
    #[test]
    fn a_creation_is_read_by_the_layout() {
        let layout = ravana_title::hooks::hooks(ravana_title::identity::KNOWN_BUILDS[0].blake3)
            .map(|hooks| hooks.write_combined.layout)
            .unwrap();
        let mut buffer = [0_u8; 0x20];
        buffer[0xE..0x10].copy_from_slice(&0x108_u16.to_le_bytes());
        buffer[0x10..0x12].copy_from_slice(&0x11_u16.to_le_bytes());
        let at = buffer.as_ptr().expose_provenance();
        let alone = asked_of(&layout, (at, 0), (false, true, true));
        assert_eq!((alone.bind, alone.flags), (0x108, 0x11));
        assert!(alone.allocates && !alone.initial_data && !alone.ring && !alone.object_ring);
        assert!(!alone.taken_ring);
        let mut init = [0_u8; 0x18];
        let given = init.as_ptr().expose_provenance();
        let filled = asked_of(&layout, (at, given), (true, false, true));
        assert!(filled.allocates && filled.taken_ring && !filled.object_ring);
        init[..8].copy_from_slice(&0x5_0000_u64.to_le_bytes());
        init[0x10..0x18].copy_from_slice(&0x6_0000_u64.to_le_bytes());
        let borrowed = asked_of(
            &layout,
            (at, init.as_ptr().expose_provenance()),
            (true, true, false),
        );
        assert!(!borrowed.allocates && borrowed.initial_data);
        assert!(borrowed.ring && borrowed.object_ring && !borrowed.taken_ring);
    }
}
