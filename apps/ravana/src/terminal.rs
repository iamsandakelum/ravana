//! What the console Ravana runs in can draw, stream by stream: colour
//! codes, box drawing one column wide and the glyphs its font has; and the
//! printing of a sheet on the surface its stream gives.

use std::io::{IsTerminal as _, Write as _};

use ravana_core::panel::{Glyphs, Mark, Surface};
use ravana_core::progress;
use ravana_core::sheet::Sheet;
use ravana_sys::console::{self, Stream};

/// The code page of UTF-8, in which lines keep the rounded set.
const UTF_8: u32 = 65_001;

/// The surface `stream` gives: a console that takes colour codes and draws
/// box drawing one column wide, unless `plain` asks for lines; lines
/// otherwise, in the ASCII set unless the console reads output as UTF-8.
/// It changes nothing but turning colour codes on for `stream`.
pub(crate) fn surface(stream: Stream, plain: bool) -> Surface {
    if !plain && takes_panels(stream) {
        Surface::Console {
            colour: colour(),
            glyphs: Glyphs::for_console(windows_terminal(), console::font(stream).as_deref()),
            size: match stream {
                Stream::Output => output_size,
                Stream::Error => error_size,
            },
        }
    } else {
        Surface::Lines {
            glyphs: if console::output_code_page() == UTF_8 {
                Glyphs::Rounded
            } else {
                Glyphs::Ascii
            },
        }
    }
}

/// Restores the cursor and colours when Ctrl+C or closing the console ends
/// Ravana, for a live panel that hides the cursor while it draws.
pub(crate) fn guard_cursor() {
    console::restore_on_interrupt();
}

/// Prints `sheet` on `stream`: framed on a console wide enough for it,
/// compact on a narrower one, and as lines otherwise or when `plain`.
///
/// # Errors
///
/// Returns the error of writing to `stream`.
pub(crate) fn print(sheet: &Sheet, stream: Stream, plain: bool) -> std::io::Result<()> {
    let mut text = sheet.draw(&surface(stream, plain)).join("\n");
    text.push('\n');
    match stream {
        Stream::Output => std::io::stdout().lock().write_all(text.as_bytes()),
        Stream::Error => std::io::stderr().lock().write_all(text.as_bytes()),
    }
}

/// Prints one row on standard error, `mark` and `text`, as lines show a
/// row: unframed, in the glyphs of the surface standard error gives, and
/// the mark in its tone on a console in colour; for news before a live
/// panel draws, or in place of one when `plain`.
pub(crate) fn note(mark: Mark, text: &str, plain: bool) {
    let surface = surface(Stream::Error, plain);
    let glyph = surface
        .palette()
        .paint(mark.tone(), &mark.glyph().to_string());
    eprintln!("{}", surface.glyphs().draw(&format!("{glyph} {text}")));
}

/// A live progress panel's surface on standard error, when it takes
/// panels and `plain` does not ask for lines; the cursor is then restored
/// when Ctrl+C ends Ravana.
pub(crate) fn progress(plain: bool) -> Option<progress::Surface> {
    match surface(Stream::Error, plain) {
        Surface::Console { colour, glyphs, .. } => {
            guard_cursor();
            Some(progress::Surface {
                colour,
                width: error_columns,
                glyphs,
            })
        }
        Surface::Lines { .. } => None,
    }
}

/// Whether `stream` is a console that takes colour codes and draws box
/// drawing one column wide.
fn takes_panels(stream: Stream) -> bool {
    let terminal = match stream {
        Stream::Output => std::io::stdout().is_terminal(),
        Stream::Error => std::io::stderr().is_terminal(),
    };
    terminal && console::takes_colour(stream) && (windows_terminal() || !console::wide_code_page())
}

/// Whether Ravana runs in Windows Terminal, which draws every glyph its
/// views use.
fn windows_terminal() -> bool {
    std::env::var_os("WT_SESSION").is_some()
}

/// Whether views are drawn in colour: unless `NO_COLOR` is set.
fn colour() -> bool {
    std::env::var_os("NO_COLOR").is_none()
}

/// The columns and rows of standard output's console window.
fn output_size() -> Option<(u16, u16)> {
    Some((
        console::width(Stream::Output)?,
        console::height(Stream::Output)?,
    ))
}

/// The columns and rows of standard error's console window.
fn error_size() -> Option<(u16, u16)> {
    Some((
        console::width(Stream::Error)?,
        console::height(Stream::Error)?,
    ))
}

/// The columns of standard error's console window.
fn error_columns() -> Option<u16> {
    console::width(Stream::Error)
}
