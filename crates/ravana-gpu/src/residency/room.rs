//! Whether the card and the PC have room for new memory of the card: the
//! card's use with it stays 256 MiB under its budget, and the PC keeps
//! 1.5 GiB of commit free besides, as the card's memory is charged to the
//! process's commit one to one.

/// Bytes of the card's budget new memory leaves free.
const CARD_SPARE: u64 = 256 << 20;

/// Bytes of commit new memory leaves free.
const COMMIT_SPARE: u64 = 3 << 29;

/// The least bytes new memory is weighed as: a block's.
const LEAST: u64 = 64 << 20;

/// Whether `bytes` of new card memory fit: under the card's budget less
/// [`CARD_SPARE`], with [`COMMIT_SPARE`] of commit left.
pub(super) fn new_memory(bytes: u64) -> bool {
    let card = crate::budget::card();
    let weighed = bytes.max(LEAST);
    let used = card.used + crate::budget::since_asked(&card);
    let fits_card = card.budget == 0 || used + weighed <= card.budget.saturating_sub(CARD_SPARE);
    let commit = ravana_sys::memory::status().map_or(u64::MAX, |status| status.commit_available);
    fits_card && commit >= COMMIT_SPARE + bytes
}
