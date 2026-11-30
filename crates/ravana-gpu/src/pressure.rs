//! The memory figures that say which budget ran out: the PC's free memory
//! and commit, this process's, and the card's use against what Windows
//! grants it, logged with every heartbeat, where memory was refused and
//! when the device is lost; and with every heartbeat, what holds it: the
//! game's own memory, PC textures, the blocks they are placed in, upload
//! memory and command lists, and the process heap when `memory` is logged
//! in detail.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::E_OUTOFMEMORY;

/// The figures now, as log fields.
pub(crate) fn figures() -> String {
    let mut fields = Vec::new();
    if let Ok(status) = ravana_sys::memory::status() {
        fields.push(format!("free_ram_mib={}", status.available_physical >> 20));
        fields.push(format!(
            "free_commit_mib={} of {}",
            status.commit_available >> 20,
            status.commit_limit >> 20
        ));
    }
    let process = ravana_sys::memory::process();
    fields.push(format!(
        "private_mib={} working_set_mib={}",
        process.private >> 20,
        process.working_set >> 20
    ));
    if let Some([(local, local_budget), (shared, shared_budget)]) =
        crate::host::host().and_then(crate::host::Host::video_memory)
    {
        fields.push(format!(
            "card_mib={} of {} shared_mib={} of {}",
            local >> 20,
            local_budget >> 20,
            shared >> 20,
            shared_budget >> 20
        ));
    }
    fields.join("  ")
}

/// Where the figures of memory held on the game's side come from: what
/// the game committed, its physical pages, its general allocator's blocks
/// and the storage workers' buffers, in bytes.
static GAME_MEMORY: OnceLock<fn() -> [usize; 4]> = OnceLock::new();

/// Takes `figures` as where the figures of memory held on the game's side
/// come from.
pub(crate) fn use_game_memory(figures: fn() -> [usize; 4]) {
    let _ = GAME_MEMORY.set(figures);
}

/// The memory held on the game's side now, in bytes: what the game
/// committed, its physical pages, its general allocator's blocks and the
/// storage workers' buffers.
pub(crate) fn game_memory() -> [u64; 4] {
    GAME_MEMORY
        .get()
        .map_or([0; 4], |figures| figures())
        .map(|bytes| bytes as u64)
}

/// What holds memory now, as log fields.
pub(crate) fn held() -> String {
    let mib = |bytes: u64| bytes >> 20;
    let [committed, physical, heap, storage] = game_memory();
    let [textures, texture_bytes, placed, placed_bytes] = crate::texture::live();
    let blocks = crate::vram::held();
    let (pages, large) = crate::ring::made();
    let (allocators, lists) = crate::pool::made();
    let process_heap = heap_field(process_heap());
    format!(
        "game_mib=committed {} pages {} heap {}  storage_scratch_mib={}{process_heap}  textures=committed {textures} ({} MiB) placed {placed} ({} MiB)  blocks={} ({} spare) {} MiB used  upload_mib={}  uploads_queued={}  own_mib={}  lists={lists} allocators={allocators}",
        mib(committed),
        mib(physical),
        mib(heap),
        mib(storage),
        mib(texture_bytes),
        mib(placed_bytes),
        blocks.blocks,
        blocks.spare,
        mib(blocks.used),
        mib(pages * crate::ring::PAGE + large),
        crate::upload::pending(),
        mib(crate::own::made()),
    )
}

/// The bytes the process heap has handed out and committed, only when
/// `memory` is logged in detail: Windows walks the whole heap for them under
/// its lock, 50 to 70 ms for the game's 600 MiB, and any thread that
/// allocates or frees a large block meanwhile waits for the walk.
pub(crate) fn process_heap() -> Option<(u64, u64)> {
    tracing::enabled!(target: "memory", tracing::Level::DEBUG)
        .then(ravana_sys::memory::process_heap)
        .flatten()
}

/// The process heap's `figures` as a log field; empty without them.
fn heap_field(figures: Option<(u64, u64)>) -> String {
    figures.map_or_else(String::new, |(used, committed)| {
        format!("  process_heap_mib={} of {}", used >> 20, committed >> 20)
    })
}

/// Logs this process's committed memory by kind and the private
/// allocations holding the most, on a thread of its own, when `memory`
/// is logged in detail; a walk still running is not started again.
pub(crate) fn census() {
    static WALKING: AtomicBool = AtomicBool::new(false);
    if !tracing::enabled!(target: "memory", tracing::Level::DEBUG)
        || WALKING.swap(true, Ordering::AcqRel)
    {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana memory census"))
        .spawn(|| {
            let started = std::time::Instant::now();
            let found = ravana_sys::vm::committed(8);
            let largest: Vec<String> = found
                .largest
                .iter()
                .map(|&(base, bytes)| format!("{base:#x} {} MiB", bytes >> 20))
                .collect();
            tracing::debug!(
                target: "memory",
                private_mib = found.private >> 20,
                mapped_mib = found.mapped >> 20,
                image_mib = found.image >> 20,
                regions = found.regions,
                ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                largest = largest.join(", "),
                "committed memory by kind"
            );
            WALKING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        WALKING.store(false, Ordering::Release);
    }
}

/// Whether `error` is the PC running out of memory.
pub(crate) fn out_of_memory(error: &windows::core::Error) -> bool {
    error.code() == E_OUTOFMEMORY
}

#[cfg(test)]
mod tests {
    use tracing::span::{Attributes, Id, Record};
    use tracing::subscriber::Interest;
    use tracing::{Event, Metadata, Subscriber};

    use super::{heap_field, held, process_heap};

    /// Takes every event on the thread it is set for, as logging `memory`
    /// in detail would.
    #[derive(Debug)]
    struct Detail;

    impl Subscriber for Detail {
        /// Asks on each thread, so other tests' threads stay without it.
        fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
            Interest::sometimes()
        }

        /// Takes everything.
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }

        /// Gives every span the same id.
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        /// Keeps nothing.
        fn record(&self, _: &Id, _: &Record<'_>) {}

        /// Keeps nothing.
        fn record_follows_from(&self, _: &Id, _: &Id) {}

        /// Keeps nothing.
        fn event(&self, _: &Event<'_>) {}

        /// Keeps nothing.
        fn enter(&self, _: &Id) {}

        /// Keeps nothing.
        fn exit(&self, _: &Id) {}
    }

    /// The process heap is read only when memory is logged in detail, and
    /// its field reads as before when it is.
    #[test]
    fn the_process_heap_is_read_only_in_detail() {
        assert_eq!(process_heap(), None);
        assert!(!held().contains("process_heap"), "{}", held());
        assert_eq!(
            heap_field(Some((587 << 20, 654 << 20))),
            "  process_heap_mib=587 of 654"
        );
        assert_eq!(heap_field(None), "");
    }

    /// With memory logged in detail, the memory line names the process
    /// heap again.
    #[test]
    fn the_process_heap_is_read_in_detail() {
        tracing::subscriber::with_default(Detail, || {
            assert!(process_heap().is_some_and(|(used, committed)| used <= committed));
            assert!(held().contains("  process_heap_mib="), "{}", held());
        });
    }
}
