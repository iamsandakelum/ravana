//! Where a range of title memory lies, for the CPU and the copy queue: runs
//! of pages the page directory shows in one arena at following offsets,
//! which the CPU reads through Ravana's own view of the section whatever
//! the game's protection and the copy queue reads from the arena's buffer;
//! pages with no arena the CPU may read at the game's own address; and
//! pages nothing shows. Bytes are only ever copied out of memory the game
//! may be writing, never borrowed.

use crate::arena::Arena;
use crate::digest::Digest;
use crate::directory::{PAGE, PAGE_BITS};

/// Bytes a digest copies out at a time.
const CHUNK: usize = 16 << 10;

/// Bytes of each piece a sample takes.
const SAMPLE: usize = 64;

/// Bytes from one piece of a sample to the next: a little over 4 KiB and
/// a multiple of no row pitch a plane is laid out at, so the pieces fall
/// at every column in turn.
const SAMPLE_EVERY: u64 = 65 * SAMPLE as u64;

/// Where one run of pages lies.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Lie {
    /// In an arena, from this byte of its section on.
    Arena {
        /// The arena.
        arena: &'static Arena,
        /// The byte of the section the run's first byte is.
        offset: u64,
    },
    /// In memory the CPU reads at the game's own address.
    Address,
    /// Nowhere.
    Missing,
}

/// A run of pages that lie together.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Run {
    /// Its first byte's title address.
    pub(crate) start: u64,
    /// Its bytes.
    pub(crate) bytes: u64,
    /// Where it lies.
    pub(crate) lie: Lie,
}

impl Run {
    /// The title address past its last byte.
    pub(crate) const fn end(&self) -> u64 {
        self.start + self.bytes
    }

    /// Where the CPU reads the byte at title address `va` in it, and the
    /// bytes from there to its end; `None` where nothing shows.
    fn pointer(&self, va: u64) -> Option<(*const u8, u64)> {
        let into = va
            .checked_sub(self.start)
            .filter(|&into| into < self.bytes)?;
        let left = self.bytes - into;
        match self.lie {
            Lie::Arena { arena, offset } => Some((arena.at(offset + into, left)?, left)),
            Lie::Address => Some((
                std::ptr::with_exposed_provenance::<u8>(usize::try_from(va).ok()?),
                left,
            )),
            Lie::Missing => None,
        }
    }
}

/// The runs a range of title memory lies in, in address order; kept by a
/// worker from job to job.
#[derive(Debug, Default)]
pub(crate) struct Pages {
    /// The runs.
    runs: Vec<Run>,
    /// The run the last lookup found.
    hint: std::cell::Cell<usize>,
}

impl Pages {
    /// Finds where the `bytes` from `va` lie.
    pub(crate) fn read(&mut self, va: u64, bytes: u64) {
        self.runs.clear();
        self.hint.set(0);
        let end = va.saturating_add(bytes);
        let title = crate::title::title();
        let mut at = va;
        while at < end {
            let page_end = ((at >> PAGE_BITS) + 1) << PAGE_BITS;
            let take = page_end.min(end) - at;
            let lie = usize::try_from(at >> PAGE_BITS)
                .ok()
                .and_then(|page| title.locate(page))
                .map_or(Lie::Missing, |(arena, offset)| Lie::Arena {
                    arena,
                    offset: offset + (at & (PAGE - 1)),
                });
            self.push(at, take, lie);
            at += take;
        }
        self.settle_unshown();
    }

    /// Adds `bytes` from `va` lying as `lie`, joined to the last run when
    /// they follow it there.
    fn push(&mut self, va: u64, bytes: u64, lie: Lie) {
        if let Some(last) = self.runs.last_mut() {
            let follows = match (last.lie, lie) {
                (
                    Lie::Arena { arena, offset },
                    Lie::Arena {
                        arena: next,
                        offset: next_offset,
                    },
                ) => std::ptr::eq(arena, next) && offset + last.bytes == next_offset,
                (Lie::Missing, Lie::Missing) | (Lie::Address, Lie::Address) => true,
                _ => false,
            };
            if follows && last.end() == va {
                last.bytes += bytes;
                return;
            }
        }
        self.runs.push(Run {
            start: va,
            bytes,
            lie,
        });
    }

    /// Splits each run no arena shows into the pages the CPU may read at
    /// the game's address and those it may not.
    fn settle_unshown(&mut self) {
        if self.runs.iter().all(|run| !matches!(run.lie, Lie::Missing)) {
            return;
        }
        let runs = std::mem::take(&mut self.runs);
        for run in runs {
            if !matches!(run.lie, Lie::Missing) {
                self.push(run.start, run.bytes, run.lie);
                continue;
            }
            if readable(run.start, run.bytes) {
                self.push(run.start, run.bytes, Lie::Address);
                continue;
            }
            let mut at = run.start;
            while at < run.end() {
                let page_end = (((at >> PAGE_BITS) + 1) << PAGE_BITS).min(run.end());
                let lie = if readable(at, page_end - at) {
                    Lie::Address
                } else {
                    Lie::Missing
                };
                self.push(at, page_end - at, lie);
                at = page_end;
            }
        }
    }

    /// The runs, in address order.
    #[cfg(test)]
    pub(crate) fn runs(&self) -> &[Run] {
        &self.runs
    }

    /// The run holding title address `va`.
    pub(crate) fn run(&self, va: u64) -> Option<&Run> {
        let hint = self.hint.get();
        if let Some(run) = self
            .runs
            .get(hint)
            .filter(|run| run.start <= va && va < run.end())
        {
            return Some(run);
        }
        let at = self.runs.partition_point(|run| run.end() <= va);
        let run = self.runs.get(at).filter(|run| run.start <= va)?;
        self.hint.set(at);
        Some(run)
    }

    /// Whether every byte of `[start, end)` shows somewhere the CPU reads.
    pub(crate) fn mapped(&self, start: u64, end: u64) -> bool {
        let mut at = start;
        while at < end {
            match self.run(at) {
                Some(run) if !matches!(run.lie, Lie::Missing) => at = run.end(),
                _ => return false,
            }
        }
        true
    }

    /// Copies the `bytes` bytes at title address `va` to `out`; false, with
    /// `out` partly written, where a byte shows nowhere.
    ///
    /// # Safety
    ///
    /// `out` is valid for writes of `bytes` bytes.
    pub(crate) unsafe fn copy(&self, va: u64, out: *mut u8, bytes: usize) -> bool {
        let mut done = 0;
        while done < bytes {
            let at = va + done as u64;
            let Some((from, left)) = self.run(at).and_then(|run| run.pointer(at)) else {
                return false;
            };
            let take = usize::try_from(left)
                .unwrap_or(usize::MAX)
                .min(bytes - done);
            let to = out.wrapping_add(done);
            unsafe { std::ptr::copy_nonoverlapping(from, to, take) };
            done += take;
        }
        true
    }

    /// Feeds the bytes of `[start, end)` to `digest` in address order,
    /// zeros where nothing shows, copying them out through `chunk`.
    pub(crate) fn feed(&self, start: u64, end: u64, digest: &mut Digest, chunk: &mut Vec<u8>) {
        if chunk.len() < CHUNK {
            chunk.resize(CHUNK, 0);
        }
        let mut at = start;
        while at < end {
            let take = usize::try_from(end - at).unwrap_or(CHUNK).min(CHUNK);
            let Some(piece) = chunk.get_mut(..take) else {
                return;
            };
            self.fill(at, piece);
            digest.feed(piece);
            at += take as u64;
        }
    }

    /// The digest of a sample of `[start, end)`: 64 bytes of every 4160,
    /// zeros where nothing shows. A plane written whole, as a video's frame
    /// is, changes it; a few bytes written elsewhere may not.
    pub(crate) fn sample(&self, start: u64, end: u64) -> u64 {
        let mut digest = Digest::new();
        let mut piece = [0_u8; SAMPLE];
        let mut at = start;
        while at < end {
            let take = usize::try_from(end - at).map_or(SAMPLE, |left| left.min(SAMPLE));
            if let Some(part) = piece.get_mut(..take) {
                self.fill(at, part);
                digest.feed(part);
            }
            at = at.saturating_add(SAMPLE_EVERY);
        }
        digest.finish()
    }

    /// Fills `out` with the bytes from title address `va`, zeros where
    /// nothing shows.
    fn fill(&self, va: u64, out: &mut [u8]) {
        if !unsafe { self.copy(va, out.as_mut_ptr(), out.len()) } {
            out.fill(0);
            let _ = unsafe { self.copy_shown(va, out.as_mut_ptr(), out.len()) };
        }
    }

    /// Copies what shows of the `bytes` bytes at `va` to `out`, leaving the
    /// rest as it was; whether anything showed.
    ///
    /// # Safety
    ///
    /// `out` is valid for writes of `bytes` bytes.
    unsafe fn copy_shown(&self, va: u64, out: *mut u8, bytes: usize) -> bool {
        let end = va + bytes as u64;
        let mut any = false;
        for run in self
            .runs
            .iter()
            .filter(|run| run.start < end && va < run.end())
        {
            let from = run.start.max(va);
            let to = run.end().min(end);
            let Some((source, _)) = run.pointer(from) else {
                continue;
            };
            let (Ok(skip), Ok(length)) = (usize::try_from(from - va), usize::try_from(to - from))
            else {
                continue;
            };
            unsafe { std::ptr::copy_nonoverlapping(source, out.wrapping_add(skip), length) };
            any = true;
        }
        any
    }

    /// The digest of the bytes of `[start, end)`, as [`Pages::feed`] reads
    /// them; a range that fits a chunk is digested in one piece.
    pub(crate) fn digest(&self, start: u64, end: u64, chunk: &mut Vec<u8>) -> u64 {
        let length = usize::try_from(end.saturating_sub(start)).unwrap_or(usize::MAX);
        if length <= CHUNK {
            if chunk.len() < length {
                chunk.resize(length, 0);
            }
            if let Some(piece) = chunk.get_mut(..length) {
                self.fill(start, piece);
                return crate::digest::digest(piece);
            }
        }
        let mut digest = Digest::new();
        self.feed(start, end, &mut digest, chunk);
        digest.finish()
    }
}

/// Whether the CPU may read the `bytes` at title address `va` where they
/// are.
fn readable(va: u64, bytes: u64) -> bool {
    match (usize::try_from(va), usize::try_from(bytes)) {
        (Ok(start), Ok(length)) => ravana_sys::vm::readable(start, length),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{Lie, Pages};
    use crate::digest::digest;

    /// Memory of the process lies at its own address in one run; its
    /// digest, taken a chunk at a time, is that of the bytes together.
    #[test]
    fn digests_process_memory() {
        let bytes: Vec<u8> = (0..300_000_u32)
            .map(|at| u8::try_from(at * 13 % 251).unwrap())
            .collect();
        let va = bytes.as_ptr() as u64;
        let mut pages = Pages::default();
        pages.read(va, bytes.len() as u64);
        assert!(
            pages
                .runs()
                .iter()
                .all(|run| matches!(run.lie, Lie::Address))
        );
        assert_eq!(pages.runs().len(), 1);
        assert!(pages.mapped(va, va + bytes.len() as u64));
        let mut chunk = Vec::new();
        assert_eq!(
            pages.digest(va, va + bytes.len() as u64, &mut chunk),
            digest(&bytes)
        );
        let mut out = vec![0_u8; 1000];
        assert!(unsafe { pages.copy(va + 70_000, out.as_mut_ptr(), out.len()) });
        assert_eq!(out, bytes[70_000..71_000]);
        let pieces: Vec<u8> = bytes
            .chunks(4160)
            .flat_map(|step| step.iter().take(64).copied())
            .collect();
        let end = va + bytes.len() as u64;
        assert_eq!(pages.sample(va, end), digest(&pieces));
    }

    /// Memory nothing shows is missing, and reads as zeros in digests.
    #[test]
    fn missing_memory() {
        let va = 0x7FFF_0000_0000_u64;
        let mut pages = Pages::default();
        pages.read(va, 3 << 16);
        assert!(
            pages
                .runs()
                .iter()
                .all(|run| matches!(run.lie, Lie::Missing))
        );
        assert!(!pages.mapped(va, va + 1));
        let mut chunk = Vec::new();
        assert_eq!(
            pages.digest(va, va + 1000, &mut chunk),
            digest(&[0_u8; 1000])
        );
    }
}
