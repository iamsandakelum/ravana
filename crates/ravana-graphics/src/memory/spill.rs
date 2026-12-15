//! Whether the card spills into the PC's memory, and what fills it, told
//! once a second by the room's sweep and given to the extended panel.
//! Windows gives the process a budget of the card's own memory and
//! one of the PC's memory the card reaches. Ravana puts memory in the
//! second on purpose: upload and read-back memory, the PC sides of copies
//! of title memory the processor fills, and blocks and textures of copies
//! made there while the card had no room. The system puts memory there that
//! belongs on the card once the process stands past its budget, and the
//! card then reads it over the bus: the kernel counts those bytes as
//! demoted, by the priority they were made with, and they are the spill.
//! The line gives both groups' budgets and use, the room a small card keeps
//! free of its budget, the spill, the blocks textures are cut from with what
//! their pieces hold, the room lying free and resting in them, the blocks
//! leaving the card and the textures moved out of them, the levels streamed
//! textures are asked below the game's choice, the objects given residency
//! priorities and the budget changes Windows told, the card's use by maker,
//! the largest first, with what none names, the driver's own, the
//! libraries' and the swap chain's, and Ravana's own memory in the PC's by
//! maker with what of that group none of it names: a second at a time, so a
//! burst of streaming and what is given back after it show as they happen.

use std::sync::OnceLock;

use ravana_sys::card_memory::PRIORITIES;
use ravana_sys::engines::Card;

use super::heaps::{self, Place};
use super::ledger::{self, Site};
use crate::host::Host;

/// The makers the line names in each memory, the rest summed in one.
const MOST_NAMED: usize = 14;

/// What the card's use holds that the extended panel shows apart, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Parts {
    /// Textures made apart from the pool's blocks, with the colour twins.
    pub apart: u64,
    /// Ravana's buffers on the card: its committed buffers and the kept
    /// heaps buffers are cut from.
    pub buffers: u64,
    /// Ravana's own memory in the PC's memory the card reaches.
    pub pc_own: u64,
    /// The PC group's use none of Ravana's own memory names.
    pub pc_unnamed: u64,
}

/// The blocks textures are cut from on the card, at one look.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Blocks {
    /// How many there are.
    pub count: u64,
    /// Their bytes.
    pub bytes: u64,
    /// The bytes their pieces hold.
    pub held: u64,
    /// The bytes lying free in them.
    pub free: u64,
    /// The bytes of the pieces resting before they are used again.
    pub resting: u64,
    /// The blocks leaving the card now.
    pub leaving: u64,
    /// The blocks that left once chosen, and those that stayed, since the
    /// start.
    pub left: (u64, u64),
    /// The textures moved out of blocks leaving and their bytes, since the
    /// start.
    pub moved: (u64, u64),
}

/// What fills the card's memory and whether it spills, at one look, in
/// bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    /// The card's own memory as Windows budgets it: budget and use.
    pub card: (u64, u64),
    /// The PC's memory the card reaches: budget and use.
    pub pc: (u64, u64),
    /// The bytes moved from the card's own memory to the PC's for want of
    /// budget, by the priority they were made with, the least first; none
    /// when the kernel does not say.
    pub spilled: Option<[u64; PRIORITIES]>,
    /// The card's use by maker, the largest first, what none names last.
    pub on_card: Vec<(&'static str, u64)>,
    /// Ravana's own memory in the PC's memory the card reaches, by maker,
    /// the largest first.
    pub in_pc: Vec<(&'static str, u64)>,
    /// The parts the extended panel shows.
    pub parts: Parts,
    /// The blocks textures are cut from.
    pub blocks: Blocks,
    /// The levels below the game's choice streamed textures are asked for.
    pub below: u32,
    /// The objects given the low and the high residency priority, and the
    /// budget changes Windows told, since the start.
    pub residency: (u64, u64, u64),
}

impl Look {
    /// The bytes spilled, every priority's; none when not known.
    pub fn spilled_bytes(&self) -> Option<u64> {
        self.spilled.map(|spilled| {
            spilled
                .iter()
                .fold(0_u64, |sum, &bytes| sum.saturating_add(bytes))
        })
    }
}

/// `named` sorted the most first, a tie by name, the empty ones left out.
fn ranked(mut named: Vec<(&'static str, u64)>) -> Vec<(&'static str, u64)> {
    named.retain(|&(_, bytes)| bytes > 0);
    named.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    named
}

/// Whether `site` is one of the ray-tracing structures', which their own
/// count holds already.
fn of_structures(site: &Site) -> bool {
    site.2.starts_with("structures")
}

/// The card's use of `used` bytes by maker: the ledger's `sites` on the
/// card, the structures' left to their own count, and the pools' own
/// counts `pools`, the largest first, with what none of them names, the
/// use less them all, last.
pub fn on_card(
    sites: &[(Site, u64, u64)],
    pools: &[(&'static str, u64)],
    used: u64,
) -> Vec<(&'static str, u64)> {
    let counted: Vec<(Site, u64, u64)> = sites
        .iter()
        .copied()
        .filter(|(site, ..)| !of_structures(site))
        .collect();
    let mut named = ledger::by_maker(&counted, true);
    named.extend_from_slice(pools);
    let named = ranked(named);
    let sum = named
        .iter()
        .fold(0_u64, |sum, &(_, bytes)| sum.saturating_add(bytes));
    let mut all = named;
    all.push(("unnamed", used.saturating_sub(sum)));
    all
}

/// Ravana's own memory in the PC's memory the card reaches by maker: the
/// ledger's `sites` there and the pools' own counts `pools`, the largest
/// first.
pub fn in_pc(
    sites: &[(Site, u64, u64)],
    pools: &[(&'static str, u64)],
) -> Vec<(&'static str, u64)> {
    let mut named = ledger::by_maker(sites, false);
    named.extend_from_slice(pools);
    ranked(named)
}

/// The sum of `makers`' bytes.
fn sum(makers: &[(&'static str, u64)]) -> u64 {
    makers
        .iter()
        .fold(0, |sum, &(_, bytes)| sum.saturating_add(bytes))
}

/// `makers` as the line tells them: each name and its mebibytes, the first
/// `MOST_NAMED` alone and the rest summed as others.
pub fn told(makers: &[(&'static str, u64)]) -> String {
    let mut parts: Vec<String> = makers
        .iter()
        .take(MOST_NAMED)
        .map(|&(name, bytes)| format!("{name} {}", bytes >> 20))
        .collect();
    let rest = sum(makers.get(MOST_NAMED..).unwrap_or_default());
    if rest > 0 {
        parts.push(format!("others {}", rest >> 20));
    }
    parts.join(", ")
}

/// `spilled` as the line tells it: each priority's mebibytes from the
/// least, or unknown.
pub fn told_spill(spilled: Option<[u64; PRIORITIES]>) -> String {
    spilled.map_or_else(
        || String::from("unknown"),
        |spilled| {
            spilled
                .iter()
                .map(|bytes| (bytes >> 20).to_string())
                .collect::<Vec<_>>()
                .join("/")
        },
    )
}

/// Ravana's own memory in the PC's memory the card reads, every maker's:
/// its committed buffers and textures there, the kept heaps of upload,
/// read-back and write-back memory, and the texture blocks there.
pub fn pc_own() -> u64 {
    let sites = ledger::held();
    let buffers = ledger::totals(&sites).1;
    [Place::Upload, Place::ReadBack, Place::WriteBack]
        .into_iter()
        .map(heap_bytes)
        .fold(buffers, u64::saturating_add)
        .saturating_add(crate::resource::pool::pc_blocks())
}

/// The card `host` runs on, by the kernel's id, read once.
fn card_of(host: &Host) -> Card {
    static CARD: OnceLock<Card> = OnceLock::new();
    *CARD.get_or_init(|| {
        let luid = unsafe { host.device().GetAdapterLuid() };
        (luid.LowPart, luid.HighPart)
    })
}

/// The bytes of the kept heaps of `place` the ledger's sites leave out:
/// those for lists, and the named ones' room and resting pieces.
fn heap_bytes(place: Place) -> u64 {
    heaps::kept_bytes(place)
}

/// What fills the card's memory of `host` and whether it spills, now:
/// Windows' figures of both groups, the kernel's spill, and the card's and
/// the PC group's use by maker from the ledger and the pools' own counts.
pub fn look(host: &Host) -> Look {
    let memory = host
        .adapter()
        .and_then(crate::video::video_memory)
        .unwrap_or_default();
    let spilled = ravana_sys::card_memory::group(card_of(host), true).map(|group| group.demoted);
    let sites = ledger::held();
    let blocks = crate::resource::pool::card_blocks();
    let held: u64 = blocks.iter().map(|pool| pool.1).sum();
    let free: u64 = blocks.iter().map(|pool| pool.2 + pool.3).sum();
    let tokens = crate::resource::tokens::layer();
    let cut_from = Blocks {
        count: u64::try_from(crate::resource::pool::card_figures().0).unwrap_or(0),
        bytes: blocks.iter().map(|pool| pool.0).sum(),
        held,
        free: blocks.iter().map(|pool| pool.2).sum(),
        resting: blocks.iter().map(|pool| pool.3).sum(),
        leaving: crate::resource::pool::leaving_now(),
        left: crate::resource::pool::left(),
        moved: (
            tokens.count(crate::resource::tokens::Count::Moved),
            tokens.count(crate::resource::tokens::Count::MovedBytes),
        ),
    };
    let card_heaps = heap_bytes(Place::Card);
    let pools = [
        ("textures in blocks", held),
        ("room in blocks", free),
        ("kept heaps", card_heaps),
        ("descriptor heaps", crate::descriptor::pc::heap_bytes()),
        ("ray tracing", crate::structures::card_bytes()),
        ("frame generation", crate::upscale::generation::card_bytes()),
    ];
    let on_card = on_card(&sites, &pools, memory.used);
    let pc_pools = [
        ("upload heaps", heap_bytes(Place::Upload)),
        ("read-back heaps", heap_bytes(Place::ReadBack)),
        (
            "write-back heaps",
            heaps::kept_bytes_of(
                Place::WriteBack,
                &[heaps::Group::Lists, heaps::Group::Named],
            ),
        ),
        (
            "window heaps",
            heaps::kept_bytes_of(Place::WriteBack, &[heaps::Group::Windows]),
        ),
        ("texture blocks", crate::resource::pool::pc_blocks()),
    ];
    let in_pc = in_pc(&sites, &pc_pools);
    let (apart, buffers) = ledger::card_parts(&sites);
    let pc_own = sum(&in_pc);
    Look {
        card: (memory.budget, memory.used),
        pc: (memory.shared_budget, memory.shared_used),
        spilled,
        on_card,
        in_pc,
        parts: Parts {
            apart,
            buffers: buffers.saturating_add(card_heaps),
            pc_own,
            pc_unnamed: memory.shared_used.saturating_sub(pc_own),
        },
        blocks: cut_from,
        below: crate::resource::detail::below(),
        residency: {
            let (low, high) = crate::residency::prioritised();
            (low, high, crate::video::budget_changes())
        },
    }
}

/// Tells `look`, the card's target being `target` bytes: both groups'
/// budgets and use, what a small card keeps free of the budget Windows
/// gives it (`crate::video::kept_free_now`), how far the card's use stands
/// from its target, the spill in all and by priority, the blocks textures
/// are cut from with what their pieces hold, the room lying free and
/// resting in them, the blocks leaving now, those that left and stayed and
/// the textures moved since the start, the levels below the game's choice,
/// the objects given the low and the high residency priority and the
/// budget changes Windows told, Ravana's own memory in the PC group and
/// what none of it names there, the committed buffers under 256 KiB alive
/// and their bytes, and both memories by maker.
pub fn tell(look: &Look, target: u64) {
    let mib = |bytes: u64| bytes >> 20;
    let (card_budget, card_used) = look.card;
    let over = card_used.saturating_sub(target);
    let under = target.saturating_sub(card_used);
    let spilled = look
        .spilled_bytes()
        .map_or_else(|| String::from("unknown"), |bytes| mib(bytes).to_string());
    let blocks = &look.blocks;
    let (small_buffers, small_bytes) = super::small::held();
    tracing::info!(target: "d3d12", card_budget_mib = mib(card_budget), kept_free_mib = mib(crate::video::kept_free_now()), card_used_mib = mib(card_used), target_mib = mib(target), over_target_mib = mib(over), under_target_mib = mib(under), pc_budget_mib = mib(look.pc.0), pc_used_mib = mib(look.pc.1), spilled_mib = %spilled, spilled_by_priority = %told_spill(look.spilled), blocks = blocks.count, blocks_mib = mib(blocks.bytes), held_mib = mib(blocks.held), free_mib = mib(blocks.free), resting_mib = mib(blocks.resting), leaving = blocks.leaving, left = blocks.left.0, stayed = blocks.left.1, moved = blocks.moved.0, moved_mib = mib(blocks.moved.1), below = look.below, low_priority = look.residency.0, high_priority = look.residency.1, budget_changes = look.residency.2, pc_own_mib = mib(look.parts.pc_own), pc_unnamed_mib = mib(look.parts.pc_unnamed), small_buffers, small_buffers_kib = small_bytes >> 10, card = %told(&look.on_card), pc = %told(&look.in_pc), "the card's memory: what fills it and whether it spills");
}

#[cfg(test)]
mod tests;
