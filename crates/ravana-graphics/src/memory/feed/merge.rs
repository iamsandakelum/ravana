//! Merging of small fed-heap writes before upload.
//!
//! A write of at most [`SMALL`] bytes is a small write. Its bytes are kept
//! in cached memory until a send. The send sorts its small writes by
//! address and joins writes that overlap or touch into spans. Where writes
//! overlap, the write cut last wins. Each span is uploaded as one copy.
//!
//! Gaps between writes are never filled from title memory. A span holds
//! only announced bytes, so no unannounced title write reaches the GPU
//! early. A large copy is ordered after the small writes it overlaps.

use std::ops::Range;

use super::super::copy_queue::Spans;

/// The largest small write, in bytes.
pub(super) const SMALL: u64 = 4 << 10;

/// The largest span built from touching writes, in bytes. Overlapping
/// writes always join a span, whatever its size.
pub(super) const MOST_SPAN: u64 = 256 << 10;

/// A small write waiting to be uploaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
pub(super) fn plan(copies: &[(bool, u64, u64)], hold: bool) -> (Vec<Step>, Vec<usize>) {
    let mut steps = Vec::new();
    let mut pending: Vec<usize> = Vec::new();
    let mut covered = Spans::default();
    for (index, &(small, at, length)) in copies.iter().enumerate() {
        if small {
            pending.push(index);
            covered.add(at, at + length);
            continue;
        }
        if !pending.is_empty() && covered.meets(at, at + length) {
            steps.push(Step::Merged(std::mem::take(&mut pending)));
            covered = Spans::default();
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
    use super::{Small, Span, Step, lay, plan, spans};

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
    /// the last small writes are returned instead of merged.
    #[test]
    fn copies_of_their_own_keep_their_order_against_small_writes() {
        let copies = [
            (true, 0, 64),
            (false, 1_000, 4_096),
            (true, 64, 64),
            (false, 32, 8_192),
            (true, 100, 8),
        ];
        let (steps, left) = plan(&copies, false);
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
        let (steps, left) = plan(&copies, true);
        assert_eq!(
            steps,
            [Step::Alone(1), Step::Merged(vec![0, 2]), Step::Alone(3)]
        );
        assert_eq!(left, [4]);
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
            for holding in [false, true] {
                let mut card = vec![0_u8; 4_096];
                let shape: Vec<(bool, u64, u64)> = copies
                    .iter()
                    .map(|&(small, at, length, _)| (small, at, length))
                    .collect();
                let (steps, left) = plan(&shape, holding);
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
                assert_eq!(card, wanted, "round {round}, holding {holding}");
            }
        }
    }
}
