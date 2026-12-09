//! The game's interface composite read out: the one draw of a known pair
//! of programs (`crate::upscale::hudless::COMPOSITE_PROGRAMS`) that lays
//! its interface stage onto its interface target. At its first draw, and
//! whenever what it draws with changes, it is told with the target's size,
//! the viewport and scissor set, the eight floats from 64 bytes into each
//! constant buffer bound as a root view, where a projection of a 3840 by
//! 2160 canvas keeps 2/3840 and -2/2160, and the first two floats of each
//! of its three vertices. Whether that projection follows a stage of
//! another shape, and where the draw's vertices lie, decide how such a
//! stage is drawn onto its target. At most one line a second is told, and
//! at most [`MOST_TOLD`] in all; a draw that changes nothing costs its
//! reads, a hash and one atomic step, and after the last line none.
//!
//! Where the stage the runtime planned has another shape than the
//! composite's target, as the console's 3840 by 2160 stage has in a wider
//! output with `RAVANA_HUD_SHAPE` at 0, that one draw's viewport and
//! scissor become the largest place of the stage's shape centred in the
//! target, so the stage is drawn whole and never stretched, and the list's
//! own are set again after it.
//!
//! Movies get the same treatment. The game lays each movie frame, a 16:9
//! texture, over its whole interface stage with one draw
//! ([`MOVIE_PROGRAMS`]). On a stage of another shape that stretched the
//! movie. While `RAVANA_MOVIE_SHAPE` is not 0, that draw's viewport and
//! scissor become the centred 16:9 box of its target, so the movie keeps
//! its shape. The frame's clear of the stage leaves black bars around it.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

use crate::list::host::HostList;
use crate::list::record::Recorded;
use crate::list::state::{DrawState, Root};
use crate::output::fit::{Place, within};
use crate::output::shapes;
use crate::resource::copies::PcTexture;
use crate::resource::targets::{RENDER_TARGET, whole_view};

/// The floats read from each constant buffer.
const FLOATS: usize = 8;

/// Where they start in it.
const CONSTANTS_AT: u64 = 64;

/// The draw's vertices.
const VERTICES: u64 = 3;

/// The most lines told.
pub const MOST_TOLD: u32 = 40;

/// The least time between two lines told.
const APART: Duration = Duration::from_secs(1);

/// What the composite drew with, floats kept as their bits.
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash)]
struct Drew {
    /// The target's width and height.
    target: Option<(u64, u32)>,
    /// The first viewport: left, top, width and height.
    viewport: Option<[u32; 4]>,
    /// The first scissor: left, top, right and bottom.
    scissor: Option<[i32; 4]>,
    /// Each root view's floats, by its root parameter.
    constants: Vec<(usize, [u32; FLOATS])>,
    /// The first two floats of each vertex, where the first vertex buffer
    /// holds them.
    vertices: Option<Vec<[u32; 2]>>,
}

/// When the last line was told, and the lines told so far; none before
/// the first.
static TOLD: Mutex<Option<(Instant, u32)>> = Mutex::new(None);

/// The draw told last, folded into a word that is never 0; 0 before the
/// first.
static LAST: AtomicU64 = AtomicU64::new(0);

/// Whether the last line was told.
static DONE: AtomicBool = AtomicBool::new(false);

/// Whether a stage drawn centred in its target was told.
static FITTED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a movie drawn centred in its target was told.
static MOVIE_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a movie draw left as the game drew it was told.
static MOVIE_MISSED: AtomicBool = AtomicBool::new(false);

/// Opaque black, which the bars around a boxed movie are filled with.
const BAR_COLOUR: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// The programs of the draw that lays a movie frame over the interface
/// stage: its vertex and pixel shaders' short hashes.
pub const MOVIE_PROGRAMS: [&str; 2] = ["80cb958cde505e15", "f9bf13c6c099ccec"];

/// The shape of the game's movies: 16:9, as their 3840x2160, 2560x1440
/// and 1920x1080 frames are.
const MOVIE_SHAPE: (u32, u32) = (3840, 2160);

/// Whether a movie keeps its own shape on a target of another shape:
/// `RAVANA_MOVIE_SHAPE`, on unless 0.
static MOVIE_BOX: Flag = Flag::new("RAVANA_MOVIE_SHAPE", Rule::OnUnlessZero);

/// Whether a pipeline whose stages have the short hashes `shorts` is the
/// draw that lays a movie frame over the interface stage.
pub fn movie(shorts: &[&str]) -> bool {
    MOVIE_PROGRAMS.iter().all(|hash| shorts.contains(hash))
}

/// How far a viewport's edge may be from the target's and still cover it,
/// in pixels.
const EDGE: f32 = 0.5;

/// Tells the draw about to be recorded into `pc` with `state` and the
/// list's `recorded` viewports and scissors, when its pipeline is the
/// interface composite, `composite`.
pub(crate) fn tell(pc: &HostList, state: &DrawState, recorded: &Recorded, composite: bool) {
    if !composite || DONE.load(Ordering::Relaxed) {
        return;
    }
    let drew = Drew {
        target: pc.targets.sole_colour().map(|copy| {
            let description = unsafe { copy.texture().GetDesc() };
            (description.Width, description.Height)
        }),
        viewport: recorded.viewports.first().map(|viewport| {
            [
                viewport.TopLeftX.to_bits(),
                viewport.TopLeftY.to_bits(),
                viewport.Width.to_bits(),
                viewport.Height.to_bits(),
            ]
        }),
        scissor: recorded
            .scissors
            .first()
            .map(|scissor| [scissor.left, scissor.top, scissor.right, scissor.bottom]),
        constants: state
            .graphics
            .iter()
            .enumerate()
            .filter_map(|(at, root)| match root {
                Root::View(address) => Some((at, floats(address.checked_add(CONSTANTS_AT)?)?)),
                Root::None | Root::Table(_) | Root::Constants(_) => None,
            })
            .collect(),
        vertices: vertices(state.vertex_buffers[0]),
    };
    let mut hasher = DefaultHasher::new();
    drew.hash(&mut hasher);
    let key = hasher.finish() | 1;
    if LAST.load(Ordering::Relaxed) == key {
        return;
    }
    let now = Instant::now();
    let mut told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    let lines = match *told {
        Some((at, _)) if now.duration_since(at) < APART => return,
        Some((_, lines)) => lines + 1,
        None => 1,
    };
    *told = Some((now, lines));
    LAST.store(key, Ordering::Relaxed);
    DONE.store(lines >= MOST_TOLD, Ordering::Relaxed);
    drop(told);
    let shown = |bits: &[u32]| {
        bits.iter()
            .map(|&word| f32::from_bits(word))
            .collect::<Vec<_>>()
    };
    tracing::info!(
        target: "d3d12",
        target_size = ?drew.target,
        viewport = ?drew.viewport.map(|bits| shown(&bits)),
        scissor = ?drew.scissor,
        constants = ?drew.constants.iter().map(|(at, bits)| (at, shown(bits))).collect::<Vec<_>>(),
        vertices = ?drew.vertices.map(|all| all.iter().map(|pair| shown(pair)).collect::<Vec<_>>()),
        "the game's interface composite draws its stage onto its target with this"
    );
}

/// Before the interface composite's draw into `pc`, `composite`, with the
/// list's `recorded` viewports and scissors: where the stage the runtime
/// planned has another shape than the draw's one target and the viewport
/// covers that target whole, the viewport and scissor set to the place of
/// [`stage_place`]; whether they were, for [`after`]. The first time is
/// told.
pub(crate) fn fit_stage(pc: &HostList, recorded: &Recorded, composite: bool) -> bool {
    if !composite {
        return false;
    }
    let Some(stage) = shapes::planned_stage() else {
        return false;
    };
    let Some(target) = pc
        .targets
        .sole_colour()
        .and_then(|copy| texture_size(&copy))
    else {
        return false;
    };
    let Some(place) = stage_place(stage, target, recorded.viewports.first().copied()) else {
        return false;
    };
    set_place(pc, recorded, place);
    if !FITTED_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(
            target: "d3d12",
            stage = ?stage,
            target_size = ?target,
            left = place.left,
            top = place.top,
            width = place.width,
            height = place.height,
            "the game's interface stage has another shape than its target: it is drawn centred at its own, never stretched"
        );
    }
    true
}

/// Before the draw that lays a movie frame into `pc`, `movie`, with the
/// list's `recorded` viewports and scissors: where the draw's one render
/// target is the interface stage the runtime planned, of another shape
/// than 16:9, and the viewport covers it whole, the viewport and scissor
/// set to the centred 16:9 box and the bars around it filled with opaque
/// black; whether they were, for [`after`]. The stage's depth target is
/// bound with it, and takes the box too. A target of another size, as a
/// texture in the world would be, is left alone. The first box is told,
/// and so is the first draw that cannot take one.
pub(crate) fn fit_movie(pc: &mut HostList, recorded: &Recorded, movie: bool) -> bool {
    if !movie || !MOVIE_BOX.on() {
        return false;
    }
    let viewport = recorded.viewports.first().copied();
    let Some((colour, target)) = pc.targets.only_colour().and_then(|copy| {
        let size = texture_size(&copy)?;
        Some((copy, size))
    }) else {
        missed(pc, None, viewport);
        return false;
    };
    if shapes::planned_stage() != Some(target) {
        return false;
    }
    let whole = Place {
        left: 0,
        top: 0,
        width: target.0,
        height: target.1,
    };
    if within(MOVIE_SHAPE, whole) == whole {
        return false;
    }
    let Some(place) = stage_place(MOVIE_SHAPE, target, viewport) else {
        missed(pc, Some(target), viewport);
        return false;
    };
    set_place(pc, recorded, place);
    black_bars(pc, &colour, target, place);
    if !MOVIE_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(
            target: "d3d12",
            target_size = ?target,
            left = place.left,
            top = place.top,
            width = place.width,
            height = place.height,
            "a movie is laid onto a target of another shape: it is drawn in a centred 16:9 box, never stretched"
        );
    }
    true
}

/// Tells once that the draw laying a movie frame into `pc` was left as
/// the game drew it: the render targets and the depth target bound, the
/// one target's size, `target`, where there is one, and the list's
/// `viewport`.
fn missed(pc: &HostList, target: Option<(u32, u32)>, viewport: Option<D3D12_VIEWPORT>) {
    if MOVIE_MISSED.swap(true, Ordering::Relaxed) {
        return;
    }
    let (colours, depth) = pc.targets.bound_counts();
    tracing::warn!(
        target: "d3d12",
        colours,
        depth,
        target_size = ?target,
        viewport = ?viewport.map(|viewport| [viewport.TopLeftX, viewport.TopLeftY, viewport.Width, viewport.Height]),
        "the draw that lays a movie frame is left as the game drew it: it has no one render target of another shape than 16:9, or its viewport covers only part of it"
    );
}

/// Fills with opaque black the parts of `pc`'s render target `colour`, of
/// `target`, around `place`, so the bars around a boxed movie never show
/// what the game left on the stage there.
fn black_bars(pc: &mut HostList, colour: &Arc<PcTexture>, target: (u32, u32), place: Place) {
    let rectangles = bars(target, place);
    if rectangles.is_empty() {
        return;
    }
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(view) = whole_view(host, colour) else {
        return;
    };
    pc.want(colour, RENDER_TARGET);
    unsafe {
        pc.list()
            .ClearRenderTargetView(view, &BAR_COLOUR, Some(rectangles.as_slice()));
    };
}

/// The parts of a target of `target` around `place` in it: the rows above
/// and below it, across the whole width, then the columns left and right
/// of it, as high as it is; none that would be empty. Together with
/// `place` they cover the target once.
pub fn bars(target: (u32, u32), place: Place) -> Vec<RECT> {
    let edge = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    let (width, height) = (edge(target.0), edge(target.1));
    let (left, top) = (edge(place.left), edge(place.top));
    let right = edge(place.left.saturating_add(place.width)).min(width);
    let bottom = edge(place.top.saturating_add(place.height)).min(height);
    [
        RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: top,
        },
        RECT {
            left: 0,
            top: bottom,
            right: width,
            bottom: height,
        },
        RECT {
            left: 0,
            top,
            right: left,
            bottom,
        },
        RECT {
            left: right,
            top,
            right: width,
            bottom,
        },
    ]
    .into_iter()
    .filter(|rectangle| rectangle.right > rectangle.left && rectangle.bottom > rectangle.top)
    .collect()
}

/// The width and height of `copy`'s texture; none where the width does not
/// fit 32 bits.
fn texture_size(copy: &PcTexture) -> Option<(u32, u32)> {
    let description = unsafe { copy.texture().GetDesc() };
    Some((u32::try_from(description.Width).ok()?, description.Height))
}

/// Sets `pc`'s viewport and scissor to `place`, the viewport keeping the
/// depth range of the list's own, `recorded`.
fn set_place(pc: &HostList, recorded: &Recorded, place: Place) {
    let side = |value: u32| f32::from(u16::try_from(value).unwrap_or(u16::MAX));
    let edge = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    let (low, high) = recorded.viewports.first().map_or((0.0, 1.0), |viewport| {
        (viewport.MinDepth, viewport.MaxDepth)
    });
    let viewport = D3D12_VIEWPORT {
        TopLeftX: side(place.left),
        TopLeftY: side(place.top),
        Width: side(place.width),
        Height: side(place.height),
        MinDepth: low,
        MaxDepth: high,
    };
    let scissor = RECT {
        left: edge(place.left),
        top: edge(place.top),
        right: edge(place.left + place.width),
        bottom: edge(place.top + place.height),
    };
    unsafe { pc.state_list().RSSetViewports(&[viewport]) };
    unsafe { pc.state_list().RSSetScissorRects(&[scissor]) };
}

/// After the draw [`fit_stage`] or [`fit_movie`] fitted, `fitted`: the
/// list's own viewports and scissors, `recorded`, set on `pc` again.
pub(crate) fn after(pc: &mut HostList, recorded: &Recorded, fitted: bool) {
    if fitted {
        crate::list::record::replay(pc, recorded);
    }
}

/// Where a stage of `stage` goes in a target of `target` when the
/// viewport set, `viewport`, covers that target whole: the largest place
/// of the stage's shape, centred; none where the two shapes are one to
/// within a hundredth or the viewport is another, which is left alone.
pub(crate) fn stage_place(
    stage: (u32, u32),
    target: (u32, u32),
    viewport: Option<D3D12_VIEWPORT>,
) -> Option<Place> {
    let side = |value: u32| f32::from(u16::try_from(value).unwrap_or(u16::MAX));
    let viewport = viewport?;
    let covers = viewport.TopLeftX.abs() <= EDGE
        && viewport.TopLeftY.abs() <= EDGE
        && (viewport.Width - side(target.0)).abs() <= EDGE
        && (viewport.Height - side(target.1)).abs() <= EDGE;
    let whole = Place {
        left: 0,
        top: 0,
        width: target.0,
        height: target.1,
    };
    let place = within(stage, whole);
    (covers && place != whole).then_some(place)
}

/// The [`FLOATS`] words at title address `at`; none where they cannot be
/// read.
fn floats(at: u64) -> Option<[u32; FLOATS]> {
    let mut bytes = [0_u8; FLOATS * 4];
    let address = usize::try_from(at).ok()?;
    ravana_sys::safe::read(address, &mut bytes).then(|| {
        std::array::from_fn(|index| {
            let start = index * 4;
            u32::from_le_bytes([
                bytes[start],
                bytes[start + 1],
                bytes[start + 2],
                bytes[start + 3],
            ])
        })
    })
}

/// The first two words of each of the draw's three vertices in the vertex
/// buffer `view` (address low and high, size, stride); none where it holds
/// no three vertices of two words or they cannot be read.
fn vertices(view: [u32; 4]) -> Option<Vec<[u32; 2]>> {
    let address = u64::from(view[1]) << 32 | u64::from(view[0]);
    let (size, stride) = (u64::from(view[2]), u64::from(view[3]));
    if address == 0 || stride < 8 || size < stride * VERTICES {
        return None;
    }
    (0..VERTICES)
        .map(|vertex| {
            let mut bytes = [0_u8; 8];
            let at = usize::try_from(address + vertex * stride).ok()?;
            ravana_sys::safe::read(at, &mut bytes).then(|| {
                [
                    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
                    u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
                ]
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

    use super::{MOVIE_SHAPE, floats, movie, stage_place, vertices};
    use crate::output::fit::Place;

    /// The view words of a vertex buffer at `address` of `size` bytes with
    /// `stride`.
    fn view(address: usize, size: u32, stride: u32) -> [u32; 4] {
        let address = address as u64;
        [
            u32::try_from(address & 0xFFFF_FFFF).unwrap(),
            u32::try_from(address >> 32).unwrap(),
            size,
            stride,
        ]
    }

    /// The composite's three vertices read as their first two floats each
    /// from a buffer of 16-byte vertices; a buffer too small, a stride
    /// under two floats or no address read none; a constant buffer's eight
    /// floats read where they can be.
    #[test]
    fn reads_the_draws_vertices_and_constants() {
        ravana_sys::safe::install();
        let corners = [[0.0_f32, 0.0], [5160.0, 0.0], [0.0, 4320.0]];
        let mut buffer = [0_u8; 48];
        for (vertex, corner) in corners.iter().enumerate() {
            for (at, value) in corner.iter().enumerate() {
                let start = vertex * 16 + at * 4;
                buffer[start..start + 4].copy_from_slice(&value.to_bits().to_le_bytes());
            }
        }
        let at = buffer.as_ptr().addr();
        let read = vertices(view(at, 48, 16)).unwrap();
        assert_eq!(
            read,
            corners.map(|corner| corner.map(f32::to_bits)).to_vec()
        );
        assert_eq!(vertices(view(at, 32, 16)), None);
        assert_eq!(vertices(view(at, 48, 4)), None);
        assert_eq!(vertices(view(0, 48, 16)), None);
        let constants: Vec<u8> = (0..8_u32)
            .flat_map(|index| {
                (2.0_f32 / (3840.0 + 100.0 * f32::from(u16::try_from(index).unwrap())))
                    .to_bits()
                    .to_le_bytes()
            })
            .collect();
        let found = floats(constants.as_ptr().addr() as u64).unwrap();
        assert_eq!(
            f32::from_bits(found[0]).to_bits(),
            (2.0_f32 / 3840.0).to_bits()
        );
        assert_eq!(floats(0x10), None);
    }

    /// A viewport over the whole of a target `target` wide and high.
    fn over(target: (u16, u16)) -> D3D12_VIEWPORT {
        D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: f32::from(target.0),
            Height: f32::from(target.1),
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }
    }

    /// The console's 3840 by 2160 stage goes into a 21:9 target as the
    /// largest 16:9 place centred across it, into a 16:10 one centred down
    /// it and into a 32:9 one in its middle half; a stage of the target's
    /// shape, one only rounded apart from it, and a viewport over part of
    /// the target are left alone.
    #[test]
    fn stages_of_another_shape_go_centred() {
        let console = (3840, 2160);
        assert_eq!(
            stage_place(console, (3440, 1440), Some(over((3440, 1440)))),
            Some(Place {
                left: 440,
                top: 0,
                width: 2560,
                height: 1440
            })
        );
        assert_eq!(
            stage_place(console, (2560, 1600), Some(over((2560, 1600)))),
            Some(Place {
                left: 0,
                top: 80,
                width: 2560,
                height: 1440
            })
        );
        assert_eq!(
            stage_place(console, (5120, 1440), Some(over((5120, 1440)))),
            Some(Place {
                left: 1280,
                top: 0,
                width: 2560,
                height: 1440
            })
        );
        assert_eq!(
            stage_place((5160, 2160), (3440, 1440), Some(over((3440, 1440)))),
            None
        );
        assert_eq!(
            stage_place((3864, 2160), (1600, 896), Some(over((1600, 896)))),
            None
        );
        let part = D3D12_VIEWPORT {
            Width: 1720.0,
            ..over((3440, 1440))
        };
        assert_eq!(stage_place(console, (3440, 1440), Some(part)), None);
        assert_eq!(stage_place(console, (3440, 1440), None), None);
    }

    /// A movie keeps its 16:9 shape in a stage of another shape. On a 16:10
    /// stage it is letterboxed; on 21:9 and 32:9 stages it is pillarboxed.
    /// A 16:9 stage, or a viewport over part of the stage, is left alone.
    #[test]
    fn movies_keep_their_shape() {
        let place = |stage: (u16, u16)| {
            let size = (u32::from(stage.0), u32::from(stage.1));
            stage_place(MOVIE_SHAPE, size, Some(over(stage)))
        };
        assert_eq!(
            place((3840, 2400)),
            Some(Place {
                left: 0,
                top: 120,
                width: 3840,
                height: 2160
            })
        );
        assert_eq!(
            place((5160, 2160)),
            Some(Place {
                left: 660,
                top: 0,
                width: 3840,
                height: 2160
            })
        );
        assert_eq!(
            place((7680, 2160)),
            Some(Place {
                left: 1920,
                top: 0,
                width: 3840,
                height: 2160
            })
        );
        assert_eq!(place((3840, 2160)), None);
        assert_eq!(place((2560, 1440)), None);
        assert_eq!(
            stage_place(MOVIE_SHAPE, (3840, 2400), Some(over((1920, 1200)))),
            None
        );
    }

    /// The movie draw is known by both of its programs, and no other pair.
    #[test]
    fn knows_the_movie_draw() {
        assert!(movie(&["80cb958cde505e15", "f9bf13c6c099ccec"]));
        assert!(!movie(&["80cb958cde505e15"]));
        assert!(!movie(&["0602c2384acbb3b2", "a78d088fa55aa495"]));
    }
}
