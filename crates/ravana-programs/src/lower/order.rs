//! The order of LDS accesses between the two host waves that run one
//! console wave. The console runs a wave's lanes in step, so an LDS write
//! is seen by every later read; two host waves keep that order only where
//! they meet between two accesses of which one writes. The program is cut
//! at its barriers into pieces joined by the edges between blocks. A read
//! or atomic with no plain write near it, in its piece or one reaching it
//! or reached from it, reads what was written before the last barrier or
//! what only atomics change, in an order the console's waves may take too:
//! it needs no meeting, nor does a plain write with nothing near it in a
//! piece that does not reach itself. A read near an atomic may see the two
//! halves differ. Atomics in a loop no plain access leads into or stands in
//! take a fence instead of a meeting: host waves leave such loops at
//! different rounds and would meet at different barriers. Where accesses
//! sit in blocks not every lane runs, the halves meet around the regions
//! of such blocks instead, when no region both reads and writes; an atomic
//! counts as both, or in the last resort as a write alone.

use crate::front::ir::{Op, Program, Site};
use crate::hash::FastSet;
use crate::isa::Encoding;
use crate::lanes::form::LaneExit;

/// What an LDS access does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// A read.
    Read,
    /// A plain write.
    Write,
    /// An atomic, which reads and writes.
    Atomic,
}

/// What the order of a program's LDS accesses allows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct LdsOrder {
    /// The accesses that need no meeting.
    pub(super) unordered: FastSet<Site>,
    /// Of those, the reads the two halves may see differently, an atomic
    /// near them.
    pub(super) unstable: FastSet<Site>,
    /// The atomics in loops no plain read or write leads into or stands
    /// in, which take a fence instead of a meeting.
    pub(super) looped: FastSet<Site>,
    /// The accesses of a program whose console waves each run as one host
    /// wave that take a fence of the memory the group shares before them.
    pub(super) fenced: FastSet<Site>,
}

/// What a program whose halves meet around a region holding LDS atomics
/// in the last resort may give a lane otherwise than the console: the
/// atomics count as writes alone, so the halves do not meet between them
/// and the region's writes.
pub(super) const ATOMICS_AS_WRITES: &str =
    "LDS atomics of a region not every lane runs met around as writes alone";

/// How a meeting plan counts an LDS atomic in a region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Atomics {
    /// As a read and a write, as it gives back what it found.
    Both,
    /// As a write alone, so a region of atomics and plain writes is met
    /// around.
    Writes,
}

/// Where the halves meet around the regions of blocks not every lane
/// runs that hold LDS accesses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MeetingPlan {
    /// Whether the halves meet at each block's start.
    pub(super) start: Vec<bool>,
    /// Whether they meet before each block's exit.
    pub(super) exit: Vec<bool>,
}

/// What the LDS access `op` does, none for another instruction, the global
/// data share, a swizzle or a permute.
fn access(op: &Op) -> Option<Access> {
    let name = op.machine.name();
    let gds = op.fields.memory.is_some_and(|memory| memory.flags.gds);
    if op.machine.encoding != Encoding::Ds
        || gds
        || name.starts_with("ds_swizzle")
        || name.contains("permute")
    {
        return None;
    }
    Some(if name.starts_with("ds_read") {
        Access::Read
    } else if name.starts_with("ds_write") {
        Access::Write
    } else {
        Access::Atomic
    })
}

/// Whether `op` is an LDS access whose order between the halves can
/// matter: any but a swizzle, a permute or one of the global data share.
pub(super) fn orders(op: &Op) -> bool {
    access(op).is_some()
}

/// The blocks a lane leaving by `exit` may go to.
fn successors(exit: &LaneExit) -> Vec<usize> {
    match *exit {
        LaneExit::Jump(to) => vec![to],
        LaneExit::Branch {
            taken, not_taken, ..
        } => vec![taken, not_taken],
        LaneExit::End | LaneExit::Indirect => Vec::new(),
    }
}

/// The pieces of a program cut at its barriers.
struct Pieces {
    /// Each piece's successors.
    next: Vec<Vec<usize>>,
    /// Each piece's predecessors.
    previous: Vec<Vec<usize>>,
    /// Each piece's accesses, with what they do.
    accesses: Vec<Vec<(Site, Access)>>,
}

impl Pieces {
    /// The pieces of `program`, its blocks leaving by `exits`.
    fn of(program: &Program, exits: &[LaneExit]) -> Self {
        let mut first = Vec::with_capacity(program.blocks.len());
        let mut count = 0;
        for block in &program.blocks {
            first.push(count);
            count += 1 + block
                .ops
                .iter()
                .filter(|op| op.machine.name() == "s_barrier")
                .count();
        }
        let mut next = vec![Vec::new(); count];
        let mut previous = vec![Vec::new(); count];
        let mut accesses = vec![Vec::new(); count];
        for (block, body) in program.blocks.iter().enumerate() {
            let mut piece = first[block];
            for (place, op) in body.ops.iter().enumerate() {
                if op.machine.name() == "s_barrier" {
                    piece += 1;
                } else if let Some(kind) = access(op) {
                    accesses[piece].push((Site { block, op: place }, kind));
                }
            }
            for to in exits.get(block).map_or_default(successors) {
                if let Some(&entry) = first.get(to)
                    && !next[piece].contains(&entry)
                {
                    next[piece].push(entry);
                    previous[entry].push(piece);
                }
            }
        }
        Self {
            next,
            previous,
            accesses,
        }
    }

    /// The pieces reached from `piece` along `edges`, itself only where a
    /// path comes back to it.
    fn reached(edges: &[Vec<usize>], piece: usize) -> FastSet<usize> {
        let mut seen = FastSet::default();
        let mut pending = edges[piece].clone();
        while let Some(at) = pending.pop() {
            if seen.insert(at) {
                pending.extend(edges[at].iter().copied());
            }
        }
        seen
    }
}

/// The order of `program`'s LDS accesses, its blocks leaving by `exits`;
/// nothing allowed where a block leaves by an address in registers.
pub(super) fn lds_order(program: &Program, exits: &[LaneExit]) -> LdsOrder {
    let mut order = LdsOrder::default();
    if exits.iter().any(|exit| matches!(exit, LaneExit::Indirect)) {
        return order;
    }
    let pieces = Pieces::of(program, exits);
    for (piece, held) in pieces.accesses.iter().enumerate() {
        if held.is_empty() {
            continue;
        }
        let forward = Pieces::reached(&pieces.next, piece);
        let backward = Pieces::reached(&pieces.previous, piece);
        let cycles = forward.contains(&piece);
        let near: Vec<(Site, Access)> = forward
            .union(&backward)
            .filter(|&&other| other != piece)
            .chain(std::iter::once(&piece))
            .flat_map(|&other| pieces.accesses[other].iter().copied())
            .collect();
        let write_near = near.iter().any(|&(_, kind)| kind == Access::Write);
        let atomic_near = near.iter().any(|&(_, kind)| kind == Access::Atomic);
        let looped = cycles
            && held
                .iter()
                .chain(backward.iter().flat_map(|&other| &pieces.accesses[other]))
                .all(|&(_, kind)| kind == Access::Atomic);
        for &(site, kind) in held {
            if looped {
                order.looped.insert(site);
            }
            let ordered = match kind {
                Access::Read | Access::Atomic => write_near,
                Access::Write => cycles || near.iter().any(|&(other, _)| other != site),
            };
            if !ordered {
                order.unordered.insert(site);
                if kind == Access::Read && atomic_near {
                    order.unstable.insert(site);
                }
            }
        }
    }
    order
}

/// The LDS accesses of `program`, its blocks leaving by `exits`, whose
/// order matters within a console wave, as [`lds_order`] finds it: a
/// read or atomic with a plain write near it, a write with another access
/// near it or in a piece that reaches itself, and a read with an atomic
/// near it. The console runs a wave's lanes in step, so one lane's write
/// is seen by another lane's later read with no barrier between; a host
/// wave holding the console wave keeps that order only where a fence of
/// the memory the group shares stands before each of them.
pub(super) fn wave_ordered(program: &Program, exits: &[LaneExit]) -> FastSet<Site> {
    let order = lds_order(program, exits);
    program
        .blocks
        .iter()
        .enumerate()
        .flat_map(|(block, body)| {
            body.ops
                .iter()
                .enumerate()
                .filter(|(_, op)| access(op).is_some())
                .map(move |(op, _)| Site { block, op })
        })
        .filter(|site| !order.unordered.contains(site) || order.unstable.contains(site))
        .collect()
}

/// Where the halves of `program` meet around the regions of blocks not
/// every lane runs, `every` saying which do, that hold LDS accesses not in
/// `unordered`, its blocks leaving by `exits`: before the exit of a block
/// every lane runs into such a region, and at the start of one entered from
/// such a region; blocks not every lane runs that an edge joins form one
/// region. An atomic counts as `atomics` says. None when a region both
/// reads and writes, as the halves cannot meet inside it.
pub(super) fn meeting_plan(
    program: &Program,
    exits: &[LaneExit],
    every: &[bool],
    unordered: &FastSet<Site>,
    atomics: Atomics,
) -> Option<MeetingPlan> {
    let count = program.blocks.len();
    let inside = |block: usize| block < count && !every.get(block).copied().unwrap_or(false);
    let mut parent: Vec<usize> = (0..count).collect();
    for block in 0..count {
        if !inside(block) {
            continue;
        }
        for to in exits.get(block).map_or_default(successors) {
            if inside(to) {
                let (a, b) = (root(&mut parent, block), root(&mut parent, to));
                parent[a] = b;
            }
        }
    }
    let mut reads = vec![false; count];
    let mut writes = vec![false; count];
    for (block, body) in program.blocks.iter().enumerate() {
        if !inside(block) {
            continue;
        }
        let region = root(&mut parent, block);
        for (place, op) in body.ops.iter().enumerate() {
            let Some(kind) = access(op) else {
                continue;
            };
            if unordered.contains(&Site { block, op: place }) {
                continue;
            }
            reads[region] |= match kind {
                Access::Read => true,
                Access::Write => false,
                Access::Atomic => atomics == Atomics::Both,
            };
            writes[region] |= kind != Access::Read;
        }
    }
    let regions: Vec<Option<usize>> = (0..count)
        .map(|block| inside(block).then(|| root(&mut parent, block)))
        .collect();
    if regions
        .iter()
        .flatten()
        .any(|&region| reads[region] && writes[region])
    {
        return None;
    }
    let accessed = |block: usize| {
        regions
            .get(block)
            .copied()
            .flatten()
            .is_some_and(|region| reads[region] || writes[region])
    };
    let mut plan = MeetingPlan {
        start: vec![false; count],
        exit: vec![false; count],
    };
    for (block, exit) in exits.iter().enumerate().take(count) {
        for to in successors(exit) {
            if regions[block].is_none() && accessed(to) {
                plan.exit[block] = true;
            }
            if accessed(block) && regions.get(to).is_some_and(Option::is_none) {
                plan.start[to] = true;
            }
        }
    }
    Some(plan)
}

/// The root of `block`'s set in the union-find `parent`, the path to it
/// halved on the way.
fn root(parent: &mut [usize], mut block: usize) -> usize {
    while parent[block] != block {
        parent[block] = parent[parent[block]];
        block = parent[block];
    }
    block
}

#[cfg(test)]
mod tests;
