//! The game's memory for its ray-tracing structures, heard for the host
//! structures (`ravana_graphics::structures`): code put in the place of
//! the function every block comes from tells the book of structures the
//! block, and code put in the place of the one every structure's memory
//! goes back through tells it the structure ended, each then running the
//! function as it was. Before memory goes back, the game's arena of bottom
//! levels is asked whether it is a range the arena handed out, the arena's
//! own question there, so the first range, which lies at the arena's block
//! address, is never taken for the block, nor the block for its first
//! range, unless `RAVANA_RT_ARENA_TOLD=0`; and the arena tells the host
//! structures the range it handed out where the game builds or copies a
//! structure (`ravana_graphics::structures::tell_spans`). Neither changes
//! what the game gets. Only with host structures asked for.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_graphics::structures::{self, Told};
use ravana_title::hooks::{ARENA_HANDED_OUT, ARENA_OWNS, StructureMemory};

#[cfg(test)]
mod tests;

/// Whether memory given back is told apart by the game's arena of bottom
/// levels: `RAVANA_RT_ARENA_TOLD`, on unless 0.
static ARENA_TOLD: Flag = Flag::new("RAVANA_RT_ARENA_TOLD", Rule::OnUnlessZero);

/// The functions as they were: the block's, then the giving back's.
static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Where [`ORIGINALS`] keeps the block's function.
const BLOCK: usize = 0;

/// Where it keeps the giving back's.
const GIVEN_BACK: usize = 1;

/// The address of the game's pointer to its arena object, once its load in
/// the give-back function was found as the build has it; 0 for none.
static ARENA: AtomicUsize = AtomicUsize::new(0);

/// Calls the function as it was at `place` of [`ORIGINALS`] with `first`.
fn call(place: usize, first: u64) -> u64 {
    let at = ORIGINALS[place].load(Ordering::Acquire);
    let function = unsafe { std::mem::transmute::<usize, extern "system" fn(u64) -> u64>(at) };
    function(first)
}

/// In place of the block's function: the game's block of `size` bytes,
/// told to the book of structures.
extern "system" fn block(size: u64) -> u64 {
    let memory = call(BLOCK, size);
    structures::block_made(memory, size);
    memory
}

/// In place of the giving back: the structures in `memory` ended, with
/// what the game's arena says of it, then the memory given back as the
/// game asked.
extern "system" fn given_back(memory: u64) -> u64 {
    let told = if ARENA_TOLD.on() {
        told(ARENA.load(Ordering::Acquire), memory)
    } else {
        Told::Unknown
    };
    structures::given_back_told(memory, told);
    call(GIVEN_BACK, memory)
}

/// The eight bytes of the game's at `at`; none where they cannot be read.
fn read_u64(at: usize) -> Option<usize> {
    let mut bytes = [0_u8; 8];
    (at != 0 && ravana_sys::safe::read(at, &mut bytes))
        .then(|| usize::try_from(u64::from_le_bytes(bytes)).ok())
        .flatten()
}

/// What the arena object the pointer at `pointer` names says of `memory`,
/// asked as the give-back function asks it ([`asked`]): none of its ranges
/// where no arena stands or its block does not hold the address, a range
/// where it handed one out there, else none of its ranges, its own block
/// given back with nothing handed out at its address; nothing with
/// `pointer` 0 or its table not read.
fn told(pointer: usize, memory: u64) -> Told {
    if pointer == 0 {
        return Told::Unknown;
    }
    let Some(object) = read_u64(pointer) else {
        return Told::Unknown;
    };
    if object == 0 {
        return Told::Elsewhere;
    }
    match asked(object, memory) {
        None => Told::Unknown,
        Some(0) => Told::Elsewhere,
        Some(_) => Told::Range,
    }
}

/// The bytes of the range the game's arena handed out at `memory`, as it
/// tells them at the game's call building or copying a structure there;
/// none where it handed out none there, no arena stands or it is not known.
fn handed_out_at(memory: u64) -> Option<u64> {
    let object = read_u64(ARENA.load(Ordering::Acquire)).filter(|&object| object != 0)?;
    asked(object, memory).filter(|&bytes| bytes > 0)
}

/// What the arena object at `object` says of `memory` through its table's
/// two entries: the bytes of the range it handed out there, 0 where its
/// block does not hold the address or it handed out none there; none where
/// the table or its entries do not read. The second question takes a lock
/// of the game's that its owner may take again, as the caller may hold it.
fn asked(object: usize, memory: u64) -> Option<u64> {
    let (owns, handed_out) = read_u64(object)
        .and_then(|table| {
            Some((
                read_u64(table.checked_add(ARENA_OWNS)?)?,
                read_u64(table.checked_add(ARENA_HANDED_OUT)?)?,
            ))
        })
        .filter(|&(owns, handed)| owns != 0 && handed != 0)?;
    let owns = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u64) -> u8>(owns) };
    if owns(object, memory) == 0 {
        return Some(0);
    }
    let handed_out =
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u64) -> u64>(handed_out) };
    Some(handed_out(object, memory))
}

/// The code put in each function's place, with the place of
/// [`ORIGINALS`] that keeps it as it was.
fn hooks_of(
    table: &StructureMemory,
) -> [(&'static str, ravana_title::hooks::Function, usize, usize); 2] {
    let [(block_name, block_function), (given_name, given_function)] = table.functions();
    [
        (
            block_name,
            block_function,
            block as *const () as usize,
            BLOCK,
        ),
        (
            given_name,
            given_function,
            given_back as *const () as usize,
            GIVEN_BACK,
        ),
    ]
}

/// Notes where the game keeps its arena of bottom levels in the image at
/// `base`, as `table` says, once the give-back function's load of it reads
/// as the build has it, and has it tell the host structures the ranges it
/// handed out; said either way.
fn arena_at(base: usize, table: &StructureMemory) {
    if table.arena.verify(base, ravana_sys::patch::holds) {
        ARENA.store(base + table.arena.pointer, Ordering::Release);
        structures::tell_spans(handed_out_at);
        tracing::info!(target: "d3d12", "memory given back is told apart by the game's arena of bottom levels, and the structures built in it span the ranges it handed out (RAVANA_RT_ARENA_TOLD, RAVANA_RT_ARENA_SPANS)");
    } else {
        tracing::warn!(target: "d3d12", offset = format_args!("{:#x}", table.arena.load.0), "the give-back function does not load the arena of bottom levels as this build has it; a block's first range is told from the block by what stands in it");
    }
}

/// Puts code in the place of the game's two structure memory functions,
/// in the image at `base` whose executable hashes to `build`, when host
/// structures are asked for and Ravana knows the build: both starts are
/// checked first, and neither is taken over when one differs; one that
/// still cannot be placed leaves the other calling the game's function as
/// it was and nothing more, said. The arena of bottom levels is noted
/// first ([`arena_at`]). Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !structures::wanted() {
        return;
    }
    let Some(table) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.structure_memory)
    else {
        tracing::info!(target: "d3d12", "the structure memory functions are unknown for this build; host structures end only when the game's memory is used again");
        return;
    };
    if let Some(offset) = table.verify(base, |at, bytes| {
        let mut found = vec![0_u8; bytes.len()];
        ravana_sys::safe::read(at, &mut found) && found == bytes
    }) {
        tracing::warn!(target: "d3d12", offset = format_args!("{offset:#x}"), "a structure memory function is not as this build has it; host structures end only when the game's memory is used again");
        return;
    }
    arena_at(base, &table);
    for (name, function, hook, place) in hooks_of(&table) {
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
            tracing::warn!(target: "d3d12", name, offset = format_args!("{:#x}", function.offset), %error, "a structure memory function could not be taken over; host structures end only when the game's memory is used again");
            return;
        }
    }
    tracing::info!(target: "d3d12", "the game's structure memory is heard: its blocks and every structure given back");
}
