//! The overflow's bookkeeping: a bit a unit of 16 bytes over the tail, set
//! while the unit is free as in the game's own bitmap, opened 4 MiB at a
//! time as runs are asked that the part opened has no room for. A run is
//! looked for from where the last one ended, then from the start. Units
//! come back as the game frees them, a block in parts or several blocks as
//! one, and a unit freed twice is counted once.

/// The bytes of a unit.
pub(super) const UNIT: usize = 16;

/// The bytes the tail is opened by at a time.
pub(super) const STEP: usize = 4 << 20;

/// The units of a step.
const STEP_UNITS: usize = STEP / UNIT;

/// The units a word of the bitmap holds.
const WORD: usize = 64;

/// Blocks given from the tail: where it lies, how much of it is open and
/// which of its units are free.
#[derive(Debug)]
pub(super) struct Overflow {
    /// The tail's first byte.
    start: usize,
    /// The tail's units.
    room: usize,
    /// The units opened so far.
    opened: usize,
    /// A bit a unit opened, set while the unit is free.
    free: Vec<u64>,
    /// Where the next search starts.
    next: usize,
    /// The units given and not taken back.
    used: usize,
    /// The most units given at once.
    most: usize,
}

impl Overflow {
    /// An overflow over the `bytes` from `start`, none of it open yet.
    pub(super) fn new(start: usize, bytes: usize) -> Self {
        Self {
            start,
            room: bytes / UNIT,
            opened: 0,
            free: Vec::new(),
            next: 0,
            used: 0,
            most: 0,
        }
    }

    /// The address of a run of `units` free units, taken, the tail opened a
    /// step at a time while none is found; none for no units, more than the
    /// tail holds, or a tail spent.
    pub(super) fn give(&mut self, units: usize) -> Option<usize> {
        if units == 0 || units > self.room {
            return None;
        }
        let first = loop {
            if let Some(first) = self.find(units) {
                break first;
            }
            if !self.open() {
                return None;
            }
        };
        self.take(first, units);
        Some(self.start + first * UNIT)
    }

    /// Takes back `units` from `at`, those past the open part left out:
    /// false where the open part does not hold `at`.
    pub(super) fn take_back(&mut self, at: usize, units: usize) -> bool {
        let Some(first) = at.checked_sub(self.start).map(|offset| offset / UNIT) else {
            return false;
        };
        if first >= self.opened {
            return false;
        }
        for unit in first..first.saturating_add(units).min(self.opened) {
            if !self.is_free(unit) {
                self.used -= 1;
            }
            self.free[unit / WORD] |= 1 << (unit % WORD);
        }
        true
    }

    /// The bytes open, those in use and the most in use at once.
    pub(super) fn bytes(&self) -> (usize, usize, usize) {
        (self.opened * UNIT, self.used * UNIT, self.most * UNIT)
    }

    /// Opens the next step of the tail, its units free: false where the
    /// tail is spent.
    fn open(&mut self) -> bool {
        let end = self.opened.saturating_add(STEP_UNITS).min(self.room);
        if end == self.opened {
            return false;
        }
        self.free.resize(end.div_ceil(WORD), 0);
        for unit in self.opened..end {
            self.free[unit / WORD] |= 1 << (unit % WORD);
        }
        self.opened = end;
        true
    }

    /// Whether `unit` is free.
    fn is_free(&self, unit: usize) -> bool {
        self.free[unit / WORD] >> (unit % WORD) & 1 != 0
    }

    /// Marks `units` from `first` taken, and the next search to start after
    /// them.
    fn take(&mut self, first: usize, units: usize) {
        for unit in first..first + units {
            self.free[unit / WORD] &= !(1 << (unit % WORD));
        }
        self.next = first + units;
        self.used += units;
        self.most = self.most.max(self.used);
    }

    /// The first unit of a run of `units` free units in the open part: from
    /// where the last search ended, else from the start.
    fn find(&self, units: usize) -> Option<usize> {
        self.run(units, self.next.min(self.opened), self.opened)
            .or_else(|| self.run(units, 0, self.opened))
    }

    /// The first run of `need` free units from `from` that ends by `to`:
    /// a word with no free unit left is passed whole, and a whole free word
    /// counted at once.
    fn run(&self, need: usize, from: usize, to: usize) -> Option<usize> {
        let (mut start, mut unit) = (from, from);
        while unit < to {
            let rest = self.free[unit / WORD] >> (unit % WORD);
            if rest == 0 {
                unit = (unit / WORD + 1) * WORD;
                start = unit;
            } else if rest == u64::MAX && unit % WORD == 0 && unit + WORD <= to {
                unit += WORD;
            } else if rest & 1 != 0 {
                unit += 1;
            } else {
                unit += 1;
                start = unit;
            }
            if unit - start >= need {
                return Some(start);
            }
        }
        None
    }
}
