//! Pieces: a copy of title memory is cut at multiples of 64 KiB of title
//! addresses, not of its own offsets, so the card's compare and the
//! processor cut the same bytes however a copy starts. A copy that does
//! not start on a 64 KiB line has a skew, where it starts inside its piece
//! 0; piece 0 holds offset 0, and each later piece starts on a line.

/// The bytes of a piece.
pub const PIECE: u64 = 64 << 10;

/// The alignment the compare reads with.
pub const HASH_STEP: u64 = 16;

/// Where a copy starting at `start` begins inside its first piece.
pub const fn skew(start: u64) -> u64 {
    start % PIECE
}

/// The offsets `[from, to)` piece `piece` of a copy at `start` of
/// `length` bytes holds.
pub const fn span(start: u64, length: u64, piece: u64) -> (u64, u64) {
    let line = start / PIECE + piece;
    let from = (line * PIECE).saturating_sub(start);
    let end = (line + 1) * PIECE - start;
    let to = if end < length { end } else { length };
    (from, to)
}

/// The first and last piece holding offsets `[from, to)` of a copy at
/// `start`, for `from < to`.
pub const fn holding(start: u64, from: u64, to: u64) -> (u64, u64) {
    let base = start / PIECE;
    (
        (start + from) / PIECE - base,
        (start + to - 1) / PIECE - base,
    )
}

/// How many pieces a copy at `start` of `length` bytes has.
pub const fn count(start: u64, length: u64) -> u64 {
    if length == 0 {
        0
    } else {
        holding(start, 0, length).1 + 1
    }
}

/// Ranges `(from, to)` joined where they overlap or touch, in order; empty
/// ones left out.
pub fn join_ranges(ranges: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut sorted: Vec<(u64, u64)> = ranges
        .iter()
        .copied()
        .filter(|&(from, to)| from < to)
        .collect();
    sorted.sort_unstable();
    let mut joined: Vec<(u64, u64)> = Vec::with_capacity(sorted.len());
    for (from, to) in sorted {
        match joined.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => joined.push((from, to)),
        }
    }
    joined
}

/// Runs `(first piece, count)` joined where they overlap or touch, each
/// piece once, in order; empty runs left out.
pub fn join_runs(runs: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let ranges: Vec<(u64, u64)> = runs
        .iter()
        .map(|&(first, count)| (first, first.saturating_add(count)))
        .collect();
    join_ranges(&ranges)
        .into_iter()
        .map(|(from, to)| (from, to - from))
        .collect()
}

/// The runs `(first piece, count)` of a copy at `start` of `length` bytes
/// that hold `ranges` of its offsets, cut to the copy, joined and in
/// order.
pub fn piece_runs(start: u64, length: u64, ranges: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let runs: Vec<(u64, u64)> = ranges
        .iter()
        .filter_map(|&(from, to)| {
            let to = to.min(length);
            (from < to).then(|| {
                let (first, last) = holding(start, from, to);
                (first, last - first + 1)
            })
        })
        .collect();
    join_runs(&runs)
}

/// The bytes the compare hashes of piece `piece` of a copy at `start` of
/// `length` bytes: the piece's offsets widened to 16 bytes, the end at
/// most `hash_size`.
pub const fn hashed(start: u64, length: u64, piece: u64, hash_size: u64) -> (u64, u64) {
    let (from, to) = span(start, length, piece);
    let low = from / HASH_STEP * HASH_STEP;
    let high = to.div_ceil(HASH_STEP) * HASH_STEP;
    let high = if high > hash_size { hash_size } else { high };
    (low, high)
}
