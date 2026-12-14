//! A change of a token's level set: the hand-out's, of the levels from its
//! first on, or one a new first level opens. Each has a texture of its own
//! holding its levels from its first, every slice, and brings the levels
//! the token did not hold before it. It is complete once issued with every
//! buffer read for it landed and detiled, and a token's changes complete in
//! the order they were opened: at completion the levels it keeps are copied
//! on the card from the texture the token shows, its texture becomes the
//! token's, and it enters the store when it holds every piece of its
//! levels. A change the store answered reads nothing and shows the store's
//! texture in its turn. With `RAVANA_WHOLE_LEVELS_STAY` a change that
//! misses pieces of its levels, a read that failed or brought part of an
//! array's slices or of a volume, or kept levels the texture shown lacks,
//! never takes the place of a complete texture: the token's texture stays
//! as it was, at the detail it had, rather than showing levels or slices
//! never uploaded.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::detile::{self, Levels, Shape};
use super::ops::{Op, Showing};
use super::record::{Hashes, Name, Record};
use super::{Count, Missing, Premise, Reach};

/// A change of a token's level set.
#[derive(Debug)]
pub(super) struct Change {
    /// Its number among the token's changes.
    pub(super) id: u64,
    /// The first title level the token holds once it is complete.
    pub(super) first: u32,
    /// The title levels it brings, `[from, to)`: those the token did not
    /// hold before it, none for a drop.
    pub(super) new: (u32, u32),
    /// Its texture; none where no shape takes the description.
    pub(super) levels: Option<Arc<Levels>>,
    /// Its buffers not yet landed and detiled.
    pub(super) open: u32,
    /// Whether every read of it was asked for.
    pub(super) issued: bool,
    /// The pieces its buffers brought, by title level and slice.
    pub(super) done: BTreeSet<(u32, u32)>,
    /// The name of its texture, when the token's content has one.
    pub(super) name: Option<Name>,
    /// Whether the store answered it: it is one of its texture's users and
    /// reads nothing, but with the store's check.
    pub(super) found: bool,
    /// With the store's check, the hashes of the pieces its buffers
    /// brought, by title level and slice.
    pub(super) hashes: Hashes,
}

/// Opens a change of `record` to the levels from `first` on, bringing the
/// levels `new`: with the store's texture of its name when keeping and the
/// store has it, else a texture of its own.
pub(super) fn open(record: &mut Record, reach: &mut Reach<'_>, first: u32, new: (u32, u32)) {
    let shape = detile::shape(&record.key, first);
    let name = record
        .range
        .content
        .filter(|_| !record.range.cpu_read)
        .map(|content| Name {
            path: content.path,
            index: content.index,
            first,
        });
    let found = match (&shape, name) {
        (Some(_), Some(name)) if reach.keep => reach.store.find(name, &record.key, reach.counts),
        _ => None,
    };
    if shape.is_none() {
        let (texinfo, class) = (record.range.texinfo, record.range.class);
        reach.counts.premise(Premise::Misplaced, || {
            format!("no console layout takes texinfo {texinfo:#x}'s description (class {class:#x}): its levels are not uploaded")
        });
    }
    let answered = found.is_some();
    let levels = found.or_else(|| shape.map(Levels::new));
    let id = record.next_change;
    record.next_change += 1;
    record.target = first;
    record.changes.push_back(Change {
        id,
        first,
        new,
        levels,
        open: 0,
        issued: false,
        done: BTreeSet::new(),
        name,
        found: answered,
        hashes: BTreeMap::new(),
    });
}

/// Opens the one change of a loaded token's `record`, complete but for its
/// turn: its texture `levels` holding every level from the first, the
/// levels `new` it brings, and the pieces `done` detiled at the placement.
pub(super) fn open_loaded(
    record: &mut Record,
    levels: Arc<Levels>,
    new: (u32, u32),
    done: Vec<(u32, u32)>,
) {
    let id = record.next_change;
    record.next_change += 1;
    record.target = 0;
    record.changes.push_back(Change {
        id,
        first: 0,
        new,
        levels: Some(levels),
        open: 0,
        issued: true,
        done: done.into_iter().collect(),
        name: None,
        found: false,
        hashes: BTreeMap::new(),
    });
}

/// Completes `token`'s changes that are complete, oldest first, each only
/// once the one before it is.
pub(super) fn advance(token: u64, record: &mut Record, reach: &mut Reach<'_>) {
    while record
        .changes
        .front()
        .is_some_and(|change| change.issued && change.open == 0)
    {
        let Some(change) = record.changes.pop_front() else {
            break;
        };
        complete(token, record, reach, &change);
    }
}

/// `change` of `token` is complete: the levels it keeps are copied on the
/// card from the texture the token shows into its own, which the token
/// shows from now on; its texture enters the store when it holds every
/// piece of its levels, and the texture shown before is let go. A change
/// that brings nothing and keeps the first level shown changes nothing; one
/// that brings nothing and drops levels has its texture made by the drops'
/// thread when the layer makes them so, `super::drops`. One missing pieces
/// changes nothing either where [`stays_back`] says, counted.
fn complete(token: u64, record: &mut Record, reach: &mut Reach<'_>, change: &Change) {
    let Some(levels) = change.levels.clone() else {
        return;
    };
    if change.found {
        show_found(token, record, reach, change, levels);
        return;
    }
    let shape = Arc::clone(levels.shape());
    let missing = missing_pieces(&shape, change);
    if missing > 0 {
        let new = change.new;
        reach.counts.premise(Premise::Misplaced, || {
            format!("token {token:#x}: {missing} pieces of levels {}..{} it brings were whole in no read: not uploaded", new.0, new.1)
        });
    }
    let nothing_new = change.new.0 == change.new.1;
    if nothing_new
        && record
            .shown
            .as_ref()
            .is_some_and(|shown| shown.first == change.first)
    {
        return;
    }
    let (ops, kept_whole, copied) = kept_copies(token, record, reach, change, &levels);
    let whole = missing == 0 && kept_whole;
    if !whole && stays_back(record, reach) {
        reach.counts.add(Count::KeptBack, 1);
        return;
    }
    reach.counts.add(Count::CardCopies, copied.0);
    reach.counts.add(Count::CardBytes, copied.1);
    exchange(token, reach, change.first, &levels, ops);
    if nothing_new && reach.drops {
        super::drops::make_ahead(&levels);
    }
    let hashes = if reach.check {
        Arc::new(texture_hashes(record, change))
    } else {
        Arc::default()
    };
    let indexed = match change.name {
        Some(name) if whole && reach.keep => reach
            .store
            .enter(name, record.key, &levels, Arc::clone(&hashes), reach.counts)
            .then_some(name),
        _ => None,
    };
    release_shown(record, reach);
    record.shown = Some(Showing {
        first: change.first,
        levels,
    });
    record.shown_name = indexed;
    record.shown_whole = whole;
    record.shown_hashes = hashes;
}

/// The hashes of the pieces of the texture `change` completes: those of
/// the levels it keeps as the texture `record` shows had them, and those
/// its buffers brought.
fn texture_hashes(record: &Record, change: &Change) -> Hashes {
    let kept = |level: u32| level >= change.first && !(change.new.0..change.new.1).contains(&level);
    record
        .shown_hashes
        .iter()
        .filter(|((level, _), _)| kept(*level))
        .chain(&change.hashes)
        .map(|(&piece, &hash)| (piece, hash))
        .collect()
}

/// With the store's check, the hashes of the pieces `change` of `token`
/// read again, compared with those of the store's texture of `name` that
/// answered it: each piece both hold counted the same or different, a
/// difference said.
fn compare(token: u64, change: &Change, name: Name, reach: &Reach<'_>) {
    let Some(kept) = reach.store.hashes(name) else {
        return;
    };
    let (mut same, mut different) = (0_u64, 0_u64);
    for (piece, hash) in &change.hashes {
        match kept.get(piece) {
            Some(held) if held == hash => same += 1,
            Some(_) => different += 1,
            None => {}
        }
    }
    reach.counts.add(Count::KeptSame, same);
    reach.counts.add(Count::KeptDifferent, different);
    if different > 0 {
        reach.counts.premise(Premise::KeptDiffers, || {
            format!("token {token:#x}: {different} pieces read again differ from the kept texture of {name:?}")
        });
    }
}

/// `change`, answered by the store with `levels`, is complete: shown with
/// no copy, unless the token shows it already, when the change's hold on
/// it goes.
fn show_found(
    token: u64,
    record: &mut Record,
    reach: &mut Reach<'_>,
    change: &Change,
    levels: Arc<Levels>,
) {
    let Some(name) = change.name else {
        return;
    };
    if reach.check {
        compare(token, change, name, reach);
    }
    let same = record
        .shown
        .as_ref()
        .is_some_and(|shown| Arc::ptr_eq(&shown.levels, &levels));
    if same {
        reach.store.release(name, &levels, reach.counts);
        return;
    }
    exchange(token, reach, change.first, &levels, Vec::new());
    release_shown(record, reach);
    record.shown = Some(Showing {
        first: change.first,
        levels,
    });
    record.shown_name = Some(name);
    record.shown_whole = true;
    record.shown_hashes = reach.store.hashes(name).unwrap_or_default();
}

/// Whether a change of `record` missing pieces of its levels leaves the
/// texture shown as it is, `RAVANA_WHOLE_LEVELS_STAY`: the one shown is
/// complete.
fn stays_back(record: &Record, reach: &Reach<'_>) -> bool {
    reach.missing == Missing::LeftBack && record.shown_whole
}

/// The pieces of the levels `change` brings that none of its buffers
/// brought.
fn missing_pieces(shape: &Shape, change: &Change) -> usize {
    let layout = shape.layout();
    let slices = shape.slices();
    (change.new.0..change.new.1.min(layout.desc.mips))
        .flat_map(|level| (0..slices).map(move |slice| (level, slice)))
        .filter(|piece| !change.done.contains(piece))
        .count()
}

/// The card copies of the levels `change` keeps, from the texture `token`
/// shows into `levels`, as one [`Op::Copy`], whether its texture holds
/// every piece of them from a texture that held every piece of its own,
/// and the subresources and bytes they copy: a kept piece that either
/// texture lacks, or no texture shown at all, stays zero (said).
fn kept_copies(
    token: u64,
    record: &Record,
    reach: &Reach<'_>,
    change: &Change,
    levels: &Arc<Levels>,
) -> (Vec<Op>, bool, (u64, u64)) {
    let shape = levels.shape();
    let kept: Vec<u32> = (change.first..shape.layout().desc.mips)
        .filter(|level| !(change.new.0..change.new.1).contains(level))
        .collect();
    if kept.is_empty() {
        return (Vec::new(), true, (0, 0));
    }
    let Some(shown) = record.shown.as_ref() else {
        reach.counts.premise(Premise::Misplaced, || {
            format!("token {token:#x} keeps levels {kept:?} it never held: not uploaded")
        });
        return (Vec::new(), false, (0, 0));
    };
    let old = shown.levels.shape();
    let mut pairs = Vec::new();
    let mut lacking = 0_u64;
    let mut bytes = 0_u64;
    for level in kept {
        for slice in 0..shape.slices() {
            match (
                old.subresource(level, slice),
                shape.subresource(level, slice),
            ) {
                (Some(from), Some(to)) => {
                    pairs.push((from, to));
                    bytes += shape.footprint(to).map_or(0, |footprint| {
                        u64::from(footprint.placed.pitch)
                            * u64::from(footprint.rows)
                            * u64::from(footprint.placed.depth.max(1))
                    });
                }
                _ => lacking += 1,
            }
        }
    }
    if lacking > 0 {
        reach.counts.premise(Premise::Misplaced, || {
            format!(
                "token {token:#x}: {lacking} pieces of the levels it keeps are not in its texture"
            )
        });
    }
    let copied = (u64::try_from(pairs.len()).unwrap_or(u64::MAX), bytes);
    let ops = if pairs.is_empty() {
        Vec::new()
    } else {
        vec![Op::Copy {
            from: Arc::clone(&shown.levels),
            into: Arc::clone(levels),
            pairs,
        }]
    };
    (ops, record.shown_whole && lacking == 0, copied)
}

/// `levels`, from title level `first`, is `token`'s texture from now on,
/// after `ops`: the entry and the ops together under the queue's lock.
fn exchange(token: u64, reach: &Reach<'_>, first: u32, levels: &Arc<Levels>, ops: Vec<Op>) {
    reach.counts.add(Count::Exchanged, 1);
    let showing = Showing {
        first,
        levels: Arc::clone(levels),
    };
    reach.queue().exchange(token, showing, ops);
    super::drain::queued();
}

/// Every piece a texture of `shape` holds, from its first held level on
/// and in every slice, as a pair of the same subresource in two textures
/// of that shape.
pub(super) fn every_piece(shape: &Shape) -> Vec<(u32, u32)> {
    (shape.held()..shape.layout().desc.mips)
        .flat_map(|level| (0..shape.slices()).map(move |slice| (level, slice)))
        .filter_map(|(level, slice)| shape.subresource(level, slice))
        .map(|index| (index, index))
        .collect()
}

/// `token` shows `levels` from now on in place of the texture it showed,
/// after `ops`, which copy that texture's pieces into it: the texture moved
/// out of a block leaving the card, its first level, name, wholeness and
/// hashes as they were.
pub(super) fn show_moved(
    token: u64,
    record: &mut Record,
    reach: &Reach<'_>,
    levels: &Arc<Levels>,
    ops: Vec<Op>,
) {
    let Some(first) = record.shown.as_ref().map(|shown| shown.first) else {
        return;
    };
    exchange(token, reach, first, levels, ops);
    record.shown = Some(Showing {
        first,
        levels: Arc::clone(levels),
    });
}

/// The store's texture `record` shows is let go by it.
fn release_shown(record: &Record, reach: &mut Reach<'_>) {
    if let (Some(name), Some(shown)) = (record.shown_name, record.shown.as_ref()) {
        reach.store.release(name, &shown.levels, reach.counts);
    }
}

/// Every texture of the store `record` uses, its answered changes' and the
/// one it shows, is let go by it.
pub(super) fn let_go(record: &Record, reach: &mut Reach<'_>) {
    for change in record.changes.iter().filter(|change| change.found) {
        if let (Some(name), Some(levels)) = (change.name, change.levels.as_ref()) {
            reach.store.release(name, levels, reach.counts);
        }
    }
    release_shown(record, reach);
}
