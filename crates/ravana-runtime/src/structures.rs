//! The game's memory for its ray-tracing structures, heard for the host
//! structures (`ravana_graphics::structures`): code put in the place of
//! the function every block comes from tells the book of structures the
//! block, and code put in the place of the one every structure's memory
//! goes back through tells it the structure ended, each then running the
//! function as it was. Neither changes what the game gets. Only with host
//! structures asked for.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_graphics::structures;
use ravana_title::hooks::StructureMemory;

/// The functions as they were: the block's, then the giving back's.
static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Where [`ORIGINALS`] keeps the block's function.
const BLOCK: usize = 0;

/// Where it keeps the giving back's.
const GIVEN_BACK: usize = 1;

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

/// In place of the giving back: the structures in `memory` ended, then
/// the memory given back as the game asked.
extern "system" fn given_back(memory: u64) -> u64 {
    structures::given_back(memory);
    call(GIVEN_BACK, memory)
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

/// Puts code in the place of the game's two structure memory functions,
/// in the image at `base` whose executable hashes to `build`, when host
/// structures are asked for and Ravana knows the build. Both starts are
/// checked first, and neither is taken over when one differs; one that
/// still cannot be placed leaves the other calling the game's function as
/// it was and nothing more, said. Called before the game runs.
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
