//! Tests of the mouse on the game's menus: a made-up interface in memory,
//! its screens, focus objects, widgets and rows read as the game's own
//! would be, and the interface's functions answered from tables.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use ravana_title::hooks::{
    MENU_CONTROLLER, MENU_FOCUS_HOLDER, MENU_FOCUS_INPUT, MENU_HOLDER_WIDGET, MENU_INPUT_ON,
    MENU_MANAGER, MENU_SCREEN_KIND, MENU_WIDGET_CHILD_COUNT, MENU_WIDGET_CHILDREN,
    MENU_WIDGET_FLAGS, MENU_WIDGET_SHOWN,
};

use super::{Follow, Hover, Interface, Pointer, focus, hooked, live, noted, take, taking, under};
use crate::map::Spot;

/// Held by each test that moves the pointer, as they share it.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// What the made-up interface was asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// A focus object's target set.
    Target(bool, usize, usize),
    /// A list node told to take its row.
    Process(bool, usize),
}

/// The made-up interface's functions, answered from tables.
#[derive(Debug, Default)]
struct Made {
    /// Each widget's rectangle.
    bounds: HashMap<usize, [f32; 4]>,
    /// The nodes that can take the focus.
    focusable: Vec<usize>,
    /// The widgets that are lists of rows.
    lists: Vec<usize>,
    /// The ids of rows, by list widget and place.
    rows: HashMap<(usize, usize), i32>,
    /// The highlight's table.
    highlight: usize,
    /// What it was asked to do, in order.
    asked: RefCell<Vec<Asked>>,
}

impl Interface for Made {
    /// The widget's rectangle from the table.
    fn bounds(&self, widget: usize) -> Option<[f32; 4]> {
        self.bounds.get(&widget).copied()
    }

    /// Whether the table lists the node.
    fn focusable(&self, node: usize, _manager: bool) -> bool {
        self.focusable.contains(&node)
    }

    /// Whether the table lists the widget as a list.
    fn list(&self, widget: usize) -> bool {
        self.lists.contains(&widget)
    }

    /// The row's id from the table.
    fn row(&self, widget: usize, place: usize) -> Option<i32> {
        self.rows.get(&(widget, place)).copied()
    }

    /// The highlight's table.
    fn highlight(&self) -> usize {
        self.highlight
    }

    /// Kept.
    fn target(&self, manager: bool, root: usize, widget: usize) {
        self.asked
            .borrow_mut()
            .push(Asked::Target(manager, root, widget));
    }

    /// Kept.
    fn process(&self, manager: bool, list: usize) {
        self.asked.borrow_mut().push(Asked::Process(manager, list));
    }
}

/// Made-up memory and where it lies.
struct Memory {
    /// The words.
    words: Vec<u64>,
    /// Where the first lies.
    base: usize,
}

impl Memory {
    /// `size` bytes of zeros.
    fn new(size: usize) -> Self {
        let mut words = vec![0_u64; size / 8];
        let base = words.as_mut_ptr().expose_provenance();
        Self { words, base }
    }

    /// The address of byte `at`.
    const fn at(&self, at: usize) -> usize {
        self.base + at
    }

    /// Writes `bytes` at byte `at`.
    fn put(&mut self, at: usize, bytes: &[u8]) {
        for (offset, byte) in bytes.iter().enumerate() {
            let word = &mut self.words[(at + offset) / 8];
            let mut le = word.to_le_bytes();
            le[(at + offset) % 8] = *byte;
            *word = u64::from_le_bytes(le);
        }
    }

    /// Writes the address of byte `to` at byte `at`.
    fn point(&mut self, at: usize, to: usize) {
        let address = u64::try_from(self.at(to)).unwrap().to_le_bytes();
        self.put(at, &address);
    }

    /// The word at byte `at`.
    fn word(&self, at: usize) -> u32 {
        let bytes: Vec<u8> = (0..4)
            .map(|offset| self.words[(at + offset) / 8].to_le_bytes()[(at + offset) % 8])
            .collect();
        u32::from_le_bytes(bytes.try_into().unwrap())
    }

    /// Makes the widget at `widget` show, with `children` as its children,
    /// their list at `list`.
    fn widget(&mut self, widget: usize, children: &[usize], list: usize) {
        self.point(widget, 0x10);
        self.put(widget + MENU_WIDGET_FLAGS, &0_u32.to_le_bytes());
        for at in MENU_WIDGET_SHOWN {
            self.put(widget + at, &[1]);
        }
        if children.is_empty() {
            return;
        }
        let count = i32::try_from(children.len()).unwrap();
        self.put(widget + MENU_WIDGET_CHILD_COUNT, &count.to_le_bytes());
        self.point(widget + MENU_WIDGET_CHILDREN, list);
        for (place, child) in children.iter().enumerate() {
            self.point(list + place * 8, *child);
        }
    }

    /// Makes the focus node at `node` take input through its input at
    /// `input`, and show the widget at `widget` through its holder at
    /// `holder`.
    fn node(&mut self, node: usize, (input, holder, widget): (usize, usize, usize)) {
        self.point(node + MENU_FOCUS_INPUT, input);
        self.put(input + MENU_INPUT_ON, &[1]);
        self.point(node + MENU_FOCUS_HOLDER, holder);
        self.point(holder + MENU_HOLDER_WIDGET, widget);
    }
}

/// Where the made-up interface keeps its parts.
mod at {
    /// The loop's array of screens.
    pub(super) const SCREENS: usize = 0x100;
    /// The one screen's entry.
    pub(super) const ENTRY: usize = 0x140;
    /// The focus object, a controller.
    pub(super) const OBJECT: usize = 0x200;
    /// Its child nodes' array.
    pub(super) const NODES: usize = 0x500;
    /// The button's node.
    pub(super) const BUTTON: usize = 0x600;
    /// The list's node.
    pub(super) const LIST: usize = 0x900;
    /// The root widget.
    pub(super) const ROOT: usize = 0xC00;
    /// The button's widget.
    pub(super) const BUTTON_WIDGET: usize = 0xE00;
    /// The list's widget.
    pub(super) const LIST_WIDGET: usize = 0x1000;
    /// The list's rows' array.
    pub(super) const ROWS: usize = 0x1200;
    /// The rows, 0x200 apart.
    pub(super) const ROW: usize = 0x1400;
    /// The highlights' array of a row, 0x40 apart.
    pub(super) const ROW_CHILDREN: usize = 0x1C00;
    /// A highlight.
    pub(super) const HIGHLIGHT: usize = 0x2000;
    /// The highlight's table.
    pub(super) const TABLE: usize = 0x2200;
    /// Inputs and holders, 0x40 apart.
    pub(super) const PARTS: usize = 0x3000;
}

/// A menu in made-up memory: one screen whose focus controller has a
/// button and a list of three rows, the second a heading with no
/// highlight, the third partly scrolled out of the list.
fn menu() -> (Memory, Made) {
    let mut memory = Memory::new(0x4000);
    memory.point(at::SCREENS, at::ENTRY);
    memory.point(at::ENTRY, at::OBJECT);
    memory.put(at::ENTRY + MENU_SCREEN_KIND, &[0]);
    memory.node(at::OBJECT, (at::PARTS, at::PARTS + 0x40, at::ROOT));
    memory.widget(at::ROOT, &[], 0);
    memory.point(at::OBJECT + MENU_CONTROLLER.children, at::NODES);
    memory.put(at::OBJECT + MENU_CONTROLLER.count, &2_u16.to_le_bytes());
    memory.point(at::NODES, at::BUTTON);
    memory.point(at::NODES + 8, at::LIST);
    memory.node(
        at::BUTTON,
        (at::PARTS + 0x80, at::PARTS + 0xC0, at::BUTTON_WIDGET),
    );
    memory.widget(at::BUTTON_WIDGET, &[], 0);
    memory.node(
        at::LIST,
        (at::PARTS + 0x100, at::PARTS + 0x140, at::LIST_WIDGET),
    );
    memory.put(at::LIST + MENU_CONTROLLER.list, &1_u32.to_le_bytes());
    let rows = [at::ROW, at::ROW + 0x200, at::ROW + 0x400];
    memory.widget(at::LIST_WIDGET, &rows, at::ROWS);
    memory.point(at::HIGHLIGHT, at::TABLE);
    for (place, row) in rows.iter().enumerate() {
        if place == 1 {
            memory.widget(*row, &[], 0);
        } else {
            memory.widget(*row, &[at::HIGHLIGHT], at::ROW_CHILDREN + place * 0x40);
        }
    }
    let address = |at: usize| memory.at(at);
    let made = Made {
        bounds: HashMap::from([
            (address(at::ROOT), [0.0, 0.0, 1920.0, 1080.0]),
            (address(at::BUTTON_WIDGET), [100.0, 100.0, 200.0, 50.0]),
            (address(at::LIST_WIDGET), [100.0, 300.0, 400.0, 300.0]),
            (address(rows[0]), [100.0, 300.0, 400.0, 100.0]),
            (address(rows[1]), [100.0, 400.0, 400.0, 100.0]),
            (address(rows[2]), [100.0, 500.0, 400.0, 150.0]),
        ]),
        focusable: vec![address(at::BUTTON), address(at::LIST)],
        lists: vec![address(at::LIST_WIDGET)],
        rows: HashMap::from([
            ((address(at::LIST_WIDGET), 0), 10),
            ((address(at::LIST_WIDGET), 1), 11),
            ((address(at::LIST_WIDGET), 2), 12),
        ]),
        highlight: address(at::TABLE),
        asked: RefCell::new(Vec::new()),
    };
    (memory, made)
}

/// The pointer at pixel `(x, y)` of a 1920 by 1080 client area.
fn pointer(x: f32, y: f32) -> Pointer {
    Pointer {
        share: [x / 1920.0, y / 1080.0],
        area: (1920, 1080),
    }
}

/// A button under the pointer takes the focus as its controller's target;
/// nothing under it, nothing does.
#[test]
fn the_button_under_the_pointer_takes_the_focus() {
    assert!(ravana_sys::probe::install());
    let (memory, made) = menu();
    let screens = memory.at(at::SCREENS);
    assert!(taking(screens, 1));
    let hover = under(&made, screens, 1, pointer(150.0, 120.0)).unwrap();
    let wanted = Hover::Widget {
        manager: false,
        root: memory.at(at::OBJECT),
        widget: memory.at(at::BUTTON_WIDGET),
    };
    assert_eq!(hover, wanted);
    focus(&made, hover);
    assert_eq!(
        *made.asked.borrow(),
        [Asked::Target(
            false,
            memory.at(at::OBJECT),
            memory.at(at::BUTTON_WIDGET)
        )]
    );
    assert_eq!(under(&made, screens, 1, pointer(1500.0, 900.0)), None);
}

/// A row under the pointer takes the focus: its list becomes the target,
/// is asked for the row's id and takes it; a row with the focus already is
/// not asked again.
#[test]
fn the_row_under_the_pointer_takes_the_focus() {
    assert!(ravana_sys::probe::install());
    let (mut memory, made) = menu();
    let screens = memory.at(at::SCREENS);
    let hover = under(&made, screens, 1, pointer(300.0, 350.0)).unwrap();
    let (root, list, widget) = (
        memory.at(at::OBJECT),
        memory.at(at::LIST),
        memory.at(at::LIST_WIDGET),
    );
    assert_eq!(
        hover,
        Hover::Row {
            manager: false,
            root,
            list,
            widget,
            id: 10,
        }
    );
    focus(&made, hover);
    assert_eq!(
        *made.asked.borrow(),
        [
            Asked::Target(false, root, widget),
            Asked::Process(false, list)
        ]
    );
    assert_eq!(memory.word(at::LIST + MENU_CONTROLLER.wanted), 10);
    assert_eq!(memory.word(at::LIST + MENU_CONTROLLER.wanted + 4), u32::MAX);
    made.asked.borrow_mut().clear();
    memory.put(at::LIST + MENU_CONTROLLER.current, &10_u32.to_le_bytes());
    focus(&made, hover);
    assert_eq!(*made.asked.borrow(), [Asked::Target(false, root, widget)]);
}

/// A list whose rows have highlights leaves out a row without one, a
/// heading, and a row partly scrolled out of the list; a hidden widget, a
/// node not taking input and a screen of another kind are passed over.
#[test]
fn headings_scrolled_rows_and_hidden_items_are_passed_over() {
    assert!(ravana_sys::probe::install());
    let (mut memory, made) = menu();
    let screens = memory.at(at::SCREENS);
    assert_eq!(under(&made, screens, 1, pointer(300.0, 450.0)), None);
    assert_eq!(under(&made, screens, 1, pointer(300.0, 550.0)), None);
    memory.put(
        at::BUTTON_WIDGET + MENU_WIDGET_FLAGS,
        &0x400_u32.to_le_bytes(),
    );
    assert_eq!(under(&made, screens, 1, pointer(150.0, 120.0)), None);
    memory.put(at::BUTTON_WIDGET + MENU_WIDGET_FLAGS, &0_u32.to_le_bytes());
    assert!(under(&made, screens, 1, pointer(150.0, 120.0)).is_some());
    memory.put(at::PARTS + 0x80 + MENU_INPUT_ON, &[0]);
    assert_eq!(under(&made, screens, 1, pointer(150.0, 120.0)), None);
    memory.put(at::PARTS + 0x80 + MENU_INPUT_ON, &[1]);
    memory.put(at::ENTRY + MENU_SCREEN_KIND, &[2]);
    assert!(!taking(screens, 1));
    assert_eq!(under(&made, screens, 1, pointer(150.0, 120.0)), None);
}

/// A focus manager's nodes are read at its own places, and its target
/// named as a manager's.
#[test]
fn a_focus_managers_nodes_are_its_own() {
    assert!(ravana_sys::probe::install());
    let (mut memory, made) = menu();
    let screens = memory.at(at::SCREENS);
    memory.put(at::ENTRY + MENU_SCREEN_KIND, &[1]);
    assert_eq!(under(&made, screens, 1, pointer(150.0, 120.0)), None);
    memory.point(at::OBJECT + MENU_MANAGER.children, at::NODES);
    memory.put(at::OBJECT + MENU_MANAGER.count, &2_u16.to_le_bytes());
    assert_eq!(
        under(&made, screens, 1, pointer(150.0, 120.0)),
        Some(Hover::Widget {
            manager: true,
            root: memory.at(at::OBJECT),
            widget: memory.at(at::BUTTON_WIDGET),
        })
    );
}

/// The pointer's point on a 16:9 canvas laid out in the middle of a 16:10
/// client area: the bands above and below are the canvas's edges, and the
/// middle stays.
#[test]
fn the_pointer_lands_on_the_canvas_box() {
    let canvas = [0.0, 0.0, 1920.0, 1080.0];
    let at = |x: f32, y: f32| {
        Pointer {
            share: [x / 2560.0, y / 1600.0],
            area: (2560, 1600),
        }
        .on(canvas)
    };
    let near = |got: [f32; 2], wanted: [f32; 2]| {
        (got[0] - wanted[0]).abs() < 0.01 && (got[1] - wanted[1]).abs() < 0.01
    };
    assert!(near(at(1280.0, 800.0), [960.0, 540.0]));
    assert!(near(at(0.0, 80.0), [0.0, 0.0]));
    assert!(near(at(2560.0, 1520.0), [1920.0, 1080.0]));
    assert!(near(at(1280.0, 0.0), [960.0, 0.0]));
    let whole = Pointer {
        share: [0.25, 0.5],
        area: (1920, 1080),
    };
    assert!(near(whole.on([10.0, 20.0, 1920.0, 1080.0]), [490.0, 560.0]));
}

/// The pointer resting as a menu opens is not placed; each move after is,
/// once, and taken once; leaving the menu drops a place not taken; a menu
/// takes input only once the loop is hooked and saw a screen take it.
#[test]
fn moves_on_a_menu_are_placed_once() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let spot = |x: i32, y: i32| Spot {
        pixel: (x, y),
        size: (1000, 500),
    };
    let _ = take();
    let mut follow = Follow::default();
    follow.step(true, Some(spot(100, 100)));
    assert!(follow.on());
    assert_eq!(take(), None, "resting as the menu opens");
    follow.step(true, Some(spot(100, 100)));
    assert_eq!(take(), None, "still");
    follow.step(true, Some(spot(250, 125)));
    let taken = take().unwrap();
    assert!((taken.share[0] - 0.25).abs() < 1e-6 && (taken.share[1] - 0.25).abs() < 1e-6);
    assert_eq!(taken.area, (1000, 500));
    assert_eq!(take(), None, "taken once");
    follow.step(true, Some(spot(300, 125)));
    follow.step(false, Some(spot(400, 125)));
    assert!(!follow.on());
    assert_eq!(take(), None, "dropped as the menu closed");
    follow.step(false, Some(spot(500, 125)));
    assert_eq!(take(), None, "off a menu");
    hooked();
    noted();
    assert!(live(crate::gameinput::now()));
}
