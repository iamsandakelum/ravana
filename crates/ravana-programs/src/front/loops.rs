//! Loops entered at more than one block, split until every loop has one
//! header. DXIL only takes reducible control flow; a compiler-rotated loop
//! whose peeled first test jumps into its body is the usual case. The
//! copies run the same instructions, so behaviour is unchanged.

use std::collections::BTreeSet;

use super::FrontError;
use super::graph::{dominates, dominators, reverse_postorder};
use super::ir::Program;

/// Splits the program's loops entered at more than one block.
///
/// # Errors
///
/// Returns a refusal when a multi-entry loop cannot be found for an
/// irreducible edge, or splitting grows the program past four times its
/// blocks and 64.
pub(super) fn split(program: &mut Program) -> Result<(), FrontError> {
    let limit = 4 * program.blocks.len() + 64;
    loop {
        let (order, place) = reverse_postorder(program);
        let dominator = dominators(program, &order, &place);
        let Some(edge_source) = irreducible_edge(program, &order, &place, &dominator) else {
            return Ok(());
        };
        let all: BTreeSet<usize> = (0..program.blocks.len()).collect();
        let found = multi_entry(program, &all);
        let refusal = || FrontError::Refusal {
            offset: program.blocks[edge_source].offset,
            what: "irreducible control flow",
        };
        let Some((region, mut entries)) = found else {
            return Err(refusal());
        };
        if program.blocks.len() >= limit {
            return Err(refusal());
        }
        entries.sort_by_key(|&block| place.get(block).copied().unwrap_or(usize::MAX));
        let (Some(&header), Some(&entry)) = (entries.first(), entries.get(1)) else {
            return Err(refusal());
        };
        copy_entry(program, &region, header, entry);
        program.link();
    }
}

/// The source of an edge `b → s` with `s` no later than `b` in the order
/// that `s` does not dominate: one making the flow irreducible.
fn irreducible_edge(
    program: &Program,
    order: &[usize],
    place: &[usize],
    dominator: &[usize],
) -> Option<usize> {
    order.iter().copied().find(|&block| {
        program.blocks[block].exit.successors().any(|successor| {
            place.get(successor).copied().unwrap_or(usize::MAX) <= place[block]
                && !dominates(dominator, successor, block)
        })
    })
}

/// The blocks of `within` reachable from `start` in one step or more.
fn reach(
    program: &Program,
    within: &BTreeSet<usize>,
    start: usize,
    backward: bool,
) -> BTreeSet<usize> {
    let mut found = BTreeSet::new();
    let mut waiting = vec![start];
    while let Some(block) = waiting.pop() {
        let next: Vec<usize> = if backward {
            program.blocks[block].predecessors.clone()
        } else {
            program.blocks[block].exit.successors().collect()
        };
        for step in next {
            if within.contains(&step) && found.insert(step) {
                waiting.push(step);
            }
        }
    }
    found
}

/// A loop within `within` entered at two blocks or more: its blocks and
/// its entries, found in block order, searching inside single-entry loops
/// with their header taken out.
fn multi_entry(
    program: &Program,
    within: &BTreeSet<usize>,
) -> Option<(BTreeSet<usize>, Vec<usize>)> {
    let mut seen = BTreeSet::new();
    for &start in within {
        if seen.contains(&start) {
            continue;
        }
        let forward = reach(program, within, start, false);
        let backward = reach(program, within, start, true);
        let region: BTreeSet<usize> = forward.intersection(&backward).copied().collect();
        if !region.contains(&start) {
            continue;
        }
        seen.extend(region.iter().copied());
        let entries: Vec<usize> = region
            .iter()
            .copied()
            .filter(|&block| {
                program.blocks[block]
                    .predecessors
                    .iter()
                    .any(|predecessor| !region.contains(predecessor))
            })
            .collect();
        match entries.len() {
            0 => {}
            1 => {
                let mut inner = region.clone();
                inner.remove(&entries[0]);
                if let Some(found) = multi_entry(program, &inner) {
                    return Some(found);
                }
            }
            _ => return Some((region, entries)),
        }
    }
    None
}

/// Copies every block of `region` reachable from `entry` without passing
/// `header`, points the copies at one another, and sends `entry`'s
/// predecessors from outside the region to its copy.
fn copy_entry(program: &mut Program, region: &BTreeSet<usize>, header: usize, entry: usize) {
    let mut copy_of: Vec<Option<usize>> = vec![None; program.blocks.len()];
    let mut stack = vec![entry];
    let mut copied = Vec::new();
    while let Some(block) = stack.pop() {
        if copy_of[block].is_some() {
            continue;
        }
        copy_of[block] = Some(program.blocks.len() + copied.len());
        copied.push(block);
        for successor in program.blocks[block].exit.successors() {
            if successor != header && region.contains(&successor) {
                stack.push(successor);
            }
        }
    }
    for &original in &copied {
        let mut copy = program.blocks[original].clone();
        copy.exit = copy
            .exit
            .retargeted(|to| copy_of.get(to).copied().flatten().unwrap_or(to));
        program.blocks.push(copy);
    }
    let entry_copy = copy_of[entry].unwrap_or(entry);
    let outside: Vec<usize> = program.blocks[entry]
        .predecessors
        .iter()
        .copied()
        .filter(|predecessor| !region.contains(predecessor))
        .collect();
    for predecessor in outside {
        let exit = program.blocks[predecessor].exit;
        program.blocks[predecessor].exit =
            exit.retargeted(|to| if to == entry { entry_copy } else { to });
    }
}
