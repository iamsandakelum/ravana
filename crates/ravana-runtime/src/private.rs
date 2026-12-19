//! What holds the process's private memory, told every ten seconds by a
//! thread of its own: the process's private commit and working set, the
//! PC memory in use, the commit less the card's memory in use, and the
//! card's charge apart, as Windows keeps a backing store of each of the
//! process's allocations on the card in its commit, untouched while the
//! allocation lies on the card (`ravana_graphics::video`); a walk
//! over its address space, the committed memory of the title's
//! reservations, private and of sections, and outside them, private, of
//! sections and of images; Ravana's own heap, the bytes of its blocks
//! alive, those mimalloc holds committed, and those of the allocations
//! named as the heap's; its D3D12 memory in the PC's memory the card
//! reads; the streamed arena; the pooled lists, whose allocators keep
//! their largest list's memory; the shader containers and translations
//! the shader table holds in Ravana's heap, with their bytes, and the
//! containers let go once the book held them on disk and read back since;
//! and the largest private allocations outside the title's reservations by
//! their start, each with the name Ravana gave it where it gave one: its
//! streamed arena, its heap's arenas, found by allocations made to look,
//! and its kept heaps in the PC's memory. What none of these names lies
//! there is the driver's and the libraries' own. The largest mapped
//! allocations outside the title's reservations are told the same way,
//! each with the file it maps, where a file backs it; under the
//! compatibility layer a name it does not give is told as not known, as a
//! file may stand behind it. Unless `RAVANA_RESIDENT_LOOK=0`, the line
//! tells what of each holder's committed memory lies in the working set,
//! from a look at one page in 64 of it, 65,536 pages at most a holder, a
//! page at a time, never the whole working set; as not known where the
//! query cannot be made, under the layer where it leaves it
//! unimplemented, or finds no page in the working set at all. The title's
//! own committed memory, what a console counts as its use, is handed to
//! its budget's answer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

/// The time between lines.
const EVERY: Duration = Duration::from_secs(10);

/// The private allocations outside the title's reservations the line
/// names, the largest.
const LARGEST: usize = 8;

/// The mapped allocations outside the title's reservations the line
/// names, the largest.
const MAPPED: usize = 4;

/// The sizes of the blocks the line's look takes from Ravana's heap and
/// gives back at once, so the allocations holding them are named as the
/// heap's: small, middling and large blocks come from different parts of
/// it.
const PROBES: [usize; 3] = [64, 64 << 10, 4 << 20];

/// The name given to the allocations of Ravana's heap.
const HEAP: &str = "ravana_heap";

/// The names given to Ravana's kept heaps in the PC's memory.
const PC_HEAPS: [&str; 4] = [
    "upload_heap",
    "read_back_heap",
    "write_back_heap",
    "window_heap",
];

/// The name given to the streamed arena.
const ARENA: &str = "streamed_arena";

/// Whether the line tells what of each holder's committed memory lies in
/// the working set: `RAVANA_RESIDENT_LOOK`, on unless 0.
static RESIDENT_LOOK: Flag = Flag::new("RAVANA_RESIDENT_LOOK", Rule::OnUnlessZero);

/// Whether the PC was short of memory at the last look.
static WAS_SHORT: AtomicBool = AtomicBool::new(false);

/// One page in this many of each holder's committed memory is looked at.
const LOOK_EVERY: usize = 64;

/// The most pages looked at for one holder.
const LOOKS_MOST: usize = 64 << 10;

/// The bytes of a page.
const PAGE: usize = 4096;

/// A committed region and what holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    /// The holder's word: the name Ravana gave its allocation, or what it
    /// is.
    holder: &'static str,
    /// Its first byte.
    base: usize,
    /// Its bytes.
    size: usize,
    /// The start of its allocation.
    allocation: usize,
}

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
    /// The pages of the allocations named as Ravana's heap's.
    heap: u64,
    /// The largest mapped allocations outside the title's reservations:
    /// each start and its bytes, the most first.
    mapped: Vec<(usize, u64)>,
    /// Every committed region with its holder, when asked for.
    held: Vec<Held>,
}

/// What of the committed memory lies in the working set, in bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Resident {
    /// Each holder's, by its word, the most first.
    holders: Vec<(&'static str, u64)>,
    /// Each of the walk's largest mapped allocations', in their order.
    mapped: Vec<u64>,
    /// The pages looked at.
    looked: usize,
}

/// Walks the process's address space: its committed memory by where it
/// lies and what it is, the allocations named in `names` told by their
/// name, and every committed region with its holder when `keep`.
fn walk(names: &HashMap<usize, &'static str>, keep: bool) -> Walked {
    let mut found = Walked::default();
    let mut outside: HashMap<usize, u64> = HashMap::new();
    let mut views: HashMap<usize, u64> = HashMap::new();
    ravana_sys::vm::walk(|region| {
        if !region.committed() {
            return;
        }
        let bytes = u64::try_from(region.size).unwrap_or(0);
        let title = ravana_watch::reservations::holding(region.base, region.size).is_some();
        let given = names.get(&region.allocation_base).copied();
        let holder = match (region.private(), region.mapped(), title) {
            (true, _, true) => {
                found.title_private += bytes;
                "title_private"
            }
            (true, _, false) => {
                found.other_private += bytes;
                *outside.entry(region.allocation_base).or_default() += bytes;
                if given == Some(HEAP) {
                    found.heap += bytes;
                }
                given.unwrap_or("private")
            }
            (_, true, true) => {
                found.title_mapped += bytes;
                "title_mapped"
            }
            (_, true, false) => {
                found.other_mapped += bytes;
                *views.entry(region.allocation_base).or_default() += bytes;
                given.unwrap_or("mapped")
            }
            _ => {
                found.image += bytes;
                "image"
            }
        };
        if keep {
            found.held.push(Held {
                holder,
                base: region.base,
                size: region.size,
                allocation: region.allocation_base,
            });
        }
    });
    found.largest = most(outside, LARGEST);
    found.mapped = most(views, MAPPED);
    found
}

/// The `count` allocations of `bytes` holding the most, each start and
/// its bytes, the most first.
fn most(bytes: HashMap<usize, u64>, count: usize) -> Vec<(usize, u64)> {
    let mut most: Vec<(usize, u64)> = bytes.into_iter().collect();
    most.sort_unstable_by_key(|&(base, bytes)| (std::cmp::Reverse(bytes), base));
    most.truncate(count);
    most
}

/// A region's pages looked at: where its addresses start among those
/// asked, how many, the pages they stand for, and the mapped allocation
/// the region belongs to, if one of those told.
#[derive(Debug, Clone, Copy)]
struct Looks {
    /// The first of its addresses among those asked.
    first: usize,
    /// Its addresses.
    count: usize,
    /// Its pages.
    pages: usize,
    /// Its place among the mapped allocations told.
    mapped: Option<usize>,
}

/// The pages of `group`, one holder's regions, to look at, in place of
/// those in `addresses` and `looks`: one in [`LOOK_EVERY`] of the
/// holder's pages, [`LOOKS_MOST`] at most and one at least a region, each
/// region's looks with its place among the mapped allocations of `mapped`.
fn plan(
    group: &[Held],
    mapped: &[(usize, u64)],
    addresses: &mut Vec<usize>,
    looks: &mut Vec<Looks>,
) {
    let pages: usize = group.iter().map(|region| region.size / PAGE).sum();
    let every = LOOK_EVERY.max(pages.div_ceil(LOOKS_MOST));
    addresses.clear();
    looks.clear();
    for region in group {
        let pages = (region.size / PAGE).max(1);
        let count = (pages / every).clamp(1, pages);
        looks.push(Looks {
            first: addresses.len(),
            count,
            pages,
            mapped: mapped
                .iter()
                .position(|&(base, _)| base == region.allocation),
        });
        addresses.extend((0..count).map(|look| region.base + look * pages / count * PAGE));
    }
}

/// What of `held` lies in the working set, by holder, and what of each of
/// `mapped`, from a look at one page in [`LOOK_EVERY`] of each holder's
/// pages, [`LOOKS_MOST`] at most a holder and one at least a region, each
/// page looked at standing for its share of its region; none where the
/// query cannot be made, or where pages were looked at and none lies in
/// the working set, which no process that runs has.
fn resident(held: &mut [Held], mapped: &[(usize, u64)]) -> Option<Resident> {
    held.sort_unstable_by_key(|region| region.holder);
    let mut found = Resident {
        mapped: vec![0; mapped.len()],
        ..Resident::default()
    };
    let mut addresses = Vec::new();
    let mut looks = Vec::new();
    for group in held.chunk_by(|one, other| one.holder == other.holder) {
        plan(group, mapped, &mut addresses, &mut looks);
        let inside = ravana_sys::vm::resident(&addresses)?;
        found.looked += addresses.len();
        let mut bytes = 0_u64;
        for look in &looks {
            let hits = inside
                .get(look.first..look.first + look.count)
                .map_or(0, |looked| looked.iter().filter(|&&hit| hit).count());
            let held = u64::try_from(hits * look.pages * PAGE / look.count).unwrap_or(0);
            bytes += held;
            if let Some(slot) = look.mapped.and_then(|at| found.mapped.get_mut(at)) {
                *slot += held;
            }
        }
        if let Some(first) = group.first() {
            found.holders.push((first.holder, bytes));
        }
    }
    found
        .holders
        .sort_unstable_by_key(|&(holder, bytes)| (std::cmp::Reverse(bytes), holder));
    let none = found.holders.iter().all(|&(_, bytes)| bytes == 0);
    (found.looked == 0 || !none).then_some(found)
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

/// The largest mapped allocations as the line tells them: each start, its
/// mebibytes and those of `resident` in the working set, where looked at,
/// then the name Ravana gave it, and the file it maps in brackets, a
/// question mark under the compatibility layer where it gives none.
fn told_mapped(mapped: &[(usize, u64)], resident: &[u64]) -> String {
    let layered = ravana_sys::layer::layered();
    mapped
        .iter()
        .enumerate()
        .map(|(at, &(base, bytes))| {
            let resident = resident
                .get(at)
                .map_or_else(String::new, |resident| format!(":{}", resident >> 20));
            let name = ravana_sys::named::name_of(base)
                .map_or_else(String::new, |name| format!("={name}"));
            let file = match ravana_sys::vm::mapped_file_name(base) {
                Some(file) => format!("[{file}]"),
                None if layered => String::from("[?]"),
                None => String::new(),
            };
            format!("{base:#x}:{}{resident}{name}{file}", bytes >> 20)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What lies in the working set by holder as the line tells it: each
/// holder's word and its mebibytes, the most first; `not known` where it
/// was looked for and could not be found, `off` where it was not looked
/// for.
fn told_resident(resident: Option<&Resident>, looked_for: bool) -> String {
    match (resident, looked_for) {
        (Some(resident), true) => resident
            .holders
            .iter()
            .map(|&(holder, bytes)| format!("{holder}={}", bytes >> 20))
            .collect::<Vec<_>>()
            .join(" "),
        (None, true) => String::from("not known"),
        (_, false) => String::from("off"),
    }
}

/// The bytes of `holders` held by those named `names`.
fn held_by(holders: &[(&'static str, u64)], names: &[&str]) -> u64 {
    holders
        .iter()
        .filter(|(holder, _)| names.contains(holder))
        .map(|&(_, bytes)| bytes)
        .sum()
}

/// Takes a block of each of [`PROBES`] from Ravana's heap and names the
/// allocation holding it as the heap's.
fn name_heap() {
    for size in PROBES {
        let block = vec![0_u8; size];
        ravana_sys::named::name_holder(block.as_ptr().addr(), HEAP);
    }
}

/// One look: Ravana's heap made to give back what waited long enough, all
/// it holds free when the PC turned short of memory since the last look;
/// the walk, the counts beside it, the title's own memory handed to its
/// budget's answer, Ravana's heap and the arena handed to the panels, and
/// the line, with the process's other heaps read at most every minute, the
/// PC's commit and its limit, and the physical pages committed in the
/// game's sections, which the process's own figures leave out once no view
/// shows them.
fn look_and_tell() {
    let short = ravana_graphics::resource::room::short();
    let turned = short && !WAS_SHORT.load(Ordering::Relaxed);
    WAS_SHORT.store(short, Ordering::Relaxed);
    crate::allocator::give_back(turned);
    name_heap();
    let process = ravana_sys::memory::process();
    let names: HashMap<usize, &'static str> = ravana_sys::named::all().into_iter().collect();
    let look = RESIDENT_LOOK.on();
    let mut walked = walk(&names, look);
    ravana_platform::xmem::budget::set_title_own(
        walked.title_private.saturating_add(walked.title_mapped),
    );
    let started = Instant::now();
    let resident = look
        .then(|| resident(&mut walked.held, &walked.mapped))
        .flatten();
    let resident_ms = started.elapsed().as_millis();
    let holders = resident
        .as_ref()
        .map_or(&[][..], |resident| &resident.holders[..]);
    let heap = crate::allocator::alive();
    let committed = crate::allocator::heap_committed();
    let pc = ravana_graphics::memory::spill::pc_own();
    let arena = ravana_platform::xmem::pager::committed();
    ravana_graphics::output::overlay::ram_told(ravana_graphics::output::overlay::RamTold {
        alive: heap,
        arena,
        committed,
        resident: if resident.is_some() {
            process.working_set
        } else {
            0
        },
        resident_heap: held_by(holders, &[HEAP]),
        resident_pc: held_by(holders, &PC_HEAPS),
        resident_arena: held_by(holders, &[ARENA]),
    });
    let (pooled, trimmed) = ravana_graphics::list::host::pooled();
    let shaders = ravana_graphics::pipeline::kept();
    let (let_go, read_back) = ravana_graphics::pipeline::book::containers_counts();
    let rest = walked.other_private.saturating_sub(heap);
    let card = ravana_graphics::video::card_charge();
    let in_use = ravana_graphics::video::pc_in_use(process.private, card);
    let mib = |bytes: u64| bytes >> 20;
    let (commit, commit_limit) = ravana_sys::memory::status().map_or((0, 0), |status| {
        (
            status.commit_limit.saturating_sub(status.commit_available),
            status.commit_limit,
        )
    });
    let sections = ravana_platform::xmem::pages::committed_bytes();
    let mapped = told_mapped(
        &walked.mapped,
        resident
            .as_ref()
            .map_or(&[][..], |resident| &resident.mapped[..]),
    );
    let looked = resident.as_ref().map_or(0, |resident| resident.looked);
    let (heaps, heaps_read) = crate::process_heaps::sizes();
    let process_heaps_mib = crate::process_heaps::Told(heaps.map(|heaps| heaps.committed));
    let process_heaps_allocated_mib =
        crate::process_heaps::Told(heaps.map(|heaps| heaps.allocated));
    let process_heaps_us = heaps_read.as_micros();
    tracing::info!(target: "host", private_mib = mib(process.private), pc_in_use_mib = mib(in_use), card_charge_mib = mib(card), working_set_mib = mib(process.working_set), title_private_mib = mib(walked.title_private), title_mapped_mib = mib(walked.title_mapped), other_private_mib = mib(walked.other_private), other_mapped_mib = mib(walked.other_mapped), image_mib = mib(walked.image), ravana_heap_mib = mib(heap), ravana_heap_committed_mib = mib(walked.heap), mimalloc_committed_mib = mib(committed), ravana_pc_d3d12_mib = mib(pc), arena_mib = mib(arena), lists_pooled = pooled, lists_trimmed = trimmed, shader_containers = shaders.containers, shader_containers_mib = mib(shaders.container_bytes), translations = shaders.translations, translations_mib = mib(shaders.translation_bytes), containers_let_go = let_go, containers_read_back = read_back, other_private_less_heap_mib = mib(rest), largest = %told(&walked.largest), mapped = %mapped, resident_mib = %told_resident(resident.as_ref(), look), resident_looked = looked, resident_ms, process_heaps_mib = %process_heaps_mib, process_heaps_allocated_mib = %process_heaps_allocated_mib, process_heaps_us, pc_commit_mib = mib(commit), pc_commit_limit_mib = mib(commit_limit), page_sections_committed_mib = mib(sections), "the process's private memory: who holds it");
    crate::pools::tell();
    crate::record_pool::tell();
    crate::join_wake::tell();
    crate::frame_watch::tell();
}

/// Starts the thread that tells the line every ten seconds, and the one
/// that takes cold mapped views out of the working set.
pub(crate) fn schedule() {
    crate::cold::schedule();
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
    use std::collections::HashMap;
    use std::os::windows::ffi::OsStrExt as _;

    use super::{Held, held_by, plan, resident, told, told_mapped, told_resident, walk};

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
        let before = walk(&HashMap::new(), false);
        ravana_watch::notices::reserved(memory, size, (0x283, 0x2404));
        let after = walk(&HashMap::new(), false);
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

    /// An allocation named counts as its holder, with its bytes as the
    /// heap's where it is the heap's; of 48 MiB written and 48 MiB
    /// committed but never touched, the look finds the written part in
    /// the working set and the rest outside it, within a look's share,
    /// and tells it by holder and for the mapped allocation it belongs to.
    #[test]
    fn the_look_tells_what_lies_in_the_working_set() {
        let size = 48 << 20;
        let commit = |bytes| {
            ravana_sys::vm::allocate(
                None,
                bytes,
                0x3000,
                0x04,
                ravana_sys::vm::Placement::ANYWHERE,
            )
        };
        let (Ok(written), Ok(untouched)) = (commit(size), commit(size)) else {
            return;
        };
        assert!(ravana_sys::safe::write(written, &vec![1; size]));
        let names = HashMap::from([(written, "ravana_heap"), (untouched, "upload_heap")]);
        let mut walked = walk(&names, true);
        assert!(walked.heap >= size as u64, "{}", walked.heap);
        assert!(
            walked
                .held
                .iter()
                .any(|held| held.holder == "upload_heap" && held.allocation == untouched)
        );
        walked
            .held
            .retain(|held| held.allocation == written || held.allocation == untouched);
        let mapped = [(untouched, size as u64)];
        let Some(found) = resident(&mut walked.held, &mapped) else {
            panic!("the working set is not known");
        };
        let heap = held_by(&found.holders, &["ravana_heap"]);
        assert!(heap >= (size as u64) * 9 / 10, "{found:?}");
        assert_eq!(held_by(&found.holders, &["upload_heap"]), 0, "{found:?}");
        assert_eq!(found.mapped, vec![0]);
        assert!(found.looked >= (size / 4096 / 64) * 2, "{found:?}");
        assert!(told_resident(Some(&found), true).starts_with("ravana_heap="));
        assert_eq!(told_resident(Some(&found), false), "off");
        let _ = unsafe { ravana_sys::vm::free(written, 0, 0x8000) };
        let _ = unsafe { ravana_sys::vm::free(untouched, 0, 0x8000) };
    }

    /// Pages looked at with none in the working set tell nothing known:
    /// no process that runs has none.
    #[test]
    fn a_look_finding_nothing_resident_is_not_known() {
        let Ok(untouched) = ravana_sys::vm::allocate(
            None,
            1 << 20,
            0x3000,
            0x04,
            ravana_sys::vm::Placement::ANYWHERE,
        ) else {
            return;
        };
        let mut held = vec![Held {
            holder: "private",
            base: untouched,
            size: 1 << 20,
            allocation: untouched,
        }];
        assert_eq!(resident(&mut held, &[]), None);
        assert_eq!(told_resident(None, true), "not known");
        let _ = unsafe { ravana_sys::vm::free(untouched, 0, 0x8000) };
    }

    /// A holder of many pages is looked at no more than its cap, its
    /// looks spread over its regions and standing for all their pages; a
    /// small region is looked at once, and a region of a mapped allocation
    /// told knows its place.
    #[test]
    fn a_holders_looks_are_capped() {
        let pages = 64 << 10;
        let region = |base: usize, size: usize| Held {
            holder: "private",
            base,
            size,
            allocation: base,
        };
        let group = [
            region(0x10_0000_0000, (pages * 64 - 1) * 4096),
            region(0x20_0000_0000, 4096),
        ];
        let (mut addresses, mut looks) = (Vec::new(), Vec::new());
        plan(
            &group,
            &[(0x20_0000_0000, 4096)],
            &mut addresses,
            &mut looks,
        );
        assert_eq!(addresses.len(), pages);
        assert_eq!(looks[0].pages, pages * 64 - 1);
        assert_eq!(addresses[1], 0x10_0000_0000 + 64 * 4096);
        assert_eq!(looks[1].count, 1);
        assert_eq!(addresses.last(), Some(&0x20_0000_0000));
        assert_eq!((looks[0].mapped, looks[1].mapped), (None, Some(0)));
        plan(
            &[region(0x10_0000_0000, pages * 256 * 4096)],
            &[],
            &mut addresses,
            &mut looks,
        );
        assert_eq!((addresses.len(), looks.len()), (pages, 1));
        plan(&group[1..], &[], &mut addresses, &mut looks);
        assert_eq!((addresses.len(), looks.len()), (1, 1));
    }

    /// Mapped allocations are told by start, mebibytes and those in the
    /// working set; one with no file named is told so on Windows, and as
    /// not known under the compatibility layer, in the test lane on Linux.
    #[test]
    fn mapped_allocations_are_told_by_start() {
        let unnamed = if ravana_sys::layer::layered() {
            "[?]"
        } else {
            ""
        };
        assert_eq!(
            told_mapped(&[(0x7000_0000, 982 << 20)], &[310 << 20]),
            format!("0x70000000:982:310{unnamed}")
        );
        assert_eq!(
            told_mapped(&[(0x7000_0000, 982 << 20)], &[]),
            format!("0x70000000:982{unnamed}")
        );
    }

    /// A mapped file is told by its name, without its folders.
    #[test]
    fn mapped_files_are_told_by_name() {
        let Ok(folder) = tempfile::tempdir() else {
            return;
        };
        let path = folder.path().join("told-by-name.bin");
        if std::fs::write(&path, vec![9_u8; 1 << 20]).is_err() {
            return;
        }
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let Ok(file) =
            ravana_sys::file::MappedFile::open(&wide, ravana_sys::vm::Placement::ANYWHERE)
        else {
            return;
        };
        let base = file.bytes().as_ptr().addr();
        let told = told_mapped(&[(base, 1 << 20)], &[]);
        assert!(told.ends_with("[told-by-name.bin]"), "{told}");
    }
}
