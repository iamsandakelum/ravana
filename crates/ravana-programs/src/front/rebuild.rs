//! A program form edited and made again: its joins and values taken out,
//! so an edit sees registers alone, the edit made on its blocks, the blocks
//! no longer reached dropped, and the form linked, split and renamed as the
//! build leaves a fresh one.

use super::FrontError;
use super::ir::{Block, Exit, Program, Value};

/// `program` with `edit` made on its blocks, in the program form anew.
///
/// # Errors
///
/// Returns the edit's reason as a refusal at byte 0, a branch to the
/// entry, or the loop split's refusal.
pub(crate) fn rebuilt(
    program: &Program,
    edit: impl FnOnce(&mut Vec<Block>) -> Result<(), &'static str>,
) -> Result<Program, FrontError> {
    let mut blocks = program.blocks.clone();
    for block in &mut blocks {
        block.phis.clear();
        block.predecessors.clear();
        for op in &mut block.ops {
            for (_, value) in op.reads.iter_mut().chain(op.writes.iter_mut()) {
                *value = Value::UNSET;
            }
        }
    }
    edit(&mut blocks).map_err(|what| FrontError::Refusal { offset: 0, what })?;
    drop_unreachable(&mut blocks);
    let mut made = Program {
        wave64: program.wave64,
        vgprs: program.vgprs,
        blocks,
        inputs: Vec::new(),
        values: 0,
    };
    made.link();
    if made
        .blocks
        .first()
        .is_some_and(|block| !block.predecessors.is_empty())
    {
        return Err(FrontError::Refusal {
            offset: 0,
            what: "a branch to the program entry",
        });
    }
    super::loops::split(&mut made)?;
    super::ssa::rename(&mut made);
    Ok(made)
}

/// Takes out the blocks the entry no longer reaches, the others kept in
/// order with their exits renumbered.
pub(crate) fn drop_unreachable(blocks: &mut Vec<Block>) {
    let mut seen = vec![false; blocks.len()];
    let mut waiting = vec![0_usize];
    if let Some(first) = seen.first_mut() {
        *first = true;
    }
    while let Some(block) = waiting.pop() {
        let Some(exit) = blocks.get(block).map(|block| block.exit) else {
            continue;
        };
        for next in exit.successors() {
            if let Some(flag) = seen.get_mut(next)
                && !*flag
            {
                *flag = true;
                waiting.push(next);
            }
        }
    }
    let mut renumbered = vec![usize::MAX; blocks.len()];
    let mut count = 0;
    for (block, &kept) in seen.iter().enumerate() {
        if kept {
            renumbered[block] = count;
            count += 1;
        }
    }
    let old = std::mem::take(blocks);
    for (block, mut body) in old.into_iter().enumerate() {
        if !seen[block] {
            continue;
        }
        body.exit = match body.exit {
            Exit::End | Exit::Indirect => body.exit,
            exit => exit.retargeted(|to| renumbered.get(to).copied().unwrap_or(usize::MAX)),
        };
        blocks.push(body);
    }
}
