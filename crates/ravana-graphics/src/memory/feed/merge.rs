//! Merging of small fed-heap writes before upload.
//!
//! A write of at most [`SMALL`] bytes is a small write. Its bytes are kept
//! in cached memory until a send. The send sorts its small writes by
//! address and joins writes that overlap or touch into spans. Where writes
//! overlap, the write cut last wins. Each span is uploaded as one copy.
//!
//! Gaps between writes are never filled from title memory. A span holds
//! only announced bytes, so no unannounced title write reaches the GPU
//! early. A large copy is ordered after the small writes it overlaps. With
//! `RAVANA_COPY_PLANS_SORTED`, the bytes waiting small writes cover are
//! marked by grains of 256 bytes rather than kept as ranges in a map: a
//! large copy sharing a grain with a waiting write is ordered after it,
//! whether or not they share a byte.

use std::ops::Range;

use super::super::copy_queue::Spans;

/// The largest small write, in bytes.
pub(super) const SMALL: u64 = 4 << 10;

/// The largest span built from touching writes, in bytes. Overlapping
/// writes always join a span, whatever its size.
pub(super) const MOST_SPAN: u64 = 256 << 10;

/// A small write waiting to be uploaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Small {
    /// Cut order. A higher number is a newer write.
    pub number: u64,
    /// Destination offset in the GPU buffer.
    pub at: u64,
    /// Length in bytes.
    pub length: u64,
    /// Address of the bytes in cached memory.
    pub bytes: usize,
}

impl Small {
    /// Destination end offset.
    const fn end(&self) -> u64 {
        self.at + self.length
    }
}

/// A run of small writes uploaded as one copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Span {
    /// Destination offset in the GPU buffer.
    pub at: u64,
    /// Length in bytes.
    pub length: u64,
    /// Indices of its writes in the slice [`spans`] sorted.
    pub writes: Range<usize>,
    /// Whether any two of its writes overlap.
    pub overlapping: bool,
}

/// Sorts `writes` by address, then cut order, and groups them into spans.
///
/// A write that overlaps the current span always joins it. A write that
/// only touches the span joins it if the span stays within `most` bytes.
pub(super) fn spans(writes: &mut [Small], most: u64) -> Vec<Span> {
    writes.sort_unstable_by_key(|write| (write.at, write.number));
    let mut spans: Vec<Span> = Vec::new();
    for (index, write) in writes.iter().enumerate() {
        match spans.last_mut() {
            Some(span)
                if write.at < span.at + span.length
                    || (write.at == span.at + span.length
                        && span.length + write.length <= most) =>
            {
                span.overlapping |= write.at < span.at + span.length;
                span.length = span.length.max(write.end() - span.at);
                span.writes.end = index + 1;
            }
            _ => spans.push(Span {
                at: write.at,
                length: write.length,
                writes: index..index + 1,
                overlapping: false,
            }),
        }
    }
    spans
}

/// Copies the bytes of `span` into `into`, which is as long as the span.
///
/// `writes` is the slice [`spans`] sorted. Writes are copied in address
/// order when none overlap, else in cut order so the newest write wins.
pub(super) fn lay(span: &Span, writes: &[Small], into: &mut [u8]) {
    let Some(held) = writes.get(span.writes.clone()) else {
        return;
    };
    if !span.overlapping {
        for write in held {
            put(span.at, write, into);
        }
        return;
    }
    let mut order: Vec<&Small> = held.iter().collect();
    order.sort_unstable_by_key(|write| write.number);
    for write in order {
        put(span.at, write, into);
    }
}

/// Copies the bytes of `write` into `into`, which starts at destination
/// offset `start`.
fn put(start: u64, write: &Small, into: &mut [u8]) {
    let place = usize::try_from(write.at - start).unwrap_or(usize::MAX);
    let length = usize::try_from(write.length).unwrap_or(0);
    let bytes = std::ptr::with_exposed_provenance::<u8>(write.bytes);
    let bytes = unsafe { std::slice::from_raw_parts(bytes, length) };
    if let Some(target) = into.get_mut(place..place.saturating_add(length)) {
        target.copy_from_slice(bytes);
    }
}

/// The bytes the waiting small writes of a plan cover, as [`plan`] asks
/// of them.
pub(super) trait Cover {
    /// Forgets every range taken in.
    fn clear(&mut self);

    /// Takes `[from, to)` in.
    fn add(&mut self, from: u64, to: u64);

    /// Whether `[from, to)` may share a byte with a range taken in: never
    /// false where it does.
    fn meets(&self, from: u64, to: u64) -> bool;
}

impl Cover for Spans {
    /// Forgets every range.
    fn clear(&mut self) {
        *self = Self::default();
    }

    /// Takes `[from, to)` in, joined with the ranges it touches.
    fn add(&mut self, from: u64, to: u64) {
        Self::add(self, from, to);
    }

    /// Whether `[from, to)` shares a byte with a range taken in.
    fn meets(&self, from: u64, to: u64) -> bool {
        Self::meets(self, from, to)
    }
}

/// The bytes in a grain of [`Grains`].
const GRAIN: u64 = 256;

/// The most words of 64 grains [`Grains`] keeps, 16 GiB of offsets: a
/// range past them is not marked, and every range is said to meet one.
const MOST_WORDS: usize = 1 << 20;

/// The grains of 256 bytes waiting small writes cover, a bit each, the
/// words set since the last clear noted so a clear touches only those.
#[derive(Debug)]
pub(super) struct Grains {
    /// The bits, 64 grains a word.
    words: Vec<u64>,
    /// The words set since the last clear.
    touched: Vec<usize>,
    /// Whether a range past [`MOST_WORDS`] was taken in since the last
    /// clear.
    beyond: bool,
}

impl Grains {
    /// No grain marked.
    pub(super) const fn new() -> Self {
        Self {
            words: Vec::new(),
            touched: Vec::new(),
            beyond: false,
        }
    }

    /// The words `[from, to)` reaches, each with the bits of its grains
    /// there; nothing where the range is empty.
    fn reach(from: u64, to: u64) -> impl Iterator<Item = (usize, u64)> {
        let first = from / GRAIN;
        let last = to.saturating_sub(1) / GRAIN;
        let words = if to > from {
            first / 64..last / 64 + 1
        } else {
            0..0
        };
        words.map(move |word| {
            let low = if word == first / 64 { first % 64 } else { 0 };
            let high = if word == last / 64 { last % 64 } else { 63 };
            let mask = (u64::MAX >> (63 - high)) & (u64::MAX << low);
            (usize::try_from(word).unwrap_or(usize::MAX), mask)
        })
    }
}

impl Cover for Grains {
    /// Clears the words set since the last clear.
    fn clear(&mut self) {
        for &word in &self.touched {
            if let Some(bits) = self.words.get_mut(word) {
                *bits = 0;
            }
        }
        self.touched.clear();
        self.beyond = false;
    }

    /// Marks the grains `[from, to)` reaches.
    fn add(&mut self, from: u64, to: u64) {
        for (word, mask) in Self::reach(from, to) {
            if word >= MOST_WORDS {
                self.beyond = true;
                continue;
            }
            if word >= self.words.len() {
                self.words.resize(word + 1, 0);
            }
            let Some(bits) = self.words.get_mut(word) else {
                continue;
            };
            if *bits == 0 {
                self.touched.push(word);
            }
            *bits |= mask;
        }
    }

    /// Whether a grain `[from, to)` reaches is marked, or a range was taken
    /// in past the words kept.
    fn meets(&self, from: u64, to: u64) -> bool {
        to > from
            && (self.beyond
                || Self::reach(from, to)
                    .any(|(word, mask)| self.words.get(word).is_some_and(|bits| bits & mask != 0)))
    }
}

/// One step of a send, in upload order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step {
    /// A large copy, by its index in the planned copies.
    Alone(usize),
    /// Small writes to merge, by their indices in the planned copies.
    Merged(Vec<usize>),
}

/// Plans the upload order of `copies`, given in cut order.
///
/// Each copy is `(small, offset, length)`. Small writes wait to be merged.
/// A large copy that overlaps a waiting small write is uploaded after the
/// waiting writes. A large copy that overlaps none is uploaded at once.
/// The remaining small writes are merged at the end. With `hold`, they are
/// returned instead, so the caller can keep them for a later send.
/// `covered` keeps the bytes the waiting writes cover, cleared first.
pub(super) fn plan(
    copies: &[(bool, u64, u64)],
    hold: bool,
    covered: &mut impl Cover,
) -> (Vec<Step>, Vec<usize>) {
    covered.clear();
    let mut steps = Vec::new();
    let mut pending: Vec<usize> = Vec::new();
    for (index, &(small, at, length)) in copies.iter().enumerate() {
        if small {
            pending.push(index);
            covered.add(at, at + length);
            continue;
        }
        if !pending.is_empty() && covered.meets(at, at + length) {
            steps.push(Step::Merged(std::mem::take(&mut pending)));
            covered.clear();
        }
        steps.push(Step::Alone(index));
    }
    if hold || pending.is_empty() {
        return (steps, pending);
    }
    steps.push(Step::Merged(pending));
    (steps, Vec::new())
}

#[cfg(test)]
mod tests {
    use super::super::super::copy_queue::Spans;
    use super::{Cover, Grains, Small, Span, Step, lay, plan, spans};

    /// Builds small writes from `(number, offset, length)`. Each write's
    /// bytes repeat a value derived from its number and are kept in `held`.
    fn smalls(writes: &[(u64, u64, u64)], held: &mut Vec<Vec<u8>>) -> Vec<Small> {
        writes
            .iter()
            .map(|&(number, at, length)| {
                held.push(vec![
                    u8::try_from(number % 251 + 1).unwrap();
                    usize::try_from(length).unwrap()
                ]);
                Small {
                    number,
                    at,
                    length,
                    bytes: held.last().unwrap().as_ptr().expose_provenance(),
                }
            })
            .collect()
    }

    /// Touching writes form one span up to the size limit. Overlapping
    /// writes join regardless of size. A gap starts a new span. Writes are
    /// sorted by address, then cut order.
    #[test]
    fn spans_join_what_touches_or_overlaps() {
        let mut held = Vec::new();
        let mut writes = smalls(
            &[
                (3, 64, 32),
                (0, 0, 64),
                (1, 96, 32),
                (2, 200, 16),
                (4, 100, 8),
            ],
            &mut held,
        );
        let made = spans(&mut writes, 1 << 20);
        assert_eq!(
            writes.iter().map(|write| write.number).collect::<Vec<_>>(),
            [0, 3, 1, 4, 2]
        );
        assert_eq!(
            made,
            [
                Span {
                    at: 0,
                    length: 128,
                    writes: 0..4,
                    overlapping: true
                },
                Span {
                    at: 200,
                    length: 16,
                    writes: 4..5,
                    overlapping: false
                }
            ]
        );
        let mut touching = smalls(
            &[(0, 0, 64), (1, 64, 64), (2, 128, 64), (3, 160, 64)],
            &mut held,
        );
        let made = spans(&mut touching, 128);
        assert_eq!(
            made.iter()
                .map(|span| (span.at, span.length, span.overlapping))
                .collect::<Vec<_>>(),
            [(0, 128, false), (128, 96, true)]
        );
    }

    /// Where writes overlap, the write cut last wins.
    #[test]
    fn the_last_write_cut_wins() {
        let mut held = Vec::new();
        let mut writes = smalls(
            &[(5, 0, 16), (2, 8, 16), (7, 12, 4), (1, 16, 16)],
            &mut held,
        );
        let made = spans(&mut writes, 1 << 20);
        assert_eq!(made.len(), 1);
        let mut laid = vec![0_u8; 32];
        lay(&made[0], &writes, &mut laid);
        let byte = |number: u64| u8::try_from(number % 251 + 1).unwrap();
        let mut wanted = vec![byte(5); 8];
        wanted.extend([byte(5); 4]);
        wanted.extend([byte(7); 4]);
        wanted.extend([byte(2); 8]);
        wanted.extend([byte(1); 8]);
        assert_eq!(laid, wanted);
    }

    /// A large copy that overlaps a waiting small write goes after the
    /// merged writes. One that overlaps none goes at once. With `hold`,
    /// the last small writes are returned instead of merged. Ranges and
    /// grains plan these alike.
    #[test]
    fn copies_of_their_own_keep_their_order_against_small_writes() {
        keep_their_order(&mut Spans::default());
        keep_their_order(&mut Grains::new());
    }

    /// The plans [`copies_of_their_own_keep_their_order_against_small_writes`]
    /// wants, made with `covered`.
    fn keep_their_order(covered: &mut impl Cover) {
        let copies = [
            (true, 0, 64),
            (false, 1_000, 4_096),
            (true, 64, 64),
            (false, 32, 8_192),
            (true, 100, 8),
        ];
        let (steps, left) = plan(&copies, false, covered);
        assert_eq!(
            steps,
            [
                Step::Alone(1),
                Step::Merged(vec![0, 2]),
                Step::Alone(3),
                Step::Merged(vec![4])
            ]
        );
        assert_eq!(left, Vec::<usize>::new());
        let (steps, left) = plan(&copies, true, covered);
        assert_eq!(
            steps,
            [Step::Alone(1), Step::Merged(vec![0, 2]), Step::Alone(3)]
        );
        assert_eq!(left, [4]);
    }

    /// Grains mark whole 256-byte grains: a large copy sharing a grain but
    /// no byte with a waiting small write goes after it, where ranges let
    /// it go first; a range reaching across words marks each; a clear
    /// forgets them all.
    #[test]
    fn grains_order_a_copy_after_writes_sharing_a_grain() {
        let copies = [(true, 0, 16), (false, 128, 4_096)];
        let (steps, _) = plan(&copies, false, &mut Spans::default());
        assert_eq!(steps, [Step::Alone(1), Step::Merged(vec![0])]);
        let mut grains = Grains::new();
        let (steps, _) = plan(&copies, false, &mut grains);
        assert_eq!(steps, [Step::Merged(vec![0]), Step::Alone(1)]);
        grains.clear();
        grains.add(256 * 63, 256 * 65 + 1);
        assert!(grains.meets(256 * 63, 256 * 63 + 1));
        assert!(grains.meets(256 * 64, 256 * 64 + 1));
        assert!(grains.meets(256 * 65 + 200, 256 * 65 + 201));
        assert!(!grains.meets(256 * 66, 256 * 70));
        assert!(!grains.meets(0, 256 * 63));
        assert!(!grains.meets(256 * 64, 256 * 64));
        grains.clear();
        assert!(!grains.meets(0, 256 * 1_000));
        grains.add(1 << 40, (1 << 40) + 16);
        assert!(grains.meets(0, 1));
        grains.clear();
        assert!(!grains.meets(0, 1));
    }

    /// Random mixes of small writes and large copies, uploaded as planned,
    /// give the same bytes as applying every write in cut order, with and
    /// without holding.
    #[test]
    fn sends_leave_the_bytes_the_order_cut_leaves() {
        let mut seed = 0x9E37_79B9_u64;
        let mut next = |below: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % below
        };
        for round in 0..200 {
            let count = 1 + next(60);
            let mut held: Vec<Vec<u8>> = Vec::new();
            let mut copies: Vec<(bool, u64, u64, usize)> = Vec::new();
            for number in 0..count {
                let small = next(4) != 0;
                let length = if small {
                    1 + next(300)
                } else {
                    300 + next(2_000)
                };
                let at = next(4_096 - length.min(4_095));
                let byte = u8::try_from(number % 251 + 1).unwrap();
                held.push(vec![byte; usize::try_from(length).unwrap()]);
                copies.push((small, at, length, held.len() - 1));
            }
            let mut wanted = vec![0_u8; 4_096];
            for &(_, at, _, place) in &copies {
                let at = usize::try_from(at).unwrap();
                wanted[at..at + held[place].len()].copy_from_slice(&held[place]);
            }
            let put = |card: &mut [u8], indexes: &[usize]| {
                let mut writes: Vec<Small> = indexes
                    .iter()
                    .map(|&index| {
                        let (_, at, length, place) = copies[index];
                        Small {
                            number: u64::try_from(index).unwrap(),
                            at,
                            length,
                            bytes: held[place].as_ptr().expose_provenance(),
                        }
                    })
                    .collect();
                for span in spans(&mut writes, 512) {
                    let at = usize::try_from(span.at).unwrap();
                    let length = usize::try_from(span.length).unwrap();
                    lay(&span, &writes, &mut card[at..at + length]);
                }
            };
            let mut grains = Grains::new();
            for (holding, by_grains) in [(false, false), (true, false), (false, true), (true, true)]
            {
                let mut card = vec![0_u8; 4_096];
                let shape: Vec<(bool, u64, u64)> = copies
                    .iter()
                    .map(|&(small, at, length, _)| (small, at, length))
                    .collect();
                let (steps, left) = if by_grains {
                    plan(&shape, holding, &mut grains)
                } else {
                    plan(&shape, holding, &mut Spans::default())
                };
                for step in &steps {
                    match step {
                        Step::Alone(index) => {
                            let (_, at, _, place) = copies[*index];
                            let at = usize::try_from(at).unwrap();
                            card[at..at + held[place].len()].copy_from_slice(&held[place]);
                        }
                        Step::Merged(indexes) => put(&mut card, indexes),
                    }
                }
                put(&mut card, &left);
                assert_eq!(
                    card, wanted,
                    "round {round}, holding {holding}, grains {by_grains}"
                );
            }
        }
    }
}
