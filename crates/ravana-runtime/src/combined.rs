//! The game's writes into its write-combined heap, heard for final ranges
//! of title memory, `ravana_graphics::memory::finals`: code put in the place
//! of the buffer lock, its unlock, a buffer's creation, the release of a
//! buffer's memory and a buffer's release reads the game's lock and buffer
//! and tells each module that follows them, in a fixed order, then runs the
//! function as it was. Streamed buffers' pieces would come first in that
//! order, then final ranges. Every read goes through the guarded copy.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_graphics::memory::finals::{self, Buffer, Lock};
use ravana_title::hooks::{BufferLayout, WriteCombinedWrites};

/// The build's table and the image's base, set before any function is
/// taken over.
static TABLE: OnceLock<(WriteCombinedWrites, usize)> = OnceLock::new();

/// The functions as they were: the lock, the creation, the unlock, the
/// release of a buffer's memory and a buffer's release.
static ORIGINALS: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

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
fn buffer_at(layout: &BufferLayout, buffer: usize) -> Buffer {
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
/// memory, the lock as it stands told to final ranges.
extern "system" fn locking(lock: usize) -> u64 {
    let result = call1(LOCK, lock);
    if result & 0xFF != 0
        && let Some((table, _)) = TABLE.get()
    {
        finals::locked(lock_at(&table.layout, lock));
    }
    result
}

/// In place of a buffer's creation: the function, then, when it gave the
/// buffer its memory, the buffer told to final ranges.
extern "system" fn creating(buffer: usize, initial: usize) -> u64 {
    let at = ORIGINALS[CREATE].load(Ordering::Acquire);
    let function =
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize) -> u64>(at) };
    let result = function(buffer, initial);
    if result & 0xFF != 0
        && let Some((table, _)) = TABLE.get()
    {
        finals::created(buffer_at(&table.layout, buffer));
    }
    result
}

/// In place of the unlock: the end of the write window told to final
/// ranges with the lock as it stands, then the function.
extern "system" fn unlocking(lock: usize) -> u64 {
    if let Some((table, _)) = TABLE.get() {
        finals::unlocking(lock_at(&table.layout, lock));
    }
    call1(UNLOCK, lock)
}

/// In place of the release of a buffer's memory: the memory and the
/// buffer's processor kind told to final ranges, then the function.
extern "system" fn releasing(parts: usize) -> u64 {
    if let Some((table, _)) = TABLE.get() {
        let layout = &table.layout;
        finals::released(
            pointer(parts + layout.parts_memory_at),
            bytes::<1>(parts + layout.parts_kind_at)[0],
        );
    }
    call1(RELEASE, parts)
}

/// In place of a buffer's release: the buffer told to final ranges, as its
/// memory may be borrowed and never given back, then the function.
extern "system" fn buffer_releasing(buffer: usize) -> u64 {
    if let Some((table, _)) = TABLE.get() {
        finals::buffer_released(buffer_at(&table.layout, buffer));
    }
    call1(BUFFER_RELEASE, buffer)
}

/// Puts code in the place of the write-combined heap's lock, unlock,
/// creation and releases, in the image at `base` whose executable hashes to
/// `build`, when Ravana knows the build and `RAVANA_FINALS` is not 0. Every
/// function's start is checked first, and none is taken over when one
/// differs; one that still cannot be placed leaves the rest out, said,
/// those placed before it only telling what final ranges would follow.
/// Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !finals::wanted() {
        tracing::info!(target: "d3d12", "the write-combined heap has no final ranges (RAVANA_FINALS=0)");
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
    let hooks: [(&str, ravana_title::hooks::Function, usize, usize); 5] = [
        ("lock", table.lock, locking as *const () as usize, LOCK),
        (
            "creation of a buffer",
            table.create,
            creating as *const () as usize,
            CREATE,
        ),
        (
            "unlock",
            table.unlock,
            unlocking as *const () as usize,
            UNLOCK,
        ),
        (
            "release of a buffer's memory",
            table.release,
            releasing as *const () as usize,
            RELEASE,
        ),
        (
            "buffer release",
            table.buffer_release,
            buffer_releasing as *const () as usize,
            BUFFER_RELEASE,
        ),
    ];
    for (name, function, hook, place) in hooks {
        let placed = unsafe {
            ravana_sys::patch::detour::detour(
                base + function.offset,
                function.start,
                function.moved,
                hook,
                &ORIGINALS[place],
            )
        };
        if let Err(error) = placed {
            tracing::warn!(target: "d3d12", name, offset = format_args!("{:#x}", function.offset), %error, "a function of the write-combined heap's writes could not be taken over; the rest are left as they are");
            return;
        }
    }
    tracing::info!(target: "d3d12", "the write-combined heap's locks, unlocks, creations and releases are heard: its buffers are final from the end of a write to the next");
}

#[cfg(test)]
mod tests {
    use super::{buffer_at, lock_at};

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
}
