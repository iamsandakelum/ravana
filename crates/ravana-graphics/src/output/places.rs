//! Where each plane of a present is drawn from and to, as the title's
//! plane entries give them (spec 04 3.11.1): the part of a plane's texture
//! its source rectangle names, drawn into the part of the picture's place
//! its destination names, as shares of that place, the way the console's
//! display lays its planes over the screen. A source rectangle that is
//! empty or reaches past its texture, a destination that is empty, reaches
//! past the screen or is not a number, and none given at all, read as the
//! whole: the whole texture over the whole place, as before. Where each
//! plane goes is published for the panels when it changes.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use super::fit::Place;
use super::shapes::{self, Plane};
use crate::queue::present::Placement;

/// How far a share may be from 0 or 1 and still read as the edge.
const EDGE: f32 = 1e-6;

/// A plane's rectangles once checked: the part of its texture shown, in
/// texels, and where it goes, as shares of the picture's place; none for
/// the whole of either.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Checked {
    /// The part shown: left, top, right and bottom, in texels.
    pub source: Option<[u32; 4]>,
    /// Where it goes: left, top, right and bottom, as shares.
    pub destination: Option<[f32; 4]>,
}

/// The part of a plane drawn and where.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    /// The part of its texture: left and top, width and height, as shares
    /// of the texture's width and height.
    pub from: [f32; 4],
    /// Where in the target it is drawn.
    pub to: Place,
}

/// The planes' placements and their textures' sizes last published,
/// folded into a word that is never 0; 0 before the first.
static TOLD: AtomicU64 = AtomicU64::new(0);

impl Checked {
    /// `placement`, where a plane's entry shows it, checked against its
    /// texture of `size`.
    pub fn of(placement: Placement, size: (u32, u32)) -> Self {
        Self {
            source: source(placement.source, size),
            destination: destination(placement.place),
        }
    }

    /// Whether the plane is drawn whole over the whole place.
    pub const fn whole(&self) -> bool {
        self.source.is_none() && self.destination.is_none()
    }

    /// Where a plane whose texture is `size` is drawn from and to when the
    /// picture is at `place`.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a share from 0 to 1 of a side that fits a u16"
    )]
    pub fn drawn(&self, (width, height): (u32, u32), place: Place) -> Drawn {
        let float = |value: u32| f32::from(u16::try_from(value).unwrap_or(u16::MAX));
        let from = self
            .source
            .map_or([0.0, 0.0, 1.0, 1.0], |[left, top, right, bottom]| {
                let (across, down) = (float(width.max(1)), float(height.max(1)));
                [
                    float(left) / across,
                    float(top) / down,
                    float(right - left) / across,
                    float(bottom - top) / down,
                ]
            });
        let to = self
            .destination
            .map_or(place, |[left, top, right, bottom]| {
                let along = |share: f32, side: u32| (share * float(side)).round() as u32;
                let (first, across) = (along(left, place.width), along(right, place.width));
                let (upper, down) = (along(top, place.height), along(bottom, place.height));
                Place {
                    left: place.left + first,
                    top: place.top + upper,
                    width: across.saturating_sub(first).max(1),
                    height: down.saturating_sub(upper).max(1),
                }
            });
        Drawn { from, to }
    }
}

/// The part of a texture of `size` that `rect` names, when it is one: not
/// empty, within the texture and not the whole of it.
fn source(rect: Option<[i32; 4]>, (width, height): (u32, u32)) -> Option<[u32; 4]> {
    let [left, top, right, bottom] = rect?.map(|side| u32::try_from(side).ok());
    let (left, top, right, bottom) = (left?, top?, right?, bottom?);
    let fits = left < right && top < bottom && right <= width && bottom <= height;
    (fits && [left, top, right, bottom] != [0, 0, width, height])
        .then_some([left, top, right, bottom])
}

/// The part of the screen `place` names, when it names one: shares from 0
/// to 1, not empty and not the whole screen.
fn destination(place: Option<[f32; 4]>) -> Option<[f32; 4]> {
    let [left, top, right, bottom] = place?;
    let share = |value: f32| (0.0..=1.0).contains(&value);
    let fits = [left, top, right, bottom].into_iter().all(share) && left < right && top < bottom;
    let whole = left.max(top) <= EDGE && right.min(bottom) >= 1.0 - EDGE;
    (fits && !whole).then_some([left, top, right, bottom])
}

/// Publishes where the base, `base`, and the interface plane, `interface`,
/// go for the panels, each by where its entry shows it and its texture's
/// size, when that changed; a present that changes nothing costs a hash
/// and one atomic step.
pub fn publish(base: (Placement, (u32, u32)), interface: Option<(Placement, (u32, u32))>) {
    let mut hasher = DefaultHasher::new();
    for (placement, size) in [Some(base), interface].into_iter().flatten() {
        placement.source.hash(&mut hasher);
        placement
            .place
            .map(|place| place.map(f32::to_bits))
            .hash(&mut hasher);
        size.hash(&mut hasher);
    }
    interface.is_some().hash(&mut hasher);
    let key = hasher.finish() | 1;
    if TOLD.swap(key, Ordering::Relaxed) != key {
        shapes::set_planes(Some(plane(base)), interface.map(plane));
    }
}

/// Where a plane goes, by its rectangles and its texture's size, for the
/// panels: over the whole picture, or its place's width and height in
/// thousandths of the picture's.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a share from 0 to 1 in thousandths"
)]
fn plane((placement, size): (Placement, (u32, u32))) -> Plane {
    let checked = Checked::of(placement, size);
    if checked.whole() {
        return Plane::Whole;
    }
    let [left, top, right, bottom] = checked.destination.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let thousandths = |share: f32| (share * 1000.0).round() as u16;
    Plane::Placed(thousandths(right - left), thousandths(bottom - top))
}
