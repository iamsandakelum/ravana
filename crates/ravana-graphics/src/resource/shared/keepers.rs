//! The members of the alias pool kept out of its heaps, each copy made with
//! memory of its own as any other texture's is. The title has another
//! member use a member's memory only while it holds nothing the title still
//! reads, but a copy on the card is laid out otherwise than the title's
//! member, so the bytes another member's copy overlaps on the card may hold
//! texels the title reads again, and the barrier taking a copy in the heaps
//! into use from no layout carries a discard. Three rules keep a member
//! out, each on unless its switch is 0:
//!
//! - `RAVANA_POOL_HISTORIES`, as the pool is laid out: a texture the title
//!   writes through unordered views, no depth texture, that shares a byte
//!   of the title's memory with another member, as what the title carries
//!   from one frame to the next is;
//! - `RAVANA_POOL_READ_FIRST`, as its copy is made: a member sharing a byte
//!   with another that the title first takes into use from no layout, with
//!   no discard of its own, into a layout only reads use, so reading what
//!   it held before;
//! - `RAVANA_POOL_UNORDERED_FIRST`, as its copy is made: a member the title
//!   first takes into use from no layout, with no discard, for writes
//!   through unordered views, that shares part of its memory with a member
//!   sharing only part of its own.
//!
//! The first keeps its members out where the card has room under its
//! budget for their copies as the pool is laid out, and the layout packs
//! the rest without them; the others keep a member out where the card has
//! room for its copy as it is made, its place in the heaps left unused, and
//! it stays out at every later making. How the title first uses a member is
//! told by the barrier that makes its copy, [`touching`].

use std::cell::Cell;

use ravana_core::switches::{Flag, Rule};

use super::Shares;
use crate::list::barrier::layouts::{
    COMMON, COPY_SOURCE, DEPTH_STENCIL_READ, DIRECT_GENERIC_READ, DIRECT_SHADER_RESOURCE,
    DIRECT_UNORDERED_ACCESS, GENERIC_READ, RESOLVE_SOURCE, SHADER_RESOURCE, SHADING_RATE_SOURCE,
    UNDEFINED, UNORDERED_ACCESS, general,
};
use crate::resource::copies::{DEPTH_STENCIL, UNORDERED};
use crate::resource::formats::ResourceDescription;

/// Whether textures written through unordered views with partners are kept
/// out as the pool is laid out: `RAVANA_POOL_HISTORIES`, on unless 0.
static HISTORIES: Flag = Flag::new("RAVANA_POOL_HISTORIES", Rule::OnUnlessZero);

/// Whether members the title first reads are kept out as their copies are
/// made: `RAVANA_POOL_READ_FIRST`, on unless 0.
static READ_FIRST: Flag = Flag::new("RAVANA_POOL_READ_FIRST", Rule::OnUnlessZero);

/// Whether members the title first writes through unordered views beside a
/// partial partner are kept out as their copies are made:
/// `RAVANA_POOL_UNORDERED_FIRST`, on unless 0.
static UNORDERED_FIRST: Flag = Flag::new("RAVANA_POOL_UNORDERED_FIRST", Rule::OnUnlessZero);

/// A texture barrier's discard flag.
const DISCARD: u32 = 0x1;

/// The direct queue's common layout.
const DIRECT_COMMON: u32 = 18;

/// The direct queue's copy source.
const DIRECT_COPY_SOURCE: u32 = 22;

thread_local! {
    /// How the title uses the member whose copy this thread may make now.
    static TOUCH: Cell<Touch> = const { Cell::new(Touch::Other) };
}

#[cfg(test)]
thread_local! {
    /// A test's word on the rules, for its own thread alone; none as the
    /// switches say.
    pub(crate) static TESTED: Cell<Option<Rules>> = const { Cell::new(None) };
}

/// How the title first uses a member whose copy is made, as a barrier of
/// its own takes it into use from no layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Touch {
    /// Into a layout only reads use, with no discard of the title's.
    Read,
    /// Into unordered access or the common layout, with no discard.
    Unordered,
    /// Any other way: into a layout draws, copies or resolves write, with
    /// the title's discard, from a layout, or by no barrier of the title's.
    Other,
}

impl Touch {
    /// The use a title entry from `layout[0]` to `layout[1]` with `flags`
    /// makes, a compute queue's layouts as the general ones.
    pub(crate) const fn of_entry(layout: [u32; 2], flags: u32) -> Self {
        if layout[0] != UNDEFINED || flags & DISCARD != 0 {
            return Self::Other;
        }
        match general(layout[1]) {
            GENERIC_READ
            | DEPTH_STENCIL_READ
            | SHADER_RESOURCE
            | COPY_SOURCE
            | RESOLVE_SOURCE
            | SHADING_RATE_SOURCE
            | DIRECT_GENERIC_READ
            | DIRECT_SHADER_RESOURCE
            | DIRECT_COPY_SOURCE => Self::Read,
            COMMON | UNORDERED_ACCESS | DIRECT_COMMON | DIRECT_UNORDERED_ACCESS => Self::Unordered,
            _ => Self::Other,
        }
    }
}

/// Runs `ask`, which may make a member's copy, with `touch` as the way the
/// title uses the member; its use before is back once `ask` returns.
pub(crate) fn touching<R>(touch: Touch, ask: impl FnOnce() -> R) -> R {
    let before = TOUCH.replace(touch);
    let asked = ask();
    TOUCH.set(before);
    asked
}

/// The way the title uses the member whose copy this thread may make now.
pub(super) fn touch_now() -> Touch {
    TOUCH.get()
}

/// Which rules are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rules {
    /// `RAVANA_POOL_HISTORIES`.
    pub(crate) histories: bool,
    /// `RAVANA_POOL_READ_FIRST`.
    pub(crate) read_first: bool,
    /// `RAVANA_POOL_UNORDERED_FIRST`.
    pub(crate) unordered_first: bool,
}

impl Rules {
    /// Every rule on, for tests.
    #[cfg(test)]
    pub(crate) const ALL: Self = Self {
        histories: true,
        read_first: true,
        unordered_first: true,
    };

    /// No rule on, for tests.
    #[cfg(test)]
    pub(crate) const NONE: Self = Self {
        histories: false,
        read_first: false,
        unordered_first: false,
    };

    /// The rules as the switches say, a test's word on its thread first.
    pub(super) fn now() -> Self {
        #[cfg(test)]
        if let Some(tested) = TESTED.get() {
            return tested;
        }
        Self {
            histories: HISTORIES.on(),
            read_first: READ_FIRST.on(),
            unordered_first: UNORDERED_FIRST.on(),
        }
    }
}

/// What a layout knows of a member's partners, the members sharing a byte
/// of the title's memory with it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Facts {
    /// Its partners.
    pub(super) partners: u32,
    /// Those of them that share only part of its bytes and hold bytes it
    /// does not share: neither lies wholly in the other.
    pub(super) partial: u32,
}

/// What each of a layout's members knows of its partners: those `shares`
/// counts common bytes for, each member's own `bytes` of the title's memory
/// in turn.
pub(super) fn facts_of(shares: &Shares, bytes: &[u64]) -> Vec<Facts> {
    let mut facts = vec![Facts::default(); bytes.len()];
    for (&(a, b), &common) in &shares.common {
        let partial = bytes
            .get(a)
            .zip(bytes.get(b))
            .is_some_and(|(&first, &second)| common < first && common < second);
        for member in [a, b] {
            if let Some(known) = facts.get_mut(member) {
                known.partners += 1;
                known.partial += u32::from(partial);
            }
        }
    }
    facts
}

/// The rule keeping a member out of the heaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Keeper {
    /// `RAVANA_POOL_HISTORIES`.
    History,
    /// `RAVANA_POOL_READ_FIRST`.
    ReadFirst,
    /// `RAVANA_POOL_UNORDERED_FIRST`.
    UnorderedFirst,
}

/// Whether `rules` keep out as the pool is laid out the member of title
/// description `texture`, none for a buffer, with `facts`: a texture the
/// title writes through unordered views and no depth texture, with a
/// partner.
pub(super) fn history(rules: Rules, texture: Option<&ResourceDescription>, facts: Facts) -> bool {
    rules.histories
        && facts.partners > 0
        && texture.is_some_and(|texture| texture.flags & (UNORDERED | DEPTH_STENCIL) == UNORDERED)
}

/// The rule of `rules` that keeps out, as its copy is made, a member with
/// `facts` the title first uses as `touch`: one first read with a partner,
/// or one first written through unordered views with a partial partner.
pub(super) fn at_making(rules: Rules, touch: Touch, facts: Facts) -> Option<Keeper> {
    match touch {
        Touch::Read if rules.read_first && facts.partners > 0 => Some(Keeper::ReadFirst),
        Touch::Unordered if rules.unordered_first && facts.partial > 0 => {
            Some(Keeper::UnorderedFirst)
        }
        _ => None,
    }
}

/// Whether the card's `room` under its budget, none where Windows gives no
/// figures, holds `bytes` more.
pub(super) fn holds(room: Option<u64>, bytes: u64) -> bool {
    room.is_some_and(|room| room > bytes)
}

#[cfg(test)]
mod tests;
