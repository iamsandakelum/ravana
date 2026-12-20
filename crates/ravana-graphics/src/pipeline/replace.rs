//! Programs of Ravana's own in place of the translator's code for title
//! programs, chosen by a program's short hash and stage
//! ([`ravana_programs::replace`]): the built-in ones, on a host whose view
//! heap they were written for, unless `RAVANA_REPLACE=0` leaves them out,
//! each the variant the translator's switches ask for where they ask for
//! one ([`ravana_programs::replace::variant`]); and the compiled ones of
//! the folder `RAVANA_SHADER_REPLACE` names, `<short>.<stage>.dxil`, read
//! once at the first translation and taken before the built-in ones
//! whatever that switch says, to try a program without building Ravana
//! again. A replacement takes its translation's place as the program is
//! translated, after the translation is made or found among those kept,
//! only where it binds nothing the translation does not declare, runs the
//! translation's group and, for a built-in one, was written against the
//! interface the translation declares; said either way.
//! `RAVANA_SHADER_SAVE` writes each translation as it came, which a
//! replacement can start from.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use ravana_core::switches::{Flag, Rule, Text};
use ravana_programs::emit::translate::{HostProgram, Options};
use ravana_programs::replace::{self, Key, Replacement};

#[cfg(test)]
mod tests;

/// The folder of compiled replacements taken before the built-in ones.
static FOLDER: Text = Text::new("RAVANA_SHADER_REPLACE");

/// Whether the built-in replacements take their translations' place: on
/// unless `0`.
static BUILT_INS: Flag = Flag::new("RAVANA_REPLACE", Rule::OnUnlessZero);

/// Replacements by short hash and stage.
type Found = HashMap<Key, Replacement>;

/// The built-in replacements by short hash and stage, and the define of a
/// variant: none for the plain ones.
type BuiltIns = HashMap<(Key, Option<&'static str>), Replacement>;

/// `program`, the translation for a host told `options` of the program of
/// `stage` whose short hash is `short`, with its code replaced where a
/// replacement is found that fits it; said either way.
pub fn apply(stage: &str, short: &str, program: HostProgram, options: &Options) -> HostProgram {
    match find(stage, short, options) {
        Some(replacement) => fitted(stage, short, program, replacement),
        None => program,
    }
}

/// `program` with `replacement`'s code in place of its own where the
/// replacement binds only what it declares, runs its group and was written
/// against its interface, else `program` as it is; said either way.
fn fitted(
    stage: &str,
    short: &str,
    program: HostProgram,
    replacement: &Replacement,
) -> HostProgram {
    if let Some(bound) = replace::undeclared(&program, replacement) {
        tracing::warn!(target: "pipelines", stage, hash = short, from = %replacement.from, binds = %replace::described(&bound), declared = %program.interface(), "a shader's replacement binds what its translation does not declare: the translation is used");
        return program;
    }
    if let Some((asked, given)) = replace::other_group(&program, replacement) {
        tracing::warn!(target: "pipelines", stage, hash = short, from = %replacement.from, threads = ?given, translation = ?asked, "a shader's replacement runs other threads in a group than its translation: the translation is used");
        return program;
    }
    if let Some(declared) = replace::other_interface(&program, replacement) {
        tracing::warn!(target: "pipelines", stage, hash = short, from = %replacement.from, written_against = replacement.interface.as_deref().unwrap_or_default(), %declared, "a shader's replacement was written against another translation than the one made now: the translation is used");
        return program;
    }
    tracing::info!(target: "pipelines", stage, hash = short, from = %replacement.from, bytes = replacement.container.len(), digest_set = replacement.digest_set, declared = %program.interface(), "a shader's code is a replacement");
    replace::swapped(program, replacement)
}

/// Whether a replacement is found for the program of `stage` whose short
/// hash is `short` on a host told `options`, whether or not it fits the
/// translation.
pub fn replaced(stage: &str, short: &str, options: &Options) -> bool {
    find(stage, short, options).is_some()
}

/// The replacement for the program of `stage` whose short hash is
/// `short` on a host told `options`: the folder's, else the built-in one.
fn find(stage: &str, short: &str, options: &Options) -> Option<&'static Replacement> {
    chosen(
        (stage, short),
        options,
        BUILT_INS.on(),
        folder(),
        built_in(),
    )
}

/// The replacement for the program of stage and short hash `named` on a
/// host told `options`, from `folder` first, else from `built_in` when
/// `built_ins` and the host takes the built-in one: its view heap the one
/// they were written for and the replacement's own switch, where it has
/// one, on; the variant the options ask for where they ask for one.
fn chosen<'a>(
    (stage, short): (&str, &str),
    options: &Options,
    built_ins: bool,
    folder: &'a Found,
    built_in: &'a BuiltIns,
) -> Option<&'a Replacement> {
    let key = (short.to_owned(), replace::stage_name(stage)?);
    if let Some(found) = folder.get(&key) {
        return Some(found);
    }
    (built_ins && replace::takes(options, short))
        .then(|| built_in.get(&(key, replace::variant(options, short))))
        .flatten()
}

/// The replacements of the folder `RAVANA_SHADER_REPLACE` names, read
/// once; none without one.
fn folder() -> &'static Found {
    static READ: OnceLock<Found> = OnceLock::new();
    READ.get_or_init(|| {
        FOLDER
            .get()
            .map_or_default(|folder| read_folder(Path::new(folder)))
    })
}

/// The built-in replacements and their variants, read once; those refused
/// said.
fn built_in() -> &'static BuiltIns {
    static READ: OnceLock<BuiltIns> = OnceLock::new();
    READ.get_or_init(|| {
        let mut found = BuiltIns::new();
        for entry in replace::BUILT_IN {
            match replace::read_built_in(entry) {
                Ok((key, replacement)) => {
                    found.insert((key, None), replacement);
                }
                Err(why) => refused(&format!("{}.{}.dxil", entry.0, entry.1), &why),
            }
        }
        for variant in replace::VARIANTS {
            let &(define, (short, stage, ..)) = variant;
            match replace::read_variant(variant) {
                Ok((key, replacement)) => {
                    found.insert((key, Some(define)), replacement);
                }
                Err(why) => refused(&format!("{short}.{stage}.{define}.dxil"), &why),
            }
        }
        found
    })
}

/// The replacements in `folder`, every file named `<short>.<stage>.dxil`
/// read and checked; said with those refused.
fn read_folder(folder: &Path) -> Found {
    let mut found = Found::new();
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(target: "pipelines", folder = %folder.display(), %error, "the folder of shader replacements cannot be read: none of it is used");
            return found;
        }
    };
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "dxil")
        })
        .collect();
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        let made = std::fs::read(&path)
            .map_err(|error| format!("unreadable: {error}"))
            .and_then(|bytes| replace::read(&name, bytes, path.display().to_string()));
        match made {
            Ok((key, replacement)) => {
                found.insert(key, replacement);
            }
            Err(why) => refused(&name, &why),
        }
    }
    tracing::info!(target: "pipelines", folder = %folder.display(), usable = found.len(), "shader replacements read from a folder");
    found
}

/// Says the replacement file `name` is refused, and why.
fn refused(name: &str, why: &str) {
    tracing::warn!(target: "pipelines", file = name, why, "a shader replacement is refused");
}
