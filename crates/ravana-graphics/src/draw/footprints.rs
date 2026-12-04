//! Footprints of placed texture views, spec 05 2.13 and 3.18: where in
//! title memory each slot's placed texture lies, as a span from its start
//! to its end at full size, the slots of one span being views of one
//! texture, with the first level each views and the end of the memory
//! that level and the smaller ones take. A view the title writes makes an
//! older view of other memory stale as the rule says: by default when
//! their starts lie within 4 KiB of each other with other ends, as no two
//! textures share the 4 KiB block of their smallest levels;
//! `RAVANA_STALE_TEXTURES=overlap` when they overlap at full size, which
//! once took packed neighbours off the card for good;
//! `RAVANA_STALE_TEXTURES=0` never, a clashing view being left out. A
//! view a draw or pass made, rather than one the title wrote, never makes
//! another stale and is left out where it clashes. The spans tell which
//! slots hold the bytes of a range of memory, for the texture pass's
//! memory notices; the lowest start and highest end ever noted bound the
//! notices worth looking at.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::switches::Text;

/// How close two starts lie for their views to clash under the shared
/// start rule: closer than this.
const SHARED: u64 = 4096;

/// The stale events told.
const TOLD: u32 = 48;

/// The rule: `overlap`, `0`, or the shared start.
static STALE_TEXTURES: Text = Text::new("RAVANA_STALE_TEXTURES");

/// The lowest start of any span noted.
static LOWEST: AtomicU64 = AtomicU64::new(u64::MAX);

/// The highest end of any span noted.
static HIGHEST: AtomicU64 = AtomicU64::new(0);

/// When a view the title writes makes an older view of other memory
/// stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// Their starts lie within 4 KiB of each other, with other ends.
    SharedStart,
    /// They overlap at full size.
    AnyOverlap,
    /// Never: a clashing view is left out.
    Never,
}

impl Rule {
    /// The rule `RAVANA_STALE_TEXTURES` names.
    pub fn chosen() -> Self {
        match STALE_TEXTURES.get() {
            Some("overlap") => Self::AnyOverlap,
            Some("0") => Self::Never,
            _ => Self::SharedStart,
        }
    }
}

/// What a slot's view reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Levels {
    /// The first level it views.
    pub first: u32,
    /// The end of the memory that level and the smaller ones take.
    pub end: u64,
}

/// The slots viewing one texture.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Span {
    /// Its end at full size.
    end: u64,
    /// The slots viewing it.
    slots: BTreeSet<u32>,
}

/// Whether memory from `start` to `end` lies inside the spans ever
/// noted: memory notices outside them name no slot.
pub fn within_noted(start: u64, end: u64) -> bool {
    end > LOWEST.load(Ordering::Relaxed) && start < HIGHEST.load(Ordering::Relaxed)
}

/// The footprints of a view heap's placed texture views.
#[derive(Debug)]
pub struct Footprints {
    /// When a view makes another stale.
    rule: Rule,
    /// The spans, by start.
    spans: BTreeMap<u64, Span>,
    /// Each slot's span start.
    starts: HashMap<u32, u64>,
    /// What each slot's view reads.
    levels: HashMap<u32, Levels>,
    /// The stale events so far.
    stale_events: u32,
}

impl Footprints {
    /// No footprints, under `rule`.
    pub fn new(rule: Rule) -> Self {
        Self {
            rule,
            spans: BTreeMap::new(),
            starts: HashMap::new(),
            levels: HashMap::new(),
            stale_events: 0,
        }
    }

    /// The rule they are noted under.
    pub const fn rule(&self) -> Rule {
        self.rule
    }

    /// Notes `slot` viewing a texture from `start` to `end` at full size,
    /// written by the title now when `newer`, spec 05 3.18: nothing when
    /// it is noted so already; otherwise forgotten first, and for memory
    /// the spans clash with under the rule, another view of the same span
    /// joining it, a newer view makes the clashing spans' slots stale and
    /// takes their place while an older one, or any under the rule never,
    /// is left out. The slots made stale.
    pub fn note(&mut self, slot: u32, start: u64, end: u64, newer: bool) -> Vec<u32> {
        if self.starts.get(&slot) == Some(&start)
            && self.spans.get(&start).is_some_and(|span| span.end == end)
        {
            return Vec::new();
        }
        self.forget(slot);
        if end <= start {
            return Vec::new();
        }
        let clashing: Vec<u64> = match self.rule {
            Rule::SharedStart => self
                .spans
                .range(start.saturating_sub(SHARED - 1)..start.saturating_add(SHARED))
                .map(|(&at, _)| at)
                .collect(),
            Rule::AnyOverlap | Rule::Never => self.overlapping(start, end, false),
        };
        let mut replaced = Vec::new();
        for at in clashing {
            if at == start && self.spans[&at].end == end {
                continue;
            }
            if !newer || self.rule == Rule::Never {
                return Vec::new();
            }
            replaced.push(at);
        }
        let mut stale = Vec::new();
        for at in replaced {
            let Some(span) = self.spans.remove(&at) else {
                continue;
            };
            self.stale_events += 1;
            if self.stale_events <= TOLD {
                tracing::info!(target: "d3d12", start = format_args!("{start:#x}"), end = format_args!("{end:#x}"), older = format_args!("{at:#x}"), older_end = format_args!("{:#x}", span.end), slots = span.slots.len(), "a texture view written over another texture's memory makes its views stale");
            }
            for old in span.slots {
                self.starts.remove(&old);
                self.levels.remove(&old);
                stale.push(old);
            }
        }
        self.spans
            .entry(start)
            .or_insert_with(|| Span {
                end,
                slots: BTreeSet::new(),
            })
            .slots
            .insert(slot);
        self.starts.insert(slot, start);
        LOWEST.fetch_min(start, Ordering::Relaxed);
        HIGHEST.fetch_max(end, Ordering::Relaxed);
        stale
    }

    /// Notes what `slot`'s view reads: its first level and the end of the
    /// memory that level and the smaller ones take.
    pub fn note_levels(&mut self, slot: u32, levels: Levels) {
        self.levels.insert(slot, levels);
    }

    /// Forgets `slot`: its levels, and its place in its span, the span
    /// dropped when no slot is left in it.
    pub fn forget(&mut self, slot: u32) {
        self.levels.remove(&slot);
        let Some(start) = self.starts.remove(&slot) else {
            return;
        };
        if let Some(span) = self.spans.get_mut(&start) {
            span.slots.remove(&slot);
            if span.slots.is_empty() {
                self.spans.remove(&start);
            }
        }
    }

    /// The span start `slot` is noted at.
    pub fn start_of(&self, slot: u32) -> Option<u64> {
        self.starts.get(&slot).copied()
    }

    /// The slots viewing the texture at `start`.
    pub fn slots_at(&self, start: u64) -> Vec<u32> {
        self.spans
            .get(&start)
            .map(|span| span.slots.iter().copied().collect())
            .unwrap_or_default()
    }

    /// The lowest first level a slot viewing the texture at `start`
    /// views, of those whose levels are noted.
    pub fn lowest_level_at(&self, start: u64) -> Option<u32> {
        self.spans
            .get(&start)?
            .slots
            .iter()
            .filter_map(|slot| self.levels.get(slot))
            .map(|levels| levels.first)
            .min()
    }

    /// The first span starting at least 4 KiB past `start` and before
    /// `end`: another texture inside a texture's memory.
    pub fn next_start(&self, start: u64, end: u64) -> Option<u64> {
        let from = start.saturating_add(SHARED);
        (from < end)
            .then(|| self.spans.range(from..end).next().map(|(&at, _)| at))
            .flatten()
    }

    /// The starts of the spans overlapping memory from `start` to `end`:
    /// the last one starting before `start` when its end is past it,
    /// spans being taken to end where the next begins, left out when
    /// `exact` and a span starts at `start` itself; and every one starting
    /// inside.
    fn overlapping(&self, start: u64, end: u64, exact: bool) -> Vec<u64> {
        if end <= start {
            return Vec::new();
        }
        let mut found = Vec::new();
        let at_start = self.spans.contains_key(&start);
        if let Some((&at, span)) = self.spans.range(..start).next_back()
            && span.end > start
            && !(exact && at_start)
        {
            found.push(at);
        }
        found.extend(self.spans.range(start..end).map(|(&at, _)| at));
        found
    }

    /// The slots of the spans `starts` whose views read past `start`: a
    /// slot whose levels are not noted reads to its span's end.
    fn reading(&self, starts: &[u64], start: u64) -> Vec<u32> {
        let mut slots = Vec::new();
        for at in starts {
            let Some(span) = self.spans.get(at) else {
                continue;
            };
            slots.extend(span.slots.iter().copied().filter(|slot| {
                self.levels
                    .get(slot)
                    .is_none_or(|levels| levels.end > start)
            }));
        }
        slots
    }

    /// The slots whose views read memory from `start` to `end`.
    pub fn slots_in(&self, start: u64, end: u64) -> Vec<u32> {
        self.reading(&self.overlapping(start, end, false), start)
    }

    /// The slots whose views read memory a write from `start` to `end`
    /// fills: as [`Footprints::slots_in`], but a write starting where a
    /// texture starts fills that texture, not the one before it.
    pub fn slots_written(&self, start: u64, end: u64) -> Vec<u32> {
        self.reading(&self.overlapping(start, end, true), start)
    }
}

#[cfg(test)]
mod tests;
