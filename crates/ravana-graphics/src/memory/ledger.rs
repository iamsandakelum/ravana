//! What Ravana's own allocations hold of the card's memory and of the PC's
//! memory the card reads, by the place in the code that made them, behind
//! `RAVANA_CARD_LEDGER=1`: each committed buffer, texture made apart from
//! the pool's blocks and colour twin is counted as it is made, under what
//! it is and the line that asked for it, and taken off once its last
//! reference goes, through a tag it holds; so the line every five seconds
//! tells what each maker holds now, the blocks' pieces told apart in the
//! pool's own figures. What no maker names is the card's use less these:
//! the driver's own, the libraries' and the swap chain's.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::GUID;

/// Whether Ravana's allocations are counted by their makers:
/// `RAVANA_CARD_LEDGER`, only with 1.
static LEDGER: Flag = Flag::new("RAVANA_CARD_LEDGER", Rule::OnlyIfOne);

/// The private data under which a counted object holds the tag that takes
/// it off.
const KEY: GUID = GUID::from_u128(0x7d3a_51c2_0e84_4b19_a6f3_2c58_e9b0_4d17);

/// Where an allocation is counted: in the card's own memory or not, what it
/// is, and the file and line that asked for it.
pub type Site = (bool, &'static str, &'static str, u32);

/// The bytes and objects each site holds now.
static HELD: Mutex<BTreeMap<Site, (u64, u64)>> = Mutex::new(BTreeMap::new());

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread counts allocations whatever the
    /// switch says.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether allocations are counted: `RAVANA_CARD_LEDGER`, only with 1, or
/// a test on this thread that counts them.
pub fn on() -> bool {
    #[cfg(test)]
    if TESTED.get() {
        return true;
    }
    LEDGER.on()
}

/// The file of `path` from its crate's `src` on, with forward slashes.
fn short(path: &'static str) -> &'static str {
    let cut = path
        .rfind("src\\")
        .or_else(|| path.rfind("src/"))
        .map_or(0, |at| at + 4);
    path.get(cut..).unwrap_or(path)
}

/// Adds `bytes` and `objects` to `site`, or takes them off when `taking`.
fn change(site: Site, bytes: u64, taking: bool) {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = held.entry(site).or_default();
    if taking {
        entry.0 = entry.0.saturating_sub(bytes);
        entry.1 = entry.1.saturating_sub(1);
    } else {
        entry.0 = entry.0.saturating_add(bytes);
        entry.1 = entry.1.saturating_add(1);
    }
}

/// Counts `resource`, `bytes` of the card's own memory when `card`, else of
/// the PC's, under `what` and the line that asked for it, until its last
/// reference goes; nothing unless allocations are counted.
#[track_caller]
pub fn hold(resource: &ID3D12Resource, what: &'static str, card: bool, bytes: u64) {
    if !on() {
        return;
    }
    let asked = std::panic::Location::caller();
    let site: Site = (card, what, short(asked.file()), asked.line());
    change(site, bytes, false);
    let taken = Box::new(move || change(site, bytes, true));
    if !super::tag::hold(resource, &KEY, taken) {
        change(site, bytes, true);
    }
}

/// What each site holds now, the most bytes first, the empty ones left out.
pub fn held() -> Vec<(Site, u64, u64)> {
    let held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut sites: Vec<(Site, u64, u64)> = held
        .iter()
        .filter(|&(_, &(bytes, _))| bytes > 0)
        .map(|(&site, &(bytes, objects))| (site, bytes, objects))
        .collect();
    drop(held);
    sites.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    sites
}

/// The sites as told: each its memory, its bytes in mebibytes, its objects,
/// what it is and its line, the most bytes first.
pub fn told(sites: &[(Site, u64, u64)]) -> String {
    sites
        .iter()
        .map(|&((card, what, file, line), bytes, objects)| {
            let memory = if card { "card" } else { "pc" };
            format!(
                "{memory} {} MiB {objects} {what} {file}:{line}",
                bytes >> 20
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The bytes the sites hold in the card's own memory and in the PC's.
pub fn totals(sites: &[(Site, u64, u64)]) -> (u64, u64) {
    sites
        .iter()
        .fold((0, 0), |(card, pc), &((on_card, ..), bytes, _)| {
            if on_card {
                (card + bytes, pc)
            } else {
                (card, pc + bytes)
            }
        })
}

/// The milliseconds and frames a copy goes unasked to count as idle, as
/// the pool's give-back counts them.
const IDLE: (u64, u64) = (2_000, 60);

/// The most sites the line names.
const MOST_SITES: usize = 40;

/// Tells, with the card's use `card`, its bytes used and the line copies
/// are kept under, where the card's memory goes by maker: the pool's
/// blocks, what each site holds, the descriptor heaps, the structures'
/// slabs, frame generation's estimate, the kept heaps of the card's own
/// memory, and what none of these names, with the title's alias pool's
/// size beside its copies; then the alias pool's copies made while
/// counting beside the title memory they stand for, and the buffers of
/// allotments by how full they are; then what holds the blocks' pieces,
/// by pool, and where levels only the card holds lie. Nothing unless
/// allocations are counted.
pub fn tell(card: (u64, u64)) {
    if !on() {
        return;
    }
    let mib = |bytes: u64| bytes >> 20;
    let sites = held();
    let (ledger_card, ledger_pc) = totals(&sites);
    let blocks: u64 = crate::resource::pool::card_blocks()
        .iter()
        .map(|pool| pool.0)
        .sum();
    let descriptors = crate::descriptor::pc::heap_bytes();
    let structures = crate::structures::card_bytes();
    let generation = crate::upscale::generation::card_bytes();
    let heaps = u64::try_from(super::heaps::figures(super::heaps::Place::Card).heaps)
        .unwrap_or(0)
        .saturating_mul(super::heaps::HEAP);
    let named = blocks + ledger_card + descriptors + structures + generation + heaps;
    let unnamed = card.0.saturating_sub(named);
    let shown: Vec<(Site, u64, u64)> = sites.iter().copied().take(MOST_SITES).collect();
    tracing::info!(target: "d3d12", card_mib = mib(card.0), line_mib = mib(card.1), blocks_mib = mib(blocks), made_card_mib = mib(ledger_card), made_pc_mib = mib(ledger_pc), descriptor_heaps_mib = mib(descriptors), structures_mib = mib(structures), frame_generation_mib = mib(generation), card_heaps_mib = mib(heaps), unnamed_mib = mib(unnamed), alias_pool_reserved_mib = mib(super::census::pool_bytes()), sites = %told(&shown), "the card's memory by maker (RAVANA_CARD_LEDGER)");
    let (aliases, alias_bytes, alias_covered) = super::owned::counted();
    let (holders, holder_bytes, allotted, empty, filled) = super::allotted::holders_filled();
    tracing::info!(target: "d3d12", alias_copies = aliases, alias_copies_mib = mib(alias_bytes), alias_title_mib = mib(alias_covered), allotment_buffers = holders, allotment_buffers_mib = mib(holder_bytes), allotments_mib = mib(allotted), empty_buffers = empty, under_tenth = filled[0], under_quarter = filled[1], under_half = filled[2], under_three_quarters = filled[3], fuller = filled[4], "the alias pool's copies beside the title memory they stand for, and the buffers of allotments by how full they are (RAVANA_CARD_LEDGER)");
    let now = crate::resource::room::now_ms();
    let frame = crate::queue::presents();
    let holders =
        crate::resource::copies::holders(now.saturating_sub(IDLE.0), frame.saturating_sub(IDLE.1));
    let ([own, small], levels) = crate::resource::pool::held_by(&holders);
    for (pool, held) in [("card", own), ("small", small)] {
        tracing::info!(target: "d3d12", pool, blocks = held.blocks, under_tenth = held.filled[0], under_quarter = held.filled[1], under_half = held.filled[2], under_three_quarters = held.filled[3], fuller = held.filled[4], largest_free_mib = mib(held.largest.0), largest_free_summed_mib = mib(held.largest.1), with_copies_in_use = held.kinds[0], with_card_levels = held.kinds[1], only_idle_copies = held.kinds[2], held_by_nothing_counted = held.kinds[3], idle_mib = mib(held.bytes[0]), in_use_mib = mib(held.bytes[1]), card_levels_mib = mib(held.bytes[2]), uncounted_mib = mib(held.bytes[3]), levels_in_card_blocks_mib = mib(levels[0]), levels_in_small_blocks_mib = mib(levels[1]), levels_elsewhere_mib = mib(levels[2]), "what holds the texture pool's blocks (RAVANA_CARD_LEDGER)");
    }
}

#[cfg(test)]
mod tests;
