//! What Ravana's own allocations hold of the card's memory and of the PC's
//! memory the card reads, by the place in the code that made them: each
//! committed buffer, named buffer cut from a named heap, texture made apart
//! from the pool's blocks and colour twin is counted as it is made, under
//! what it is and the line that asked for it, and taken off once its last
//! reference goes, through a tag it
//! holds, a few hundred nanoseconds beside the kernel's allocation. The
//! line on where the card's memory lies and whether it spills
//! (`super::spill`) sums them by maker every five seconds; with
//! `RAVANA_CARD_LEDGER=1` lines of their own tell each site, the blocks'
//! pieces told apart in the pool's own figures. What no maker names is the
//! card's use less these: the driver's own, the libraries' and the swap
//! chain's. A line of its own then splits the copies of textures the card
//! writes by the title's alias pool, whose addresses share few physical
//! pages: those in it with the title memory they span and the distinct
//! pages shown under it, the rest, and their twins with those an unordered
//! view has named.

use std::collections::{BTreeMap, HashSet};
use std::hash::BuildHasher;
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::ID3D12Object;
use windows::core::GUID;

/// Whether each site's allocations are told on lines of their own:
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
    /// Whether a test on this thread tells each site whatever the switch
    /// says.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether each site is told on lines of its own: `RAVANA_CARD_LEDGER`,
/// only with 1, or a test on this thread that tells them.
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

/// Counts `object`, a resource or heap of the device, `bytes` of the
/// card's own memory when `card`, else of the PC's, under `what` and the
/// line that asked for it, until its last reference goes.
#[track_caller]
pub fn hold(object: &ID3D12Object, what: &'static str, card: bool, bytes: u64) {
    let asked = std::panic::Location::caller();
    let site: Site = (card, what, short(asked.file()), asked.line());
    change(site, bytes, false);
    let taken = Box::new(move || change(site, bytes, true));
    if !super::tag::hold(object, &KEY, taken) {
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

/// Whether a site of `what` holds textures, those made apart from the
/// pool's blocks and the colour twins of depth textures; else buffers.
pub fn is_texture(what: &str) -> bool {
    what.starts_with("texture") || what.starts_with("twin")
}

/// The maker `site` is summed under: what a texture is, else the buffer's
/// file without its folder and extension, as each file makes the memory of
/// one part of Ravana.
pub fn maker(site: &Site) -> &'static str {
    let (_, what, file, _) = *site;
    if is_texture(what) {
        return what;
    }
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    name.strip_suffix(".rs").unwrap_or(name)
}

/// The bytes `sites` hold in the card's own memory when `card`, else in
/// the PC's, summed by [`maker`], the most first, a tie by name.
pub fn by_maker(sites: &[(Site, u64, u64)], card: bool) -> Vec<(&'static str, u64)> {
    let mut summed: BTreeMap<&'static str, u64> = BTreeMap::new();
    for (site, bytes, _) in sites.iter().filter(|(site, ..)| site.0 == card) {
        let entry = summed.entry(maker(site)).or_default();
        *entry = entry.saturating_add(*bytes);
    }
    let mut makers: Vec<(&'static str, u64)> = summed.into_iter().collect();
    makers.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    makers
}

/// The bytes `sites` hold in the card's own memory as textures and as
/// buffers.
pub fn card_parts(sites: &[(Site, u64, u64)]) -> (u64, u64) {
    sites.iter().filter(|((card, ..), ..)| *card).fold(
        (0, 0),
        |(textures, buffers), &((_, what, ..), bytes, _)| {
            if is_texture(what) {
                (textures.saturating_add(bytes), buffers)
            } else {
                (textures, buffers.saturating_add(bytes))
            }
        },
    )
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
/// allotments by how full they are; then the fed heap's tiles used, as
/// `super::feed::used` counts them; then what holds the blocks' pieces,
/// by pool, and where levels only the card holds lie. Nothing unless each
/// site is told.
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
    let heaps = super::heaps::kept_bytes(super::heaps::Place::Card);
    let named = blocks + ledger_card + descriptors + structures + generation + heaps;
    let unnamed = card.0.saturating_sub(named);
    let shown: Vec<(Site, u64, u64)> = sites.iter().copied().take(MOST_SITES).collect();
    tracing::info!(target: "d3d12", card_mib = mib(card.0), line_mib = mib(card.1), blocks_mib = mib(blocks), made_card_mib = mib(ledger_card), made_pc_mib = mib(ledger_pc), descriptor_heaps_mib = mib(descriptors), structures_mib = mib(structures), frame_generation_mib = mib(generation), card_heaps_mib = mib(heaps), unnamed_mib = mib(unnamed), alias_pool_reserved_mib = mib(super::census::pool_bytes()), sites = %told(&shown), "the card's memory by maker (RAVANA_CARD_LEDGER)");
    let (aliases, alias_bytes, alias_covered) = super::owned::counted();
    let (holders, holder_bytes, allotted, empty, filled) = super::allotted::holders_filled();
    tracing::info!(target: "d3d12", alias_copies = aliases, alias_copies_mib = mib(alias_bytes), alias_title_mib = mib(alias_covered), allotment_buffers = holders, allotment_buffers_mib = mib(holder_bytes), allotments_mib = mib(allotted), empty_buffers = empty, under_tenth = filled[0], under_quarter = filled[1], under_half = filled[2], under_three_quarters = filled[3], fuller = filled[4], "the alias pool's copies beside the title memory they stand for, and the buffers of allotments by how full they are (RAVANA_CARD_LEDGER)");
    if let Some([heap, stated, filled, cards, used]) = super::feed::used() {
        tracing::info!(target: "d3d12", heap_mib = mib(heap), stated_mib = mib(stated), filled_mib = mib(filled), cards_own_mib = mib(cards), used_mib = mib(used), never_used_mib = mib(heap.saturating_sub(used)), "the fed graphics heap's 64 KiB tiles the title stated written since the start, holding bytes at the first fill, or only the card writes, and all of them (RAVANA_CARD_LEDGER)");
    }
    let now = crate::resource::room::now_ms();
    let frame = crate::queue::presents();
    let holders =
        crate::resource::copies::holders(now.saturating_sub(IDLE.0), frame.saturating_sub(IDLE.1));
    let ([own, small], levels) = crate::resource::pool::held_by(&holders);
    for (pool, held) in [("card", own), ("small", small)] {
        tracing::info!(target: "d3d12", pool, blocks = held.blocks, under_tenth = held.filled[0], under_quarter = held.filled[1], under_half = held.filled[2], under_three_quarters = held.filled[3], fuller = held.filled[4], largest_free_mib = mib(held.largest.0), largest_free_summed_mib = mib(held.largest.1), with_copies_in_use = held.kinds[0], with_card_levels = held.kinds[1], only_idle_copies = held.kinds[2], held_by_nothing_counted = held.kinds[3], idle_mib = mib(held.bytes[0]), in_use_mib = mib(held.bytes[1]), card_levels_mib = mib(held.bytes[2]), uncounted_mib = mib(held.bytes[3]), levels_in_card_blocks_mib = mib(levels[0]), levels_in_small_blocks_mib = mib(levels[1]), levels_elsewhere_mib = mib(levels[2]), "what holds the texture pool's blocks (RAVANA_CARD_LEDGER)");
    }
    tell_written();
}

/// The copies of textures the card writes on one side of the title's alias
/// pool: how many, their bytes, the title memory their ranges span, the
/// bytes of the distinct pages shown under them, the bytes of their pages
/// no view shows, and their twins' bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Side {
    /// The copies.
    pub copies: u64,
    /// Their bytes on the card.
    pub bytes: u64,
    /// The title memory their ranges span.
    pub title: u64,
    /// The bytes of the distinct pages shown under them, each counted once.
    pub pages: u64,
    /// The bytes of their pages no view shows.
    pub unshown: u64,
    /// Their twins' bytes.
    pub twins: u64,
}

/// The copies of textures the card writes split by the title's alias pool,
/// with their twins and those an unordered view has named.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Split {
    /// Those whose title memory lies in the pool.
    pub pool: Side,
    /// The rest.
    pub other: Side,
    /// The twins and their bytes.
    pub twins: (u64, u64),
    /// The twins an unordered view has named and their bytes.
    pub named: (u64, u64),
}

/// The pool's buffers beside the copies of its textures the card writes:
/// how many, the bytes of the distinct pages their title ranges show, and
/// of those the bytes of the pages the textures' copies show too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Buffers {
    /// The buffers.
    pub copies: u64,
    /// The bytes of the distinct pages their title ranges show.
    pub pages: u64,
    /// The bytes of those pages the textures' copies show too.
    pub shared: u64,
}

/// The 64 KiB the view book counts pages in.
const PAGE: u64 = 64 << 10;

/// The bytes of `count` pages.
fn page_bytes(count: usize) -> u64 {
    u64::try_from(count)
        .unwrap_or(u64::MAX)
        .saturating_mul(PAGE)
}

/// `written` split by the title's alias pool: a copy is in it where
/// `in_pool` says so of its title range, and `shown` adds to a set the
/// pages each side's ranges show, giving the bytes of their pages no view
/// shows, so a page two members share counts once.
pub fn split(
    written: &[crate::resource::copies::Written],
    in_pool: impl Fn(u64, u64) -> bool,
    shown: impl FnMut(u64, u64, &mut HashSet<(u64, u64)>) -> u64,
) -> Split {
    split_with_pages(written, in_pool, shown).0
}

/// `written` split by the title's alias pool, as [`split`] has it, with the
/// pages the pool's copies show, each once.
pub fn split_with_pages(
    written: &[crate::resource::copies::Written],
    in_pool: impl Fn(u64, u64) -> bool,
    mut shown: impl FnMut(u64, u64, &mut HashSet<(u64, u64)>) -> u64,
) -> (Split, HashSet<(u64, u64)>) {
    let mut split = Split::default();
    let mut pages = [HashSet::new(), HashSet::new()];
    for copy in written {
        let (at, bytes) = copy.title;
        let member = bytes != 0 && in_pool(at, bytes);
        let index = usize::from(!member);
        let side = if member {
            &mut split.pool
        } else {
            &mut split.other
        };
        side.copies += 1;
        side.bytes += copy.bytes;
        side.title += bytes;
        side.twins += copy.twins.1;
        if bytes != 0 {
            side.unshown += shown(at, bytes, &mut pages[index]);
        }
        split.twins.0 += copy.twins.0;
        split.twins.1 += copy.twins.1;
        split.named.0 += copy.named.0;
        split.named.1 += copy.named.1;
    }
    split.pool.pages = page_bytes(pages[0].len());
    split.other.pages = page_bytes(pages[1].len());
    let [pool, _] = pages;
    (split, pool)
}

/// The pool's buffers over the title ranges `ranges`, beside `textures`,
/// the pages the copies of the pool's textures show: `shown` adds to a set
/// the pages a range shows, so a page two buffers show counts once, and a
/// range of no bytes shows none.
pub fn buffers<S: BuildHasher>(
    ranges: &[(u64, u64)],
    textures: &HashSet<(u64, u64), S>,
    mut shown: impl FnMut(u64, u64, &mut HashSet<(u64, u64)>) -> u64,
) -> Buffers {
    let mut pages = HashSet::new();
    for &(at, bytes) in ranges.iter().filter(|&&(_, bytes)| bytes != 0) {
        shown(at, bytes, &mut pages);
    }
    Buffers {
        copies: u64::try_from(ranges.len()).unwrap_or(u64::MAX),
        pages: page_bytes(pages.len()),
        shared: page_bytes(pages.iter().filter(|page| textures.contains(page)).count()),
    }
}

/// Tells the copies of textures the card writes split by the title's alias
/// pool ([`split`]), by the reservation holding each one's title memory and
/// the view book's pages, with the pool's buffers beside them
/// ([`buffers`]).
fn tell_written() {
    let mib = |bytes: u64| bytes >> 20;
    let written = crate::resource::copies::written();
    let shown = |at: u64, bytes: u64, pages: &mut HashSet<(u64, u64)>| {
        let (Ok(at), Ok(bytes)) = (usize::try_from(at), usize::try_from(bytes)) else {
            return 0;
        };
        u64::try_from(ravana_watch::views::pages_shown(at, bytes, pages)).unwrap_or(0)
    };
    let (split, pool_pages) = split_with_pages(
        &written,
        |at, bytes| super::census::of(at, bytes, false) == super::census::Class::Pool,
        shown,
    );
    let buffers = buffers(&super::owned::ranges(), &pool_pages, shown);
    let (pool, other) = (split.pool, split.other);
    tracing::info!(target: "d3d12", pool_copies = pool.copies, pool_copies_mib = mib(pool.bytes), pool_title_mib = mib(pool.title), pool_pages_mib = mib(pool.pages), pool_unshown_mib = mib(pool.unshown), pool_twins_mib = mib(pool.twins), pool_buffers = buffers.copies, pool_buffer_pages_mib = mib(buffers.pages), pool_pages_both_mib = mib(buffers.shared), other_copies = other.copies, other_copies_mib = mib(other.bytes), other_title_mib = mib(other.title), other_pages_mib = mib(other.pages), other_twins_mib = mib(other.twins), twins = split.twins.0, twins_mib = mib(split.twins.1), twins_named = split.named.0, twins_named_mib = mib(split.named.1), "the copies of textures the card writes, by the title's alias pool: those whose title memory lies in it, with the title memory they span, the distinct pages shown under it and what no page shows, and their twins; the pool's buffers, the distinct pages they show and of those the pages the textures show too; the rest; and the twins, with those an unordered view has named (RAVANA_CARD_LEDGER)");
}

#[cfg(test)]
mod tests;
