//! A program's basic blocks: runs of instructions entered only at their
//! start, each ending at a branch, at the end of the program, or before an
//! instruction a branch lands on; and what makes their control flow
//! reducible, as DXIL requires, where the console's compiler entered a loop
//! in the middle. A loop no branch leaves, which would hang the console's
//! card, ends the program where it would go round again, as DXIL wants a
//! way out of every loop.

use std::collections::{BTreeSet, HashMap};

use crate::isa::{Flow, Instruction, flow_in};

/// How a basic block ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Exit {
    /// Into the next block.
    Fall(usize),
    /// To a block, unconditionally.
    Jump(usize),
    /// To `taken` when the last instruction's condition holds, else to
    /// `fall`.
    Branch {
        /// The branch's target.
        taken: usize,
        /// The next block.
        fall: usize,
    },
    /// The program ends.
    End,
}

/// A basic block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BasicBlock {
    /// Its first instruction's index.
    pub(crate) start: usize,
    /// The index after its last instruction.
    pub(crate) end: usize,
    /// How it ends.
    pub(crate) exit: Exit,
    /// The blocks that come to it.
    pub(crate) predecessors: Vec<usize>,
    /// Whether it ends the program in place of going round again a loop no
    /// branch leaves.
    pub(crate) endless: bool,
}

impl BasicBlock {
    /// The blocks it goes to.
    pub(crate) fn successors(&self) -> Vec<usize> {
        match self.exit {
            Exit::Fall(next) | Exit::Jump(next) => vec![next],
            Exit::Branch { taken, fall } => vec![taken, fall],
            Exit::End => Vec::new(),
        }
    }
}

/// The blocks reached from `start` without going through `stop`.
pub(crate) fn region(blocks: &[BasicBlock], start: usize, stop: usize) -> Vec<bool> {
    let mut inside = vec![false; blocks.len()];
    let mut pending = vec![start];
    while let Some(at) = pending.pop() {
        if at == stop || inside[at] {
            continue;
        }
        inside[at] = true;
        pending.extend(blocks[at].successors());
    }
    inside
}

/// Whether every path from `start` comes to `join` without ending.
fn closes(blocks: &[BasicBlock], start: usize, join: usize) -> bool {
    let inside = region(blocks, start, join);
    blocks
        .iter()
        .zip(&inside)
        .filter(|&(_, &inside)| inside)
        .all(|(block, _)| {
            block.exit != Exit::End
                && block
                    .successors()
                    .iter()
                    .all(|&next| inside[next] || next == join)
        })
}

/// The first block every path from `a` and from `b` comes to.
pub(crate) fn join(blocks: &[BasicBlock], a: usize, b: usize) -> Option<usize> {
    let (from_a, from_b) = (region(blocks, a, usize::MAX), region(blocks, b, usize::MAX));
    (0..blocks.len())
        .filter(|&at| from_a[at] && from_b[at])
        .find(|&at| closes(blocks, a, at) && closes(blocks, b, at))
}

/// The blocks of `instructions`, decoded and ordered by offset; the first
/// block is the entry, and a loop no branch leaves ends where it would go
/// round again.
pub(crate) fn blocks(instructions: &[Instruction]) -> Vec<BasicBlock> {
    let index_of = |target: isize| {
        instructions
            .binary_search_by_key(&target, |instruction| {
                (instruction.offset as usize).cast_signed()
            })
            .ok()
    };
    let mut leaders = BTreeSet::from([0]);
    for (at, instruction) in instructions.iter().enumerate() {
        match flow_in(instructions, at) {
            Flow::Jump(target) | Flow::Branch(target) => {
                leaders.extend(index_of(target));
                leaders.insert(at + 1);
            }
            Flow::Stop => {
                leaders.insert(at + 1);
            }
            Flow::Next => {
                let contiguous = instructions
                    .get(at + 1)
                    .is_none_or(|next| next.offset as usize == instruction.next());
                if !contiguous {
                    leaders.insert(at + 1);
                }
            }
        }
    }
    let starts: Vec<usize> = leaders
        .into_iter()
        .filter(|&at| at < instructions.len())
        .collect();
    let block_of = |at: usize| starts.binary_search(&at).ok();
    let mut found: Vec<BasicBlock> = Vec::with_capacity(starts.len());
    for (number, &start) in starts.iter().enumerate() {
        let end = starts
            .get(number + 1)
            .copied()
            .unwrap_or(instructions.len());
        let last = &instructions[end - 1];
        let following = (end < instructions.len()
            && instructions[end].offset as usize == last.next())
        .then_some(number + 1);
        let exit = match flow_in(instructions, end - 1) {
            Flow::Next => following.map_or(Exit::End, Exit::Fall),
            Flow::Stop => Exit::End,
            Flow::Jump(target) => index_of(target)
                .and_then(block_of)
                .map_or(Exit::End, Exit::Jump),
            Flow::Branch(target) => match (index_of(target).and_then(block_of), following) {
                (Some(taken), Some(fall)) => Exit::Branch { taken, fall },
                (Some(taken), None) => Exit::Jump(taken),
                (None, Some(fall)) => Exit::Fall(fall),
                (None, None) => Exit::End,
            },
        };
        found.push(BasicBlock {
            start,
            end,
            exit,
            predecessors: Vec::new(),
            endless: false,
        });
    }
    for number in 0..found.len() {
        for successor in found[number].successors() {
            found[successor].predecessors.push(number);
        }
    }
    unhang(&mut found);
    found
}

/// Ends the program in a block of each loop no branch leaves, one that
/// jumps back to where the loop is entered if one does: a fallback for
/// code that, as its bytes say, would go round forever and hang the
/// console's card (the last far jumps of three ray-tracing programs land
/// 8 bytes before where their copies land), so the game never runs it.
/// [`Translation::endless`](super::Translation::endless) names such jumps,
/// which the runtime logs once per program.
fn unhang(blocks: &mut [BasicBlock]) {
    let edges: Vec<Vec<usize>> = blocks.iter().map(BasicBlock::successors).collect();
    let found = components(&vec![true; blocks.len()], &edges);
    let mut component_of = vec![0; blocks.len()];
    for (number, component) in found.iter().enumerate() {
        for &node in component {
            component_of[node] = number;
        }
    }
    for (number, component) in found.iter().enumerate() {
        let closed = component.iter().all(|&node| {
            !edges[node].is_empty() && edges[node].iter().all(|&next| component_of[next] == number)
        });
        if !closed {
            continue;
        }
        let entered = |node: usize| {
            node == 0
                || blocks[node]
                    .predecessors
                    .iter()
                    .any(|&from| component_of[from] != number)
        };
        let cut = component
            .iter()
            .copied()
            .filter(|&node| matches!(blocks[node].exit, Exit::Fall(_) | Exit::Jump(_)))
            .max_by_key(|&node| entered(edges[node][0]));
        if let Some(node) = cut {
            let next = edges[node][0];
            blocks[next].predecessors.retain(|&from| from != node);
            blocks[node].exit = Exit::End;
            blocks[node].endless = true;
        }
    }
}

/// The prologue, as the predecessor of the first block.
pub(crate) const PROLOGUE: usize = usize::MAX;

/// A block giving a loop entered at several blocks one entry: edges into
/// those blocks come to it instead, each setting a selector it switches on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Dispatcher {
    /// The blocks it goes to, by selector value.
    pub(crate) targets: Vec<usize>,
}

/// The dispatchers that make a program's control flow reducible.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Reducible {
    /// The dispatchers.
    pub(crate) dispatchers: Vec<Dispatcher>,
    /// The edges that go through a dispatcher, by their source and target
    /// blocks: the dispatcher and the selector value.
    pub(crate) redirected: HashMap<(usize, usize), (usize, u32)>,
}

/// The dispatchers that make the control flow of `blocks` reducible, one
/// for each loop entered at more than one block; `None` when such loops
/// share entries with loops around them.
pub(crate) fn reducible(blocks: &[BasicBlock]) -> Option<Reducible> {
    let mut found = Reducible::default();
    let mut pending = vec![(0..blocks.len()).collect::<Vec<_>>()];
    while let Some(nodes) = pending.pop() {
        let mut inside = vec![false; blocks.len()];
        for &node in &nodes {
            inside[node] = true;
        }
        let edges: Vec<Vec<usize>> = blocks
            .iter()
            .enumerate()
            .map(|(from, block)| {
                block
                    .successors()
                    .into_iter()
                    .filter(|&to| !found.redirected.contains_key(&(from, to)))
                    .collect()
            })
            .collect();
        for component in components(&inside, &edges) {
            if component.len() < 2 {
                continue;
            }
            let entries = found.entries(blocks, &component);
            match entries.as_slice() {
                [] => {}
                [header] => pending.push(
                    component
                        .into_iter()
                        .filter(|node| node != header)
                        .collect(),
                ),
                _ => {
                    found.dispatch(blocks, entries)?;
                    pending.push(component);
                }
            }
        }
    }
    Some(found)
}

impl Reducible {
    /// The blocks of loop `component` that control enters from outside it.
    fn entries(&self, blocks: &[BasicBlock], component: &[usize]) -> Vec<usize> {
        let mut inside = vec![false; blocks.len()];
        for &node in component {
            inside[node] = true;
        }
        component
            .iter()
            .copied()
            .filter(|&node| {
                let first = node == 0 && !self.redirected.contains_key(&(PROLOGUE, 0));
                let from_outside = blocks[node]
                    .predecessors
                    .iter()
                    .any(|&from| !inside[from] && !self.redirected.contains_key(&(from, node)));
                let dispatched = self
                    .dispatchers
                    .iter()
                    .any(|dispatcher| dispatcher.targets.contains(&node));
                first || from_outside || dispatched
            })
            .collect()
    }

    /// Adds a dispatcher for `entries` and sends every edge into them
    /// through it; `None` when one is already a dispatcher's target.
    fn dispatch(&mut self, blocks: &[BasicBlock], entries: Vec<usize>) -> Option<()> {
        if self.dispatchers.iter().any(|dispatcher| {
            dispatcher
                .targets
                .iter()
                .any(|target| entries.contains(target))
        }) {
            return None;
        }
        let dispatcher = self.dispatchers.len();
        for (&entry, selector) in entries.iter().zip(0_u32..) {
            for &from in &blocks[entry].predecessors {
                self.redirected
                    .insert((from, entry), (dispatcher, selector));
            }
            if entry == 0 {
                self.redirected
                    .insert((PROLOGUE, 0), (dispatcher, selector));
            }
        }
        self.dispatchers.push(Dispatcher { targets: entries });
        Some(())
    }
}

/// The strongly connected components of the nodes `inside` marks, along
/// `edges` (each node's successors), by Tarjan's algorithm without
/// recursion.
fn components(inside: &[bool], edges: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let count = inside.len();
    let mut index = vec![usize::MAX; count];
    let mut low = vec![0; count];
    let mut on_stack = vec![false; count];
    let mut stack = Vec::new();
    let mut found = Vec::new();
    let mut next = 0;
    for root in 0..count {
        if !inside[root] || index[root] != usize::MAX {
            continue;
        }
        let mut calls = vec![(root, 0_usize)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&(node, position)) = calls.last() {
            if let Some(&target) = edges[node].get(position) {
                if let Some(call) = calls.last_mut() {
                    call.1 += 1;
                }
                if !inside[target] {
                    continue;
                }
                if index[target] == usize::MAX {
                    index[target] = next;
                    low[target] = next;
                    next += 1;
                    stack.push(target);
                    on_stack[target] = true;
                    calls.push((target, 0));
                } else if on_stack[target] {
                    low[node] = low[node].min(index[target]);
                }
                continue;
            }
            calls.pop();
            if let Some(&(parent, _)) = calls.last() {
                low[parent] = low[parent].min(low[node]);
            }
            if low[node] == index[node] {
                let mut component = Vec::new();
                while let Some(member) = stack.pop() {
                    on_stack[member] = false;
                    component.push(member);
                    if member == node {
                        break;
                    }
                }
                found.push(component);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{Exit, PROLOGUE, blocks, reducible};
    use crate::isa::decode;
    use crate::signature::Signatures;
    use crate::translate::run::{
        LITERAL, addresses, compute, inline, results, run, sop1, sop2, sopc, sopp, store, stored,
        v, vop1, vop2,
    };
    use crate::translate::translate;

    /// A program counting to three in a loop that a far jump closes, then
    /// jumping far over code that would undo the count, storing it.
    fn far_jumping() -> Vec<u32> {
        let mut words = addresses().to_vec();
        words.extend([
            vop1("v_mov_b32", 1, inline(1)),
            sop1("s_mov_b32", 12, inline(0)),
            vop2("v_add_nc_u32", 1, inline(1), v(1)),
            sop2("s_add_u32", 12, 12, inline(1)),
            sopc("s_cmp_ge_u32", 12, inline(3)),
            sopp("s_cbranch_scc1", 5),
            sop1("s_getpc_b64", 10, 0),
            sop2("s_sub_u32", 10, 10, LITERAL),
            20,
            sop2("s_subb_u32", 11, 11, inline(0)),
            sop1("s_setpc_b64", 0, 10),
            sop1("s_getpc_b64", 10, 0),
            sop2("s_add_u32", 10, LITERAL, 10),
            20,
            sop2("s_addc_u32", 11, inline(0), 11),
            sop1("s_setpc_b64", 0, 10),
            vop1("v_mov_b32", 1, inline(0)),
        ]);
        words.extend(store(1, 0));
        words.push(sopp("s_endpgm", 0));
        words
    }

    /// Far jumps, back and forward, end their blocks as jumps to their
    /// targets, and the code they jump over is never decoded.
    #[test]
    fn takes_far_jumps() {
        let code: Vec<u8> = far_jumping()
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let instructions = decode(&code).unwrap();
        assert!(
            instructions
                .iter()
                .all(|instruction| instruction.offset != 76)
        );
        let found = blocks(&instructions);
        let start = |offset: u32| {
            found
                .iter()
                .position(|block| instructions[block.start].offset == offset)
                .unwrap()
        };
        let exits: Vec<(u32, Exit)> = found
            .iter()
            .map(|block| (instructions[block.start].offset, block.exit))
            .collect();
        assert!(exits.contains(&(36, Exit::Jump(start(20)))), "{exits:?}");
        assert!(exits.contains(&(56, Exit::Jump(start(80)))), "{exits:?}");
    }

    /// The far jumps run as the console runs them.
    #[test]
    fn runs_far_jumps() {
        let program = compute(&far_jumping(), false, 32, 0);
        let Some(memory) = run(&program, 1, &[crate::translate::run::BASE, 0], &[0; 32]) else {
            return;
        };
        assert!(memory.iter().all(|&value| value == 4), "{memory:?}");
    }

    /// A conditional branch splits the program into a diamond's blocks.
    #[test]
    fn splits_at_branches() {
        let words = [
            0xBF88_0002_u32,
            0x7E00_0280,
            0xBF82_0001,
            0x7E00_0281,
            0xBF81_0000,
        ];
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let found = blocks(&decode(&code).unwrap());
        let exits: Vec<Exit> = found.iter().map(|block| block.exit).collect();
        assert_eq!(
            exits,
            [
                Exit::Branch { taken: 2, fall: 1 },
                Exit::Jump(3),
                Exit::Fall(3),
                Exit::End
            ]
        );
        assert_eq!(found[3].predecessors, [1, 2]);
    }

    /// A loop entered at two blocks gets a dispatcher that every edge into
    /// them goes through, the loop's own edges included.
    #[test]
    fn dispatches_loops_entered_twice() {
        let words = [
            0xBF84_0002_u32,
            0xBF80_0000,
            0xBF80_0000,
            0xBF85_FFFD,
            0xBF81_0000,
        ];
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let found = blocks(&decode(&code).unwrap());
        let reducible = reducible(&found).unwrap();
        assert_eq!(reducible.dispatchers.len(), 1);
        let mut targets = reducible.dispatchers[0].targets.clone();
        targets.sort_unstable();
        assert_eq!(targets, [1, 2]);
        for edge in [(0, 1), (0, 2), (1, 2), (2, 1)] {
            assert!(reducible.redirected.contains_key(&edge), "{edge:?}");
        }
        assert!(!reducible.redirected.contains_key(&(PROLOGUE, 0)));
    }

    /// Stores 7 to slot 0 and ends when `s2` is not 1, else goes round a
    /// loop no branch leaves, adding 1 and storing to slot 1 each time.
    fn never_left() -> Vec<u32> {
        let mut words = addresses().to_vec();
        words.extend([
            vop1("v_mov_b32", 1, inline(7)),
            sopc("s_cmp_eq_u32", 2, inline(1)),
            sopp("s_cbranch_scc0", 1),
            sopp("s_branch", 3),
        ]);
        words.extend(store(1, 0));
        words.push(sopp("s_endpgm", 0));
        words.push(vop2("v_add_nc_u32", 1, inline(1), v(1)));
        words.extend(store(1, 1));
        words.push(sopp("s_branch", 0xFFF8));
        words
    }

    /// The jump back into a loop no branch leaves ends the program instead,
    /// and only the block before the loop comes to its entry.
    #[test]
    fn ends_loops_never_left() {
        let code: Vec<u8> = never_left()
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let found = blocks(&decode(&code).unwrap());
        let exits: Vec<Exit> = found.iter().map(|block| block.exit).collect();
        assert_eq!(
            exits,
            [
                Exit::Branch { taken: 2, fall: 1 },
                Exit::Jump(3),
                Exit::End,
                Exit::End
            ]
        );
        assert_eq!(found[1].predecessors, [0]);
    }

    /// The program validates and runs as on the console up to the loop,
    /// where the wave goes round once and ends.
    #[test]
    fn runs_up_to_a_loop_never_left() {
        let program = compute(&never_left(), false, 32, 0);
        let translation = translate(&program, &Signatures::default()).unwrap();
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
        for (entered, expected) in [(0, [7, 0]), (1, [0, 8])] {
            let Some(memory) = results(&never_left(), false, &[entered]) else {
                return;
            };
            for (slot, value) in expected.into_iter().enumerate() {
                assert!(
                    stored(&memory, slot, 32).iter().all(|&got| got == value),
                    "s2 = {entered}, slot {slot}: {:?}",
                    stored(&memory, slot, 32)
                );
            }
        }
    }
}
