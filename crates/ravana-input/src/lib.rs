//! The console's input system for the game. The game sees one gamepad,
//! always connected, which is the PC's controllers through XInput and,
//! while one of the game's windows has the focus, the keyboard and mouse as
//! a pad of their own, all merged; `RAVANA_PRESS` adds presses at set times
//! for runs nobody sits at.

mod gameinput;
#[cfg(not(test))]
mod host;
pub mod keys;
pub mod pad;
pub mod press;

pub use pad::Pad;

/// Has `listener` told of the buttons the game sees pressed on the pad:
/// each time it takes a reading newer than those it took before, the
/// buttons that reading holds that the one before did not. Only the first
/// listener counts.
pub fn on_press(listener: fn(u32)) {
    gameinput::on_press(listener);
}

/// The address of Ravana's implementation of the export with `ordinal`
/// imported from `dll`, if Ravana has one.
pub fn find_ordinal(dll: &str, ordinal: u16) -> Option<usize> {
    let module = dll.strip_suffix(".dll").unwrap_or(dll);
    if module != "gameinput" {
        return None;
    }
    gameinput::find_ordinal(ordinal).map(<*const ()>::addr)
}

#[cfg(test)]
mod tests {
    use super::find_ordinal;

    /// The library's one export resolves by ordinal, and only it.
    #[test]
    fn resolves_its_export() {
        assert!(find_ordinal("gameinput.dll", 1).is_some());
        assert!(find_ordinal("gameinput", 1).is_some());
        assert!(find_ordinal("gameinput.dll", 2).is_none());
        assert!(find_ordinal("xmem.dll", 1).is_none());
    }
}
