//! Which steps of a submission are done on the card, and in what order,
//! spec 03's steps on the card: every title copy and fill that flights in
//! the air stop, and every title copy or fill in the way of one done there,
//! as it writes what that one reads or writes, or reads what it writes,
//! so that what stays with the processor writes none of their bytes and
//! reads of them only what comes before them. The steps done on the card
//! are cut into levels, every read of a level before every write: a step
//! that writes what an earlier one reads or writes, or reads what it
//! writes, goes a level after it.

/// The most steps of a submission done on the card.
const MOST: usize = 16_384;

/// What a step of a submission does to title memory, as the plan sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Does {
    /// A title copy done by the processor: its destination, source and
    /// bytes, and whether flights in the air stop it.
    Copy {
        /// The destination.
        to: u64,
        /// The source.
        from: u64,
        /// The bytes.
        length: u64,
        /// Whether flights stop it.
        asked: bool,
    },
    /// A fill of a constant buffer: its source and bytes, whether flights
    /// stop it, and whether table slots alone read it, so that the card can
    /// give it its bytes.
    Fill {
        /// The source.
        from: u64,
        /// The bytes.
        length: u64,
        /// Whether flights stop it.
        asked: bool,
        /// Whether table slots alone read it.
        slots: bool,
    },
    /// A read of title memory at its place that stays with the processor,
    /// vertices expanded.
    Read {
        /// The first address.
        from: u64,
        /// The address past the end.
        to: u64,
        /// Whether flights stop it.
        asked: bool,
    },
    /// A title copy the card does at its place in a list, its destination,
    /// source and bytes.
    Placed {
        /// The destination.
        to: u64,
        /// The source.
        from: u64,
        /// The bytes.
        length: u64,
    },
}

/// Whether `a` and `b` meet.
const fn meet(a: (u64, u64), b: (u64, u64)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

/// The title memory `does` reads and writes as a title copy or a fill, an
/// empty range for what it does not write; none for any other step.
const fn reads_writes(does: &Does) -> Option<((u64, u64), (u64, u64))> {
    match *does {
        Does::Copy {
            to, from, length, ..
        } => Some(((from, from + length), (to, to + length))),
        Does::Fill { from, length, .. } => Some(((from, from + length), (0, 0))),
        Does::Read { .. } | Does::Placed { .. } => None,
    }
}

/// `ranges` and `more` sorted and joined.
fn joined(mut ranges: Vec<(u64, u64)>, more: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.extend(more);
    crate::memory::pieces::join_ranges(&ranges)
}

/// Whether `range` meets any of `ranges`, sorted and joined.
fn touched(ranges: &[(u64, u64)], range: (u64, u64)) -> bool {
    let at = ranges.partition_point(|&(_, end)| end <= range.0);
    range.0 < range.1 && ranges.get(at).is_some_and(|&(start, _)| start < range.1)
}

/// The steps of `does`, by their place, to be done on the card, in order,
/// each with its level, title copies among them when `copies`; or why the
/// submission is refused and waits for the flights.
///
/// # Errors
///
/// Why the steps flights stop cannot all be done on the card: vertices
/// expanded read what flights write, a title copy with copies off, a fill
/// read by more than table slots, a copy onto itself, a copy at its place
/// in a list in the way, or a read left to the processor behind a copy
/// done on the card that writes what it reads.
pub(super) fn plan(does: &[Does], copies: bool) -> Result<Vec<(usize, u32)>, &'static str> {
    let allowed = |step: &Does| match *step {
        Does::Copy { .. } if !copies => {
            Err("a title copy, done on the card with RAVANA_CARD_STEPS=2")
        }
        Does::Fill { slots: false, .. } => Err("a fill something other than table slots reads"),
        _ => Ok(()),
    };
    let has_copy = does.iter().any(|step| matches!(step, Does::Copy { .. }));
    let has_placed = does.iter().any(|step| matches!(step, Does::Placed { .. }));
    let mut taken = vec![false; does.len()];
    let (mut read, mut written) = (Vec::new(), Vec::new());
    let mut more = Vec::new();
    for (index, step) in does.iter().enumerate() {
        match *step {
            Does::Read { asked: true, .. } => {
                return Err("vertices expanded read what flights write");
            }
            Does::Copy { asked: true, .. } | Does::Fill { asked: true, .. } => more.push(index),
            _ => {}
        }
    }
    while !more.is_empty() {
        let (mut reads, mut writes) = (Vec::new(), Vec::new());
        for index in std::mem::take(&mut more) {
            if taken[index] {
                continue;
            }
            allowed(&does[index])?;
            taken[index] = true;
            if let Some((reach, write)) = reads_writes(&does[index]) {
                if write.0 < write.1 && meet(reach, write) {
                    return Err("a title copy onto itself");
                }
                if has_copy || has_placed {
                    reads.push(reach);
                }
                if write.0 < write.1 {
                    writes.push(write);
                }
            }
        }
        read = joined(read, reads);
        written = joined(written, writes);
        if taken.iter().filter(|&&on| on).count() > MOST {
            return Err("too many steps depend on it");
        }
        if !written.is_empty() || has_copy {
            for (index, step) in does.iter().enumerate() {
                if taken[index] || matches!(step, Does::Fill { slots: false, .. }) {
                    continue;
                }
                if let Some((reach, write)) = reads_writes(step)
                    && (touched(&written, reach)
                        || touched(&written, write)
                        || touched(&read, write))
                {
                    more.push(index);
                }
            }
        }
    }
    if has_placed && placed_in_the_way(does, &read, &written) {
        return Err("a title copy at its place in a list reaches what a step on the card does");
    }
    if !written.is_empty() {
        behind_copies(does, &taken)?;
    }
    Ok(levels(does, &taken))
}

/// Whether a title copy at its place in a list writes what the steps done
/// on the card read, `read`, or reaches what they write, `written`.
fn placed_in_the_way(does: &[Does], read: &[(u64, u64)], written: &[(u64, u64)]) -> bool {
    does.iter().any(|step| match *step {
        Does::Placed { to, from, length } => {
            touched(read, (to, to + length))
                || touched(written, (to, to + length))
                || touched(written, (from, from + length))
        }
        _ => false,
    })
}

/// Checks that no step left to the processor reads what a title copy done
/// on the card before it writes, `taken` the steps done there.
///
/// # Errors
///
/// What reads behind such a copy.
fn behind_copies(does: &[Does], taken: &[bool]) -> Result<(), &'static str> {
    let mut behind: Vec<(u64, u64)> = Vec::new();
    for (index, step) in does.iter().enumerate() {
        if taken[index] {
            if let Some((_, write)) = reads_writes(step)
                && write.0 < write.1
            {
                behind = joined(behind, vec![write]);
            }
            continue;
        }
        match *step {
            Does::Read { from, to, .. } if touched(&behind, (from, to)) => {
                return Err("vertices expanded read what a title copy on the card writes");
            }
            Does::Fill { from, length, .. } if touched(&behind, (from, from + length)) => {
                return Err(
                    "a fill left to the processor reads what a title copy on the card writes",
                );
            }
            _ => {}
        }
    }
    Ok(())
}

/// The steps of `does` that `taken` names, in order, each with its level:
/// a title copy goes a level after every earlier step whose writes meet
/// what it reads or writes, or whose reads meet what it writes; a fill a
/// level after every earlier copy that writes what it reads.
fn levels(does: &[Does], taken: &[bool]) -> Vec<(usize, u32)> {
    let mut out: Vec<(usize, u32)> = Vec::new();
    let mut copy_places: Vec<usize> = Vec::new();
    for (index, step) in does.iter().enumerate() {
        if !taken[index] {
            continue;
        }
        let Some((reach, write)) = reads_writes(step) else {
            continue;
        };
        let writes = write.0 < write.1;
        let earlier: Vec<usize> = if writes {
            (0..out.len()).collect()
        } else {
            copy_places.clone()
        };
        let mut level = 0;
        for place in earlier {
            let (before, at) = out[place];
            let Some((earlier_reach, earlier_write)) = reads_writes(&does[before]) else {
                continue;
            };
            if at >= level
                && (meet(earlier_write, reach)
                    || meet(earlier_write, write)
                    || meet(earlier_reach, write))
            {
                level = at + 1;
            }
        }
        if writes {
            copy_places.push(out.len());
        }
        out.push((index, level));
    }
    out
}

#[cfg(test)]
mod tests;
