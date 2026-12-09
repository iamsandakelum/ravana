//! The game's interface movies. Each screen of the interface, the HUD,
//! the menus and the loading screens, is a movie authored at a size of
//! its own. The interface runtime lays each movie onto the interface stage
//! through the movie's viewport and its view scale mode. The scale mode
//! says how a movie fills a viewport of another shape: at its authored
//! size, whole and centred, stretched to fill it, or filling it with what
//! passes the viewport's edges cut away.

use super::Function;

/// The movie class's scale mode and viewport setters, and where a movie
/// keeps what they set, its file name and its authored size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InterfaceMovies {
    /// The movie class's table of functions, as an offset from the image's
    /// base.
    pub table: usize,
    /// `set_scale_mode(movie, mode)`, at byte 0x70 of the table: keeps the
    /// mode, then lays the movie out again through the viewport setter.
    /// The scale mode setter of the interface scripts calls it as well.
    pub set_scale_mode: Function,
    /// `set_viewport(movie, &viewport)`, at byte 0x60 of the table: keeps a
    /// viewport that differs from the movie's, then lays the movie out.
    pub set_viewport: Function,
    /// Where the movie keeps its definition, a pointer.
    pub definition: usize,
    /// Where the movie keeps its viewport, thirteen four-byte words: the
    /// buffer's width and height, the viewport's left, top, width and
    /// height, its scissor's four, its flags, then its scale and its
    /// pixels' aspect as floats. The viewport setter is handed one alike.
    pub viewport: usize,
    /// Where the movie keeps its scale mode, a four-byte integer.
    pub scale_mode: usize,
    /// Where the movie keeps its alignment, a four-byte integer.
    pub alignment: usize,
    /// The pointers from a definition to its loaded data: each read at
    /// its offset in the object the one before named.
    pub data_chain: [usize; 3],
    /// Where the loaded data keeps the authored frame: left, top, right
    /// and bottom, floats in twentieths of a pixel.
    pub frame: usize,
    /// Where the loaded data keeps its file name: a pointer to a string
    /// record whose two low bits are flags. The record holds the length
    /// in its first eight bytes and the characters from [`NAME_CHARS`].
    pub file_name: usize,
}

/// Where the table names the scale mode setter, in bytes.
const SCALE_MODE_SLOT: usize = 0x70;

/// Where the table names the viewport setter, in bytes.
const VIEWPORT_SLOT: usize = 0x60;

/// Where a string record's characters start.
pub const NAME_CHARS: usize = 12;

/// The scale modes by number, as the interface scripts name them.
pub const SCALE_MODES: [&str; 4] = ["noScale", "showAll", "exactFit", "noBorder"];

/// The scale mode that fills the viewport at the movie's own shape and
/// cuts away what passes its edges.
pub const NO_BORDER: u32 = 3;

/// The words of a viewport, as the movie keeps it and the setter is
/// handed it.
pub const VIEWPORT_WORDS: usize = 13;

impl InterfaceMovies {
    /// The functions, each with its name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 2] {
        [
            ("scale mode setter", self.set_scale_mode),
            ("viewport setter", self.set_viewport),
        ]
    }

    /// Checks the image at `base` with `holds`, which says whether the
    /// bytes at an address are the ones given: the setters' starts, then
    /// the table's slots naming them. The first that differs, as its offset
    /// from the base, or `None` when all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        let starts = self
            .functions()
            .into_iter()
            .map(|(_, function)| (function.offset, function.start.to_vec()));
        let slots = [
            (SCALE_MODE_SLOT, self.set_scale_mode.offset),
            (VIEWPORT_SLOT, self.set_viewport.offset),
        ]
        .map(|(slot, offset)| {
            let named = u64::try_from(base + offset).unwrap_or(u64::MAX);
            (self.table + slot, named.to_le_bytes().to_vec())
        });
        starts
            .chain(slots)
            .find(|(offset, bytes)| !holds(base + offset, bytes))
            .map(|(offset, _)| offset)
    }
}

/// Build 1.0.2.1's: both setters start with `push rsi`, `push rdi` and a
/// frame.
pub(super) const INTERFACE_MOVIES_1_0_2_1: InterfaceMovies = InterfaceMovies {
    table: 0x663_6AC0,
    set_scale_mode: Function {
        offset: 0x13C_BFF0,
        start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x58],
        moved: &[],
    },
    set_viewport: Function {
        offset: 0x13C_BCA0,
        start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x68],
        moved: &[],
    },
    definition: 0x50,
    viewport: 0xA8,
    scale_mode: 0xF0,
    alignment: 0xF4,
    data_chain: [0x60, 0x18, 0x40],
    frame: 0x60,
    file_name: 0x48,
};

#[cfg(test)]
mod tests {
    use super::{
        INTERFACE_MOVIES_1_0_2_1, NO_BORDER, SCALE_MODE_SLOT, SCALE_MODES, VIEWPORT_SLOT,
        VIEWPORT_WORDS,
    };

    /// The end of build 1.0.2.1's code and the start of its data, as
    /// offsets from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// See [`CODE_END`].
    const DATA_START: usize = 0x67E_2000;

    /// Both setters lie in the code with a start a jump fits in and
    /// nothing moved, the table lies in the read-only data between, the
    /// viewport's words end before the scale mode with the alignment after
    /// it, and the check names the first part that differs, the table's
    /// slots last.
    #[test]
    fn the_interface_movies_lie_where_they_belong() {
        let movies = INTERFACE_MOVIES_1_0_2_1;
        for (_, function) in movies.functions() {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert_eq!(function.moved, &[] as &[usize]);
        }
        assert!((CODE_END..DATA_START).contains(&movies.table));
        assert!(movies.viewport + 4 * VIEWPORT_WORDS <= movies.scale_mode);
        assert_eq!(movies.alignment, movies.scale_mode + 4);
        assert_eq!(SCALE_MODES[2], "exactFit");
        assert_eq!(SCALE_MODES[usize::try_from(NO_BORDER).unwrap()], "noBorder");
        let base = 0x1_4000_0000;
        assert_eq!(movies.verify(base, |_, _| true), None);
        assert_eq!(
            movies.verify(base, |_, _| false),
            Some(movies.set_scale_mode.offset)
        );
        let slot = base + movies.table + VIEWPORT_SLOT;
        assert_eq!(
            movies.verify(base, |at, _| at != slot),
            Some(movies.table + VIEWPORT_SLOT)
        );
        let named = movies.verify(base, |at, bytes| {
            at != base + movies.table + SCALE_MODE_SLOT
                || bytes == (base + movies.set_scale_mode.offset).to_le_bytes()
        });
        assert_eq!(named, None);
    }
}
