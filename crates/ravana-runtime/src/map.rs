//! The mouse on the game's world map, on the game's side, unless
//! `RAVANA_MAP_MOUSE=0`. Ravana's code before the map input handler's
//! update notes the handler while its input is live and the map shows.
//! Ravana's code at the update's fetch of the map's camera puts the map's
//! cursor where the mouse is, and pans and zooms the map by what input
//! gathered, through the map's own functions. The cursor takes its place
//! as a share of the middle 16:9 box of the screen, where the game lays
//! its interface out on a screen of any shape, the camera's calls theirs
//! as a share of the whole screen. Ravana's code at the call
//! that centres the map's cursor keeps it where the mouse is. Every part
//! is checked first; on a build Ravana does not know, or one whose map
//! differs, nothing is changed and the map keeps its keys.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ravana_input::map::{self, Drag, NOTCH};
use ravana_sys::patch::{self, detour};
use ravana_sys::probe;
use ravana_title::hooks::{
    MAP_CAMERA_CURSOR_MODE as CAMERA_CURSOR_MODE, MAP_CAMERA_DEPTH as CAMERA_DEPTH,
    MAP_CAMERA_EASE as CAMERA_EASE, MAP_CAMERA_HEADING as CAMERA_HEADING,
    MAP_CAMERA_INTERIOR as CAMERA_INTERIOR, MAP_CAMERA_OPENING as CAMERA_OPENING,
    MAP_CAMERA_VIEWPORT as CAMERA_VIEWPORT, MAP_CAMERA_ZOOM as CAMERA_ZOOM,
    MAP_HANDLER_ACTIVE as HANDLER_ACTIVE, MAP_HANDLER_BINDING as HANDLER_BINDING,
    MAP_HANDLER_CURSOR as HANDLER_CURSOR, MAP_HANDLER_HOLDER as HANDLER_HOLDER,
    MAP_HOLDER_WIDGET as HOLDER_WIDGET, MAP_MANAGER_LOCKED as MANAGER_LOCKED,
    MAP_WIDGET_FLAGS as WIDGET_FLAGS, MAP_WIDGET_SHOWN as WIDGET_SHOWN, MapSites,
};

/// How much one notch of the wheel zooms the map.
const ZOOM_STEP: f32 = 1.24;

/// The most notches one frame zooms by.
const MOST_NOTCHES: i32 = 12;

/// How far a drag pans the map in its own units a pixel at zoom 1, when
/// the map's points under the pointer cannot be had.
const DRAG_SCALE: f32 = 2.5;

/// The longest pan one frame's drag makes, in the map's units: a longer one
/// comes of a point under the pointer far off the ground.
const LONGEST_PAN: f32 = 8_000.0;

/// A widget's flag that hides it.
const HIDDEN: u32 = 0x400;

/// The cursor mode that keeps the map's cursor from locking onto a blip
/// or pulling the map toward one.
const FREE_CURSOR: u8 = 2;

/// The image's base, once the map is hooked.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The map's sites of the build.
static SITES: OnceLock<MapSites> = OnceLock::new();

/// The update as it was.
static UPDATE: AtomicUsize = AtomicUsize::new(0);

/// The camera fetch.
static FETCH: AtomicUsize = AtomicUsize::new(0);

/// The call that puts the map's cursor at a point.
static SET_CURSOR: AtomicUsize = AtomicUsize::new(0);

/// The map handler whose update ran last with its input live.
static HANDLER: AtomicUsize = AtomicUsize::new(0);

/// Whether the first drag, the first zoom and the canvas were logged.
static TOLD: [AtomicBool; 3] = [
    AtomicBool::new(false),
    AtomicBool::new(false),
    AtomicBool::new(false),
];

/// A call of the game's of up to four registers, returning a register.
type Call4 = extern "system" fn(u64, u64, u64, u64) -> u64;

/// `zoom_step`: a camera, a factor and a pivot.
type ZoomStep = extern "system" fn(u64, f32, *const [f32; 4]) -> u8;

/// `screen_to_world`: a viewport, a point of the screen, a depth and the
/// world point out; whether there was one.
type ToWorld = extern "system" fn(u64, *const [f32; 4], f32, *mut [f32; 4]) -> u8;

/// Four floats, as the map's functions take a point or a delta: on 16
/// bytes, as they read them whole.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy)]
struct Four([f32; 4]);

/// Whether `at` can be a pointer into the game's heap.
const fn pointer_like(at: u64) -> bool {
    at >= 0x1_0000 && at >> 47 == 0 && at.trailing_zeros() >= 2
}

/// The pointer at `at`, when it can be one.
fn pointer(at: usize) -> Option<usize> {
    let value = probe::read_u64(at)?;
    pointer_like(value)
        .then(|| usize::try_from(value).ok())
        .flatten()
}

/// `at` as a register.
fn register(at: usize) -> u64 {
    u64::try_from(at).unwrap_or(0)
}

/// Whether `handler` is the map's input handler, active, with its input
/// bound.
fn bound(sites: &MapSites, base: usize, handler: usize) -> bool {
    pointer_like(register(handler))
        && probe::read_u64(handler).and_then(|table| usize::try_from(table).ok())
            == Some(base + sites.handler_table)
        && probe::read_u8(handler + HANDLER_ACTIVE).is_some_and(|active| active != 0)
        && pointer(handler + HANDLER_BINDING).is_some()
}

/// The map camera of `handler`: the widget its holder keeps, on 16 bytes.
fn camera_of(handler: usize) -> Option<usize> {
    let holder = pointer(handler + HANDLER_HOLDER)?;
    pointer(holder + HOLDER_WIDGET).filter(|camera| camera.is_multiple_of(16))
}

/// Whether the map camera at `camera` shows: a widget not hidden, both its
/// shown bytes 1, with a viewport.
fn shows(camera: usize) -> bool {
    pointer(camera).is_some()
        && probe::read_u32(camera + WIDGET_FLAGS).is_some_and(|flags| flags & HIDDEN == 0)
        && WIDGET_SHOWN
            .iter()
            .all(|&at| probe::read_u8(camera + at) == Some(1))
        && pointer(camera + CAMERA_VIEWPORT).is_some()
}

/// The function of the map at `offset` from `base`, as a call.
fn call(base: usize, offset: usize) -> Call4 {
    unsafe { std::mem::transmute::<usize, Call4>(base + offset) }
}

/// The size of the interface canvas the map camera at `camera` lays the
/// map's cursor out on, as the game's own getter gives it; none when it
/// gives no size.
fn canvas_of(sites: &MapSites, base: usize, camera: usize) -> Option<[f32; 2]> {
    let mut size = Four([0.0; 4]);
    let out = register((&raw mut size.0).addr());
    call(base, sites.calls.canvas_size.offset)(register(camera), out, 0, 0);
    let [width, height, ..] = size.0;
    let fits = |value: f32| value.is_finite() && value > 0.0;
    (fits(width) && fits(height)).then_some([width, height])
}

/// Where the map's cursor goes for the pointer on the map camera at
/// `camera`: its place in the middle box of the canvas's shape, the
/// client area's share while the canvas's size is not known.
fn marker_of(sites: &MapSites, base: usize, camera: usize) -> Option<[f32; 2]> {
    let canvas = canvas_of(sites, base, camera);
    if first(2) {
        tracing::info!(target: "input", canvas = ?canvas, "the map lays its cursor out on its interface canvas, centred on the screen");
    }
    canvas.map_or_else(map::cursor, map::marker)
}

/// Shows the map's cursor of `handler`.
fn show_cursor(sites: &MapSites, base: usize, handler: usize) {
    call(base, sites.calls.show_cursor.offset)(register(handler), 1, 0, 0);
}

/// Brings the map's cursor of `handler` up when it is down, as the map does
/// at its first input.
fn ready_cursor(sites: &MapSites, base: usize, handler: usize) {
    if probe::read_u8(handler + HANDLER_CURSOR) == Some(0) {
        call(base, sites.calls.start_cursor.offset)(register(handler), 0, 0, 0);
        show_cursor(sites, base, handler);
    }
}

/// Stops a pan the map camera at `camera` eases toward, so the mouse wins.
fn stop_easing(camera: usize) {
    if probe::read_u32(camera + CAMERA_EASE[0]).is_some_and(|ease| ease != 0) {
        for at in CAMERA_EASE {
            let _ = ravana_sys::safe::write(camera + at, &0_u32.to_le_bytes());
        }
    }
}

/// Tells the map it was panned or zoomed: its idle timer starts again and
/// `handler` is marked panned.
fn note_panned(sites: &MapSites, base: usize, handler: usize) {
    if let Some(manager) = pointer(base + sites.manager) {
        call(base, sites.calls.reset_idle.offset)(register(manager), 0, 0, 0);
    }
    call(base, sites.calls.mark_panned.offset)(register(handler), 1, 0, 0);
}

/// What the map does after the camera at `camera` was panned or zoomed.
fn after_moving(sites: &MapSites, base: usize, camera: usize, handler: usize) {
    let _ = ravana_sys::safe::write(camera + CAMERA_CURSOR_MODE, &[FREE_CURSOR]);
    call(base, sites.calls.after_drag.offset)(register(camera), 0, 0, 0);
    note_panned(sites, base, handler);
}

/// The two points of a drag, `from` and `to`, as shares of the screen, kept
/// where the map's points under them can be had: inside the map's area as
/// they are, else the same step about the middle of the screen.
fn safe_pair(from: [f32; 2], to: [f32; 2]) -> ([f32; 2], [f32; 2]) {
    let inside =
        |point: [f32; 2]| (0.02..=0.98).contains(&point[0]) && (0.12..=0.98).contains(&point[1]);
    if inside(from) && inside(to) {
        return (from, to);
    }
    let step_x = (to[0] - from[0]).clamp(-0.8, 0.8);
    let step_y = (to[1] - from[1]).clamp(-0.7, 0.7);
    (
        [0.5 - 0.5 * step_x, 0.5 - 0.5 * step_y],
        [0.5 + 0.5 * step_x, 0.5 + 0.5 * step_y],
    )
}

/// The world delta a drag of `pixels` pans the map by when its points under
/// the pointer cannot be had: turned by the map's `heading`, degrees, and
/// shrunk by its `zoom`.
fn pan_by_pixels(pixels: (i32, i32), heading: f32, zoom: f32) -> [f32; 2] {
    let float = |value: i32| f32::from(i16::try_from(value).unwrap_or(i16::MAX));
    let (right, down) = (-float(pixels.0), float(pixels.1));
    let zoom = if zoom.is_finite() && zoom > 0.05 {
        zoom
    } else {
        1.0
    };
    let scale = DRAG_SCALE / zoom;
    let turn = if heading.is_finite() {
        heading.to_radians()
    } else {
        0.0
    };
    let (sine, cosine) = turn.sin_cos();
    [
        right.mul_add(cosine, down * sine) * scale,
        down.mul_add(cosine, -(right * sine)) * scale,
    ]
}

/// The world delta of a drag from `from` to `to` on the map camera at
/// `camera`, through the map's own points under the pointer, so the map
/// moves exactly with the mouse; none when they cannot be had.
fn pan_under(
    sites: &MapSites,
    base: usize,
    camera: usize,
    from: [f32; 2],
    to: [f32; 2],
) -> Option<[f32; 2]> {
    if !from.iter().chain(&to).all(|part| part.is_finite())
        || (to[0] - from[0]).hypot(to[1] - from[1]) < f32::EPSILON
    {
        return None;
    }
    let viewport = register(pointer(camera + CAMERA_VIEWPORT)?);
    let depth = probe::read_f32(camera + CAMERA_DEPTH).filter(|depth| depth.is_finite())?;
    let to_world =
        unsafe { std::mem::transmute::<usize, ToWorld>(base + sites.calls.screen_to_world.offset) };
    let world = |point: [f32; 2]| -> Option<[f32; 4]> {
        let point = Four([point[0], point[1], 0.0, 0.0]);
        let mut out = Four([f32::NAN; 4]);
        (to_world(viewport, &raw const point.0, depth, &raw mut out.0) != 0).then_some(out.0)
    };
    let (from, to) = safe_pair(from, to);
    let (start, end) = (world(from)?, world(to)?);
    let delta = [start[0] - end[0], start[1] - end[1]];
    let fits = delta.iter().all(|part| part.is_finite())
        && delta != [0.0, 0.0]
        && delta[0].hypot(delta[1]) <= LONGEST_PAN;
    fits.then_some(delta)
}

/// The world delta of `drag` on the map camera at `camera`: through the
/// map's points under the pointer, else by its pixels.
fn pan_of(sites: &MapSites, base: usize, camera: usize, drag: Drag) -> [f32; 2] {
    pan_under(sites, base, camera, drag.from, drag.to).unwrap_or_else(|| {
        let heading = probe::read_f32(camera + CAMERA_HEADING).unwrap_or(0.0);
        let zoom = probe::read_f32(camera + CAMERA_ZOOM).unwrap_or(1.0);
        pan_by_pixels(drag.pixels, heading, zoom)
    })
}

/// How much `units` of the wheel zoom the map: a step a notch, up in, at
/// most twelve steps.
fn zoom_factor(units: i32) -> f32 {
    let most = MOST_NOTCHES * NOTCH;
    let units = i16::try_from(units.clamp(-most, most)).unwrap_or(0);
    let notch = i16::try_from(NOTCH).unwrap_or(1);
    ZOOM_STEP.powf(f32::from(units) / f32::from(notch))
}

/// Whether this is the first of a kind, `which`, to log.
fn first(which: usize) -> bool {
    TOLD.get(which)
        .is_some_and(|told| !told.swap(true, Ordering::Relaxed))
}

/// Pans the map camera at `camera` of `handler` by `drag`.
fn pan(sites: &MapSites, base: usize, (camera, handler): (usize, usize), drag: Drag) {
    ready_cursor(sites, base, handler);
    stop_easing(camera);
    let world = pan_of(sites, base, camera, drag);
    if !world.iter().all(|part| part.is_finite()) || world == [0.0, 0.0] {
        return;
    }
    let delta = Four([world[0], world[1], 0.0, 0.0]);
    let at = register((&raw const delta.0).addr());
    call(base, sites.calls.add_target_delta.offset)(register(camera), at, 0, 0);
    after_moving(sites, base, camera, handler);
    if first(0) {
        tracing::info!(target: "input", pixels = ?drag.pixels, x = world[0], y = world[1], "the mouse panned the world map");
    }
}

/// Zooms the map camera at `camera` of `handler` by `units` of the wheel
/// around the pointer at `cursor`, the middle of the screen without one; in
/// an interior's view, the wheel down leaves it for the world, unless the
/// map holds it there.
fn zoom(
    sites: &MapSites,
    base: usize,
    (camera, handler): (usize, usize),
    units: i32,
    cursor: Option<[f32; 2]>,
) {
    ready_cursor(sites, base, handler);
    stop_easing(camera);
    if probe::read_u8(camera + CAMERA_INTERIOR).is_some_and(|inside| inside != 0) {
        let held = pointer(base + sites.manager).is_some_and(|manager| {
            probe::read_u8(manager + MANAGER_LOCKED).is_some_and(|held| held != 0)
        });
        if units < 0 && !held {
            call(base, sites.calls.set_interior.offset)(register(camera), 0, 1, 0);
            show_cursor(sites, base, handler);
            note_panned(sites, base, handler);
        }
        return;
    }
    let factor = zoom_factor(units);
    let [x, y] = cursor.unwrap_or([0.5, 0.5]);
    let pivot = Four([x, y, 0.0, 0.0]);
    let zoom_step =
        unsafe { std::mem::transmute::<usize, ZoomStep>(base + sites.calls.zoom_step.offset) };
    zoom_step(register(camera), factor, &raw const pivot.0);
    after_moving(sites, base, camera, handler);
    if first(1) {
        tracing::info!(target: "input", units, factor, x, y, "the mouse zoomed the world map");
    }
}

/// At the map's fetch of its camera at `camera`, on the game's thread: the
/// map's cursor put where the mouse is, and the drag and the wheel's
/// notches gathered applied, while the map shows and takes input; dropped
/// while it does not; kept while it is still opening.
fn apply(camera: usize) {
    let (Some(sites), base) = (SITES.get(), BASE.load(Ordering::Acquire)) else {
        return;
    };
    let handler = HANDLER.load(Ordering::Acquire);
    if base == 0 || !camera.is_multiple_of(16) || !bound(sites, base, handler) || !shows(camera) {
        let _ = map::take();
        return;
    }
    if probe::read_u32(camera + CAMERA_OPENING) != Some(0) {
        return;
    }
    let (drag, units) = map::take();
    let cursor = map::cursor();
    if let Some(share) = marker_of(sites, base, camera) {
        ready_cursor(sites, base, handler);
        let _ = ravana_sys::safe::write(camera + CAMERA_CURSOR_MODE, &[FREE_CURSOR]);
        let point = Four([share[0], share[1], 0.0, 0.0]);
        let at = register((&raw const point.0).addr());
        call(base, sites.calls.set_cursor.offset)(register(handler), at, 0, 0);
        show_cursor(sites, base, handler);
    }
    if let Some(drag) = drag {
        pan(sites, base, (camera, handler), drag);
    }
    if units != 0 {
        zoom(sites, base, (camera, handler), units, cursor);
    }
}

/// In place of the map handler's update: the handler noted while its input
/// is live and the map shows, and let go when it no longer is, then the
/// update as it was.
extern "system" fn update(handler: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    if let (Some(sites), base) = (SITES.get(), BASE.load(Ordering::Acquire))
        && base != 0
        && let Ok(at) = usize::try_from(handler)
    {
        if bound(sites, base, at) && camera_of(at).is_some_and(shows) {
            HANDLER.store(at, Ordering::Release);
            map::noted();
        } else if HANDLER.load(Ordering::Acquire) == at {
            HANDLER.store(0, Ordering::Release);
            map::lost();
        }
    }
    let original = unsafe { std::mem::transmute::<usize, Call4>(UPDATE.load(Ordering::Acquire)) };
    original(handler, rdx, r8, r9)
}

/// In place of the update's call that fetches the map's camera: the fetch,
/// then the mouse's work on the camera it gave.
extern "system" fn camera(holder: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    let fetch = unsafe { std::mem::transmute::<usize, Call4>(FETCH.load(Ordering::Acquire)) };
    let fetched = fetch(holder, rdx, r8, r9);
    if pointer_like(fetched)
        && let Ok(at) = usize::try_from(fetched)
    {
        apply(at);
    }
    fetched
}

/// In place of the call that centres the map's cursor of `handler` at the
/// two floats at `point`: the point made the mouse's while the pointer
/// moved on the map, the cursor shown, then the call.
extern "system" fn centre(handler: u64, point: u64, r8: u64, r9: u64) -> u64 {
    if let (Some(sites), base) = (SITES.get(), BASE.load(Ordering::Acquire))
        && pointer_like(handler)
        && pointer_like(point)
        && let (Ok(at), Ok(owner)) = (usize::try_from(point), usize::try_from(handler))
        && let Some(share) = camera_of(owner).and_then(|camera| marker_of(sites, base, camera))
    {
        let [x, y] = share.map(f32::to_le_bytes);
        let _ = ravana_sys::safe::write(at, &x);
        let _ = ravana_sys::safe::write(at + 4, &y);
        if probe::read_u8(owner + HANDLER_CURSOR) == Some(0) {
            show_cursor(sites, base, owner);
        }
    }
    let set_cursor =
        unsafe { std::mem::transmute::<usize, Call4>(SET_CURSOR.load(Ordering::Acquire)) };
    set_cursor(handler, point, r8, r9)
}

/// Puts Ravana's code before the map handler's update, at its camera fetch
/// and at the call that centres the map's cursor, in the image at `base`
/// whose executable hashes to `build`, unless `RAVANA_MAP_MOUSE=0`: every
/// part checked first, nothing changed when one differs, and the map
/// taking the mouse only once all are in. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !map::wanted() {
        return;
    }
    let Some(sites) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.map)
    else {
        tracing::info!(target: "host", "this build is unknown to Ravana; the map keeps its keys (RAVANA_MAP_MOUSE)");
        return;
    };
    if let Some(offset) = sites.verify(base, patch::holds) {
        tracing::warn!(target: "host", offset = format_args!("{offset:#x}"), "the game's map differs from the known build's; the map keeps its keys (RAVANA_MAP_MOUSE)");
        return;
    }
    let _ = SITES.set(sites);
    BASE.store(base, Ordering::Release);
    FETCH.store(base + sites.camera_fetch(), Ordering::Release);
    SET_CURSOR.store(base + sites.calls.set_cursor.offset, Ordering::Release);
    let placed = unsafe {
        patch::retarget(
            base + sites.camera_call.0,
            base + sites.camera_fetch(),
            camera as *const () as usize,
        )
    }
    .and_then(|()| unsafe {
        patch::retarget(
            base + sites.centre_call.0,
            base + sites.calls.set_cursor.offset,
            centre as *const () as usize,
        )
    })
    .and_then(|()| unsafe {
        detour::detour(
            base + sites.update.offset,
            sites.update.start,
            sites.update.moved,
            update as *const () as usize,
            &UPDATE,
        )
    });
    match placed {
        Ok(()) => {
            map::hooked();
            tracing::info!(target: "host", "the mouse works the world map: a click presses where it points, a drag pans and the wheel zooms at the pointer (RAVANA_MAP_MOUSE)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's map could not be taken over; the map keeps its keys (RAVANA_MAP_MOUSE)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{NOTCH, pan_by_pixels, pointer_like, safe_pair, zoom_factor};

    /// A drag pans against the pointer at zoom 1 with the map unturned,
    /// turns with the map's heading and shrinks as it zooms in; a heading
    /// or zoom that cannot be read counts as none.
    #[test]
    fn a_drag_pans_with_the_map() {
        let pan = pan_by_pixels((10, 0), 0.0, 1.0);
        assert!(
            (pan[0] + 25.0).abs() < 1e-3 && pan[1].abs() < 1e-3,
            "{pan:?}"
        );
        let turned = pan_by_pixels((10, 0), 90.0, 1.0);
        assert!(
            turned[0].abs() < 1e-3 && (turned[1] - 25.0).abs() < 1e-3,
            "{turned:?}"
        );
        let zoomed = pan_by_pixels((10, 0), 0.0, 2.0);
        assert!((zoomed[0] + 12.5).abs() < 1e-3, "{zoomed:?}");
        let unknown = pan_by_pixels((0, 4), f32::NAN, 0.0);
        assert!(
            unknown[0].abs() < 1e-3 && (unknown[1] - 10.0).abs() < 1e-3,
            "{unknown:?}"
        );
    }

    /// Points inside the map's area stay as they are; a pair with one off
    /// it becomes the same step about the middle.
    #[test]
    fn drag_points_stay_where_the_map_can_be_read() {
        assert_eq!(safe_pair([0.2, 0.3], [0.4, 0.5]), ([0.2, 0.3], [0.4, 0.5]));
        let (from, to) = safe_pair([0.0, 0.05], [0.1, 0.15]);
        assert!((to[0] - from[0] - 0.1).abs() < 1e-6 && (to[1] - from[1] - 0.1).abs() < 1e-6);
        assert!((from[0] + to[0] - 1.0).abs() < 1e-6 && (from[1] + to[1] - 1.0).abs() < 1e-6);
    }

    /// A notch up zooms in by one step and down out by one, part of a notch
    /// by part of a step; the steps of a frame stop at twelve.
    #[test]
    fn the_wheel_zooms_by_steps() {
        assert!((zoom_factor(NOTCH) - 1.24).abs() < 1e-6);
        assert!((zoom_factor(-NOTCH) - 1.0 / 1.24).abs() < 1e-6);
        assert!((zoom_factor(NOTCH / 2) - 1.24_f32.sqrt()).abs() < 1e-6);
        assert!((zoom_factor(40 * NOTCH) - 1.24_f32.powi(12)).abs() < 1e-3);
        assert!((zoom_factor(0) - 1.0).abs() < f32::EPSILON);
    }

    /// Pointers into the game's heap are aligned, in the lower half and
    /// past the first 64 KiB.
    #[test]
    fn pointers_look_like_the_games() {
        assert!(pointer_like(0x2_0000_1000));
        assert!(!pointer_like(0x10));
        assert!(!pointer_like(0x2_0000_1001));
        assert!(!pointer_like(0x8000_0000_0000));
    }
}
