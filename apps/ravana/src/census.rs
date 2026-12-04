//! `ravana census`: what the game's program and the libraries beside it
//! import, as a sheet: the game's folder and its program in the header,
//! then a row for each DLL they import from, the most functions first, its
//! count in the field and where it is on the right; with `--list`, the
//! images importing from each and every function, under its row.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ravana_core::Config;
use ravana_core::panel::{self, Mark, Piece, Tone};
use ravana_core::sheet::{Row, Sheet};
use ravana_pe::{Image, Symbol};
use ravana_title::manifest;

/// What the footer says of `--list` when it is not given.
const HINT: &str = "--list adds every function";

/// Where a DLL that ships with the game is.
const BESIDE: &str = "beside the game";

/// Where any other DLL is.
const SYSTEM: &str = "system";

/// What every image imports from one DLL.
#[derive(Debug, Default)]
struct Imported {
    /// The DLL's name as the first image importing from it spells it.
    name: String,
    /// Imported functions.
    symbols: BTreeSet<Symbol>,
    /// File names of the images that import from it.
    importers: BTreeSet<String>,
}

/// What `ravana census` shows, read from the game's folder.
#[derive(Debug)]
struct Census {
    /// The game's folder.
    folder: PathBuf,
    /// Where it was found or named, in words.
    origin: String,
    /// The file name of the game's program.
    program: String,
    /// How many libraries are beside it.
    libraries: usize,
    /// What the images import, by DLL in lower case.
    imports: BTreeMap<String, Imported>,
    /// The DLLs beside the game, in lower case.
    shipped: BTreeSet<String>,
}

/// The sheet of `ravana census` for `config`, every function under its DLL
/// with `list`.
///
/// # Errors
///
/// Returns an error when no folder holding the game was named or found, or
/// an image cannot be read or parsed.
pub(crate) fn sheet(config: &Config, list: bool) -> Result<Sheet> {
    Ok(layout(&census(config)?, list))
}

/// What the game's program and the DLLs beside it in the game's folder of
/// `config` import.
///
/// # Errors
///
/// Returns an error when no folder holding the game was named or found, or
/// an image cannot be read or parsed.
fn census(config: &Config) -> Result<Census> {
    let directory = crate::locate::game_dir(config)?;
    let program = manifest::read(directory)?.executable;
    let shipped = dlls_in(directory)?;
    let mut imports: BTreeMap<String, Imported> = BTreeMap::new();
    gather(&directory.join(&program), &mut imports)?;
    for path in &shipped {
        gather(path, &mut imports)?;
    }
    Ok(Census {
        folder: directory.to_path_buf(),
        origin: crate::locate::origin(config),
        program,
        libraries: shipped.len(),
        imports,
        shipped: shipped
            .iter()
            .map(|path| file_name(path).to_ascii_lowercase())
            .collect(),
    })
}

/// Adds the imports of the image at `path`.
///
/// # Errors
///
/// Returns an error when the image cannot be read or parsed.
fn gather(path: &Path, imports: &mut BTreeMap<String, Imported>) -> Result<()> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let image = Image::parse(&data).with_context(|| format!("parsing {}", path.display()))?;
    let importer = file_name(path);
    for module in image.imports()? {
        let entry = imports.entry(module.name.to_ascii_lowercase()).or_default();
        if entry.name.is_empty() {
            entry.name = module.name;
        }
        entry.importers.insert(importer.clone());
        entry
            .symbols
            .extend(module.symbols.into_iter().map(|import| import.symbol));
    }
    Ok(())
}

/// The sheet `census` makes: the game's folder and program in the header,
/// a row for each DLL, the most functions first, with the importers and
/// every function under it when `list` asks, and a footer counting the
/// DLLs, the functions and the images.
fn layout(census: &Census, list: bool) -> Sheet {
    let mut dlls: Vec<(&String, &Imported)> = census.imports.iter().collect();
    dlls.sort_by(|a, b| b.1.symbols.len().cmp(&a.1.symbols.len()).then(a.0.cmp(b.0)));
    let functions: usize = dlls
        .iter()
        .map(|(_, imported)| imported.symbols.len())
        .sum();
    let rows = dlls
        .iter()
        .map(|(key, imported)| dll_row(imported, census.shipped.contains(*key), list))
        .collect();
    Sheet::new("census")
        .label(
            "game",
            vec![
                plain(crate::words::shown_path(&census.folder)),
                dot(),
                plain(census.origin.as_str()),
            ],
        )
        .label(
            "program",
            vec![
                plain(panel::clean(&census.program)),
                quiet(" and "),
                plain(counted(census.libraries, "library", "libraries")),
                quiet(" beside it"),
            ],
        )
        .block(rows)
        .footer(
            vec![
                plain(counted(dlls.len(), "DLL", "DLLs")),
                dot(),
                plain(counted(functions, "function", "functions")),
                dot(),
                plain(counted(census.libraries + 1, "image", "images")),
            ],
            if list { "" } else { HINT },
        )
}

/// The row of the DLL `imported`, beside the game when `shipped`: how many
/// functions the images import from it, its name and where it is; with
/// `list`, the images importing from it and each function under it.
fn dll_row(imported: &Imported, shipped: bool, list: bool) -> Row {
    let row = Row::timed(
        Mark::Info,
        &figure(imported.symbols.len()),
        &panel::clean(&imported.name),
        if shipped { BESIDE } else { SYSTEM },
    );
    if !list {
        return row;
    }
    let importers: Vec<String> = imported
        .importers
        .iter()
        .map(|importer| panel::clean(importer))
        .collect();
    let mut lines = vec![vec![quiet(format!(
        "imported by {}",
        importers.join(" · ")
    ))]];
    lines.extend(imported.symbols.iter().map(|symbol| {
        vec![quiet(match symbol {
            Symbol::Name(name) => panel::clean(name),
            Symbol::Ordinal(ordinal) => format!("#{ordinal}"),
        })]
    }));
    row.more(lines)
}

/// `count`, grouped.
fn figure(count: usize) -> String {
    panel::grouped(u64::try_from(count).unwrap_or(u64::MAX))
}

/// `count` and its noun, `one` or `many` as it agrees.
fn counted(count: usize, one: &str, many: &str) -> String {
    panel::counted(u64::try_from(count).unwrap_or(u64::MAX), one, many)
}

/// `text`, plain.
fn plain(text: impl Into<String>) -> Piece {
    (Tone::Plain, text.into())
}

/// `text`, quiet.
fn quiet(text: impl Into<String>) -> Piece {
    (Tone::Quiet, text.into())
}

/// The quiet dot between facts on one line.
fn dot() -> Piece {
    quiet(" · ")
}

/// The DLL files directly inside `directory`, sorted.
///
/// # Errors
///
/// Returns an error when the directory cannot be listed.
fn dlls_in(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(directory)
        .with_context(|| format!("listing {}", directory.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"))
        })
        .collect();
    found.sort();
    Ok(found)
}

/// The file name of `path`, lossily.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    use ravana_core::panel::{
        self, COLOURED, Glyphs, NARROWEST, PLAIN, square_glyph, stray_glyphs, visible_width,
    };
    use ravana_core::sheet::Sheet;
    use ravana_pe::Symbol;

    use super::{Census, Imported, layout};
    use crate::guard::WIDEST;

    /// The census's top, down to the row of xmem.dll, as the mockup draws
    /// it: 80 columns wide, without colour, in the square set.
    const HEAD: &str = "\
┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 1.0.0 · census                                                        │
├──────────────────────────────────────────────────────────────────────────────┤
│ game      D:\\Games\\MyDump · the folder ravana.exe is in                      │
│ program   game_scarlett_master.exe and 16 libraries beside it                │
├──────────────────────────────────────────────────────────────────────────────┤
│ »   162  msvcp140.dll                                        beside the game │
│ »    56  kernel32.dll                                                 system │
│ »    54  api-ms-win-crt-math-l1-1-0.dll                               system │
│ »    13  xmem.dll                                                     system │";

    /// The census's last row and its footer, as the mockup draws them,
    /// above the frame's bottom.
    const FOOT: &str = "\
│ »     1  xcrdapi.dll                                                  system │
├──────────────────────────────────────────────────────────────────────────────┤
│ 93 DLLs · 962 functions · 17 images               --list adds every function │";

    /// The row of msvcp140.dll with `--list`, down to its second function,
    /// as the mockup draws it.
    const LISTED: &str = "\
│ »   162  msvcp140.dll                                        beside the game │
│          imported by XboxBvhBuilder.dll · amd_fidelityfx_upscaler_xbox.dll · │
│          concrt140.dll · game_scarlett_master.exe · libHttpClient.GDK.dll ·  │
│          msvcp140_1.dll · msvcp140_2.dll · msvcp140_atomic_wait.dll ·        │
│          vccorlib140.dll                                                     │
│          ??0?$basic_ios@DU?$char_traits@D@std@@@std@@IEAA@XZ                 │
│          ??0?$basic_iostream@DU?$char_traits@D@std@@@std@@QEAA@PEAV?$basic_s │
│          treambuf@DU?$char_traits@D@std@@@1@@Z                               │";

    /// What `count` functions imported from `name` by `importers` look
    /// like, the functions named after `first` and filled out with others.
    fn imported(name: &str, count: usize, importers: &[&str], first: &[&str]) -> Imported {
        let mut symbols: BTreeSet<Symbol> = first
            .iter()
            .map(|name| Symbol::Name((*name).to_owned()))
            .collect();
        let mut filler = 0;
        while symbols.len() < count {
            symbols.insert(Symbol::Name(format!("{name}_{filler:03}")));
            filler += 1;
        }
        Imported {
            name: name.to_owned(),
            symbols,
            importers: importers
                .iter()
                .map(|importer| (*importer).to_owned())
                .collect(),
        }
    }

    /// The reference game's census: its program and sixteen libraries
    /// importing 962 functions from 93 DLLs, the five the mockup shows and
    /// 88 between xmem.dll and xcrdapi.dll.
    fn reference() -> Census {
        let mut imports = BTreeMap::new();
        let mut add = |imported: Imported| {
            imports.insert(imported.name.to_ascii_lowercase(), imported);
        };
        add(imported(
            "msvcp140.dll",
            162,
            &[
                "XboxBvhBuilder.dll",
                "amd_fidelityfx_upscaler_xbox.dll",
                "concrt140.dll",
                "game_scarlett_master.exe",
                "libHttpClient.GDK.dll",
                "msvcp140_1.dll",
                "msvcp140_2.dll",
                "msvcp140_atomic_wait.dll",
                "vccorlib140.dll",
            ],
            &[
                "??0?$basic_ios@DU?$char_traits@D@std@@@std@@IEAA@XZ",
                "??0?$basic_iostream@DU?$char_traits@D@std@@@std@@QEAA@PEAV?$basic_streambuf@DU?$\
                 char_traits@D@std@@@1@@Z",
            ],
        ));
        add(imported(
            "kernel32.dll",
            56,
            &["libHttpClient.GDK.dll"],
            &[],
        ));
        add(imported(
            "api-ms-win-crt-math-l1-1-0.dll",
            54,
            &["game_scarlett_master.exe"],
            &[],
        ));
        add(imported("xmem.dll", 13, &["game_scarlett_master.exe"], &[]));
        add(imported(
            "xcrdapi.dll",
            1,
            &["game_scarlett_master.exe"],
            &[],
        ));
        for between in 0..88 {
            let count = if between < 60 { 8 } else { 7 };
            add(imported(
                &format!("between-{between:02}.dll"),
                count,
                &["game_scarlett_master.exe"],
                &[],
            ));
        }
        Census {
            folder: PathBuf::from(r"D:\Games\MyDump"),
            origin: String::from("the folder ravana.exe is in"),
            program: String::from("game_scarlett_master.exe"),
            libraries: 16,
            imports,
            shipped: BTreeSet::from([String::from("msvcp140.dll")]),
        }
    }

    /// The census is a sheet as the mockups draw it: the game's folder and
    /// program in the header, a row for each DLL, the most functions first,
    /// with where it is on the right, and a footer counting the DLLs, the
    /// functions and the images; with --list each row has its importers
    /// and functions under it, the importers' own spelling kept; every line
    /// is the frame's width at every width a frame takes, coloured or not,
    /// nothing is cut, framed or compact, and the lines for scripts keep a
    /// row a line.
    #[test]
    fn census_sheet() {
        let census = reference();
        let square = |list: bool| -> String {
            layout(&census, list)
                .framed(81, &PLAIN)
                .iter()
                .map(|line| Glyphs::Square.draw(line))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let bottom = panel::bottom(80, &PLAIN)
            .iter()
            .map(|line| Glyphs::Square.draw(line))
            .collect::<Vec<_>>()
            .join("\n");
        let short = square(false);
        assert!(short.starts_with(HEAD), "{short}");
        assert!(short.ends_with(&format!("{FOOT}\n{bottom}")), "{short}");
        assert_eq!(short.lines().count(), 6 + 93 + 5);
        let listed = square(true);
        assert!(listed.contains(LISTED), "{listed}");
        assert!(
            listed.ends_with(&format!(
                "│ 93 DLLs · 962 functions · 17 images                                          │\n\
                 {bottom}"
            )),
            "{listed}"
        );
        for list in [false, true] {
            let sheet = layout(&census, list);
            for width in NARROWEST..=WIDEST {
                for palette in [&COLOURED, &PLAIN] {
                    for line in sheet.framed(width + 1, palette) {
                        assert_eq!(visible_width(&line), width, "{width}: {line}");
                        assert!(!line.contains('…'), "{width}: {line}");
                    }
                }
            }
            for columns in [30, 50, 64] {
                for line in sheet.compact(columns, &PLAIN) {
                    assert!(visible_width(&line) < columns, "{columns}: {line}");
                    assert!(!line.contains('…'), "{columns}: {line}");
                }
            }
            for line in sheet.framed(81, &PLAIN) {
                assert!(
                    Glyphs::Square.draw(&line).chars().all(square_glyph),
                    "{line}"
                );
            }
        }
        let lines = layout(&census, false).lines();
        assert_eq!(lines[0], "RAVANA 1.0.0 · census");
        assert_eq!(
            lines[2],
            r"game      D:\Games\MyDump · the folder ravana.exe is in"
        );
        assert_eq!(lines[5], "»   162  msvcp140.dll  beside the game");
        assert_eq!(
            lines.last().map(String::as_str),
            Some("93 DLLs · 962 functions · 17 images  --list adds every function")
        );
        assert_eq!(stray_glyphs(include_str!("census.rs")), Vec::<char>::new());
    }

    /// The reference game's census, short and with --list, for the guard
    /// over every view.
    pub(crate) fn samples() -> Vec<Sheet> {
        let census = reference();
        vec![layout(&census, false), layout(&census, true)]
    }
}
