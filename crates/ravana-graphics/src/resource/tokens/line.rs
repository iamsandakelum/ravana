//! The tokens' lines: once a meter second in which the run's layer counted
//! anything, what it counted in that second, with the premise of another
//! description since the start and what it holds now beside it; and while
//! it keeps textures, once a second in which its store counted anything,
//! what the store answered, kept and dropped, beside the card's figures it
//! was last trimmed by; and once a second in which textures moved out of
//! blocks leaving the card, what moved and what was dropped for it.

use std::sync::atomic::{AtomicU64, Ordering};

use super::{COUNTS, Count, Premise, drops, layer};

/// The counts the line tells, in its order.
const TOLD: [Count; 22] = [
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
    Count::MadeAhead,
    Count::MadeByDrain,
    Count::OpsAhead,
    Count::OpsAtDrain,
    Count::KeptBack,
];

/// The counts the kept textures' line tells, in its order.
const KEPT: [Count; 15] = [
    Count::FromShown,
    Count::FromKept,
    Count::NotFound,
    Count::ReadsSaved,
    Count::ReadBytesSaved,
    Count::KeptEntered,
    Count::Dropped,
    Count::DroppedBytes,
    Count::LetGo,
    Count::LetGoBytes,
    Count::LetGoOver,
    Count::Superseded,
    Count::NotIndexed,
    Count::KeptSame,
    Count::KeptDifferent,
];

/// The counts the loaded textures' line tells, in its order.
const LOADED: [Count; 12] = [
    Count::HandedLoaded,
    Count::LoadedRefused,
    Count::LoadedReleased,
    Count::NamedByNothing,
    Count::LoadedBytes,
    Count::LoadedObjects,
    Count::ImagesStaged,
    Count::ImagesRead,
    Count::ImagesWaitedMs,
    Count::PagesDiscarded,
    Count::PagesReset,
    Count::PagesOutside,
];

/// The counts the moved textures' line tells, in its order.
const MOVED: [Count; 6] = [
    Count::Moved,
    Count::MovedBytes,
    Count::MoveRefused,
    Count::MoveDeferred,
    Count::KeptLeft,
    Count::KeptLeftBytes,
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

/// Says the tokens' line, and the kept textures' line while the run's
/// layer keeps textures; the level drops' textures made ahead and left to
/// the drain in the second handed to Ravana's panels while one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's textures are far below 2^52"
)]
pub fn speak(_frames: u64, _long: bool) {
    let [ahead, left] = drops::take_second();
    crate::output::overlay::drops_second(ahead as f64, left as f64);
    tell_tokens((ahead, left));
    if layer().keeps() {
        tell_kept();
    }
    tell_loaded();
    tell_moved();
}

/// Says, once a meter second in which the run's layer counted anything,
/// the tokens handed out whole and in place, the level sets grown and
/// shrunk, the tokens released, the reads asked for and their megabytes,
/// the megabytes detiled, the buffers left for want of upload memory and
/// the pieces not detiled, the subresources copied on the card and their
/// megabytes, the views of tokens written, the textures exchanged, the
/// drains that sent a list with the subresources they uploaded, the
/// textures whose slots were made again, the textures made by the workers
/// that detiled their levels and those the drains made, the ops recorded
/// ahead by the drains' thread and those the drains recorded themselves,
/// the changes missing pieces that left the complete texture shown, and
/// the level drops' textures made ahead on the drops' thread and left to
/// the drain,
/// `drops`, in that second; the views of
/// another description since the start; and the tokens alive, the buffers
/// not landed, those waiting for upload memory and the textures waiting
/// for their drains.
fn tell_tokens((drops_ahead, drops_left): (u64, u64)) {
    let second = TOLD.map(moved);
    if second.iter().all(|&value| value == 0) && drops_ahead + drops_left == 0 {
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
        made_ahead,
        made_by_drain,
        ops_ahead,
        ops_at_drain,
        kept_back,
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
        made_ahead,
        made_by_drain,
        ops_ahead,
        ops_at_drain,
        kept_back,
        drops_ahead,
        drops_left,
        live = gauges.tokens,
        buffers = gauges.buffers,
        deferred = gauges.deferred,
        waiting = gauges.waiting,
        "tokens in the last second"
    );
}

/// Says, once a meter second in which the store counted anything, the
/// changes it answered from textures shown and from kept ones, those it
/// did not, the reads not made for them and their megabytes, the textures
/// kept, dropped for the card's budget with their megabytes, let go at
/// once with no room to keep them with their megabytes and those of them
/// let go as the card stood over the target, superseded
/// and not indexed, and with the check the pieces read again that matched
/// and that differed, in that second; the textures kept now with their
/// megabytes; and the card's use, the line the store keeps it under, the
/// room kept for the next textures and the room in the blocks textures are
/// cut from, as the store was last trimmed by.
fn tell_kept() {
    let second = KEPT.map(moved);
    if second.iter().all(|&value| value == 0) {
        return;
    }
    let [
        from_shown,
        from_kept,
        not_found,
        reads_saved,
        saved_bytes,
        entered,
        dropped,
        dropped_bytes,
        let_go,
        let_go_bytes,
        let_go_over,
        superseded,
        not_indexed,
        same,
        different,
    ] = second;
    let layer = layer();
    let gauges = layer.gauges();
    let figures = layer.figures().unwrap_or_default();
    tracing::info!(
        target: "d3d12",
        from_shown,
        from_kept,
        not_found,
        reads_saved,
        saved_mb = format_args!("{:.1}", megabytes(saved_bytes)),
        entered,
        kept = gauges.kept,
        kept_mb = format_args!("{:.1}", megabytes(gauges.kept_bytes)),
        dropped,
        dropped_mb = format_args!("{:.1}", megabytes(dropped_bytes)),
        let_go,
        let_go_mb = format_args!("{:.1}", megabytes(let_go_bytes)),
        let_go_over,
        superseded,
        not_indexed,
        same,
        different,
        used_mib = figures.used >> 20,
        target_mib = figures.target() >> 20,
        reserve_mib = figures.reserve() >> 20,
        free_mib = figures.free >> 20,
        "kept textures in the last second"
    );
}

/// Says, once a meter second in which textures moved out of blocks leaving
/// the card, the textures tokens show moved with their megabytes, those
/// that found no room in the blocks that stay, those left to a later sweep
/// as a sweep's time for moves was spent, the longest a sweep took moving
/// them, and the kept textures dropped as their blocks leave with their
/// megabytes, in that second.
fn tell_moved() {
    let second = MOVED.map(moved);
    let longest = crate::resource::room::leave_longest();
    if second.iter().all(|&value| value == 0) {
        return;
    }
    let [moved_now, moved_bytes, refused, deferred, kept, kept_bytes] = second;
    tracing::info!(
        target: "d3d12",
        moved = moved_now,
        moved_mb = format_args!("{:.1}", megabytes(moved_bytes)),
        refused,
        moves_deferred = deferred,
        longest_sweep_ms = format_args!("{}.{:02}", longest / 1000, longest % 1000 / 10),
        kept_dropped = kept,
        kept_dropped_mb = format_args!("{:.1}", megabytes(kept_bytes)),
        "textures moved out of blocks leaving the card in the last second"
    );
}

/// Says, once a meter second in which the layer counted anything of loaded
/// textures, the loaded tokens handed out, the textures left on title
/// memory, the tokens gone and those named by nothing when made, the
/// megabytes detiled at placements, the objects made at tokens, the level
/// images taken from upload memory and read back from the card with the
/// milliseconds waited for them, and the megabytes of title pages given up
/// by discarding and by resetting, and of those outside the arena kept, in
/// that second.
fn tell_loaded() {
    let second = LOADED.map(moved);
    if second.iter().all(|&value| value == 0) {
        return;
    }
    let [
        handed,
        refused,
        released,
        named_by_nothing,
        detiled_bytes,
        objects,
        images_staged,
        images_read,
        waited_ms,
        discarded,
        reset,
        outside,
    ] = second;
    tracing::info!(
        target: "d3d12",
        handed,
        refused,
        released,
        named_by_nothing,
        detiled_mb = format_args!("{:.1}", megabytes(detiled_bytes)),
        objects,
        images_staged,
        images_read,
        waited_ms,
        discarded_mb = format_args!("{:.1}", megabytes(discarded)),
        reset_mb = format_args!("{:.1}", megabytes(reset)),
        outside_mb = format_args!("{:.1}", megabytes(outside)),
        "loaded textures in the last second"
    );
}
