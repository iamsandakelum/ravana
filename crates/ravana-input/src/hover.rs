//! The mouse on the game's menus, unless `RAVANA_MENU_HOVER=0`. While a
//! menu of the game takes input, the Windows pointer shows, kept to the
//! game's window, and the item under it takes the focus as it moves, as
//! the d-pad would move the focus there; a click then presses what the left
//! or right button does in menus. The input thread gathers the pointer's
//! place here, and Ravana's code in the loop where the game's screens take
//! their focus finds the item under it, through the game's own functions,
//! once each time the pointer moves: of every widget and list row that can
//! take the focus and lies under it, the smallest. While no screen takes
//! input, or on a build Ravana does not know, menus keep the pointer
//! hidden.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_sys::probe;
use ravana_title::hooks::{
    FocusLayout, MENU_CONTROLLER as CONTROLLER, MENU_FOCUS_HOLDER as FOCUS_HOLDER,
    MENU_FOCUS_INPUT as FOCUS_INPUT, MENU_HOLDER_WIDGET as HOLDER_WIDGET,
    MENU_INPUT_ON as INPUT_ON, MENU_MANAGER as MANAGER, MENU_SCREEN_FOCUS as SCREEN_FOCUS,
    MENU_SCREEN_KIND as SCREEN_KIND, MENU_WIDGET_CHILD_COUNT as WIDGET_CHILD_COUNT,
    MENU_WIDGET_CHILDREN as WIDGET_CHILDREN, MENU_WIDGET_FLAGS as WIDGET_FLAGS,
    MENU_WIDGET_PARENT as WIDGET_PARENT, MENU_WIDGET_SHOWN as WIDGET_SHOWN,
};

use crate::context::Micros;
use crate::map::{self, Spot};

/// How long after the screens' loop last saw a screen take input a menu
/// still counts as taking it.
const LIVE: Micros = 250_000;

/// A widget's flag that hides it.
const HIDDEN: u32 = 0x400;

/// The most screens the loop is read for.
const MOST_SCREENS: usize = 64;

/// The most child nodes a focus node is read for.
const MOST_NODES: u16 = 256;

/// The most children a widget is read for when its rows are looked for.
const MOST_CHILDREN: i32 = 512;

/// The most children a row is read for when its highlight is looked for.
const MOST_ROW_CHILDREN: i32 = 64;

/// How deep focus nodes are followed.
const NODE_DEPTH: usize = 6;

/// How deep widgets are followed for rows.
const ROW_DEPTH: usize = 5;

/// How many parents are followed up to a widget's root.
const MOST_PARENTS: usize = 16;

/// How far a point may lie outside a rectangle's edge and still be in it,
/// in the canvas's units.
const EDGE: f32 = 0.001;

/// How far a row may reach past its list's edge and still be whole, in the
/// canvas's units: a row partly scrolled out is left out, as focusing it
/// scrolls the list under a still pointer.
const SLACK: f32 = 2.0;

/// Whether Ravana's code is in the screens' loop.
static HOOKED: AtomicBool = AtomicBool::new(false);

/// When the screens' loop last saw a screen take input, in microseconds; 0
/// for never.
static LIVE_AT: AtomicU64 = AtomicU64::new(0);

/// The pointer's place as shares of the client area, packed.
static PLACED: AtomicU64 = AtomicU64::new(0);

/// The client area's size when the pointer was last placed, packed.
static AREA: AtomicU64 = AtomicU64::new(0);

/// How many times the pointer was placed.
static MOVED: AtomicU64 = AtomicU64::new(0);

/// How many of those places the screens' loop took.
static TAKEN: AtomicU64 = AtomicU64::new(0);

/// Whether the mouse may focus the menus' items: `RAVANA_MENU_HOVER`, on
/// unless 0.
#[must_use]
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_MENU_HOVER").is_none_or(|value| value != "0"))
}

/// Has input know Ravana's code is in the screens' loop.
pub fn hooked() {
    HOOKED.store(true, Ordering::Release);
}

/// Notes that a screen takes input: called by Ravana's code in the screens'
/// loop, on the game's thread.
pub fn noted() {
    LIVE_AT.store(crate::gameinput::now().max(1), Ordering::Release);
}

/// Whether a menu takes input at `now`: Ravana's code is in the screens'
/// loop, which saw a screen take input in the last quarter second.
pub(crate) fn live(now: Micros) -> bool {
    let at = LIVE_AT.load(Ordering::Acquire);
    HOOKED.load(Ordering::Acquire) && at != 0 && now.saturating_sub(at) <= LIVE
}

/// The pointer, as the screens' loop takes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pointer {
    /// Its place as shares of the client area.
    pub share: [f32; 2],
    /// The client area's width and height, in pixels.
    pub area: (i32, i32),
}

impl Pointer {
    /// The pointer's point on `rect`, a screen's root widget's rectangle on
    /// the canvas: its place in the largest box of the rectangle's shape the
    /// client area holds, in its middle, as the game lays its interface out
    /// on a screen of any shape.
    #[must_use]
    pub fn on(self, rect: [f32; 4]) -> [f32; 2] {
        let [left, top, width, height] = rect;
        let [across, down] = map::boxed(self.share, self.area, [width, height]);
        [across.mul_add(width, left), down.mul_add(height, top)]
    }
}

/// Puts the pointer at `spot`, for the screens' loop to take.
fn place(spot: Spot) {
    PLACED.store(map::packed(spot.share()), Ordering::Release);
    AREA.store(map::area_of(spot.size), Ordering::Release);
    MOVED.fetch_add(1, Ordering::AcqRel);
}

/// Drops a place not yet taken, as a menu opens or closes.
fn forget() {
    TAKEN.store(MOVED.load(Ordering::Acquire), Ordering::Release);
}

/// The pointer, when it moved since the screens' loop last took it, taken:
/// for Ravana's code in the loop.
#[must_use]
pub fn take() -> Option<Pointer> {
    let moved = MOVED.load(Ordering::Acquire);
    if TAKEN.swap(moved, Ordering::AcqRel) == moved {
        return None;
    }
    let area = AREA.load(Ordering::Acquire);
    Some(Pointer {
        share: map::unpacked(PLACED.load(Ordering::Acquire)),
        area: (
            i32::try_from(area >> 32).unwrap_or(0),
            i32::try_from(area & u64::from(u32::MAX)).unwrap_or(0),
        ),
    })
}

/// The pointer on the menus as the input thread follows it: whether a menu
/// took input at the last step, and where the pointer was then.
#[derive(Debug, Default)]
pub(crate) struct Follow {
    /// Whether a menu took input at the last step.
    on: bool,
    /// Where the pointer was at the last step on a menu, client pixels.
    last: Option<(i32, i32)>,
}

impl Follow {
    /// Whether a menu took input at the last step, so the pointer focuses
    /// its items.
    pub(crate) const fn on(&self) -> bool {
        self.on
    }

    /// One step: a menu taking input or not, `on`, the pointer at `point`
    /// when over the window. A move of the pointer on a menu places it for
    /// the screens' loop; the place it rests at as a menu opens does not.
    pub(crate) fn step(&mut self, on: bool, point: Option<Spot>) {
        if on != self.on {
            self.on = on;
            self.last = None;
            forget();
        }
        let Some(spot) = point.filter(|_| on) else {
            return;
        };
        if self.last.is_some_and(|last| last != spot.pixel) {
            place(spot);
        }
        self.last = Some(spot.pixel);
    }
}

/// What Ravana calls in the game's interface to find what lies under the
/// pointer and move the focus there.
pub trait Interface {
    /// The rectangle of `widget` on the canvas, its left, top, width and
    /// height; none when it has none.
    fn bounds(&self, widget: usize) -> Option<[f32; 4]>;
    /// Whether `node`, of a focus manager when `manager` and else of a
    /// focus controller, can take the focus.
    fn focusable(&self, node: usize, manager: bool) -> bool;
    /// Whether `widget` is a list of rows the game makes as it goes.
    fn list(&self, widget: usize) -> bool;
    /// The id of the row at `place` among the children of the list
    /// `widget`; none for none.
    fn row(&self, widget: usize, place: usize) -> Option<i32>;
    /// The address of the table of virtual functions of a selectable row's
    /// highlight.
    fn highlight(&self) -> usize;
    /// Puts the focus of `root`, a focus manager when `manager` and else a
    /// focus controller, on `widget`.
    fn target(&self, manager: bool, root: usize, widget: usize);
    /// Has the list node `list` of a focus manager when `manager`, else of
    /// a focus controller, take the row it was asked for.
    fn process(&self, manager: bool, list: usize);
}

/// What the pointer lies over and takes the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hover {
    /// A widget a focus object's node shows.
    Widget {
        /// Whether the focus object is a focus manager.
        manager: bool,
        /// The focus object.
        root: usize,
        /// The widget.
        widget: usize,
    },
    /// A row of a list.
    Row {
        /// Whether the focus object is a focus manager.
        manager: bool,
        /// The focus object.
        root: usize,
        /// The list's node.
        list: usize,
        /// The list's widget.
        widget: usize,
        /// The row's id.
        id: i32,
    },
}

/// The pointer at `at` when it can point into the game's heap: canonical,
/// past the first 64 KiB, on 4 bytes.
fn pointer_at(at: usize) -> Option<usize> {
    let value = probe::read_u64(at)?;
    let fits = value >= 0x1_0000 && value >> 47 == 0 && value.trailing_zeros() >= 2;
    fits.then(|| usize::try_from(value).ok()).flatten()
}

/// The word at `at`, as a signed number.
fn signed_at(at: usize) -> Option<i32> {
    probe::read_u32(at).map(u32::cast_signed)
}

/// Whether the focus object or node at `node` takes input.
fn input_on(node: usize) -> bool {
    pointer_at(node + FOCUS_INPUT)
        .and_then(|input| probe::read_u8(input + INPUT_ON))
        .is_some_and(|on| on != 0)
}

/// The widget of the focus object or node at `node`, through its holder.
fn widget_of(node: usize) -> Option<usize> {
    pointer_at(node + FOCUS_HOLDER).and_then(|holder| pointer_at(holder + HOLDER_WIDGET))
}

/// Whether `widget` shows: an object, not hidden, both its shown bytes 1.
fn shows(widget: usize) -> bool {
    pointer_at(widget).is_some()
        && probe::read_u32(widget + WIDGET_FLAGS).is_some_and(|flags| flags & HIDDEN == 0)
        && WIDGET_SHOWN
            .iter()
            .all(|&at| probe::read_u8(widget + at) == Some(1))
}

/// The topmost parent of `widget`, through at most sixteen parents.
fn root_of(mut widget: usize) -> usize {
    for _ in 0..MOST_PARENTS {
        match pointer_at(widget + WIDGET_PARENT) {
            Some(parent) if parent != widget => widget = parent,
            _ => break,
        }
    }
    widget
}

/// The children of `widget`, at most `most`; none past that.
fn children(widget: usize, most: i32) -> Option<(usize, usize)> {
    let count = signed_at(widget + WIDGET_CHILD_COUNT)?;
    let list = pointer_at(widget + WIDGET_CHILDREN)?;
    (1..=most)
        .contains(&count)
        .then(|| usize::try_from(count).ok().map(|count| (list, count)))
        .flatten()
}

/// The area of `rect` when `point` lies in it.
fn area_at(rect: [f32; 4], point: [f32; 2]) -> Option<f32> {
    let [left, top, width, height] = rect;
    let [x, y] = point;
    let inside = width > 0.0
        && height > 0.0
        && x >= left - EDGE
        && x <= left + width + EDGE
        && y >= top - EDGE
        && y <= top + height + EDGE;
    inside.then_some(width * height)
}

/// Whether `rect` lies whole inside `clip`, give or take [`SLACK`]; inside
/// no clip at all.
fn whole_in(rect: [f32; 4], clip: Option<[f32; 4]>) -> bool {
    let Some([left, top, width, height]) = clip else {
        return true;
    };
    let [x, y, w, h] = rect;
    x >= left - SLACK
        && y >= top - SLACK
        && x + w <= left + width + SLACK
        && y + h <= top + height + SLACK
}

/// Whether `row` keeps a selectable row's highlight among its children.
fn highlighted(ui: &impl Interface, row: usize) -> bool {
    let Some((list, count)) = children(row, MOST_ROW_CHILDREN) else {
        return false;
    };
    let table = u64::try_from(ui.highlight()).unwrap_or(0);
    (0..count).any(|place| {
        pointer_at(list + place * 8)
            .and_then(probe::read_u64)
            .is_some_and(|found| found == table)
    })
}

/// The id and area of the smallest row under `point` among the rows of the
/// lists in and under `widget`, `depth` deep, each whole inside `clip`.
fn row_under(
    ui: &impl Interface,
    widget: usize,
    point: [f32; 2],
    depth: usize,
    clip: Option<[f32; 4]>,
) -> Option<(i32, f32)> {
    if depth > ROW_DEPTH || !shows(widget) {
        return None;
    }
    let (list, count) = children(widget, MOST_CHILDREN)?;
    let rows: Vec<Option<usize>> = (0..count)
        .map(|place| pointer_at(list + place * 8).filter(|&child| shows(child)))
        .collect();
    let is_list = ui.list(widget);
    let filtered = is_list && rows.iter().flatten().any(|&row| highlighted(ui, row));
    let mut best: Option<(i32, f32)> = None;
    let mut keep = |id: i32, area: f32| {
        if best.is_none_or(|(_, smallest)| area < smallest) {
            best = Some((id, area));
        }
    };
    for (place, child) in rows.iter().enumerate() {
        let Some(child) = *child else {
            continue;
        };
        if let Some((id, area)) = row_under(ui, child, point, depth + 1, clip) {
            keep(id, area);
        }
        if !is_list || (filtered && !highlighted(ui, child)) {
            continue;
        }
        let Some(rect) = ui.bounds(child).filter(|&rect| whole_in(rect, clip)) else {
            continue;
        };
        if let Some(area) = area_at(rect, point)
            && let Some(id) = ui.row(widget, place)
        {
            keep(id, area);
        }
    }
    best
}

/// Keeps `hover` of `area` in `best` when it is smaller than what `best`
/// holds.
fn consider(best: &mut Option<(f32, Hover)>, area: f32, hover: Hover) {
    if area > 0.0 && best.is_none_or(|(smallest, _)| area < smallest) {
        *best = Some((area, hover));
    }
}

/// The layout of a focus manager's nodes when `manager`, else of a focus
/// controller's.
const fn layout(manager: bool) -> FocusLayout {
    if manager { MANAGER } else { CONTROLLER }
}

/// A focus walk: the focus object walked, and the point on its canvas.
#[derive(Debug, Clone, Copy)]
struct Walk {
    /// Whether the focus object is a focus manager.
    manager: bool,
    /// The focus object.
    root: usize,
    /// The pointer's point on its canvas.
    point: [f32; 2],
}

/// Looks under `node` of the walk's focus object, `depth` deep, for the
/// smallest widget or row under the pointer that can take the focus, into
/// `best`.
fn walk_node(
    ui: &impl Interface,
    walk: Walk,
    node: usize,
    depth: usize,
    best: &mut Option<(f32, Hover)>,
) {
    if depth > NODE_DEPTH || !input_on(node) {
        return;
    }
    let shape = layout(walk.manager);
    let count = probe::read_u16(node + shape.count).unwrap_or(0);
    let nodes = pointer_at(node + shape.children);
    let (Some(nodes), 1..=MOST_NODES) = (nodes, count) else {
        walk_list(ui, walk, node, best);
        return;
    };
    for place in 0..usize::from(count) {
        let Some(child) = pointer_at(nodes + place * 8).filter(|&child| input_on(child)) else {
            continue;
        };
        let Some(widget) = widget_of(child).filter(|&widget| shows(widget)) else {
            continue;
        };
        let below = probe::read_u16(child + shape.count).unwrap_or(0);
        if below > 0 {
            walk_node(ui, walk, child, depth + 1, best);
        }
        if !ui.focusable(child, walk.manager) {
            continue;
        }
        if probe::read_u32(child + shape.list).is_some_and(|list| list != 0) {
            if let Some((id, area)) = row_under(ui, widget, walk.point, 0, ui.bounds(widget)) {
                let row = Hover::Row {
                    manager: walk.manager,
                    root: walk.root,
                    list: child,
                    widget,
                    id,
                };
                consider(best, area, row);
            }
        } else if below == 0
            && let Some(area) = ui.bounds(widget).and_then(|rect| area_at(rect, walk.point))
        {
            let hover = Hover::Widget {
                manager: walk.manager,
                root: walk.root,
                widget,
            };
            consider(best, area, hover);
        }
    }
}

/// A node with no child nodes that is itself a list: its row under the
/// pointer, into `best`.
fn walk_list(ui: &impl Interface, walk: Walk, node: usize, best: &mut Option<(f32, Hover)>) {
    let shape = layout(walk.manager);
    if probe::read_u32(node + shape.list).is_none_or(|list| list == 0)
        || !ui.focusable(node, walk.manager)
    {
        return;
    }
    let Some(widget) = widget_of(node) else {
        return;
    };
    if let Some((id, area)) = row_under(ui, widget, walk.point, 0, ui.bounds(widget)) {
        let row = Hover::Row {
            manager: walk.manager,
            root: walk.root,
            list: node,
            widget,
            id,
        };
        consider(best, area, row);
    }
}

/// The focus object of the entry at `entry` of the loop's screens, with
/// whether it is a focus manager, while it takes input.
fn focus_object(entry: usize) -> Option<(usize, bool)> {
    let kind = probe::read_u8(entry + SCREEN_KIND)?;
    let object = pointer_at(entry + SCREEN_FOCUS)?;
    (kind <= 1 && input_on(object)).then_some((object, kind == 1))
}

/// The focus objects of the `count` screens the loop hands at `screens`
/// that take input, each with whether it is a focus manager.
fn focus_objects(screens: usize, count: usize) -> Vec<(usize, bool)> {
    if !(1..=MOST_SCREENS).contains(&count) {
        return Vec::new();
    }
    (0..count)
        .filter_map(|place| pointer_at(screens + place * 8))
        .filter_map(focus_object)
        .collect()
}

/// Whether one of the `count` screens the loop hands at `screens` takes
/// input: a menu shows.
#[must_use]
pub fn taking(screens: usize, count: usize) -> bool {
    !focus_objects(screens, count).is_empty()
}

/// What lies under `pointer` and can take the focus among the `count`
/// screens the loop hands at `screens`: of every screen taking input, the
/// smallest widget or row under the pointer's point on that screen's
/// canvas.
pub fn under(ui: &impl Interface, screens: usize, count: usize, pointer: Pointer) -> Option<Hover> {
    let mut best = None;
    for (root, manager) in focus_objects(screens, count) {
        let Some(widget) = widget_of(root).filter(|&widget| shows(widget)) else {
            continue;
        };
        let point = ui
            .bounds(root_of(widget))
            .map_or(pointer.share, |rect| pointer.on(rect));
        let walk = Walk {
            manager,
            root,
            point,
        };
        walk_node(ui, walk, root, 0, &mut best);
    }
    best.map(|(_, hover)| hover)
}

/// Moves the focus to `hover`: a widget becomes its focus object's target;
/// a row's list becomes the target, when the list is not the object
/// itself, and takes the row, unless the row has the focus already.
pub fn focus(ui: &impl Interface, hover: Hover) {
    match hover {
        Hover::Widget {
            manager,
            root,
            widget,
        } => ui.target(manager, root, widget),
        Hover::Row {
            manager,
            root,
            list,
            widget,
            id,
        } => {
            if list != root {
                ui.target(manager, root, widget);
            }
            let shape = layout(manager);
            if signed_at(list + shape.current) == Some(id) {
                return;
            }
            let mut asked = [0_u8; 8];
            asked[..4].copy_from_slice(&id.to_le_bytes());
            asked[4..].copy_from_slice(&u32::MAX.to_le_bytes());
            if ravana_sys::safe::write(list + shape.wanted, &asked) {
                ui.process(manager, list);
            }
        }
    }
}

#[cfg(test)]
mod tests;
