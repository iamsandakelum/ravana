//! What holds the process's private memory, told every ten seconds by a
//! thread of its own: the process's private commit and working set, the
//! PC memory in use, the commit less the card's memory in use, and the
//! card's charge apart, as Windows keeps a backing store of each of the
//! process's allocations on the card in its commit, untouched while the
//! allocation lies on the card (`ravana_graphics::video`); a walk
//! over its address space, the committed memory of the title's
//! reservations, private and of sections, and outside them, private, of
//! sections and of images; Ravana's own heap, the bytes of its blocks
//! alive; its D3D12 memory in the PC's memory the card reads; the streamed
//! arena; the pooled lists, whose allocators keep their largest list's
//! memory; the shader containers and translations the shader table holds
//! in Ravana's heap, with their bytes, and the containers let go once the
//! book held them on disk and read back since; and the largest private
//! allocations outside the title's reservations by their start, each with
//! the name Ravana gave it where it gave one: its streamed arena, its
//! heap's arenas, found by allocations made to look, and its kept heaps in
//! the PC's memory. What none of these names lies there is the driver's
//! and the libraries' own. The title's own committed memory, what a
//! console counts as its use, is handed to its budget's answer.

use std::time::Duration;

/// The time between lines.
const EVERY: Duration = Duration::from_secs(10);

/// The private allocations outside the title's reservations the line
/// names, the largest.
const LARGEST: usize = 8;

/// The sizes of the blocks the line's look takes from Ravana's heap and
/// gives back at once, so the allocations holding them are named as the
/// heap's: small, middling and large blocks come from different parts of
/// it.
const PROBES: [usize; 3] = [64, 64 << 10, 4 << 20];

/// What the walk found committed, in bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Walked {
    /// Private pages in the title's reservations.
    title_private: u64,
    /// Section pages in the title's reservations.
    title_mapped: u64,
    /// Private pages outside them.
    other_private: u64,
    /// Section pages outside them.
    other_mapped: u64,
    /// Image pages.
    image: u64,
    /// The largest private allocations outside the title's reservations:
    /// each start and its bytes, the most first.
    largest: Vec<(usize, u64)>,
}

/// Walks the process's address space: its committed memory by where it
/// lies and what it is.
fn walk() -> Walked {
    let mut found = Walked::default();
    let mut outside: std::collections::HashMap<usize, u64> = std::collections::HashMap::new();
    ravana_sys::vm::walk(|region| {
        if !region.committed() {
            return;
        }
        let bytes = u64::try_from(region.size).unwrap_or(0);
        let title = ravana_watch::reservations::holding(region.base, region.size).is_some();
        match (region.private(), region.mapped(), title) {
            (true, _, true) => found.title_private += bytes,
            (true, _, false) => {
                found.other_private += bytes;
                *outside.entry(region.allocation_base).or_default() += bytes;
            }
            (_, true, true) => found.title_mapped += bytes,
            (_, true, false) => found.other_mapped += bytes,
            _ => found.image += bytes,
        }
    });
    let mut largest: Vec<(usize, u64)> = outside.into_iter().collect();
    largest.sort_unstable_by_key(|&(base, bytes)| (std::cmp::Reverse(bytes), base));
    largest.truncate(LARGEST);
    found.largest = largest;
    found
}

/// The largest allocations as the line tells them: each start and its
/// mebibytes, then the name Ravana gave it, where it gave one.
fn told(largest: &[(usize, u64)]) -> String {
    largest
        .iter()
        .map(|&(base, bytes)| match ravana_sys::named::name_of(base) {
            Some(name) => format!("{base:#x}:{}={name}", bytes >> 20),
            None => format!("{base:#x}:{}", bytes >> 20),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Takes a block of each of [`PROBES`] from Ravana's heap and names the
/// allocation holding it as the heap's.
fn name_heap() {
    for size in PROBES {
        let block = vec![0_u8; size];
        ravana_sys::named::name_holder(block.as_ptr().addr(), "ravana_heap");
    }
}

/// One look: the walk, the counts beside it, the title's own memory handed
/// to its budget's answer, Ravana's heap and the arena handed to the
/// panels, and the line.
fn look_and_tell() {
    name_heap();
    let process = ravana_sys::memory::process();
    let walked = walk();
    ravana_platform::xmem::budget::set_title_own(
        walked.title_private.saturating_add(walked.title_mapped),
    );
    let heap = crate::allocator::alive();
    let pc = ravana_graphics::memory::spill::pc_own();
    let arena = ravana_platform::xmem::pager::committed();
    ravana_graphics::output::overlay::ram_told(heap, arena);
    let (pooled, trimmed) = ravana_graphics::list::host::pooled();
    let shaders = ravana_graphics::pipeline::kept();
    let (let_go, read_back) = ravana_graphics::pipeline::book::containers_counts();
    let rest = walked.other_private.saturating_sub(heap);
    let card = ravana_graphics::video::card_charge();
    let in_use = ravana_graphics::video::pc_in_use(process.private, card);
    let mib = |bytes: u64| bytes >> 20;
    tracing::info!(target: "host", private_mib = mib(process.private), pc_in_use_mib = mib(in_use), card_charge_mib = mib(card), working_set_mib = mib(process.working_set), title_private_mib = mib(walked.title_private), title_mapped_mib = mib(walked.title_mapped), other_private_mib = mib(walked.other_private), other_mapped_mib = mib(walked.other_mapped), image_mib = mib(walked.image), ravana_heap_mib = mib(heap), ravana_pc_d3d12_mib = mib(pc), arena_mib = mib(arena), lists_pooled = pooled, lists_trimmed = trimmed, shader_containers = shaders.containers, shader_containers_mib = mib(shaders.container_bytes), translations = shaders.translations, translations_mib = mib(shaders.translation_bytes), containers_let_go = let_go, containers_read_back = read_back, other_private_less_heap_mib = mib(rest), largest = %told(&walked.largest), "the process's private memory: who holds it");
}

/// Starts the thread that tells the line every ten seconds.
pub(crate) fn schedule() {
    let started = std::thread::Builder::new()
        .name(String::from("ravana private memory"))
        .spawn(|| {
            loop {
                std::thread::sleep(EVERY);
                look_and_tell();
            }
        })
        .is_ok();
    if !started {
        tracing::warn!(target: "host", "no thread tells what holds the process's private memory");
    }
}

#[cfg(test)]
mod tests {
    use super::{told, walk};

    /// Committed memory in a reservation of the title's counts as the
    /// title's private memory, outside every reservation as the process's
    /// other; given back, it counts no more.
    #[test]
    fn the_walk_tells_the_titles_memory_apart() {
        let size = 32 << 20;
        let placement = ravana_sys::vm::Placement {
            lowest: 0x1F_8000_0000,
            highest: (1 << 40) - 1,
            alignment: 64 << 10,
            top_down: false,
        };
        let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
            return;
        };
        assert!(ravana_sys::safe::write(memory, &vec![1; size]));
        let before = walk();
        ravana_watch::notices::reserved(memory, size, (0x283, 0x2404));
        let after = walk();
        let grown = after.title_private.saturating_sub(before.title_private);
        assert!(grown >= 32 << 20, "{before:?} then {after:?}");
        ravana_watch::notices::freed(memory, size);
        let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    }

    /// The largest allocations are told by their start and mebibytes.
    #[test]
    fn allocations_are_told_by_start() {
        assert_eq!(
            told(&[(0x1000_0000, 96 << 20), (0x2000, 1 << 20)]),
            "0x10000000:96 0x2000:1"
        );
    }
}
