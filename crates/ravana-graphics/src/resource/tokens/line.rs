//! The tokens' line: once a meter second in which the run's layer counted
//! anything, what it counted in that second, with the premise of another
//! description since the start and what it holds now beside it.

use std::sync::atomic::{AtomicU64, Ordering};

use super::{COUNTS, Count, Premise, layer};

/// The counts the line tells, in its order.
const TOLD: [Count; 17] = [
    Count::HandedWhole,
    Count::HandedInPlace,
    Count::Grown,
    Count::Shrunk,
    Count::Released,
    Count::Reads,
    Count::ReadBytes,
    Count::DetiledBytes,
    Count::NoUpload,
    Count::NotDetiled,
    Count::CardCopies,
    Count::CardBytes,
    Count::Viewed,
    Count::Exchanged,
    Count::Drains,
    Count::Uploads,
    Count::Remade,
];

/// Each count as the last line took it.
static LAST: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// `bytes` in megabytes.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's bytes are far below 2^52"
)]
fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1_u32 << 20)
}

/// How far `count` moved since the last line, taken.
fn moved(count: Count) -> u64 {
    let now = layer().count(count);
    now.wrapping_sub(LAST[count as usize].swap(now, Ordering::Relaxed))
}

/// Says, once a meter second in which the run's layer counted anything,
/// the tokens handed out whole and in place, the level sets grown and
/// shrunk, the tokens released, the reads asked for and their megabytes,
/// the megabytes detiled, the buffers left for want of upload memory and
/// the pieces not detiled, the subresources copied on the card and their
/// megabytes, the views of tokens written, the textures exchanged, the
/// drains that sent a list with the subresources they uploaded and the
/// textures whose slots were made again, in that second; the views of
/// another description since the start; and the tokens alive, the buffers
/// not landed, those waiting for upload memory and the textures waiting
/// for their drains.
pub fn speak(_frames: u64, _long: bool) {
    let second = TOLD.map(moved);
    if second.iter().all(|&value| value == 0) {
        return;
    }
    let [
        whole,
        in_place,
        grown,
        shrunk,
        released,
        reads,
        read_bytes,
        detiled_bytes,
        no_upload,
        not_detiled,
        card_copies,
        card_bytes,
        views,
        exchanged,
        drains,
        uploads,
        remade,
    ] = second;
    let layer = layer();
    let gauges = layer.gauges();
    tracing::info!(
        target: "d3d12",
        whole,
        in_place,
        grown,
        shrunk,
        released,
        reads,
        read_mb = format_args!("{:.1}", megabytes(read_bytes)),
        detiled_mb = format_args!("{:.1}", megabytes(detiled_bytes)),
        no_upload,
        not_detiled,
        card_copies,
        card_copies_mb = format_args!("{:.1}", megabytes(card_bytes)),
        views,
        other_description = layer.broken(Premise::OtherDescription),
        exchanged,
        drains,
        uploads,
        remade,
        live = gauges.tokens,
        buffers = gauges.buffers,
        deferred = gauges.deferred,
        waiting = gauges.waiting,
        "tokens in the last second"
    );
}
