//! The game's world map: its input handler's update, which fetches the
//! map's camera each frame, the call in it that does, the call that
//! centres the map's cursor, and the map's own functions Ravana calls to
//! put the cursor where the mouse is, pan the map under a drag and zoom it
//! around the cursor, with the fields it reads and writes on the way.

use super::Function;

/// One of the map's functions Ravana calls, with its first bytes, checked
/// before any call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapCall {
    /// Its offset from the image's base.
    pub offset: usize,
    /// Its first bytes.
    pub start: &'static [u8],
}

/// The map's functions Ravana calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapCalls {
    /// `add_target_delta(camera, delta)`: moves the point the camera looks
    /// at by a world delta, four floats.
    pub add_target_delta: MapCall,
    /// `zoom_step(camera, factor, pivot)`: zooms by `factor` around a point
    /// of the screen, four floats, its first two from 0 to 1.
    pub zoom_step: MapCall,
    /// `screen_to_world(viewport, point, depth, out)`: the world point under
    /// a point of the screen, four floats each, at a depth.
    pub screen_to_world: MapCall,
    /// `set_interior(camera, on, now)`: in or out of an interior's view.
    pub set_interior: MapCall,
    /// `after_drag(camera)`: what the map does once dragged.
    pub after_drag: MapCall,
    /// `set_cursor(handler, point)`: puts the map's cursor at a point of
    /// the screen, two floats from 0 to 1.
    pub set_cursor: MapCall,
    /// `start_cursor(handler)`: brings the map's cursor up.
    pub start_cursor: MapCall,
    /// `show_cursor(handler, on)`: shows or hides the map's cursor.
    pub show_cursor: MapCall,
    /// `mark_panned(handler, on)`: tells the map it was panned.
    pub mark_panned: MapCall,
    /// `reset_idle(manager)`: restarts the map's idle timer.
    pub reset_idle: MapCall,
    /// `canvas_size(camera, out)`: the size of the interface canvas the
    /// map's widgets are laid out on, two floats, which the map multiplies
    /// its cursor's shares by.
    pub canvas_size: MapCall,
}

/// The world map of one build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapSites {
    /// `update(handler)`: the map input handler's update, each frame
    /// while the map takes input.
    pub update: Function,
    /// The update's call that fetches the map's camera from the handler's
    /// widget holder, with its five bytes.
    pub camera_call: (usize, [u8; 5]),
    /// The call that centres the map's cursor, `set_cursor`, with its five
    /// bytes.
    pub centre_call: (usize, [u8; 5]),
    /// The map input handler's table of virtual functions.
    pub handler_table: usize,
    /// The global pointer to the map's manager.
    pub manager: usize,
    /// The map's functions Ravana calls.
    pub calls: MapCalls,
}

/// Where a map input handler keeps its widget holder, a pointer.
pub const HANDLER_HOLDER: usize = 0x30;

/// Whether a map input handler is active, a byte.
pub const HANDLER_ACTIVE: usize = 0x3C;

/// A map input handler's live input binding, a pointer.
pub const HANDLER_BINDING: usize = 0x48;

/// Whether a map input handler's cursor is up, a byte.
pub const HANDLER_CURSOR: usize = 0x159;

/// Where a widget holder keeps its widget, a pointer.
pub const HOLDER_WIDGET: usize = 0x10;

/// A widget's flags, a word: hidden while 0x400 is set.
pub const WIDGET_FLAGS: usize = 0x148;

/// Two bytes of a widget that are 1 while it shows.
pub const WIDGET_SHOWN: [usize; 2] = [0x153, 0x155];

/// A map camera's viewport, a pointer.
pub const CAMERA_VIEWPORT: usize = 0x1C0;

/// A map camera's heading, degrees, a float.
pub const CAMERA_HEADING: usize = 0x238;

/// The depth of a map camera's ground plane, a float.
pub const CAMERA_DEPTH: usize = 0x308;

/// A map camera's zoom, a float.
pub const CAMERA_ZOOM: usize = 0x314;

/// A pan a map camera eases toward, two words: set while it eases.
pub const CAMERA_EASE: [usize; 2] = [0x350, 0x478];

/// Whether a map camera shows an interior, a byte.
pub const CAMERA_INTERIOR: usize = 0x3CC;

/// Whether a map camera is still opening, a word.
pub const CAMERA_OPENING: usize = 0x450;

/// How a map camera's cursor treats the blips under it, a byte: 2 keeps
/// it from locking onto one or pulling the map toward it.
pub const CAMERA_CURSOR_MODE: usize = 0x48B;

/// Whether the map's manager holds the map in an interior, a byte.
pub const MANAGER_LOCKED: usize = 0x486;

/// Build 1.0.2.1's: the update's eight pushes, its camera fetch and the
/// cursor centring, both calls checked with it, and the map's functions
/// with their first bytes.
pub(super) const MAP_1_0_2_1: MapSites = MapSites {
    update: Function {
        offset: 0x232_2EA0,
        start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
        moved: &[],
    },
    camera_call: (0x232_2EC3, [0xE8, 0x58, 0x11, 0x00, 0x00]),
    centre_call: (0x232_3392, [0xE8, 0x39, 0x13, 0x00, 0x00]),
    handler_table: 0x61B_AE50,
    manager: 0x74F_C260,
    calls: MapCalls {
        add_target_delta: MapCall {
            offset: 0x22D_AAC0,
            start: &[0x56, 0x48, 0x83, 0xEC, 0x60],
        },
        zoom_step: MapCall {
            offset: 0x22D_AF20,
            start: &[
                0x48, 0x83, 0xEC, 0x28, 0x48, 0x83, 0xB9, 0xC0, 0x01, 0x00, 0x00, 0x00,
            ],
        },
        screen_to_world: MapCall {
            offset: 0x22D_A8C0,
            start: &[0x56, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCE],
        },
        set_interior: MapCall {
            offset: 0x22D_A980,
            start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48],
        },
        after_drag: MapCall {
            offset: 0x22C_9BE0,
            start: &[0x56, 0x48, 0x83, 0xEC, 0x40, 0xC4, 0xE2, 0x79],
        },
        set_cursor: MapCall {
            offset: 0x232_46D0,
            start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x50, 0xC5],
        },
        start_cursor: MapCall {
            offset: 0x232_4060,
            start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x48, 0x48, 0x89],
        },
        show_cursor: MapCall {
            offset: 0x232_40C0,
            start: &[0x48, 0x81, 0xC1, 0x59, 0x01, 0x00, 0x00, 0x45],
        },
        mark_panned: MapCall {
            offset: 0x232_4120,
            start: &[0x38, 0x91, 0x5B, 0x01, 0x00, 0x00, 0x75, 0x01],
        },
        reset_idle: MapCall {
            offset: 0x22D_DFC0,
            start: &[0xC7, 0x81, 0xB8, 0x04, 0x00, 0x00, 0x00, 0x00],
        },
        canvas_size: MapCall {
            offset: 0x22D_A840,
            start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x31, 0xC0],
        },
    },
};

impl MapSites {
    /// Where the call at `site` with `bytes` leads, as an offset from the
    /// image's base.
    fn target((site, bytes): (usize, [u8; 5])) -> usize {
        let [_, a, b, c, d] = bytes;
        let offset = i32::from_le_bytes([a, b, c, d]);
        site.wrapping_add(5)
            .wrapping_add_signed(isize::try_from(offset).unwrap_or(0))
    }

    /// The camera fetch the update calls, as an offset from the base.
    #[must_use]
    pub fn camera_fetch(&self) -> usize {
        Self::target(self.camera_call)
    }

    /// Every one of the map's functions Ravana calls.
    const fn every_call(&self) -> [MapCall; 11] {
        let calls = self.calls;
        [
            calls.add_target_delta,
            calls.zoom_step,
            calls.screen_to_world,
            calls.set_interior,
            calls.after_drag,
            calls.set_cursor,
            calls.start_cursor,
            calls.show_cursor,
            calls.mark_panned,
            calls.reset_idle,
            calls.canvas_size,
        ]
    }

    /// Checks the update's start, both calls and every function Ravana
    /// calls in the image at `base` with `holds`, which says whether the
    /// bytes at an address are the ones given; the centring call must lead
    /// to `set_cursor`. The first that differs, as its offset from the
    /// base, or `None` when all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        if Self::target(self.centre_call) != self.calls.set_cursor.offset {
            return Some(self.centre_call.0);
        }
        if !holds(base + self.update.offset, self.update.start) {
            return Some(self.update.offset);
        }
        [self.camera_call, self.centre_call]
            .iter()
            .map(|(site, bytes)| (*site, &bytes[..]))
            .chain(
                self.every_call()
                    .into_iter()
                    .map(|call| (call.offset, call.start)),
            )
            .find(|&(site, bytes)| !holds(base + site, bytes))
            .map(|(site, _)| site)
    }
}

#[cfg(test)]
mod tests {
    use super::{MAP_1_0_2_1, MapSites};

    /// The end of build 1.0.2.1's code and the start of its data, as
    /// offsets from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// See [`CODE_END`].
    const DATA_START: usize = 0x67E_2000;

    /// The update and every function lie in the code with starts a jump
    /// fits in or a call can be checked by, both calls are calls, the
    /// centring call leads to `set_cursor`, the handler's table lies in
    /// the read-only data and the manager in the data.
    #[test]
    fn the_map_lies_where_it_belongs() {
        let map = MAP_1_0_2_1;
        assert!(map.update.offset < CODE_END);
        assert!((5..=19).contains(&map.update.start.len()));
        for (site, bytes) in [map.camera_call, map.centre_call] {
            assert!(site < CODE_END);
            assert_eq!(bytes[0], 0xE8);
            assert!(MapSites::target((site, bytes)) < CODE_END);
        }
        assert_eq!(
            MapSites::target(map.centre_call),
            map.calls.set_cursor.offset
        );
        assert_eq!(map.camera_fetch(), 0x232_4020);
        for call in map.every_call() {
            assert!(call.offset < CODE_END && !call.start.is_empty());
        }
        assert!((CODE_END..DATA_START).contains(&map.handler_table));
        assert!(map.manager >= DATA_START);
    }

    /// The check names the first part that differs: the update's start,
    /// then each call, then each function, none when all hold.
    #[test]
    fn the_check_names_what_differs() {
        let map = MAP_1_0_2_1;
        let base = 0x1_4000_0000;
        assert_eq!(map.verify(base, |_, _| true), None);
        let all_but = |offset: usize| move |at: usize, _: &[u8]| at != base + offset;
        assert_eq!(
            map.verify(base, all_but(map.update.offset)),
            Some(map.update.offset)
        );
        assert_eq!(
            map.verify(base, all_but(map.camera_call.0)),
            Some(map.camera_call.0)
        );
        let zoom = map.calls.zoom_step.offset;
        assert_eq!(map.verify(base, all_but(zoom)), Some(zoom));
    }
}
