//! The shapes the game makes its picture in, for the panels: the view's
//! width over its height and the stage its HUD is laid out on, as the
//! runtime reads them once a second, and where each plane of a present
//! goes over the picture, as the presents give it. Each is published with
//! a store or two and read whole enough for a row of a panel. The stage
//! the runtime planned at the start is kept too, for the draw that lays
//! the stage onto its target.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The view's width over its height, a float's bits; 0 before it is read.
static VIEW: AtomicU32 = AtomicU32::new(0);

/// The stage's width above its height; 0 before it is read.
static STAGE: AtomicU64 = AtomicU64::new(0);

/// The scene plane's place and the interface plane's, each [`packed`]; 0
/// before a present gave one.
static PLANES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The stage the runtime planned, width above height; 0 for none.
static PLANNED: AtomicU64 = AtomicU64::new(0);

/// A plane given and drawn over the whole picture.
const WHOLE: u64 = 1;

/// The mark of a plane given a place of its own.
const PLACED: u64 = 1 << 63;

/// Where a plane goes over the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plane {
    /// Over the whole picture, from its whole texture.
    Whole,
    /// From part of its texture, or into part of the picture: the place's
    /// width and height in thousandths of the picture's.
    Placed(u16, u16),
}

/// What the panels show of the shapes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Shapes {
    /// The view's width over its height, once read.
    pub view: Option<f32>,
    /// The stage's width and height, once read.
    pub stage: Option<(u32, u32)>,
    /// The scene plane's place, once a present gave one.
    pub scene: Option<Plane>,
    /// The interface plane's, once a present gave one.
    pub interface: Option<Plane>,
}

/// Publishes the view's width over its height, `view`, and the stage's
/// size, `stage`, as the runtime reads them.
pub fn set_view(view: f32, stage: (u32, u32)) {
    VIEW.store(view.to_bits(), Ordering::Relaxed);
    STAGE.store(
        u64::from(stage.0) << 32 | u64::from(stage.1),
        Ordering::Relaxed,
    );
}

/// Keeps `stage`, the stage the runtime made the game lay its menus and
/// HUD out on.
pub fn plan_stage(stage: (u32, u32)) {
    PLANNED.store(
        u64::from(stage.0) << 32 | u64::from(stage.1),
        Ordering::Relaxed,
    );
}

/// The stage the runtime planned; none before it planned one, as at the
/// game's own size.
pub(crate) fn planned_stage() -> Option<(u32, u32)> {
    let stage = PLANNED.load(Ordering::Relaxed);
    let side = |at: u32| u32::try_from(stage >> at & 0xFFFF_FFFF).unwrap_or(0);
    (stage != 0).then(|| (side(32), side(0)))
}

/// Publishes where the scene plane, `scene`, and the interface plane,
/// `interface`, go, none for a present without that plane.
pub(crate) fn set_planes(scene: Option<Plane>, interface: Option<Plane>) {
    for (slot, plane) in PLANES.iter().zip([scene, interface]) {
        slot.store(packed(plane), Ordering::Relaxed);
    }
}

/// The shapes as last published.
pub fn shapes() -> Shapes {
    let view = f32::from_bits(VIEW.load(Ordering::Relaxed));
    let stage = STAGE.load(Ordering::Relaxed);
    let sides = |at: u32| u32::try_from(stage >> at & 0xFFFF_FFFF).unwrap_or(0);
    Shapes {
        view: (view > 0.0).then_some(view),
        stage: (stage != 0).then(|| (sides(32), sides(0))),
        scene: unpacked(PLANES[0].load(Ordering::Relaxed)),
        interface: unpacked(PLANES[1].load(Ordering::Relaxed)),
    }
}

/// `plane` in one word: 0 for none, [`WHOLE`], or [`PLACED`] with the
/// width's thousandths above the height's.
fn packed(plane: Option<Plane>) -> u64 {
    match plane {
        None => 0,
        Some(Plane::Whole) => WHOLE,
        Some(Plane::Placed(width, height)) => PLACED | u64::from(width) << 16 | u64::from(height),
    }
}

/// The plane [`packed`] made `word`.
fn unpacked(word: u64) -> Option<Plane> {
    let side = |at: u32| u16::try_from(word >> at & 0xFFFF).unwrap_or(0);
    match word {
        0 => None,
        WHOLE => Some(Plane::Whole),
        _ => Some(Plane::Placed(side(16), side(0))),
    }
}

#[cfg(test)]
mod tests {
    use super::{Plane, packed, unpacked};

    /// A plane's place goes into one word and back whole: none, the whole
    /// picture, and a place of its own by its thousandths.
    #[test]
    fn planes_go_into_a_word_and_back() {
        for plane in [
            None,
            Some(Plane::Whole),
            Some(Plane::Placed(750, 1000)),
            Some(Plane::Placed(0, 1)),
        ] {
            assert_eq!(unpacked(packed(plane)), plane);
        }
    }
}
