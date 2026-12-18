//! A few items kept in place, more behind them in a vector: an
//! announcement's pieces outside the card's own ranges and the copies it
//! cut, so an announcement allocates nothing while they fit.

/// Up to `N` items in place, every item in a vector once more came.
#[derive(Debug)]
pub(super) struct Few<T: Copy + Default, const N: usize> {
    /// The items while they fit.
    kept: [T; N],
    /// How many of `kept` are held.
    count: usize,
    /// Every item, once more than `N` came.
    more: Vec<T>,
}

impl<T: Copy + Default, const N: usize> Few<T, N> {
    /// None yet.
    pub(super) fn new() -> Self {
        Self {
            kept: [T::default(); N],
            count: 0,
            more: Vec::new(),
        }
    }

    /// Adds `item` behind the others, moving them all into the vector when
    /// it is the first that does not fit.
    pub(super) fn push(&mut self, item: T) {
        if self.more.is_empty() {
            if let Some(place) = self.kept.get_mut(self.count) {
                *place = item;
                self.count += 1;
                return;
            }
            self.more.reserve(2 * N);
            self.more.extend_from_slice(&self.kept);
        }
        self.more.push(item);
    }

    /// The items, in the order added.
    pub(super) fn as_slice(&self) -> &[T] {
        if self.more.is_empty() {
            self.kept.get(..self.count).unwrap_or_default()
        } else {
            &self.more
        }
    }

    /// Whether it holds no item.
    pub(super) fn is_empty(&self) -> bool {
        self.as_slice().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::Few;

    /// Items come back in the order added, those past the room kept too.
    #[test]
    fn items_keep_their_order_past_the_room() {
        let mut few: Few<(usize, usize), 2> = Few::new();
        assert!(few.is_empty());
        few.push((1, 2));
        few.push((3, 4));
        assert_eq!(few.as_slice(), [(1, 2), (3, 4)]);
        few.push((5, 6));
        few.push((7, 8));
        assert_eq!(few.as_slice(), [(1, 2), (3, 4), (5, 6), (7, 8)]);
        assert!(!few.is_empty());
    }
}
