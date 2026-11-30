//! What the console Ravana runs in can draw: colour codes, and the glyphs
//! its font has.

use std::io::IsTerminal as _;

use ravana_core::progress::{Glyphs, Surface};

/// Whether standard error is a console that takes colour codes and draws
/// box drawing one column wide; the console is then restored when Ctrl+C
/// ends Ravana.
pub(crate) fn takes_panels() -> bool {
    if !std::io::stderr().is_terminal() || !ravana_sys::console::enable_colour() {
        return false;
    }
    if !windows_terminal() && ravana_sys::console::wide_code_page() {
        return false;
    }
    ravana_sys::console::restore_on_interrupt();
    true
}

/// Whether Ravana runs in Windows Terminal, which draws every glyph its
/// panels use.
fn windows_terminal() -> bool {
    std::env::var_os("WT_SESSION").is_some()
}

/// The glyphs this console's font has.
pub(crate) fn glyphs() -> Glyphs {
    Glyphs::for_console(windows_terminal(), ravana_sys::console::font().as_deref())
}

/// Whether panels are drawn in colour: unless `NO_COLOR` is set.
pub(crate) fn colour() -> bool {
    std::env::var_os("NO_COLOR").is_none()
}

/// A live panel's surface on standard error, when it takes panels.
pub(crate) fn surface() -> Option<Surface> {
    takes_panels().then(|| Surface {
        colour: colour(),
        width: ravana_sys::console::width,
        glyphs: glyphs(),
    })
}
