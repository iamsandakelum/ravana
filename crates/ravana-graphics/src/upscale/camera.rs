//! The game's camera for DLSS Frame Generation, which needs the camera's
//! motion between the frames it goes between, while the game's upscale
//! dispatch names no camera: on a build Ravana knows, its reader of the
//! game's own view record ([`set_source`]) is asked on the thread that
//! records the dispatch, while frame generation runs, and for DLSS's
//! history whatever runs ([`super::history`]). A camera is taken
//! when its numbers are finite, its axes of length one and at right
//! angles, its planes, field of view and shape a projection, and its planes
//! and field of view the dispatch's own. A frame's constants then carry its
//! projection, its place and axes, and the motion of its clip space from
//! the camera of the last frame given one, worked out in f64 around this
//! camera's place, so that large coordinates lose nothing; with none
//! earlier the history starts again (`reset_due`). A camera not read or
//! not taken leaves the stand-in camera at the origin, whose motion lies in
//! the motion vectors, and is counted, the first not taken told.
//! `RAVANA_DLSS_FG_CAMERA=0` keeps the stand-in throughout.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::abi;
use super::plan::View;

/// Whether frame generation takes the game's camera:
/// `RAVANA_DLSS_FG_CAMERA`, on unless 0.
static GAME_CAMERA: Flag = Flag::new("RAVANA_DLSS_FG_CAMERA", Rule::OnUnlessZero);

/// A camera as the game's view record holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// Four rows of four: its right, up and back directions, then its
    /// place; it looks down the opposite of its back direction.
    pub matrix: [[f32; 4]; 4],
    /// One of its planes; the record holds the near and far planes in
    /// either order.
    pub near: f32,
    /// The other.
    pub far: f32,
    /// The vertical field of view, in degrees.
    pub fov_degrees: f32,
    /// The width over the height.
    pub aspect: f32,
}

/// What reads the game's camera on the calling thread, once set.
static SOURCE: OnceLock<fn() -> Option<Camera>> = OnceLock::new();

/// Sets `read` as what reads the game's camera on the thread that records
/// the game's upscale dispatch: the first set stands, false after it.
pub fn set_source(read: fn() -> Option<Camera>) -> bool {
    SOURCE.set(read).is_ok()
}

/// The game's camera on the calling thread, while frame generation runs
/// and takes it; none without a reader.
pub(crate) fn read() -> Option<Camera> {
    let reader = *SOURCE.get()?;
    (super::generation::running() && GAME_CAMERA.on())
        .then(reader)
        .flatten()
}

/// The game's camera on the calling thread whatever runs, for DLSS's
/// history ([`super::history`]); none without a reader.
pub(crate) fn now() -> Option<Camera> {
    let reader = *SOURCE.get()?;
    reader()
}

/// Whether `camera` is taken against the dispatch's `view`: its numbers
/// finite, its axes of length one and at right angles, its planes, field
/// of view and shape a projection, and its planes and field of view the
/// dispatch's own.
pub(crate) fn taken(camera: &Camera, view: &View) -> bool {
    Seen::of(camera, view).is_ok()
}

/// A matrix of f64s, rows as stored.
type Wide = [[f64; 4]; 4];

/// The most a camera's axes may stray from length one or right angles, in
/// their dot products.
const AXIS_SLACK: f64 = 0.02;

/// The most a camera's planes and field of view may differ from the
/// dispatch's, relatively.
const NAMED_SLACK: f64 = 1e-3;

/// Where the constants keep the projection, its inverse, the motion of
/// clip space to the earlier frame's and its inverse.
const VIEW_TO_CLIP: usize = 0;

/// See [`VIEW_TO_CLIP`].
const CLIP_TO_VIEW: usize = 1;

/// See [`VIEW_TO_CLIP`].
const CLIP_TO_EARLIER: usize = 3;

/// See [`VIEW_TO_CLIP`].
const EARLIER_TO_CLIP: usize = 4;

/// Where the constants keep the width over the height.
const SHAPE: usize = 3;

/// Why a camera was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    /// A number of it is not finite.
    NotFinite,
    /// Its axes are not of length one and at right angles.
    Axes,
    /// Its planes, field of view or shape make no projection.
    Projection,
    /// Its planes or field of view are not the dispatch's.
    NotTheDispatch,
}

/// A camera taken, in f64.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Seen {
    /// Its right, up and forward directions.
    axes: [[f64; 3]; 3],
    /// Its place.
    place: [f64; 3],
    /// Its view, x right, y up and z forward, to clip space.
    to_clip: Wide,
    /// Clip space to its view.
    from_clip: Wide,
    /// The width over the height, as the record holds it.
    shape: f32,
}

/// The dot product of `a` and `b`.
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `a` less `b`.
fn less(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// `a` times `b`, rows as stored.
fn times(a: &Wide, b: &Wide) -> Wide {
    let mut out = [[0.0; 4]; 4];
    for (row, outs) in a.iter().zip(out.iter_mut()) {
        for (column, out) in outs.iter_mut().enumerate() {
            *out = row
                .iter()
                .zip(b.iter())
                .map(|(left, below)| left * below[column])
                .sum();
        }
    }
    out
}

/// `matrix` in f32.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the constants are f32; the f64 work is what keeps the precision"
)]
fn single(matrix: &Wide) -> abi::Matrix {
    matrix.map(|row| row.map(|value| value as f32))
}

/// Whether `a` and `b` agree within [`NAMED_SLACK`] of the larger.
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= NAMED_SLACK * a.abs().max(b.abs())
}

/// The projection from a view with x right, y up and z forward to clip
/// space for row vectors, as `super::plan::Lens` makes it, and its
/// inverse: x and y scaled by the field of view `fov` in radians and the
/// shape `aspect`, depth 0 at `near` and 1 at `far`, or the other way round
/// for `inverted`, and w taking z.
fn projection(near: f64, far: f64, fov: f64, aspect: f64, inverted: bool) -> (Wide, Wide) {
    let tall = 1.0 / (fov / 2.0).tan();
    let wide = tall / aspect;
    let (scale, shift) = if inverted {
        (near / (near - far), near * far / (far - near))
    } else {
        (far / (far - near), -near * far / (far - near))
    };
    let to = [
        [wide, 0.0, 0.0, 0.0],
        [0.0, tall, 0.0, 0.0],
        [0.0, 0.0, scale, 1.0],
        [0.0, 0.0, shift, 0.0],
    ];
    let from = [
        [1.0 / wide, 0.0, 0.0, 0.0],
        [0.0, 1.0 / tall, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0 / shift],
        [0.0, 0.0, 1.0, -scale / shift],
    ];
    (to, from)
}

impl Seen {
    /// `camera` taken against the dispatch's `view`, or why it is not.
    fn of(camera: &Camera, view: &View) -> Result<Self, Refused> {
        let lens = [camera.near, camera.far, camera.fov_degrees, camera.aspect];
        if !camera
            .matrix
            .iter()
            .flatten()
            .chain(&lens)
            .all(|number| number.is_finite())
        {
            return Err(Refused::NotFinite);
        }
        let axis = |at: usize| {
            let [x, y, z, _] = camera.matrix[at];
            [f64::from(x), f64::from(y), f64::from(z)]
        };
        let (right, up, back, place) = (axis(0), axis(1), axis(2), axis(3));
        let unit = |a: [f64; 3]| (dot(a, a) - 1.0).abs() < AXIS_SLACK;
        let square = |a: [f64; 3], b: [f64; 3]| dot(a, b).abs() < AXIS_SLACK;
        let upright = unit(right) && unit(up) && unit(back);
        if !(upright && square(right, up) && square(up, back) && square(back, right)) {
            return Err(Refused::Axes);
        }
        let near = f64::from(camera.near.min(camera.far));
        let far = f64::from(camera.near.max(camera.far));
        let fov = f64::from(camera.fov_degrees).to_radians();
        let aspect = f64::from(camera.aspect);
        let shaped =
            near > 0.0 && far > near && (0.01..3.1).contains(&fov) && (0.1..10.0).contains(&aspect);
        if !shaped {
            return Err(Refused::Projection);
        }
        let named = (
            f64::from(view.near.min(view.far)),
            f64::from(view.near.max(view.far)),
            f64::from(view.fov_y),
        );
        if !(close(near, named.0) && close(far, named.1) && close(fov, named.2)) {
            return Err(Refused::NotTheDispatch);
        }
        let (to_clip, from_clip) = projection(near, far, fov, aspect, view.inverted());
        Ok(Self {
            axes: [right, up, back.map(|value| -value)],
            place,
            to_clip,
            from_clip,
            shape: camera.aspect,
        })
    }

    /// Its view to the world with `origin` taken from it: its axes as rows
    /// and its place, less `origin`, below them.
    fn view_to_world(&self, origin: [f64; 3]) -> Wide {
        let [right, up, forward] = self.axes;
        let place = less(self.place, origin);
        [
            [right[0], right[1], right[2], 0.0],
            [up[0], up[1], up[2], 0.0],
            [forward[0], forward[1], forward[2], 0.0],
            [place[0], place[1], place[2], 1.0],
        ]
    }

    /// The world with `origin` taken from it to its view, the inverse of
    /// [`Seen::view_to_world`]: its axes as columns, their length one and at
    /// right angles, and its place taken back through them.
    fn world_to_view(&self, origin: [f64; 3]) -> Wide {
        let [right, up, forward] = self.axes;
        let place = less(self.place, origin);
        [
            [right[0], up[0], forward[0], 0.0],
            [right[1], up[1], forward[1], 0.0],
            [right[2], up[2], forward[2], 0.0],
            [
                -dot(place, right),
                -dot(place, up),
                -dot(place, forward),
                1.0,
            ],
        ]
    }

    /// What takes a point of this camera's clip space to `other`'s, the
    /// world taken around `origin`.
    fn clip_to_clip(&self, other: &Self, origin: [f64; 3]) -> Wide {
        let into_world = times(&self.from_clip, &self.view_to_world(origin));
        times(
            &times(&into_world, &other.world_to_view(origin)),
            &other.to_clip,
        )
    }

    /// Its place, then its up, right and forward directions, as the
    /// constants keep them.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the constants are f32; the f64 work is what keeps the precision"
    )]
    fn kept_axes(&self) -> [[f32; 3]; 4] {
        let [right, up, forward] = self.axes;
        [self.place, up, right, forward].map(|axis| axis.map(|value| value as f32))
    }
}

/// The camera of the last frame given the game's camera, for the next
/// one's motion.
static EARLIER: Mutex<Option<Seen>> = Mutex::new(None);

/// Frames given the game's camera, frames whose camera was not read and
/// frames whose camera was not taken, since the last line.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Where [`COUNTS`] counts the frames given the game's camera.
const TAKEN: usize = 0;

/// Where it counts those whose camera was not read.
const UNREAD: usize = 1;

/// Where it counts those whose camera was not taken.
const REFUSED: usize = 2;

/// Whether the first camera taken was told.
static TAKEN_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the first camera not taken was told.
static REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// Gives `constants`, made from the dispatch's `view` around the stand-in
/// camera, the game's `camera` read as the dispatch was recorded, when it
/// is taken: its projection and the inverse, the motion of its clip space
/// to the earlier camera's and back, its place, axes and shape; with no
/// earlier camera the motion stays none, the history starting again as
/// [`reset_due`] told before. A camera not read or not taken leaves the
/// constants as they are, counted while the switch is on, and the next
/// camera taken has none earlier.
pub(crate) fn fill(constants: &mut abi::Constants, camera: Option<&Camera>, view: &View) {
    let mut earlier = EARLIER.lock().unwrap_or_else(PoisonError::into_inner);
    let taken = camera.map(|camera| (camera, Seen::of(camera, view)));
    let seen = match taken {
        Some((_, Ok(seen))) => seen,
        Some((camera, Err(why))) => {
            *earlier = None;
            COUNTS[REFUSED].fetch_add(1, Ordering::Relaxed);
            if !REFUSED_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", ?why, ?camera, near = view.near, far = view.far, fov_y = view.fov_y, "DLSS Frame Generation keeps its stand-in camera for a frame: the game's view record is not the camera of its upscale dispatch; such frames are counted on its line");
            }
            return;
        }
        None => {
            *earlier = None;
            if GAME_CAMERA.on() {
                COUNTS[UNREAD].fetch_add(1, Ordering::Relaxed);
            }
            return;
        }
    };
    let motion = earlier.as_ref().map(|before| {
        (
            seen.clip_to_clip(before, seen.place),
            before.clip_to_clip(&seen, seen.place),
        )
    });
    constants.matrices[VIEW_TO_CLIP] = single(&seen.to_clip);
    constants.matrices[CLIP_TO_VIEW] = single(&seen.from_clip);
    if let Some((to_earlier, from_earlier)) = motion {
        constants.matrices[CLIP_TO_EARLIER] = single(&to_earlier);
        constants.matrices[EARLIER_TO_CLIP] = single(&from_earlier);
    }
    constants.axes = seen.kept_axes();
    constants.planes[SHAPE] = seen.shape;
    *earlier = Some(seen);
    COUNTS[TAKEN].fetch_add(1, Ordering::Relaxed);
    if !TAKEN_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", "DLSS Frame Generation takes the game's camera from its view record");
    }
}

/// Whether the frame about to be given constants with the game's `camera`,
/// read as its dispatch `view` was recorded, starts the history again: its
/// camera is taken and no frame before it had one to move from. Asked
/// before [`fill`] gives that frame its constants.
pub(crate) fn reset_due(camera: Option<&Camera>, view: &View) -> bool {
    let earlier = EARLIER.lock().unwrap_or_else(PoisonError::into_inner);
    earlier.is_none() && camera.is_some_and(|camera| Seen::of(camera, view).is_ok())
}

/// Frames given the game's camera, frames whose camera was not read and
/// frames whose camera was not taken, since the last time asked.
pub(crate) fn counts_since() -> [u64; 3] {
    COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

#[cfg(test)]
mod tests;
