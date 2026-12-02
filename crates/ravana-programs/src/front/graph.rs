//! Orders over a program's blocks: the reverse postorder of a walk from
//! the entry that takes the successors in exit order (taken, then not
//! taken), and the immediate dominators over it.

use super::ir::Program;

/// The blocks reachable from the entry in reverse postorder, and each
/// block's place in it (`usize::MAX` for blocks not reached).
pub(super) fn reverse_postorder(program: &Program) -> (Vec<usize>, Vec<usize>) {
    let count = program.blocks.len();
    let mut visited = vec![false; count];
    let mut post = Vec::with_capacity(count);
    let mut stack: Vec<(usize, Vec<usize>)> = Vec::new();
    if count > 0 {
        visited[0] = true;
        stack.push((0, successors(program, 0)));
    }
    while let Some((block, pending)) = stack.last_mut() {
        if let Some(next) = (!pending.is_empty()).then(|| pending.remove(0)) {
            if let Some(seen) = visited.get_mut(next)
                && !*seen
            {
                *seen = true;
                let more = successors(program, next);
                stack.push((next, more));
            }
        } else {
            post.push(*block);
            stack.pop();
        }
    }
    post.reverse();
    let mut place = vec![usize::MAX; count];
    for (index, &block) in post.iter().enumerate() {
        if let Some(slot) = place.get_mut(block) {
            *slot = index;
        }
    }
    (post, place)
}

/// The successors of `block`, in exit order.
fn successors(program: &Program, block: usize) -> Vec<usize> {
    program
        .blocks
        .get(block)
        .map_or_else(Vec::new, |block| block.exit.successors().collect())
}

/// The immediate dominator of each block by intersection over the reverse
/// postorder `order` with places `place`; `usize::MAX` for blocks not
/// reached. The entry is its own.
pub(super) fn dominators(program: &Program, order: &[usize], place: &[usize]) -> Vec<usize> {
    let mut dominator = vec![usize::MAX; program.blocks.len()];
    let Some(&entry) = order.first() else {
        return dominator;
    };
    dominator[entry] = entry;
    let mut changed = true;
    while changed {
        changed = false;
        for &block in order.iter().skip(1) {
            let mut found = usize::MAX;
            for &predecessor in &program.blocks[block].predecessors {
                if dominator
                    .get(predecessor)
                    .is_none_or(|&known| known == usize::MAX)
                {
                    continue;
                }
                found = if found == usize::MAX {
                    predecessor
                } else {
                    intersect(&dominator, place, predecessor, found)
                };
            }
            if found != usize::MAX && dominator[block] != found {
                dominator[block] = found;
                changed = true;
            }
        }
    }
    dominator
}

/// The nearest common dominator of `a` and `b`.
fn intersect(dominator: &[usize], place: &[usize], a: usize, b: usize) -> usize {
    let (mut a, mut b) = (a, b);
    while a != b {
        while place[a] > place[b] {
            a = dominator[a];
        }
        while place[b] > place[a] {
            b = dominator[b];
        }
    }
    a
}

/// Whether `ancestor` dominates `block`: it lies on `block`'s dominator
/// chain up to the entry.
pub(super) fn dominates(dominator: &[usize], ancestor: usize, block: usize) -> bool {
    let mut at = block;
    loop {
        if at == ancestor {
            return true;
        }
        let up = dominator.get(at).copied().unwrap_or(usize::MAX);
        if up == usize::MAX || up == at {
            return false;
        }
        at = up;
    }
}
