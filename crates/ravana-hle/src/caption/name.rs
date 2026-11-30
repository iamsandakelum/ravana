//! The window's title in words: the game's name and the port's, the output
//! the game makes, then the graphics card, the display's mode and the
//! display's name. A PC's own
//! panel is named after the PC, as its firmware names it; another display
//! by the name Windows gives it, its maker in front where the name leaves
//! the maker out.

use ravana_sys::display::{Link, Product, Target};
use ravana_sys::machine::Machine;

/// What follows the game's name.
const PORT: &str = "(PC Port by Ravana)";

/// Makers as PCs' firmware names them, by how the first word starts in
/// lower case, and the short names they go by.
const MAKERS: [(&str, &str); 8] = [
    ("asus", "ASUS"),
    ("micro-star", "MSI"),
    ("msi", "MSI"),
    ("lenovo", "Lenovo"),
    ("dell", "Dell"),
    ("hewlett", "HP"),
    ("hp", "HP"),
    ("lg", "LG"),
];

/// Display makers by the PNP id in their displays' EDIDs.
const BRANDS: [(&str, &str); 21] = [
    ("ACI", "ASUS"),
    ("ACR", "Acer"),
    ("AOC", "AOC"),
    ("APP", "Apple"),
    ("AUS", "ASUS"),
    ("BNQ", "BenQ"),
    ("DEL", "Dell"),
    ("ENC", "EIZO"),
    ("GBT", "Gigabyte"),
    ("GSM", "LG"),
    ("HPN", "HP"),
    ("HWP", "HP"),
    ("IVM", "iiyama"),
    ("LEN", "Lenovo"),
    ("MSI", "MSI"),
    ("NEC", "NEC"),
    ("PHL", "Philips"),
    ("SAM", "Samsung"),
    ("SNY", "Sony"),
    ("VSC", "ViewSonic"),
    ("XMI", "Xiaomi"),
];

/// Names that name no display in particular, in lower case.
const GENERIC: [&str; 6] = [
    "default monitor",
    "default_monitor",
    "pnp monitor",
    "built-in display",
    "internal display",
    "integrated display",
];

/// Firmware values that name nothing, in lower case: what a board's maker
/// leaves for the PC's maker to fill in.
const PLACEHOLDERS: [&str; 12] = [
    "default string",
    "system manufacturer",
    "system product name",
    "system family",
    "system version",
    "not applicable",
    "not specified",
    "none",
    "oem",
    "o.e.m.",
    "unknown",
    "n/a",
];

/// Where the game's frames are shown, as the title says it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Place {
    /// The graphics card's name.
    pub(super) card: String,
    /// The display's width and height, in pixels.
    pub(super) size: (u32, u32),
    /// Its refresh rate in hertz, when known.
    pub(super) refresh: Option<f64>,
    /// The display's name.
    pub(super) display: String,
}

impl Place {
    /// The display's mode in words: 2560x1600 @ 240 Hz.
    pub(super) fn mode(&self) -> String {
        let (width, height) = self.size;
        let rate = self
            .refresh
            .map_or_default(|rate| format!(" @ {} Hz", hertz(rate)));
        format!("{width}x{height}{rate}")
    }
}

/// The window's title: the game's name and the port's, the `output` the
/// game makes unless empty, then where frames are shown once the card and
/// the display are known.
pub(super) fn title(game: &str, output: &str, place: Option<&Place>) -> String {
    let mut short = format!("{game} {PORT}").trim().to_owned();
    if !output.is_empty() {
        short = format!("{short} - {output} output");
    }
    let Some(place) =
        place.filter(|place| !place.card.is_empty() && place.size.0 > 0 && place.size.1 > 0)
    else {
        return short;
    };
    format!(
        "{short} - {} on {} at {}",
        place.card,
        place.mode(),
        place.display
    )
}

/// The game's name: `display_name`, its manifest's, else `stem`, its
/// executable's file stem.
pub(super) fn game(display_name: Option<&str>, stem: &str) -> String {
    display_name
        .map(|name| unescape(name.trim()))
        .filter(|name| !name.is_empty() && !name.starts_with("ms-resource:"))
        .unwrap_or_else(|| stem.trim().to_owned())
}

/// `text`, an XML attribute's value, with its entities written out.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// A refresh rate in hertz, whole where it is within a hundredth of a
/// whole number, else to two decimals.
pub(super) fn hertz(rate: f64) -> String {
    let whole = rate.round();
    if (rate - whole).abs() <= 0.01 {
        format!("{whole:.0}")
    } else {
        format!("{rate:.2}")
    }
}

/// Whether firmware value `value` names nothing.
fn names_nothing(value: &str) -> bool {
    let lower = value.trim().to_lowercase();
    lower.is_empty() || lower.contains("to be filled") || PLACEHOLDERS.contains(&lower.as_str())
}

/// The short name of `maker`, a PC's maker as its firmware gives it: the
/// name it goes by, else its first word title-cased.
pub(super) fn maker(maker: &str) -> Option<String> {
    if names_nothing(maker) {
        return None;
    }
    let first = maker
        .split_whitespace()
        .next()?
        .trim_matches(|letter: char| !letter.is_alphanumeric());
    let lower = first.to_lowercase();
    let short = MAKERS
        .iter()
        .find(|(start, _)| lower.starts_with(start))
        .map_or_else(|| title_case(first), |(_, short)| (*short).to_owned());
    (!short.is_empty()).then_some(short)
}

/// `word` with its first letter in upper case and the rest in lower case.
fn title_case(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| {
        first
            .to_uppercase()
            .chain(letters.flat_map(char::to_lowercase))
            .collect()
    })
}

/// Whether the first word of `text` is `word`, in any case.
fn starts_with_word(text: &str, word: &str) -> bool {
    text.split_whitespace()
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case(word))
}

/// Whether `word` is a board code, such as `103C_5335KV`: a maker's
/// four-digit PCI id in hexadecimal, an underscore and its code for the
/// board.
fn is_board_code(word: &str) -> bool {
    word.split_once('_').is_some_and(|(id, board)| {
        id.len() == 4
            && id.bytes().all(|byte| byte.is_ascii_hexdigit())
            && !board.is_empty()
            && board.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// `model` without the board code some makers' firmware puts in front of
/// the family, as in `103C_5335KV HP Pavilion`.
fn without_board_code(model: &str) -> &str {
    match model.split_once(char::is_whitespace) {
        Some((first, rest)) if is_board_code(first) => rest.trim_start(),
        _ => model,
    }
}

/// The name of the panel of `machine`, a PC with one: its maker, then its
/// family or else its product name, then `display`; `None` when its
/// firmware names no model.
pub(super) fn laptop(machine: &Machine) -> Option<String> {
    let model = [&machine.family, &machine.product]
        .into_iter()
        .map(|value| without_board_code(value.trim()))
        .find(|value| !names_nothing(value) && !is_board_code(value))?;
    let named = match maker(&machine.maker) {
        Some(maker) if !starts_with_word(model, &maker) => format!("{maker} {model}"),
        _ => model.to_owned(),
    };
    Some(format!("{named} display"))
}

/// Whether `name` names no display in particular.
fn is_generic(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    lower.is_empty() || lower.contains("generic") || GENERIC.contains(&lower.as_str())
}

/// `name` with the maker the PNP id in `product` stands for in front, when
/// the id is known and the name starts with neither.
fn branded(name: &str, product: Option<&Product>) -> String {
    let brand =
        product.and_then(|product| BRANDS.iter().find(|(id, _)| *id == product.maker).copied());
    match brand {
        Some((id, brand)) if !starts_with_word(name, brand) && !starts_with_word(name, id) => {
            format!("{brand} {name}")
        }
        _ => name.to_owned(),
    }
}

/// The display's name: a PC's own panel after the PC, else the name Windows
/// gives the display or the one in `edid`, its EDID's own, with its maker in
/// front, else its maker's PNP id and model code, else what kind of display
/// it is. `target` is the display as Windows' display configuration
/// describes it: one whose connection it does not give counts as the panel
/// when it names nothing and `machine` has one, and one it does not describe
/// never does.
pub(super) fn display(target: Option<&Target>, edid: &str, machine: &Machine) -> String {
    let named = [target.map_or("", |target| target.name.as_str()), edid]
        .into_iter()
        .map(str::trim)
        .find(|name| !is_generic(name));
    let built_in = match target.map(|target| target.link) {
        Some(Link::Internal) => true,
        Some(Link::Unknown) => named.is_none() && machine.has_panel(),
        Some(Link::External) | None => false,
    };
    if built_in && let Some(panel) = laptop(machine) {
        return panel;
    }
    let product = target.and_then(|target| target.product.as_ref());
    named
        .map(|name| branded(name, product))
        .or_else(|| product.map(Product::id))
        .unwrap_or_else(|| {
            if built_in {
                String::from("built-in display")
            } else {
                String::from("display")
            }
        })
}

#[cfg(test)]
mod tests {
    use ravana_sys::display::{Link, Product, Target};
    use ravana_sys::machine::Machine;

    use super::{Place, display, game, hertz, laptop, maker, title};

    /// A laptop as its firmware names it.
    fn strix() -> Machine {
        Machine {
            maker: String::from("ASUSTeK COMPUTER INC."),
            family: String::from("ROG Strix G16"),
            product: String::from("ROG Strix G16 G615JPR_G615JPR"),
            chassis: Some(10),
        }
    }

    /// A tower whose firmware names nothing.
    fn tower() -> Machine {
        Machine {
            maker: String::from("System manufacturer"),
            family: String::from("To be filled by O.E.M."),
            product: String::from("System Product Name"),
            chassis: Some(3),
        }
    }

    /// A display of `link` that Windows names `name`, by maker `maker` with
    /// model code `code`.
    fn target(link: Link, name: &str, maker: Option<(&str, u16)>) -> Target {
        Target {
            size: (2560, 1600),
            refresh: (240, 1),
            link,
            name: String::from(name),
            product: maker.map(|(maker, code)| Product {
                maker: String::from(maker),
                code,
            }),
        }
    }

    /// Refresh rates are whole within a hundredth, else to two decimals.
    #[test]
    fn shows_refresh_rates() {
        assert_eq!(hertz(240.0), "240");
        assert_eq!(hertz(117_504_000.0 / 489_600.0), "240");
        assert_eq!(hertz(59_999.0 / 1000.0), "60");
        assert_eq!(hertz(60_000.0 / 1001.0), "59.94");
        assert_eq!(hertz(143.856), "143.86");
        assert_eq!(hertz(165.0), "165");
    }

    /// Makers go by their short names, others by their first word
    /// title-cased, and placeholders name no maker.
    #[test]
    fn shortens_makers() {
        assert_eq!(maker("ASUSTeK COMPUTER INC.").as_deref(), Some("ASUS"));
        assert_eq!(
            maker("Micro-Star International Co., Ltd.").as_deref(),
            Some("MSI")
        );
        assert_eq!(maker("LENOVO").as_deref(), Some("Lenovo"));
        assert_eq!(maker("Dell Inc.").as_deref(), Some("Dell"));
        assert_eq!(maker("HP").as_deref(), Some("HP"));
        assert_eq!(maker("Hewlett-Packard").as_deref(), Some("HP"));
        assert_eq!(maker("LG Electronics").as_deref(), Some("LG"));
        assert_eq!(maker("GIGABYTE").as_deref(), Some("Gigabyte"));
        assert_eq!(maker("Razer").as_deref(), Some("Razer"));
        assert_eq!(
            maker("SAMSUNG ELECTRONICS CO., LTD.").as_deref(),
            Some("Samsung")
        );
        assert_eq!(maker("System manufacturer"), None);
        assert_eq!(maker("To Be Filled By O.E.M."), None);
        assert_eq!(maker(""), None);
    }

    /// A laptop's panel is named by maker and family, the product name
    /// standing in for a missing family, without a board code in front and
    /// the maker never twice.
    #[test]
    fn names_laptops() {
        assert_eq!(
            laptop(&strix()).as_deref(),
            Some("ASUS ROG Strix G16 display")
        );
        let unnamed_family = Machine {
            family: String::from("Default string"),
            ..strix()
        };
        assert_eq!(
            laptop(&unnamed_family).as_deref(),
            Some("ASUS ROG Strix G16 G615JPR_G615JPR display")
        );
        let hp = Machine {
            maker: String::from("HP"),
            family: String::from("HP ENVY x360"),
            ..strix()
        };
        assert_eq!(laptop(&hp).as_deref(), Some("HP ENVY x360 display"));
        let coded = Machine {
            family: String::from("103C_5335KV HP Pavilion"),
            ..hp.clone()
        };
        assert_eq!(laptop(&coded).as_deref(), Some("HP Pavilion display"));
        let elite = Machine {
            family: String::from("103C_5336AN HP EliteBook"),
            ..hp.clone()
        };
        assert_eq!(laptop(&elite).as_deref(), Some("HP EliteBook display"));
        let only_code = Machine {
            family: String::from("103C_5335KV"),
            product: String::from("HP Pavilion Laptop 15-eg0xxx"),
            ..hp
        };
        assert_eq!(
            laptop(&only_code).as_deref(),
            Some("HP Pavilion Laptop 15-eg0xxx display")
        );
        let no_maker = Machine {
            maker: String::new(),
            ..strix()
        };
        assert_eq!(laptop(&no_maker).as_deref(), Some("ROG Strix G16 display"));
        assert_eq!(laptop(&tower()), None);
    }

    /// The PC's own panel is named after the PC, else by its own names, its
    /// maker's id or its kind.
    #[test]
    fn names_built_in_panels() {
        let panel = target(Link::Internal, "NE160QDM-NZC", Some(("BOE", 0x0CFB)));
        assert_eq!(
            display(Some(&panel), "NE160QDM-NZC", &strix()),
            "ASUS ROG Strix G16 display"
        );
        assert_eq!(display(Some(&panel), "", &tower()), "NE160QDM-NZC");
        let unnamed = target(Link::Internal, "", Some(("BOE", 0x0CFB)));
        assert_eq!(display(Some(&unnamed), "", &tower()), "BOE0CFB");
        let bare = target(Link::Internal, "", None);
        assert_eq!(display(Some(&bare), "", &tower()), "built-in display");
        let unsure = target(Link::Unknown, "Generic PnP Monitor", None);
        assert_eq!(
            display(Some(&unsure), "", &strix()),
            "ASUS ROG Strix G16 display"
        );
        assert_eq!(display(Some(&unsure), "", &tower()), "display");
    }

    /// A display Windows' display configuration does not describe goes by
    /// its EDID's name, never taken for the PC's own panel.
    #[test]
    fn names_undescribed_displays() {
        assert_eq!(display(None, "NE160QDM-NZC", &strix()), "NE160QDM-NZC");
        assert_eq!(display(None, "XZ342CU P", &strix()), "XZ342CU P");
        assert_eq!(display(None, "", &strix()), "display");
        assert_eq!(display(None, "Generic PnP Monitor", &strix()), "display");
    }

    /// Other displays go by their names with their makers in front, else by
    /// their maker's id and model code.
    #[test]
    fn names_monitors() {
        let acer = target(Link::External, "XZ342CU P", Some(("ACR", 0x091B)));
        assert_eq!(
            display(Some(&acer), "XZ342CU P", &strix()),
            "Acer XZ342CU P"
        );
        let dell = target(Link::External, "DELL U2720Q", Some(("DEL", 0xA0F4)));
        assert_eq!(display(Some(&dell), "", &strix()), "DELL U2720Q");
        let philips = target(Link::External, "PHL 272E1", Some(("PHL", 0x0BA2)));
        assert_eq!(display(Some(&philips), "", &strix()), "PHL 272E1");
        let aoc = target(Link::External, "Generic PnP Monitor", Some(("AOC", 0x2702)));
        assert_eq!(display(Some(&aoc), "Q27G2G4", &strix()), "AOC Q27G2G4");
        let unknown_maker = target(Link::External, "", Some(("ZZZ", 0x0001)));
        assert_eq!(display(Some(&unknown_maker), "", &strix()), "ZZZ0001");
        let bare = target(Link::External, "", None);
        assert_eq!(display(Some(&bare), "", &strix()), "display");
        let unsure = target(Link::Unknown, "", Some(("ACR", 0x091B)));
        assert_eq!(
            display(Some(&unsure), "XZ342CU P", &strix()),
            "Acer XZ342CU P"
        );
    }

    /// The title is the game's and the port's names, then the card, the
    /// mode and the display once both are known.
    #[test]
    fn writes_titles() {
        let mut place = Place {
            card: String::from("NVIDIA GeForce RTX 5070 Laptop GPU"),
            size: (2560, 1600),
            refresh: Some(240.0),
            display: String::from("ASUS ROG Strix G16 display"),
        };
        assert_eq!(title("Example", "", None), "Example (PC Port by Ravana)");
        assert_eq!(
            title("Example", "", Some(&place)),
            "Example (PC Port by Ravana) - NVIDIA GeForce RTX 5070 Laptop GPU on 2560x1600 @ 240 Hz at ASUS ROG Strix G16 display"
        );
        assert_eq!(
            title("Example", "1440p", None),
            "Example (PC Port by Ravana) - 1440p output"
        );
        assert_eq!(
            title("Example", "1440p", Some(&place)),
            "Example (PC Port by Ravana) - 1440p output - NVIDIA GeForce RTX 5070 Laptop GPU on 2560x1600 @ 240 Hz at ASUS ROG Strix G16 display"
        );
        place.refresh = Some(60_000.0 / 1001.0);
        assert_eq!(
            title("Example", "", Some(&place)),
            "Example (PC Port by Ravana) - NVIDIA GeForce RTX 5070 Laptop GPU on 2560x1600 @ 59.94 Hz at ASUS ROG Strix G16 display"
        );
        place.refresh = None;
        assert_eq!(
            title("Example", "", Some(&place)),
            "Example (PC Port by Ravana) - NVIDIA GeForce RTX 5070 Laptop GPU on 2560x1600 at ASUS ROG Strix G16 display"
        );
        place.card.clear();
        assert_eq!(
            title("Example", "", Some(&place)),
            "Example (PC Port by Ravana)"
        );
        assert_eq!(title("", "", None), "(PC Port by Ravana)");
    }

    /// The game's name is its manifest's, written out, else its
    /// executable's.
    #[test]
    fn names_games() {
        assert_eq!(
            game(Some(" Example &amp; Sons "), "example_master"),
            "Example & Sons"
        );
        assert_eq!(game(Some(""), "example_master"), "example_master");
        assert_eq!(
            game(Some("ms-resource:Title"), "example_master"),
            "example_master"
        );
        assert_eq!(game(None, "example_master"), "example_master");
    }
}
