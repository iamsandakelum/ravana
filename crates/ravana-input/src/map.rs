//! The mouse on the game's world map, unless `RAVANA_MAP_MOUSE=0`. While
//! the map takes input the pointer is let go and the map's own cursor
//! follows it. A left click with no drag presses what the left button does
//! on the map, its accept, where the cursor is, and a middle click what the
//! middle button does. The left or middle button held and moved pans the
//! map under the pointer, and the wheel zooms around the pointer. The input
//! thread gathers this here, and Ravana's code in the map's update takes
//! it once a frame on the game's thread. With no map update running, or
//! on a build Ravana does not know, the map keeps its keys.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::context::Micros;
use crate::key::Key;
use crate::mapper::Event;

/// How long after its last update the map still counts as taking input.
const LIVE: Micros = 250_000;

/// How far a held button moves, squared, in pixels, before it drags.
const DRAG_START: i32 = 16;

/// The wheel's units of one notch, as the map's zoom counts them.
pub const NOTCH: i32 = 120;

/// Whether Ravana's code is in the map's update.
static HOOKED: AtomicBool = AtomicBool::new(false);

/// When the map's update last ran with its input live, in microseconds; 0
/// for never.
static LIVE_AT: AtomicU64 = AtomicU64::new(0);

/// The pointer over the window as shares of its client area, x in the high
/// half and y in the low, as float bits.
static CURSOR: AtomicU64 = AtomicU64::new(0);

/// The client area's width in the high half and height in the low, in
/// pixels, when the pointer was last placed.
static AREA: AtomicU64 = AtomicU64::new(0);

/// Whether the pointer moved on the open map, so its cursor follows it.
static CURSOR_ON: AtomicBool = AtomicBool::new(false);

/// The wheel's units gathered for the map and not yet taken.
static WHEEL: AtomicI32 = AtomicI32::new(0);

/// The drag gathered for the map and not yet taken.
static DRAG: Mutex<Option<Drag>> = Mutex::new(None);

/// A drag of the map gathered since the map last took one: the pointer's
/// place where it started and where it is now, as shares of the client
/// area, and how far it moved in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    /// Where it started.
    pub from: [f32; 2],
    /// Where it is now.
    pub to: [f32; 2],
    /// How far it moved, right and down, in pixels.
    pub pixels: (i32, i32),
}

/// Whether the mouse may work the map: `RAVANA_MAP_MOUSE`, on unless 0.
#[must_use]
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_MAP_MOUSE").is_none_or(|value| value != "0"))
}

/// Has input know Ravana's code is in the map's update, its camera fetch
/// and its cursor's centring.
pub fn hooked() {
    HOOKED.store(true, Ordering::Release);
}

/// Notes that the map's update ran with its input live and the map shown:
/// called by Ravana's code in the update, on the game's thread.
pub fn noted() {
    LIVE_AT.store(crate::gameinput::now().max(1), Ordering::Release);
}

/// Notes that the map let its input go or no longer shows: called by
/// Ravana's code in the update, on the game's thread. The map's cursor
/// stops following the pointer until it moves on the map again.
pub fn lost() {
    LIVE_AT.store(0, Ordering::Release);
    CURSOR_ON.store(false, Ordering::Release);
}

/// Whether the map takes input at `now`: Ravana's code is in its update,
/// which ran with the input live in the last quarter second.
pub(crate) fn live(now: Micros) -> bool {
    let at = LIVE_AT.load(Ordering::Acquire);
    HOOKED.load(Ordering::Acquire) && at != 0 && now.saturating_sub(at) <= LIVE
}

/// The pointer as shares of the client area, while the pointer moved on
/// the open map; for Ravana's code in the map's update.
#[must_use]
pub fn cursor() -> Option<[f32; 2]> {
    CURSOR_ON
        .load(Ordering::Acquire)
        .then(|| unpacked(CURSOR.load(Ordering::Acquire)))
}

/// Where the map's cursor goes for the pointer, while the pointer moved on
/// the open map, as shares of the box the map lays its cursor out in: a
/// canvas of the size `layout` the game's interface gives, as large as the
/// client area holds and in its middle; for Ravana's code in the map's
/// update. The client area's share when the area is not known.
#[must_use]
pub fn marker(layout: [f32; 2]) -> Option<[f32; 2]> {
    let share = cursor()?;
    let area = AREA.load(Ordering::Acquire);
    let width = i32::try_from(area >> 32).unwrap_or(0);
    let height = i32::try_from(area & u64::from(u32::MAX)).unwrap_or(0);
    Some(boxed(share, (width, height), layout))
}

/// The client area's size, `size`, as its width and its height.
pub(crate) fn area_of(size: (i32, i32)) -> u64 {
    let part = |value: i32| u64::from(u32::try_from(value.max(0)).unwrap_or(0));
    (part(size.0) << 32) | part(size.1)
}

/// The point at `share` of a client area of `size` pixels as shares of the
/// largest box of `layout`'s shape the area holds, in its middle, as the
/// game lays its interface's canvas out on a screen of any shape; 0 or 1
/// past the box's edges, and `share` itself where a size is not known.
pub(crate) fn boxed(share: [f32; 2], size: (i32, i32), layout: [f32; 2]) -> [f32; 2] {
    let (width, height) = (float(size.0), float(size.1));
    let [across, down] = layout;
    let known = |value: f32| value.is_finite() && value > 0.0;
    if !(known(width) && known(height) && known(across) && known(down)) {
        return share;
    }
    let wide = width.min(height * across / down);
    let tall = height.min(width * down / across);
    let left = (width - wide) / 2.0;
    let top = (height - tall) / 2.0;
    [
        share[0].mul_add(width, -left) / wide,
        share[1].mul_add(height, -top) / tall,
    ]
    .map(|part| part.clamp(0.0, 1.0))
}

/// Two floats as one word, the first in the high half.
pub(crate) fn packed(pair: [f32; 2]) -> u64 {
    (u64::from(pair[0].to_bits()) << 32) | u64::from(pair[1].to_bits())
}

/// The two floats of a word [`packed`] made.
pub(crate) fn unpacked(bits: u64) -> [f32; 2] {
    let x = u32::try_from(bits >> 32).unwrap_or(0);
    let y = u32::try_from(bits & u64::from(u32::MAX)).unwrap_or(0);
    [f32::from_bits(x), f32::from_bits(y)]
}

/// The pointer over the window's client area: its pixel and the area's
/// size, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spot {
    /// The pixel, from the area's top left.
    pub(crate) pixel: (i32, i32),
    /// The area's width and height.
    pub(crate) size: (i32, i32),
}

/// `value` as a float, for pixels and sizes.
fn float(value: i32) -> f32 {
    f32::from(i16::try_from(value).unwrap_or(i16::MAX))
}

impl Spot {
    /// The share of the area's width and height at `pixel`, each from 0
    /// to 1.
    fn share_at(self, pixel: (i32, i32)) -> [f32; 2] {
        let part = |at: i32, of: i32| {
            if of > 0 {
                (float(at) / float(of)).clamp(0.0, 1.0)
            } else {
                0.5
            }
        };
        [part(pixel.0, self.size.0), part(pixel.1, self.size.1)]
    }

    /// The pointer's share of the area.
    pub(crate) fn share(self) -> [f32; 2] {
        self.share_at(self.pixel)
    }
}

/// The drag and the wheel's units gathered since the last take, taken:
/// for Ravana's code in the map's update.
#[must_use]
pub fn take() -> (Option<Drag>, i32) {
    let drag = DRAG.lock().unwrap_or_else(PoisonError::into_inner).take();
    (drag, WHEEL.swap(0, Ordering::AcqRel))
}

/// Puts the pointer at `spot`, and has the map's cursor follow it.
fn place(spot: Spot) {
    CURSOR.store(packed(spot.share()), Ordering::Release);
    AREA.store(area_of(spot.size), Ordering::Release);
    CURSOR_ON.store(true, Ordering::Release);
}

/// Adds a step of a drag to the one gathered.
fn gather(step: Drag) {
    let mut gathered = DRAG.lock().unwrap_or_else(PoisonError::into_inner);
    *gathered = Some(match *gathered {
        Some(before) => Drag {
            from: before.from,
            to: step.to,
            pixels: (
                before.pixels.0.saturating_add(step.pixels.0),
                before.pixels.1.saturating_add(step.pixels.1),
            ),
        },
        None => step,
    });
}

/// Drops what was gathered for the map, as it opens or closes.
fn forget() {
    CURSOR_ON.store(false, Ordering::Release);
    WHEEL.store(0, Ordering::Release);
    *DRAG.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// A button held on the map that may drag: where it went down and was
/// last, and whether it drags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    /// Where it went down, in client pixels.
    origin: (i32, i32),
    /// Where it was last, in client pixels.
    last: (i32, i32),
    /// Whether it moved far enough to drag.
    drags: bool,
}

/// The pointer on the map as the input thread follows it: the left and
/// middle buttons held there, the buttons held as the map opened, which
/// are the game's until let go, and where the pointer was last.
#[derive(Debug, Default)]
pub(crate) struct Pointer {
    /// Whether the map took input at the last step.
    on_map: bool,
    /// The left and middle buttons, while held on the map.
    held: [Option<Held>; 2],
    /// The left and middle buttons held as the map opened.
    kept: [bool; 2],
    /// The left and middle buttons held now, wherever.
    down: [bool; 2],
    /// Where the pointer was at the last step on the map, client pixels.
    last: Option<(i32, i32)>,
}

/// The place of `key` among the buttons that drag: the left, then the
/// middle.
fn dragging_button(key: Key) -> Option<usize> {
    if key == Key::mouse(1) {
        Some(0)
    } else if key == Key::mouse(3) {
        Some(1)
    } else {
        None
    }
}

impl Pointer {
    /// One step: the map taking input or not, `on_map`, the pointer at
    /// `point`, client pixels and shares of the client area, when over the
    /// window. On the map, the left and middle buttons and the wheel leave
    /// `events`: a click with no drag goes back in as a press and release
    /// of its button, so it presses what the button does on the map, a
    /// drag goes to the map, and so do the wheel's notches once Ravana's
    /// code is in the map. A button held as the map opened keeps its
    /// events. Elsewhere `events` stay as they are.
    pub(crate) fn step(&mut self, on_map: bool, point: Option<Spot>, events: &mut Vec<Event>) {
        let working = on_map && wanted();
        if working != self.on_map {
            self.on_map = working;
            self.held = [None, None];
            self.kept = self.down;
            self.last = None;
            forget();
        }
        let mut kept = Vec::with_capacity(events.len());
        for event in events.drain(..) {
            if let Event::Down(key) | Event::Up(key) = event
                && let Some(at) = dragging_button(key)
            {
                self.down[at] = matches!(event, Event::Down(_));
            }
            if working {
                self.handle(event, point, &mut kept);
            } else {
                kept.push(event);
            }
        }
        *events = kept;
        if working && let Some(spot) = point {
            if self.last.is_some_and(|last| last != spot.pixel) {
                place(spot);
                self.drag_to(spot);
            }
            self.last = Some(spot.pixel);
        }
    }

    /// Takes `event` on the map, the pointer at `point`, into `kept` as
    /// [`Pointer::step`] says.
    fn handle(&mut self, event: Event, point: Option<Spot>, kept: &mut Vec<Event>) {
        match event {
            Event::Down(key) => match dragging_button(key) {
                Some(at) if self.kept[at] => kept.push(event),
                Some(at) => {
                    let origin = point.map_or((0, 0), |spot| spot.pixel);
                    self.held[at] = Some(Held {
                        origin,
                        last: origin,
                        drags: false,
                    });
                    if let Some(spot) = point {
                        place(spot);
                    }
                }
                None => kept.push(event),
            },
            Event::Up(key) => match dragging_button(key) {
                Some(at) if self.kept[at] => {
                    self.kept[at] = false;
                    kept.push(event);
                }
                Some(at) => {
                    if self.held[at].take().is_some_and(|held| !held.drags) {
                        kept.push(Event::Down(key));
                        kept.push(Event::Up(key));
                    }
                }
                None => kept.push(event),
            },
            Event::Notch(key) => match notch_units(key) {
                Some(units) if HOOKED.load(Ordering::Acquire) => {
                    WHEEL.fetch_add(units, Ordering::AcqRel);
                    if let Some(spot) = point {
                        place(spot);
                    }
                }
                _ => kept.push(event),
            },
        }
    }

    /// The pointer moved to `spot`: a held button that moved far enough
    /// from where it went down drags, and the drag's step goes to the map,
    /// once for both buttons.
    fn drag_to(&mut self, spot: Spot) {
        let pixels = spot.pixel;
        let mut stepped = false;
        for held in self.held.iter_mut().flatten() {
            let from = if held.drags {
                held.last
            } else {
                let (dx, dy) = (pixels.0 - held.origin.0, pixels.1 - held.origin.1);
                if dx * dx + dy * dy < DRAG_START {
                    continue;
                }
                held.drags = true;
                held.origin
            };
            if !stepped && from != pixels {
                stepped = true;
                gather(Drag {
                    from: spot.share_at(from),
                    to: spot.share(),
                    pixels: (pixels.0 - from.0, pixels.1 - from.1),
                });
            }
            held.last = pixels;
        }
    }
}

/// The wheel's units of a notch of `key`: up zooms in, down zooms out; the
/// wheel tilted left or right is no zoom.
fn notch_units(key: Key) -> Option<i32> {
    if key == Key::WHEEL_UP {
        Some(NOTCH)
    } else if key == Key::WHEEL_DOWN {
        Some(-NOTCH)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, PoisonError};

    use super::{
        Drag, NOTCH, Pointer, Spot, boxed, cursor, hooked, live, lost, marker, notch_units, noted,
        take,
    };
    use crate::key::Key;
    use crate::mapper::Event;

    /// Held by each test, as they share the map's gathered state.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    /// The pointer at pixel `(x, y)` of a 1000 by 500 client area.
    fn at(x: i32, y: i32) -> Spot {
        Spot {
            pixel: (x, y),
            size: (1000, 500),
        }
    }

    /// Whether `got` is `wanted` to a thousandth.
    fn near(got: [f32; 2], wanted: [f32; 2]) -> bool {
        (got[0] - wanted[0]).abs() < 1e-3 && (got[1] - wanted[1]).abs() < 1e-3
    }

    /// The map's cursor goes to the pointer's place in the middle box of the
    /// interface canvas's shape: for a 16:9 canvas the whole screen at
    /// 16:9; on a 16:10 screen the box leaves 80 rows above and below at
    /// 2560 by 1600, so the middle stays and the edges move in; on a 21:9
    /// screen 440 columns at each side at 3440 by 1440. Past the box's
    /// edges the cursor stays on them, and a canvas of the screen's own
    /// shape, or one not known, changes nothing.
    #[test]
    fn the_cursor_follows_the_canvas_box() {
        let canvas = [3840.0, 2160.0];
        let spot = |x: i32, y: i32, size: (i32, i32)| {
            boxed(
                Spot {
                    pixel: (x, y),
                    size,
                }
                .share(),
                size,
                canvas,
            )
        };
        let sixteen_nine = (1920, 1080);
        assert!(near(spot(960, 540, sixteen_nine), [0.5, 0.5]));
        assert!(near(spot(480, 270, sixteen_nine), [0.25, 0.25]));
        assert!(near(spot(0, 0, sixteen_nine), [0.0, 0.0]));
        assert!(near(spot(1920, 1080, sixteen_nine), [1.0, 1.0]));
        let sixteen_ten = (2560, 1600);
        assert!(near(spot(1280, 800, sixteen_ten), [0.5, 0.5]));
        assert!(near(spot(640, 440, sixteen_ten), [0.25, 0.25]));
        assert!(near(spot(0, 80, sixteen_ten), [0.0, 0.0]));
        assert!(near(spot(2560, 1520, sixteen_ten), [1.0, 1.0]));
        assert!(near(spot(1280, 0, sixteen_ten), [0.5, 0.0]));
        assert!(near(spot(1280, 1600, sixteen_ten), [0.5, 1.0]));
        let twenty_one_nine = (3440, 1440);
        assert!(near(spot(1720, 720, twenty_one_nine), [0.5, 0.5]));
        assert!(near(spot(1080, 360, twenty_one_nine), [0.25, 0.25]));
        assert!(near(spot(440, 1440, twenty_one_nine), [0.0, 1.0]));
        assert!(near(spot(0, 720, twenty_one_nine), [0.0, 0.5]));
        assert!(near(spot(3440, 720, twenty_one_nine), [1.0, 0.5]));
        let share = Spot {
            pixel: (640, 400),
            size: sixteen_ten,
        }
        .share();
        assert!(near(share, [0.25, 0.25]));
        assert!(near(boxed(share, sixteen_ten, [3840.0, 2400.0]), share));
        assert!(near(boxed(share, sixteen_ten, [0.0, 2160.0]), share));
        assert!(near(boxed(share, (0, 0), canvas), share));
    }

    /// The pointer's moves on the map give the map's cursor its place in the
    /// canvas's box and keep the share of the whole area for the map's
    /// camera.
    #[test]
    fn the_pointer_gives_both_places() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let mut pointer = Pointer::default();
        let spot = |x: i32, y: i32| Spot {
            pixel: (x, y),
            size: (2560, 1600),
        };
        pointer.step(true, Some(spot(1280, 800)), &mut Vec::new());
        pointer.step(true, Some(spot(640, 400)), &mut Vec::new());
        assert!(near(cursor().unwrap(), [0.25, 0.25]));
        assert!(near(marker([3840.0, 2160.0]).unwrap(), [0.25, 2.0 / 9.0]));
    }

    /// On the map a left click that does not move presses the left button
    /// once it is let go; one that moves four pixels or more drags instead,
    /// its steps gathered for the map, and presses nothing; the pointer's
    /// moves put the map's cursor where it is.
    #[test]
    fn clicks_press_and_drags_pan() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let left = Key::mouse(1);
        let mut pointer = Pointer::default();
        let mut events = vec![Event::Down(left)];
        pointer.step(true, Some(at(100, 100)), &mut events);
        assert_eq!(events, [] as [Event; 0]);
        let mut events = vec![Event::Up(left)];
        pointer.step(true, Some(at(101, 101)), &mut events);
        assert_eq!(events, [Event::Down(left), Event::Up(left)]);
        let _ = take();
        let mut events = vec![Event::Down(left)];
        pointer.step(true, Some(at(200, 100)), &mut events);
        pointer.step(true, Some(at(210, 100)), &mut Vec::new());
        pointer.step(true, Some(at(230, 110)), &mut Vec::new());
        let (drag, _) = take();
        let drag: Drag = drag.unwrap();
        assert_eq!(drag.pixels, (30, 10));
        assert!((drag.from[0] - 0.2).abs() < 1e-3 && (drag.to[0] - 0.23).abs() < 1e-3);
        let mut events = vec![Event::Up(left)];
        pointer.step(true, Some(at(230, 110)), &mut events);
        assert_eq!(events, [] as [Event; 0]);
        let shown = cursor().unwrap();
        assert!((shown[0] - 0.23).abs() < 1e-3 && (shown[1] - 0.22).abs() < 1e-3);
    }

    /// Off the map every event stays; a button held as the map opens keeps
    /// its events, so its release lets it go as the game knew it, and the
    /// right button stays the map's own.
    #[test]
    fn off_the_map_and_held_buttons_stay() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let left = Key::mouse(1);
        let mut pointer = Pointer::default();
        let mut events = vec![Event::Down(left)];
        pointer.step(false, Some(at(10, 10)), &mut events);
        assert_eq!(events, [Event::Down(left)]);
        let mut events = vec![Event::Up(left)];
        pointer.step(true, Some(at(10, 10)), &mut events);
        assert_eq!(events, [Event::Up(left)]);
        let right = Key::mouse(2);
        let mut events = vec![Event::Down(right), Event::Up(right)];
        pointer.step(true, Some(at(10, 10)), &mut events);
        assert_eq!(events, [Event::Down(right), Event::Up(right)]);
    }

    /// Once Ravana's code is in the map the wheel's notches go to it, up
    /// zooming in; tilts and other keys stay.
    #[test]
    fn the_wheel_zooms_the_map() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        hooked();
        let mut pointer = Pointer::default();
        let mut events = vec![
            Event::Notch(Key::WHEEL_UP),
            Event::Notch(Key::WHEEL_UP),
            Event::Notch(Key::WHEEL_DOWN),
            Event::Notch(Key::WHEEL_LEFT),
        ];
        pointer.step(true, Some(at(500, 250)), &mut events);
        assert_eq!(events, [Event::Notch(Key::WHEEL_LEFT)]);
        let (_, wheel) = take();
        assert_eq!(wheel, NOTCH);
        assert_eq!(notch_units(Key::WHEEL_DOWN), Some(-NOTCH));
        assert_eq!(notch_units(Key::WHEEL_RIGHT), None);
    }

    /// The map takes input from its update's note until it lets its input
    /// go, and then its cursor stops following the pointer.
    #[test]
    fn the_map_letting_go_ends_its_input() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        hooked();
        noted();
        assert!(live(crate::gameinput::now()));
        let mut pointer = Pointer::default();
        pointer.step(true, Some(at(100, 100)), &mut Vec::new());
        pointer.step(true, Some(at(120, 100)), &mut Vec::new());
        assert!(cursor().is_some());
        lost();
        assert!(!live(crate::gameinput::now()));
        assert_eq!(cursor(), None);
    }
}
