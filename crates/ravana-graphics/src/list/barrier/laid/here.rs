//! What a list knows of a laid copy where its recording has got to: each
//! subresource in the layout the list's own barriers left it in, as a
//! barrier of the title's stated it or as a use of Ravana's own chose it,
//! or named by none of them yet, in whatever layout the lists before it
//! leave it, which no list knows while it records.

use super::own::Own;
use crate::list::barrier::layouts::{self, WHOLE};

/// What a list knows of one subresource of a laid copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// Named by none of its barriers.
    Unnamed,
    /// In this layout, as a barrier of the title's in it stated.
    Stated(u32),
    /// In this layout, as the use of Ravana's own chose it, taking the
    /// lists before to leave it there.
    Chosen(u32, Own),
}

impl Spot {
    /// Its layout; none where unnamed.
    pub const fn layout(self) -> Option<u32> {
        match self {
            Self::Unnamed => None,
            Self::Stated(layout) | Self::Chosen(layout, _) => Some(layout),
        }
    }
}

/// What a list's barrier on a laid copy is, as [`Here`] and the copy's
/// submission take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// The title's: what it leaves is stated.
    Title,
    /// The title's, told the layout the use of Ravana's own left the
    /// subresources in before it, where the title stated `stated`.
    Told {
        /// The layout before the title stated.
        stated: u32,
        /// The use that left them where they were.
        by: Own,
    },
    /// Work of Ravana's own: what it leaves is known as it was known before,
    /// a subresource named by none chosen by the use.
    Own(Own),
    /// No barrier: the layout the list takes the subresources in at its
    /// start, chosen by the use, which the list's lead-in makes true.
    Start(Own),
}

/// What a list knows of each subresource of a laid copy where it has got
/// to: one spot for all of them, or each by its index while they differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Here {
    /// Levels, slices and planes.
    shape: [u32; 3],
    /// The spot of all of them, while they share one.
    all: Spot,
    /// Each one's, while they differ.
    each: Vec<Spot>,
}

impl Here {
    /// A copy of `shape` the list's barriers name nowhere.
    pub const fn new(shape: [u32; 3]) -> Self {
        Self {
            shape,
            all: Spot::Unnamed,
            each: Vec::new(),
        }
    }

    /// Takes the list's barrier, `how` it is the list's, leaving the
    /// subresources `range` names in `layout`.
    pub fn step(&mut self, range: [u32; 6], layout: u32, how: How) {
        let next = |spot: Spot| match (how, spot) {
            (How::Title | How::Told { .. }, _) | (How::Own(_), Spot::Stated(_)) => {
                Spot::Stated(layout)
            }
            (How::Start(own), _)
            | (How::Own(own), Spot::Unnamed)
            | (How::Own(_), Spot::Chosen(_, own)) => Spot::Chosen(layout, own),
        };
        let named = layouts::named(self.shape, range);
        if self.each.is_empty() && named.is_none() {
            self.all = next(self.all);
            return;
        }
        if self.each.is_empty() {
            let count = usize::try_from(layouts::count(self.shape)).unwrap_or(0);
            self.each = vec![self.all; count];
        }
        match named {
            None => self.each.iter_mut().for_each(|spot| *spot = next(*spot)),
            Some(named) => {
                for index in named {
                    if let Some(spot) = usize::try_from(index)
                        .ok()
                        .and_then(|index| self.each.get_mut(index))
                    {
                        *spot = next(*spot);
                    }
                }
            }
        }
        if let Some(&first) = self.each.first()
            && self.each.iter().all(|&spot| spot == first)
        {
            self.all = first;
            self.each.clear();
        }
    }

    /// The spot of subresource `index`.
    fn at(&self, index: u32) -> Spot {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.each.get(index))
            .copied()
            .unwrap_or(self.all)
    }

    /// The subresources `range` names with their spots, as barriers'
    /// ranges: the range whole where they share a spot, else each by its
    /// index.
    pub fn spots(&self, range: [u32; 6]) -> Vec<([u32; 6], Spot)> {
        if self.each.is_empty() {
            return vec![(range, self.all)];
        }
        let named = layouts::named(self.shape, range)
            .unwrap_or_else(|| (0..layouts::count(self.shape)).collect());
        let spots: Vec<(u32, Spot)> = named
            .into_iter()
            .map(|index| (index, self.at(index)))
            .collect();
        match spots.first() {
            Some(&(_, first)) if spots.iter().all(|&(_, spot)| spot == first) => {
                vec![(range, first)]
            }
            _ => spots
                .into_iter()
                .map(|(index, spot)| ([index, 0, 0, 0, 0, 0], spot))
                .collect(),
        }
    }

    /// The subresources named by none of the list's barriers, as barriers'
    /// ranges, each with the layout `layout_at` gives its index: the whole
    /// copy where all of them are and share one, else each by its index.
    pub fn unnamed(&self, layout_at: impl Fn(u32) -> u32) -> Vec<([u32; 6], u32)> {
        let indices: Vec<u32> = (0..layouts::count(self.shape).max(1))
            .filter(|&index| self.at(index) == Spot::Unnamed)
            .collect();
        let whole =
            indices.len() == usize::try_from(layouts::count(self.shape).max(1)).unwrap_or(0);
        let layouts: Vec<(u32, u32)> = indices
            .into_iter()
            .map(|index| (index, layout_at(index)))
            .collect();
        match layouts.first() {
            Some(&(_, first)) if whole && layouts.iter().all(|&(_, layout)| layout == first) => {
                vec![(WHOLE, first)]
            }
            _ => layouts
                .into_iter()
                .map(|(index, layout)| ([index, 0, 0, 0, 0, 0], layout))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests;
