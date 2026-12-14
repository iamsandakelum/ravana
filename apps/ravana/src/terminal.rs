//! What the console Ravana runs in can draw, stream by stream: colour
//! codes, box drawing one column wide and the glyphs its font has; and the
//! printing of a sheet on the surface its stream gives.

use std::io::{IsTerminal as _, Write as _};

use ravana_core::panel::{Glyphs, Mark, Surface};
use ravana_core::sheet::{Row, Sheet};
use ravana_core::switches::{Flag, Rule};
use ravana_sys::console::{self, Stream};

/// The code page of UTF-8, in which lines keep the rounded set.
const UTF_8: u32 = 65_001;

/// `RAVANA_LAYER_LINES`: `0` draws panels under the compatibility layer
/// too, whose console prints their colour codes and box lines as text.
static LAYER_LINES: Flag = Flag::new("RAVANA_LAYER_LINES", Rule::OnUnlessZero);

/// Whether views are lines because Ravana runs under the compatibility
/// layer, whose console prints colour codes and box lines as text, and
/// whose console is a shell's, never Ravana's own: unless
/// `RAVANA_LAYER_LINES` is `0`, or the shell's terminal is reached through
/// pipes, which draws panels itself.
pub(crate) fn layer_lines() -> bool {
    ravana_sys::layer::layered() && LAYER_LINES.on() && !ravana_sys::terminal::passed_through()
}

/// The surface `stream` gives: a console that takes colour codes and draws
/// box drawing one column wide, unless `plain` asks for lines; lines
/// otherwise, in the ASCII set unless the console reads output as UTF-8.
/// It changes nothing but turning colour codes on for `stream`. A terminal
/// reached through pipes under the compatibility layer takes panels in
/// the rounded set, its size as it reports it.
pub(crate) fn surface(stream: Stream, plain: bool) -> Surface {
    if !plain && ravana_sys::terminal::passed_through() {
        return Surface::Console {
            colour: colour(),
            glyphs: Glyphs::Rounded,
            size: ravana_sys::terminal::size,
        };
    }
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

/// Prints `row` on standard error as lines show it: unframed, in the
/// glyphs of the surface standard error gives, and its mark in its tone on
/// a console in colour unless `plain`; for a run's ending without its
/// panel.
pub(crate) fn row(row: &Row, plain: bool) {
    let surface = surface(Stream::Error, plain);
    for (index, line) in row.lines().iter().enumerate() {
        let line = match row.mark().filter(|_| index == 0) {
            Some(mark) => format!(
                "{}{}",
                surface
                    .palette()
                    .paint(mark.tone(), &mark.glyph().to_string()),
                line.chars().skip(1).collect::<String>()
            ),
            None => line.clone(),
        };
        eprintln!("{}", surface.glyphs().draw(&line));
    }
}

/// The surface of a live panel on standard error, lines when `plain`
/// asks for them; on a console the cursor is restored when Ctrl+C ends
/// Ravana.
pub(crate) fn live(plain: bool) -> Surface {
    let surface = surface(Stream::Error, plain);
    if matches!(surface, Surface::Console { .. }) {
        guard_cursor();
    }
    surface
}

/// Prints `lines`, the result of work a live panel showed on `panel`, on
/// standard output in the glyphs it takes, unless the panel's last frame
/// already shows them on the same console; `plain` asks for lines.
///
/// # Errors
///
/// Returns the error of writing to standard output.
pub(crate) fn result(lines: &[String], panel: &Surface, plain: bool) -> std::io::Result<()> {
    let output = surface(Stream::Output, plain);
    if matches!(
        (panel, output),
        (Surface::Console { .. }, Surface::Console { .. })
    ) {
        return Ok(());
    }
    let glyphs = output.glyphs();
    let mut out = std::io::stdout().lock();
    for line in lines {
        writeln!(out, "{}", glyphs.draw(line))?;
    }
    out.flush()
}

/// Whether `stream` is a console that takes colour codes and draws box
/// drawing one column wide; never under the compatibility layer's lines.
fn takes_panels(stream: Stream) -> bool {
    let terminal = match stream {
        Stream::Output => std::io::stdout().is_terminal(),
        Stream::Error => std::io::stderr().is_terminal(),
    };
    panels(terminal, layer_lines(), || {
        console::takes_colour(stream) && (windows_terminal() || !console::wide_code_page())
    })
}

/// Whether a stream that is a `terminal` takes panels: never with the
/// layer's `lines`, its console then left as it is, colour codes off;
/// else as its console `takes` them, which turns colour codes on.
fn panels(terminal: bool, lines: bool, takes: impl FnOnce() -> bool) -> bool {
    terminal && !lines && takes()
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

#[cfg(test)]
mod tests {
    use super::{layer_lines, panels};

    /// Under the compatibility layer a terminal gets lines and its console
    /// is never asked, so no colour codes are turned on; elsewhere a
    /// terminal whose console takes panels gets them, and a stream that is
    /// no terminal never does.
    #[test]
    fn layer_consoles_get_lines() {
        assert!(!panels(true, true, || panic!("the console was asked")));
        assert!(panels(true, false, || true));
        assert!(!panels(true, false, || false));
        assert!(!panels(false, false, || panic!("the console was asked")));
        std::thread::spawn(|| {
            ravana_sys::layer::pretend(Some(true));
            let switch = std::env::var("RAVANA_LAYER_LINES").as_deref() != Ok("0");
            assert_eq!(layer_lines(), switch);
            ravana_sys::layer::pretend(Some(false));
            assert!(!layer_lines());
        })
        .join()
        .unwrap();
    }
}
