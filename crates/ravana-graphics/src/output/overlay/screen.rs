//! The display the game's frames go to, as the route last looked at it,
//! for the panels' picture rows: the monitor's name and the mode it shows,
//! whether frames go straight out to it, and the shape of the picture the
//! game makes.

use std::sync::Mutex;

use super::panel::{DIM, EMBER, Panel, VALUE, value};

/// The most letters of a monitor's name a row shows.
const NAME_MOST: usize = 20;

/// The shapes displays are sold by, each with the narrowest and widest
/// width over height that reads as it.
const SHAPES: [(&str, f64, f64); 6] = [
    ("5:4", 1.24, 1.26),
    ("4:3", 1.32, 1.35),
    ("16:10", 1.59, 1.61),
    ("16:9", 1.76, 1.79),
    ("21:9", 2.32, 2.42),
    ("32:9", 3.5, 3.6),
];

/// The display frames go to, as the route last looked at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Screen {
    /// The monitor's name, from its EDID.
    pub name: String,
    /// The width and height of the mode it shows, in pixels.
    pub size: (u32, u32),
    /// Its refresh rate now, in hertz.
    pub refresh: u32,
    /// Whether frames go straight out of the swap chain to it.
    pub direct: bool,
}

/// The display frames go to as last told; none before the route's first
/// look.
static SCREEN: Mutex<Option<Screen>> = Mutex::new(None);

/// Tells the panels the display frames go to, `screen`.
pub(crate) fn tell(screen: Screen) {
    if let Ok(mut kept) = SCREEN.lock() {
        *kept = Some(screen);
    }
}

/// The display frames go to as last told; none before the route's first
/// look.
pub(super) fn told() -> Option<Screen> {
    SCREEN.lock().ok().and_then(|kept| kept.clone())
}

/// The shape of a picture `width` by `height`: the shape displays are sold
/// by that it reads as, else its width over its height to two places.
pub(super) fn shape(width: u32, height: u32) -> String {
    let ratio = f64::from(width) / f64::from(height.max(1));
    SHAPES
        .iter()
        .find(|(_, narrowest, widest)| (*narrowest..=*widest).contains(&ratio))
        .map_or_else(|| format!("{ratio:.2}:1"), |(name, ..)| (*name).to_owned())
}

/// The picture rows of the game's output, `output` pixels across and
/// down, and of `screen`, the display its frames go to: the output's
/// SHAPE, the MONITOR, the MODE it shows and the ROUTE frames take,
/// straight out or, ember, composed by Windows; dim dashes for what is not
/// known yet.
pub(super) fn rows(panel: &mut Panel, screen: Option<&Screen>, output: Option<(u32, u32)>) {
    let dash = || value("-", DIM, "");
    panel.row(
        "SHAPE",
        output.map_or_else(dash, |(width, height)| {
            value(&shape(width, height), VALUE, "")
        }),
    );
    let Some(screen) = screen else {
        for label in ["MONITOR", "MODE", "ROUTE"] {
            panel.row(label, dash());
        }
        return;
    };
    panel.row("MONITOR", value(&letters(&screen.name), VALUE, ""));
    let (width, height) = screen.size;
    panel.row(
        "MODE",
        value(
            &format!("{width}X{height}"),
            VALUE,
            &format!(" @ {} HZ", screen.refresh),
        ),
    );
    let (route, colour) = if screen.direct {
        ("DIRECT", VALUE)
    } else {
        ("COMPOSED", EMBER)
    };
    panel.row("ROUTE", value(route, colour, ""));
}

/// `name` as a row writes it: in capitals and printable ASCII, a letter
/// outside it a question mark, at most [`NAME_MOST`] letters; `DISPLAY`
/// for a name with none.
fn letters(name: &str) -> String {
    let written: String = name
        .trim()
        .chars()
        .map(|glyph| {
            if glyph.is_ascii_graphic() || glyph == ' ' {
                glyph.to_ascii_uppercase()
            } else {
                '?'
            }
        })
        .take(NAME_MOST)
        .collect();
    let written = written.trim_end();
    if written.is_empty() {
        String::from("DISPLAY")
    } else {
        written.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{Screen, letters, rows, shape};
    use crate::output::overlay::panel::{EMBER, Line, Panel, Span};

    /// The rows of `panel`, each its label and its value's text.
    fn read(panel: &Panel) -> Vec<(String, String, bool)> {
        let text = |spans: &[Span]| spans.iter().map(|span| span.text.as_str()).collect();
        panel
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::Text { left, right } => Some((
                    text(left),
                    text(right),
                    right.first().is_some_and(|span| span.colour == EMBER),
                )),
                _ => None,
            })
            .collect()
    }

    /// Shapes read as displays are sold, 21:9 across the sizes sold as
    /// it, and any other as its width over its height.
    #[test]
    fn shapes_read_as_displays_are_sold() {
        assert_eq!(shape(2560, 1600), "16:10");
        assert_eq!(shape(3840, 2160), "16:9");
        assert_eq!(shape(1280, 720), "16:9");
        for (width, height) in [(2560, 1080), (3440, 1440), (3840, 1600)] {
            assert_eq!(shape(width, height), "21:9", "{width}x{height}");
        }
        assert_eq!(shape(5120, 1440), "32:9");
        assert_eq!(shape(4416, 1240), "32:9");
        assert_eq!(shape(1024, 768), "4:3");
        assert_eq!(shape(1280, 1024), "5:4");
        assert_eq!(shape(1080, 1920), "0.56:1");
    }

    /// The picture rows read the output's shape, the monitor in capitals,
    /// its mode with its rate, and the route, composed in ember; dashes
    /// before the route's first look; a long or strange name cut to a
    /// row's room in printable letters.
    #[test]
    fn rows_read_the_display() {
        let mut panel = Panel::new(48);
        let screen = Screen {
            name: String::from("Studio 27"),
            size: (3440, 1440),
            refresh: 100,
            direct: false,
        };
        rows(&mut panel, Some(&screen), Some((3440, 1440)));
        assert_eq!(
            read(&panel),
            [
                (String::from("SHAPE"), String::from("21:9"), false),
                (String::from("MONITOR"), String::from("STUDIO 27"), false),
                (
                    String::from("MODE"),
                    String::from("3440X1440 @ 100 HZ"),
                    false
                ),
                (String::from("ROUTE"), String::from("COMPOSED"), true),
            ]
        );
        let mut waiting = Panel::new(48);
        rows(&mut waiting, None, None);
        assert!(read(&waiting).iter().all(|(_, text, _)| text == "-"));
        assert_eq!(
            letters("A very long monitor name indeed"),
            "A VERY LONG MONITOR"
        );
        assert_eq!(letters("Écran 24"), "?CRAN 24");
        assert_eq!(letters("  "), "DISPLAY");
        let direct = Screen {
            direct: true,
            ..screen
        };
        let mut straight = Panel::new(48);
        rows(&mut straight, Some(&direct), None);
        assert!(read(&straight).contains(&(String::from("ROUTE"), String::from("DIRECT"), false)));
    }
}
