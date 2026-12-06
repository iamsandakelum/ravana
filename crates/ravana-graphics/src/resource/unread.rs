//! Uploads left out because a texture's memory was not all there: those
//! waiting out the frames before partly readable memory is read again,
//! those whose read found only zeros, and those whose read found the
//! memory not all there, which are never staged with zeros for what is
//! missing. Each is counted each second; the first 32, then every power of
//! two, are told with the texture's address, bytes, format and layout and
//! the 64 KiB blocks of its range the reader could not read, with no book
//! view there or in one.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::formats::ResourceDescription;

/// Why an upload was left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Its partly readable memory waits for its next read.
    Waiting,
    /// A read of its partly readable memory found only zeros.
    Zeros,
    /// A read of its memory found it not all there.
    Partial,
}

/// Uploads left out since the meter last spoke: waiting, zeros, partial.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Uploads left out since the start.
static SEEN: AtomicU64 = AtomicU64::new(0);

/// The uploads told before only powers of two are.
const TOLD_FIRST: u64 = 32;

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Notes an upload left out for `why`, of the texture of `description`
/// whose copy starts at level `base`, reading `bytes` of title memory
/// from `address`: counted, and told among the first 32 and at every power
/// of two.
pub fn note(
    why: Why,
    (address, bytes): (usize, usize),
    description: &ResourceDescription,
    base: u32,
) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    let (index, said) = match why {
        Why::Waiting => (0, "waiting"),
        Why::Zeros => (1, "zeros"),
        Why::Partial => (2, "partial"),
    };
    COUNTS[index].fetch_add(1, Ordering::Relaxed);
    let seen = SEEN.fetch_add(1, Ordering::Relaxed) + 1;
    if seen > TOLD_FIRST && !seen.is_power_of_two() {
        return;
    }
    let unread = crate::memory::copy::unread_blocks(address, bytes);
    tracing::info!(
        target: "d3d12",
        seen,
        why = said,
        address = format_args!("{address:#x}"),
        bytes,
        format = description.format,
        layout = format_args!("{:#x}", description.layout),
        width = description.width,
        height = description.height,
        levels = description.mips,
        base,
        blocks = unread.blocks,
        unread_without_book = unread.without_book,
        unread_in_book = unread.in_book,
        "a texture's upload left out, its memory not all there"
    );
}

/// Tells the uploads left out in the last second when there were any.
fn speak(_frames: u64, _long: bool) {
    let [waiting, zeros, partial] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if waiting + zeros + partial > 0 {
        tracing::info!(target: "d3d12", waiting, zeros, partial, "texture uploads left out in the last second, their memory not all there");
    }
}
