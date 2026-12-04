//! The last guard over every view ravana.exe draws: the sources of the app
//! and of the kit it draws with use only glyphs of the rounded set; every
//! view's fixture sheet is exactly as wide as its frame at each width
//! [`widths`] gives, up to [`WIDEST`] columns, coloured or not, ends with
//! the credits, and keeps to the glyphs every console font has once drawn
//! in the square set; and the help speaks of the game in plain words.

use std::path::{Path, PathBuf};

use clap::CommandFactory as _;
use ravana_core::panel::{
    self, COLOURED, Glyphs, NARROWEST, PLAIN, square_glyph, stray_glyphs, visible_width,
};
use ravana_core::sheet::Sheet;

use crate::cli::Cli;

/// The widest console the tests draw every view for.
pub(crate) const WIDEST: usize = 300;

/// The frame widths the tests draw views at: each from the narrowest frame
/// to 128 columns, then every ninth to [`WIDEST`], and [`WIDEST`].
pub(crate) fn widths() -> impl Iterator<Item = usize> {
    (NARROWEST..=128)
        .chain((137..WIDEST).step_by(9))
        .chain([WIDEST])
}

/// The Rust files under `folder`, at any depth.
fn sources(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }
    found
}

/// Every view's fixture sheets, by the view's name.
fn views() -> Vec<(&'static str, Vec<Sheet>)> {
    vec![
        ("doctor", crate::doctor::tests::samples()),
        ("paths", crate::paths::tests::samples()),
        ("controls", crate::controls::tests::samples()),
        ("census", crate::census::tests::samples()),
        ("shaders", crate::shaders::tests::samples()),
        ("get", crate::get::tests::samples()),
        ("warm", crate::warm::tests::samples()),
        ("run", crate::run::tests::samples()),
        ("stopped", crate::stopped::tests::samples()),
        ("help", crate::help::tests::samples()),
    ]
}

/// Every text the help of `command` and of its commands shows.
fn texts(command: &clap::Command) -> Vec<String> {
    let mut said: Vec<String> = [
        command.get_about(),
        command.get_long_about(),
        command.get_before_help(),
        command.get_before_long_help(),
        command.get_after_help(),
        command.get_after_long_help(),
    ]
    .into_iter()
    .flatten()
    .map(ToString::to_string)
    .collect();
    for arg in command.get_arguments() {
        said.extend(
            [arg.get_help(), arg.get_long_help()]
                .into_iter()
                .flatten()
                .map(ToString::to_string),
        );
        said.extend(
            arg.get_possible_values()
                .iter()
                .filter_map(|value| value.get_help())
                .map(ToString::to_string),
        );
    }
    for inner in command.get_subcommands() {
        said.extend(texts(inner));
    }
    said
}

/// Every source of the app and of the kit it draws with, walked from the
/// app's folder, uses only glyphs of the rounded set.
#[test]
fn sources_draw_safe_glyphs() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut read = 0;
    for folder in [app.join("src"), app.join("../../crates/ravana-core/src")] {
        for path in sources(&folder) {
            let source = std::fs::read_to_string(&path).unwrap();
            assert_eq!(
                stray_glyphs(&source),
                Vec::<char>::new(),
                "{}",
                path.display()
            );
            read += 1;
        }
    }
    assert!(read > 40, "{read} sources");
}

/// Every view's fixture sheet has every line exactly as wide as its frame
/// at each width [`widths`] gives, up to [`WIDEST`] columns, coloured or
/// not, ends with the credits in a section of their own, and once drawn in
/// the square set keeps to the glyphs every console font has, checked on
/// the drawing without colour, as colour changes no glyph.
#[test]
fn views_line_up() {
    for (view, sheets) in views() {
        assert!(!sheets.is_empty(), "{view}");
        for sheet in &sheets {
            for width in widths() {
                let coloured = sheet.framed(width + 1, &COLOURED);
                let plain = sheet.framed(width + 1, &PLAIN);
                for (palette, lines) in [(&COLOURED, &coloured), (&PLAIN, &plain)] {
                    for line in lines {
                        assert_eq!(visible_width(line), width, "{view} at {width}: {line}");
                    }
                    assert!(
                        lines.ends_with(&panel::bottom(width, palette)),
                        "{view} at {width}: {lines:#?}"
                    );
                }
                for line in &plain {
                    let square = Glyphs::Square.draw(line);
                    assert!(square.chars().all(square_glyph), "{view}: {square}");
                }
            }
        }
    }
}

/// The help speaks of the game, never of the title, and in plain words,
/// without Markdown's backticks.
#[test]
fn help_speaks_plainly() {
    let said = texts(&Cli::command());
    assert!(said.len() > 30, "{said:#?}");
    for text in &said {
        assert!(!text.contains("the title"), "{text}");
        assert!(!text.contains('`'), "{text}");
    }
}
