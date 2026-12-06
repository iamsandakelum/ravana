//! The view table: one per process, behind a reader-writer lock. Views of
//! resource objects, samplers and placed patterns live here; a slot
//! record names an entry at its generation, so when a resource goes its
//! entries move to a new generation and records naming the old one decode
//! to nothing rather than to whatever is made at the same address next.
//! Constant views and views of placed memory are named whole in their
//! records and add nothing, unless they do not fit: then they become
//! entries kept for good. `RAVANA_VIEW_INLINE=0` makes every view an
//! entry but a view of a token's texture, which is always named whole, as
//! a token is no address and an entry for each would be kept for good.

use std::collections::HashMap;
use std::sync::{LazyLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use ravana_core::switches::{Flag, Rule};

use super::record::{self, LOW_30, MOST_PATTERNS, Named};
use super::view::{TitleView, normalized, placed_address, with_address};
use crate::resource::tokens;

/// Whether constant and placed views are named whole in their records:
/// `RAVANA_VIEW_INLINE`, on unless 0.
static VIEW_INLINE: Flag = Flag::new("RAVANA_VIEW_INLINE", Rule::OnUnlessZero);

/// A placed view without its address: whether it is unordered, the
/// resource's words and the view's words with 10 and 11 zero.
type Pattern = (bool, [u32; 14], [u32; 16]);

/// An entry: the view and its current generation.
#[derive(Debug, Clone)]
struct Entry {
    /// The view.
    view: TitleView,
    /// Its generation, 1 to 2^30 - 1.
    generation: u32,
}

/// The table.
#[derive(Debug, Default)]
pub struct ViewTable {
    /// The entries by index.
    entries: Vec<Entry>,
    /// The entry of each view.
    reverse: HashMap<TitleView, u32>,
    /// The entries naming each resource object.
    by_resource: HashMap<usize, Vec<u32>>,
    /// Entries let go, for reuse.
    free: Vec<u32>,
    /// The placed patterns by number.
    patterns: Vec<Pattern>,
    /// The number of each placed pattern.
    numbers: HashMap<Pattern, u32>,
}

/// The process's table.
static TABLE: LazyLock<RwLock<ViewTable>> = LazyLock::new(|| RwLock::new(ViewTable::default()));

/// Entry `index` as a position in the entries.
fn at(index: u32) -> usize {
    usize::try_from(index).unwrap_or(usize::MAX)
}

/// The table, shared.
fn shared() -> RwLockReadGuard<'static, ViewTable> {
    TABLE.read().unwrap_or_else(PoisonError::into_inner)
}

/// The table, alone.
fn alone() -> RwLockWriteGuard<'static, ViewTable> {
    TABLE.write().unwrap_or_else(PoisonError::into_inner)
}

/// The generation after `generation`: never 0, wrapping at 2^30.
const fn next_generation(generation: u32) -> u32 {
    let next = generation.wrapping_add(1) & LOW_30;
    if next == 0 { 1 } else { next }
}

impl ViewTable {
    /// The entry of `view`, made when it has none: a freed entry is reused
    /// at the generation it was moved to when freed.
    fn enter(&mut self, view: TitleView) -> (u32, u32) {
        if let Some(&index) = self.reverse.get(&view)
            && let Some(entry) = self.entries.get(at(index))
        {
            return (index, entry.generation);
        }
        let resources = view.resources();
        let (index, generation) = if let Some(index) = self.free.pop() {
            let generation = self
                .entries
                .get(at(index))
                .map_or(1, |entry| entry.generation);
            if let Some(entry) = self.entries.get_mut(at(index)) {
                entry.view = view.clone();
            }
            (index, generation)
        } else {
            let index = u32::try_from(self.entries.len()).unwrap_or(u32::MAX);
            self.entries.push(Entry {
                view: view.clone(),
                generation: 1,
            });
            (index, 1)
        };
        for resource in resources {
            self.by_resource.entry(resource).or_default().push(index);
        }
        self.reverse.insert(view, index);
        (index, generation)
    }

    /// The number of `pattern`, given one when it has none and fewer than
    /// 2^22 are given.
    fn number(&mut self, pattern: Pattern) -> Option<u32> {
        if let Some(&number) = self.numbers.get(&pattern) {
            return Some(number);
        }
        let number = u32::try_from(self.patterns.len())
            .ok()
            .filter(|&number| number < MOST_PATTERNS)?;
        self.patterns.push(pattern);
        self.numbers.insert(pattern, number);
        Some(number)
    }
}

/// The words of the record naming `view`: whole for a constant view that
/// fits and a placed view with a pattern number, a view of a token's
/// texture always so, else its entry, made when it has none. Placed views
/// are made alike first.
pub fn encode(view: TitleView) -> (u32, u32) {
    let view = match view {
        TitleView::Placed {
            unordered,
            resource,
            view,
        } => {
            let (resource, view) = normalized(unordered, resource, view);
            TitleView::Placed {
                unordered,
                resource,
                view,
            }
        }
        other => other,
    };
    if let Some(words) = token_words(&view) {
        return words;
    }
    if VIEW_INLINE.on()
        && let Some(words) = inline(&view)
    {
        return words;
    }
    let found = shared().reverse.get(&view).copied();
    if let Some(index) = found
        && let Some(words) = entry_words(index)
    {
        return words;
    }
    alone().enter(view)
}

/// The words of entry `index` at its current generation.
fn entry_words(index: u32) -> Option<(u32, u32)> {
    shared()
        .entries
        .get(at(index))
        .map(|entry| (index, entry.generation))
}

/// The words naming `view` whole, when it can be.
fn inline(view: &TitleView) -> Option<(u32, u32)> {
    match view {
        TitleView::Constant { address, size } => record::words(Named::Constant {
            address: *address,
            size: u64::from(*size),
        }),
        TitleView::Placed {
            unordered,
            resource,
            view,
        } => {
            let address = placed_address(view);
            if address >> 40 != 0 {
                return None;
            }
            record::words(Named::Placed {
                address,
                pattern: pattern_number((*unordered, *resource, with_address(*view, 0)))?,
            })
        }
        _ => None,
    }
}

/// The words naming `view` whole when it is a placed view of a token's
/// texture: the token's bits a record carries and its pattern's number;
/// none for any other view, or when no pattern number is left.
fn token_words(view: &TitleView) -> Option<(u32, u32)> {
    let TitleView::Placed {
        unordered,
        resource,
        view,
    } = view
    else {
        return None;
    };
    let address = placed_address(view);
    if !tokens::is_token(address) {
        return None;
    }
    record::words(Named::Token {
        bits: tokens::record_bits(address),
        pattern: pattern_number((*unordered, *resource, with_address(*view, 0)))?,
    })
}

/// The number of `pattern`, given one when it has none and fewer than 2^22
/// are given.
fn pattern_number(pattern: Pattern) -> Option<u32> {
    let found = shared().numbers.get(&pattern).copied();
    match found {
        Some(number) => Some(number),
        None => alone().number(pattern),
    }
}

/// The view the record words `(i, g)` name: `None` for an entry at an
/// old generation, an unknown pattern, or nothing.
pub fn decode(i: u32, g: u32) -> Option<TitleView> {
    match record::named(i, g) {
        Named::Entry { index, generation } => shared()
            .entries
            .get(at(index))
            .filter(|entry| entry.generation == generation)
            .map(|entry| entry.view.clone()),
        Named::Constant { address, size } => Some(TitleView::Constant {
            address,
            size: u32::try_from(size).unwrap_or(u32::MAX),
        }),
        Named::Placed { address, pattern } => {
            let table = shared();
            let (unordered, resource, view) = *table.patterns.get(at(pattern))?;
            Some(TitleView::Placed {
                unordered,
                resource,
                view: with_address(view, address),
            })
        }
        Named::Token { bits, pattern } => {
            let table = shared();
            let (unordered, resource, view) = *table.patterns.get(at(pattern))?;
            Some(TitleView::Placed {
                unordered,
                resource,
                view: with_address(view, tokens::from_record(bits)),
            })
        }
        Named::Nothing => None,
    }
}

/// The resource object at `resource` went: every entry still naming it
/// moves to its next generation and is let go for reuse.
pub fn released(resource: usize) {
    if resource == 0 {
        return;
    }
    let mut table = alone();
    let Some(indices) = table.by_resource.remove(&resource) else {
        return;
    };
    for index in indices {
        let Some(entry) = table.entries.get(at(index)) else {
            continue;
        };
        let view = entry.view.clone();
        if table.reverse.get(&view) != Some(&index) || !view.names(resource) {
            continue;
        }
        table.reverse.remove(&view);
        if let Some(entry) = table.entries.get_mut(at(index)) {
            entry.generation = next_generation(entry.generation);
        }
        table.free.push(index);
    }
}

/// How many entries and patterns the table holds.
pub fn sizes() -> (usize, usize) {
    let table = shared();
    (table.entries.len(), table.patterns.len())
}
