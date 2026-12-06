//! Fingerprints of a texture's title memory, to tell whether it changed
//! since its copy was filled: a texture streams in whole levels, its small
//! ones lying first, so all of its memory up to 48 KiB is digested, and of
//! more only 16 KiB at its start, its middle and its end, each as
//! `copies::digest_of` digests bytes, folded together, never 0. A copy
//! notes the fingerprint of the bytes it was filled with, and a look at its
//! memory later takes the same windows where the memory lies, so a look
//! costs at most 48 KiB of digest whatever the texture's size.

use std::cell::RefCell;

use super::copies::{digest_in_place, digest_of};

/// The bytes of one window.
const WINDOW: usize = 16 << 10;

/// The bytes up to which all of the memory is digested.
const WHOLE: usize = 3 * WINDOW;

thread_local! {
    /// The bytes of a window read through the book's views and Windows.
    static READ: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// The windows of memory of `size` bytes a fingerprint digests, as
/// offsets and lengths: the whole up to 48 KiB, else 16 KiB at the start,
/// at the middle rounded down to 4 KiB, and at the end.
fn windows(size: usize) -> Vec<(usize, usize)> {
    if size <= WHOLE {
        return vec![(0, size)];
    }
    vec![
        (0, WINDOW),
        ((size / 2) & !0xFFF, WINDOW),
        (size - WINDOW, WINDOW),
    ]
}

/// The fingerprint folded from the digests `digests` of a memory's
/// windows, never 0.
fn folded(digests: impl IntoIterator<Item = u64>) -> u64 {
    digests
        .into_iter()
        .fold(0, |print: u64, digest| print.rotate_left(37) ^ digest)
        | 1
}

/// The fingerprint of `bytes`, a texture's memory as read.
pub fn of(bytes: &[u8]) -> u64 {
    folded(
        windows(bytes.len())
            .into_iter()
            .map(|(offset, length)| digest_of(&bytes[offset..offset + length])),
    )
}

/// The fingerprint of title memory `[from, from + size)` where it lies:
/// each window digested in place where no book view shows it, its mapping
/// holds steady and it is all readable, else read through the book's views
/// and Windows as a read for an upload reads it, bytes not there taken as
/// zeros; none for an empty range or one past the end of the address
/// space.
pub fn in_place(from: usize, size: usize) -> Option<u64> {
    if size == 0 || from.checked_add(size).is_none() {
        return None;
    }
    let parts = windows(size);
    if let Some(digests) = parts
        .iter()
        .map(|&(offset, length)| digest_in_place(from + offset, length))
        .collect::<Option<Vec<u64>>>()
    {
        return Some(folded(digests));
    }
    let digests = READ.with(|read| {
        let mut read = read.borrow_mut();
        parts
            .iter()
            .map(|&(offset, length)| {
                read.clear();
                read.resize(length, 0);
                let _ = crate::memory::copy::read_gap(from + offset, &mut read);
                digest_of(&read)
            })
            .collect::<Vec<u64>>()
    });
    Some(folded(digests))
}

#[cfg(test)]
mod tests;
