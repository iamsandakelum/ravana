//! The game's menus: the loop in which its screens take their focus each
//! frame, the functions of its interface Ravana calls to find the item
//! under the pointer and focus it, and the fields of its widgets and focus
//! objects read on the way.

use super::Function;

/// One of the interface's functions Ravana calls, with its first bytes,
/// checked before any call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuCall {
    /// Its offset from the image's base.
    pub offset: usize,
    /// Its first bytes.
    pub start: &'static [u8],
}

/// The interface's functions Ravana calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuCalls {
    /// `bounds(widget, out)`: the widget's rectangle on the interface's
    /// canvas, four floats on 16 bytes: left, top, width and height.
    pub bounds: MenuCall,
    /// `focusable(node) -> bool`: whether a focus controller's node can
    /// take the focus.
    pub controller_focusable: MenuCall,
    /// The same for a focus manager's node.
    pub manager_focusable: MenuCall,
    /// `list_of(widget) -> pointer`: the widget's list of rows made as the
    /// game goes, none for a widget that is no such list.
    pub list_of: MenuCall,
    /// `row_id(widget, place) -> i32`: the id of the row at a place among a
    /// list widget's children, -1 for none.
    pub row_id: MenuCall,
    /// `process(node, how, now)`: a focus controller's list node takes the
    /// row it was asked for.
    pub controller_process: MenuCall,
    /// `target(root, target, how)`: a focus controller puts its focus on
    /// the widget a target names.
    pub controller_target: MenuCall,
    /// The same as `controller_process` for a focus manager's list node.
    pub manager_process: MenuCall,
    /// The same as `controller_target` for a focus manager.
    pub manager_target: MenuCall,
}

/// The menus of one build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuSites {
    /// `screens(count, screens)`: each frame, the screens that take input
    /// take their focus, one after another.
    pub screens: Function,
    /// The interface's functions Ravana calls.
    pub calls: MenuCalls,
    /// The table of virtual functions of the highlight a list's selectable
    /// row keeps among its children, and a heading or a line does not.
    pub highlight_table: usize,
}

/// How one of the two kinds of focus object keeps its nodes: a focus
/// controller's or a focus manager's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusLayout {
    /// Where a node keeps a pointer to its child nodes.
    pub children: usize,
    /// Where it keeps how many, a halfword.
    pub count: usize,
    /// Where it keeps a word, not 0 while the node is a list.
    pub list: usize,
    /// Where a list node keeps the id of its row in focus, a word.
    pub current: usize,
    /// Where a list node takes the id of the row asked for, a word, and
    /// past it the id of the row's part, all ones for none.
    pub wanted: usize,
    /// How the kind asks its focus to move to a target or a row.
    pub how: u32,
}

/// A focus controller's nodes.
pub const CONTROLLER: FocusLayout = FocusLayout {
    children: 0x60,
    count: 0x68,
    list: 0x1A8,
    current: 0x19C,
    wanted: 0x180,
    how: 3,
};

/// A focus manager's nodes.
pub const MANAGER: FocusLayout = FocusLayout {
    children: 0x58,
    count: 0x60,
    list: 0x198,
    current: 0x190,
    wanted: 0x178,
    how: 2,
};

/// Where an entry of the loop's screens keeps its focus object, a pointer;
/// the byte at [`SCREEN_KIND`] says which kind it is.
pub const SCREEN_FOCUS: usize = 0x00;

/// Where an entry of the loop's screens keeps the kind of its focus
/// object, a byte: 0 a focus controller, 1 a focus manager.
pub const SCREEN_KIND: usize = 0x08;

/// Where a focus object or node keeps a pointer to its input, whose byte
/// at [`INPUT_ON`] is not 0 while it takes input.
pub const FOCUS_INPUT: usize = 0x48;

/// See [`FOCUS_INPUT`].
pub const INPUT_ON: usize = 0x20;

/// Where a focus object or node keeps its widget holder, a pointer.
pub const FOCUS_HOLDER: usize = 0x30;

/// Where a widget holder keeps its widget, a pointer.
pub const HOLDER_WIDGET: usize = 0x10;

/// A widget's flags, a word: hidden while 0x400 is set.
pub const WIDGET_FLAGS: usize = 0x148;

/// Two bytes of a widget that are 1 while it shows.
pub const WIDGET_SHOWN: [usize; 2] = [0x153, 0x155];

/// Where a widget keeps its parent, a pointer.
pub const WIDGET_PARENT: usize = 0x70;

/// Where a widget keeps how many children it has, a word.
pub const WIDGET_CHILD_COUNT: usize = 0x16C;

/// Where a widget keeps a pointer to its children, a pointer each.
pub const WIDGET_CHILDREN: usize = 0x170;

/// Build 1.0.2.1's: the screens' loop with its three pushes and frame, and
/// the interface's functions with their first bytes.
pub(super) const MENUS_1_0_2_1: MenuSites = MenuSites {
    screens: Function {
        offset: 0x22B_F310,
        start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20],
        moved: &[],
    },
    calls: MenuCalls {
        bounds: MenuCall {
            offset: 0x108_ABF0,
            start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x48],
        },
        controller_focusable: MenuCall {
            offset: 0x232_F250,
            start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8D],
        },
        manager_focusable: MenuCall {
            offset: 0x2A2_95F0,
            start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8D],
        },
        list_of: MenuCall {
            offset: 0x8E_84E0,
            start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8D],
        },
        row_id: MenuCall {
            offset: 0x2A2_BC50,
            start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x89, 0xD6],
        },
        controller_process: MenuCall {
            offset: 0x232_E580,
            start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57],
        },
        controller_target: MenuCall {
            offset: 0x232_F300,
            start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
        },
        manager_process: MenuCall {
            offset: 0x2A2_8670,
            start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53],
        },
        manager_target: MenuCall {
            offset: 0x2A2_8820,
            start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57],
        },
    },
    highlight_table: 0x61A_0F90,
};

impl MenuSites {
    /// Every one of the interface's functions Ravana calls.
    const fn every_call(&self) -> [MenuCall; 9] {
        let calls = self.calls;
        [
            calls.bounds,
            calls.controller_focusable,
            calls.manager_focusable,
            calls.list_of,
            calls.row_id,
            calls.controller_process,
            calls.controller_target,
            calls.manager_process,
            calls.manager_target,
        ]
    }

    /// Checks the screens' loop's start and every function Ravana calls in
    /// the image at `base` with `holds`, which says whether the bytes at an
    /// address are the ones given: the first that differs, as its offset
    /// from the base, or `None` when all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        [(self.screens.offset, self.screens.start)]
            .into_iter()
            .chain(
                self.every_call()
                    .into_iter()
                    .map(|call| (call.offset, call.start)),
            )
            .find(|&(offset, bytes)| !holds(base + offset, bytes))
            .map(|(offset, _)| offset)
    }
}

#[cfg(test)]
mod tests {
    use super::{CONTROLLER, MANAGER, MENUS_1_0_2_1};

    /// The end of build 1.0.2.1's code and the start of its data, as
    /// offsets from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// See [`CODE_END`].
    const DATA_START: usize = 0x67E_2000;

    /// The loop and every function lie in the code, each its own, with
    /// starts a jump fits in or a call can be checked by, nothing moved in
    /// the loop's; the highlight's table lies in the read-only data; the two
    /// kinds of focus object keep their fields apart.
    #[test]
    fn the_menus_lie_where_they_belong() {
        let menus = MENUS_1_0_2_1;
        assert!(menus.screens.offset < CODE_END);
        assert!((5..=19).contains(&menus.screens.start.len()));
        assert_eq!(menus.screens.moved, &[] as &[usize]);
        let mut offsets = vec![menus.screens.offset];
        for call in menus.every_call() {
            assert!(call.offset < CODE_END && call.start.len() >= 5);
            offsets.push(call.offset);
        }
        offsets.sort_unstable();
        offsets.dedup();
        assert_eq!(offsets.len(), 10);
        assert!((CODE_END..DATA_START).contains(&menus.highlight_table));
        for layout in [CONTROLLER, MANAGER] {
            assert!(layout.children + 8 <= layout.count);
            assert!(layout.wanted + 8 <= layout.current && layout.current < layout.list);
        }
        assert_ne!(CONTROLLER.how, MANAGER.how);
    }

    /// The check names the first part that differs: the loop's start, then
    /// each function, none when all hold.
    #[test]
    fn the_check_names_what_differs() {
        let menus = MENUS_1_0_2_1;
        let base = 0x1_4000_0000;
        assert_eq!(menus.verify(base, |_, _| true), None);
        assert_eq!(menus.verify(base, |_, _| false), Some(menus.screens.offset));
        let target = menus.calls.manager_target.offset;
        assert_eq!(
            menus.verify(base, |at, _| at != base + target),
            Some(target)
        );
    }
}
