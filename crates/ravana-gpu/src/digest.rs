//! Digests that tell whether bytes changed since they were last read: four
//! lanes of 64-bit words, each step a bijection of its lane, so a change to
//! any one word always shows. A digest can be taken a piece at a time.

/// The mixing constant.
const MIX: u64 = 0x9E37_79B9_7F4A_7C15;

/// Bytes mixed in one step.
const BLOCK: usize = 32;

/// A digest being taken.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Digest {
    /// The lanes.
    lanes: [u64; 4],
    /// Bytes taken so far.
    length: u64,
    /// Bytes taken past the last whole block.
    pending: [u8; BLOCK],
    /// How many of them.
    held: usize,
}

impl Digest {
    /// A digest of nothing yet.
    pub(crate) const fn new() -> Self {
        Self {
            lanes: [
                MIX,
                MIX.rotate_left(16),
                MIX.rotate_left(32),
                MIX.rotate_left(48),
            ],
            length: 0,
            pending: [0; BLOCK],
            held: 0,
        }
    }

    /// Mixes one block into the lanes.
    fn block(&mut self, block: &[u8; BLOCK]) {
        let (words, _) = block.as_chunks::<8>();
        for (lane, word) in self.lanes.iter_mut().zip(words) {
            *lane = (*lane ^ u64::from_le_bytes(*word))
                .wrapping_mul(MIX)
                .rotate_left(31);
        }
    }

    /// Takes the next `bytes`.
    pub(crate) fn feed(&mut self, mut bytes: &[u8]) {
        self.length += bytes.len() as u64;
        if self.held > 0 {
            let fill = (BLOCK - self.held).min(bytes.len());
            if let (Some(to), Some(from)) = (
                self.pending.get_mut(self.held..self.held + fill),
                bytes.get(..fill),
            ) {
                to.copy_from_slice(from);
            }
            self.held += fill;
            bytes = bytes.get(fill..).unwrap_or_default();
            if self.held < BLOCK {
                return;
            }
            let block = self.pending;
            self.block(&block);
            self.held = 0;
        }
        let (blocks, rest) = bytes.as_chunks::<BLOCK>();
        for block in blocks {
            self.block(block);
        }
        if let Some(to) = self.pending.get_mut(..rest.len()) {
            to.copy_from_slice(rest);
        }
        self.held = rest.len();
    }

    /// The digest of everything taken: the last block padded with zeros,
    /// and the length folded in.
    pub(crate) fn finish(mut self) -> u64 {
        let mut tail = [0_u8; BLOCK];
        if let (Some(to), Some(from)) = (tail.get_mut(..self.held), self.pending.get(..self.held)) {
            to.copy_from_slice(from);
        }
        self.block(&tail);
        self.lanes.iter().fold(self.length, |hash, lane| {
            (hash ^ lane).wrapping_mul(MIX).rotate_left(29)
        })
    }
}

/// The digest of `bytes`.
pub(crate) fn digest(bytes: &[u8]) -> u64 {
    let mut digest = Digest::new();
    digest.feed(bytes);
    digest.finish()
}

#[cfg(test)]
mod tests {
    use super::{Digest, digest};

    /// Digests taken a piece at a time match those taken at once, however
    /// the pieces fall, and one byte more or less shows.
    #[test]
    fn pieces_match_the_whole() {
        let bytes: Vec<u8> = (0..1000_u32)
            .map(|at| u8::try_from(at * 31 % 251).unwrap())
            .collect();
        for cut in [0, 1, 31, 32, 33, 500, 999, 1000] {
            let mut pieces = Digest::new();
            pieces.feed(&bytes[..cut]);
            pieces.feed(&bytes[cut..]);
            assert_eq!(pieces.finish(), digest(&bytes));
        }
        let mut bytes_one_at_a_time = Digest::new();
        for byte in &bytes {
            bytes_one_at_a_time.feed(std::slice::from_ref(byte));
        }
        assert_eq!(bytes_one_at_a_time.finish(), digest(&bytes));
        assert_ne!(digest(&bytes[..999]), digest(&bytes));
        let mut changed = bytes.clone();
        changed[640] ^= 1;
        assert_ne!(digest(&changed), digest(&bytes));
    }
}
