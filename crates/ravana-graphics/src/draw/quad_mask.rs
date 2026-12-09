//! The console's quad sample mask on the card. The title limits a draw to
//! some pixels of each 2 by 2 quad with sixteen sample bits a pixel, set
//! through the list before its draws and put back to none by a pipeline
//! set: it fades one level of an object's detail into the next, the old
//! level and the new drawn with complementary masks, a quarter of each
//! quad more every few frames, and fades things in and out so. The card
//! has no such state, so a draw under a mask that leaves pixels out runs
//! its pipeline's quad-mask variant, whose pixel stage discards the pixels
//! the mask leaves out by their place in their quad, given in a host word;
//! the variant is made when a draw first needs it, by the build queue's
//! workers, and the draws are drawn whole until it is. A draw whose
//! pipeline makes the first scene's inputs waits for its variant instead,
//! as for its pipeline: such draws bake into textures kept across frames,
//! where pixels drawn whole would stay. A draw keeping no
//! pixel is left out unless its first stage stores, as it leaves nothing
//! else; every other draw runs its pipeline as it is, at no cost.
//! `RAVANA_QUAD_MASK=0` draws every draw whole, as before. Each second with
//! any, a line after the frame line says how many draws a frame kept to
//! their pixels, were drawn whole for want of the variant or were left
//! out, and how many masks leaving pixels out the title set.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Once};

use ravana_core::switches::{Flag, Rule};

use crate::output::tally::{self, Held};
use crate::pipeline::Pipeline;
use crate::pipeline::host_build::HostPipeline;
use crate::pipeline::record::{NOT_QUEUED, Record};

/// Whether draws keep to the pixels the quad sample mask keeps: on unless
/// `RAVANA_QUAD_MASK=0`, which draws them whole.
static QUAD_MASK: Flag = Flag::new("RAVANA_QUAD_MASK", Rule::OnUnlessZero);

/// The bits of a pixel's samples in a mask.
const PIXEL_BITS: u32 = 16;

/// The most samples a pixel has.
const MOST_SAMPLES: u32 = 16;

/// Every pixel of a quad, a bit each.
pub const WHOLE: u32 = 0b1111;

/// The kinds of the counts: draws kept to their pixels, drawn whole for
/// want of the variant, left out, and masks set that leave pixels out.
const KINDS: usize = 4;

/// The place among the counts of draws kept to their pixels.
const KEPT: usize = 0;

/// The place of draws drawn whole for want of the variant.
const WHOLE_DRAWN: usize = 1;

/// The place of draws left out.
const LEFT_OUT: usize = 2;

/// The place of masks set that leave pixels out.
const SET: usize = 3;

/// The counts so far, by kind.
static TOTALS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

thread_local! {
    /// This thread's counts not yet in [`TOTALS`].
    static HELD: Held<KINDS> = const { std::cell::Cell::new(([0; KINDS], 0)) };
}

/// Whether the first mask leaving pixels out was said.
static FIRST_SAID: AtomicBool = AtomicBool::new(false);

/// What a quad sample mask leaves of a call's pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// Every pixel of each quad: the call runs as it is.
    Whole,
    /// These pixels of each quad, a bit each, bit `(x & 1) | (y & 1) << 1`
    /// for the pixel at column x and row y.
    Part(u32),
    /// No pixel.
    Nothing,
}

/// Whether draws keep to the pixels the quad sample mask keeps.
pub fn on() -> bool {
    QUAD_MASK.on()
}

/// The pixels of a quad `mask` keeps on targets of `samples` samples a
/// pixel, a bit each: pixel `i`, at `(i & 1, i >> 1)` in its quad, holds
/// bits `16 i` up of the mask and is kept where any of its samples' bits
/// is set. A pixel keeping some of its samples is kept whole.
pub fn pixels(mask: u64, samples: u32) -> u32 {
    let samples = samples.clamp(1, MOST_SAMPLES);
    let field = (1_u64 << samples) - 1;
    (0..4).fold(0, |kept, pixel| {
        let bits = (mask >> (PIXEL_BITS * pixel)) & field;
        kept | u32::from(bits != 0) << pixel
    })
}

/// What the quad sample mask `mask`, none for none, leaves of a call's
/// pixels on targets of `samples` samples a pixel.
pub fn kept(mask: Option<u64>, samples: u32) -> Kept {
    match mask.map(|mask| pixels(mask, samples)) {
        None | Some(WHOLE) => Kept::Whole,
        Some(0) => Kept::Nothing,
        Some(part) => Kept::Part(part),
    }
}

/// Counts one of `kind`, the speaker added at the first.
fn count(kind: usize) {
    static SPEAKER: Once = Once::new();
    SPEAKER.call_once(|| crate::output::meter::add_speaker(speak));
    tally::add(&HELD, &TOTALS, kind);
}

/// Notes that the title set the quad sample mask `mask`: one leaving
/// pixels out is counted, and the first said.
pub fn set(mask: u64) {
    if mask == u64::MAX {
        return;
    }
    count(SET);
    if !FIRST_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", mask = format_args!("{mask:#018x}"), switched_on = on(), "the title set a quad sample mask leaving pixels out: its draws keep to the pixels it keeps");
    }
}

/// The host pipeline a graphics call of the title's `pipeline`, whose own
/// host pipeline is `plain`, runs with under the quad sample mask `mask`,
/// and the pixels of each quad it keeps: `plain` and every pixel for no
/// mask, one keeping every pixel, or with the switch off; the pipeline's
/// quad-mask variant for one keeping some, as `variant_made` gives it,
/// the call drawn with `plain` whole while it has none; none for a call
/// keeping no pixel whose first stage stores nothing, which leaves
/// nothing. Each but the first kind is counted.
pub fn chosen(
    mask: Option<u64>,
    pipeline: &Pipeline,
    plain: Arc<HostPipeline>,
) -> Option<(Arc<HostPipeline>, u32)> {
    if mask.is_none() {
        return Some((plain, WHOLE));
    }
    let record = pipeline.record();
    let samples = record.state().map_or(1, |state| state.samples.0);
    let part = match kept(mask, samples) {
        Kept::Whole => return Some((plain, WHOLE)),
        _ if !on() => {
            count(WHOLE_DRAWN);
            return Some((plain, WHOLE));
        }
        Kept::Nothing if !first_stores(&plain) => {
            count(LEFT_OUT);
            return None;
        }
        Kept::Nothing => 0,
        Kept::Part(part) => part,
    };
    if let Some(made) = variant_made(record, crate::pipeline::build_queue::ask) {
        count(KEPT);
        Some((made, part))
    } else {
        count(WHOLE_DRAWN);
        Some((plain, WHOLE))
    }
}

/// The quad-mask variant of `record` for a call under a mask that leaves
/// pixels out, noted as used for the next run at its first ask. A variant
/// with a result gives it, none when it was refused. One without a result
/// is asked for through `ask` when `record` makes the first scene's
/// inputs, so the call waits for it as for its pipeline: such calls bake
/// into textures kept across frames, where pixels drawn whole would stay.
/// Any other is started and gives none, so the call is drawn whole until
/// the variant is made.
fn variant_made(
    record: &Record,
    ask: impl FnOnce(&Arc<Record>) -> Option<Arc<HostPipeline>>,
) -> Option<Arc<HostPipeline>> {
    let variant = record.masked();
    if variant.note_asked() {
        crate::pipeline::history::note_used(&variant.key_hex());
    }
    match variant.result() {
        Some(made) => made.as_ref().ok().map(Arc::clone),
        None if record.scene_input() => ask(variant),
        None => {
            if variant.priority() == NOT_QUEUED {
                crate::pipeline::build_queue::request(variant);
            }
            None
        }
    }
}

/// Whether the first stage of `made` can store, so a call of it leaves
/// something even when the mask keeps no pixel.
fn first_stores(made: &HostPipeline) -> bool {
    made.stages
        .first()
        .is_some_and(|stage| stage.translation.stores.any)
}

/// The counts so far, by kind: draws kept to their pixels, drawn whole
/// for want of the variant, left out, and masks set leaving pixels out.
pub fn totals() -> [u64; KINDS] {
    TOTALS.each_ref().map(|total| total.load(Ordering::Relaxed))
}

/// Says after the frame line, for a second of `frames` frames, how many
/// draws a frame kept to their pixels, were drawn whole for want of the
/// variant or were left out, and how many masks leaving pixels out the
/// title set; nothing for a second with none.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and frames are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    static LAST: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    let totals = totals();
    let since: [u64; KINDS] = std::array::from_fn(|index| {
        totals[index].saturating_sub(LAST[index].swap(totals[index], Ordering::Relaxed))
    });
    if since.iter().all(|&count| count == 0) || frames == 0 {
        return;
    }
    let [kept, whole, left_out, set] =
        since.map(|count| format!("{:.1}", count as f64 / frames as f64));
    tracing::info!(target: "d3d12", kept, whole, left_out, set, switched_on = on(), "draws a frame under a quad sample mask leaving pixels out: kept to their pixels, drawn whole while their variant is made or where it has none, left out as they keep no pixel; masks set");
}

#[cfg(test)]
mod tests;
