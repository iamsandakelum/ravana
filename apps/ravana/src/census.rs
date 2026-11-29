//! `ravana census`: what the game executable and the DLLs beside it import.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ravana_core::Config;
use ravana_pe::{Image, Symbol};
use ravana_title::manifest;

/// What every image imports from one DLL.
#[derive(Debug, Default)]
struct Imported {
    /// Imported functions.
    symbols: BTreeSet<Symbol>,
    /// File names of the images that import from it.
    importers: BTreeSet<String>,
}

/// The census as text: one line per imported DLL, and every function with `list`.
///
/// # Errors
///
/// Returns an error when the game folder is not configured or an image
/// cannot be read or parsed.
pub(crate) fn render(config: &Config, list: bool) -> Result<String> {
    let directory = config
        .game_dir
        .as_deref()
        .context("no game folder configured: pass --game-dir")?;
    let executable = manifest::read(directory)?.executable;
    let shipped = dlls_in(directory)?;
    let mut images = vec![directory.join(&executable)];
    images.extend(shipped.iter().cloned());
    let mut imports: BTreeMap<String, Imported> = BTreeMap::new();
    for path in &images {
        gather(path, &mut imports)?;
    }
    let shipped_names: BTreeSet<String> = shipped
        .iter()
        .map(|path| file_name(path).to_ascii_lowercase())
        .collect();
    Ok(format_census(images.len(), &imports, &shipped_names, list))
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
        entry.importers.insert(importer.clone());
        entry
            .symbols
            .extend(module.symbols.into_iter().map(|import| import.symbol));
    }
    Ok(())
}

/// The census table, largest DLLs first.
fn format_census(
    image_count: usize,
    imports: &BTreeMap<String, Imported>,
    shipped: &BTreeSet<String>,
    list: bool,
) -> String {
    let total: usize = imports
        .values()
        .map(|imported| imported.symbols.len())
        .sum();
    let mut rows: Vec<(&String, &Imported)> = imports.iter().collect();
    rows.sort_by(|a, b| b.1.symbols.len().cmp(&a.1.symbols.len()).then(a.0.cmp(b.0)));
    let mut out = format!(
        "{image_count} images import {total} functions from {} DLLs\n\n",
        rows.len()
    );
    for (dll, imported) in rows {
        let origin = if shipped.contains(dll) {
            "beside the game"
        } else {
            "system"
        };
        let importers: Vec<&str> = imported.importers.iter().map(String::as_str).collect();
        let _ = writeln!(
            out,
            "{:>5}  {dll:<52} {origin:<16} {}",
            imported.symbols.len(),
            importers.join(", ")
        );
        if list {
            for symbol in &imported.symbols {
                let _ = match symbol {
                    Symbol::Name(name) => writeln!(out, "         {name}"),
                    Symbol::Ordinal(ordinal) => writeln!(out, "         #{ordinal}"),
                };
            }
        }
    }
    out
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
