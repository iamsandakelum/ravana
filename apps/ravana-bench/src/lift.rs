//! `ravana-bench lift <game folder>`: the programs the lift lists, found in
//! the shader archive by key, each translated for this machine's card with
//! the lift on and with it off: what the lift did, the structure views its
//! queries trace, whether the validator takes the program, and its size.
//! With `RAVANA_BENCH_LIST` naming a folder, each listed program's machine
//! code is written there as a listing, `<key>.txt`, and so is that of each
//! program whose key `RAVANA_BENCH_KEYS` names, a comma list of 16 hex
//! digits each.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result};

use crate::lowering::card_options;
use ravana_d3d::sign_dxil;
use ravana_programs::archive::{self, Record};
use ravana_programs::container::{Container, Tag};
use ravana_programs::emit::translate::{HostProgram, translate_lifted};
use ravana_programs::lift::{self, Lift, Lifted};
use ravana_programs::{isa, native};

/// The game's shader archive, in its folder.
const ARCHIVE: &str = "shaders.rpf";

/// Finds the listed programs in the archive, translates each both ways and
/// prints what came of it.
///
/// # Errors
///
/// Returns an error when the archive cannot be read.
pub(crate) fn run(game_dir: &Path) -> Result<()> {
    let path = game_dir.join(ARCHIVE);
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let records: Vec<Record<'_>> = archive::records(&data).collect();
    let extra: Vec<u64> = std::env::var("RAVANA_BENCH_KEYS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|key| u64::from_str_radix(key.trim(), 16).ok())
        .collect();
    let next = AtomicUsize::new(0);
    let found: Mutex<BTreeMap<u64, Vec<u8>>> = Mutex::new(BTreeMap::new());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(record) = records.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let Ok(container) = record.unpack() else {
                        continue;
                    };
                    let key = lift::key(&container);
                    if lift::listed(key) || extra.contains(&key) {
                        found
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(key, container);
                    }
                }
            });
        }
    });
    let found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    if let Some(folder) = std::env::var_os("RAVANA_BENCH_LIST") {
        for key in &extra {
            if let Some(container) = found.get(key) {
                write_listing(Path::new(&folder), *key, container);
            }
        }
    }
    let options = card_options();
    let mut out = String::new();
    let (mut lifted, mut walks, mut valid) = (0_usize, 0_u32, 0_usize);
    let keys: Vec<u64> = lift::keys().collect();
    for key in &keys {
        let Some(container) = found.get(key) else {
            let _ = writeln!(out, "{key:016x}: not in the archive");
            continue;
        };
        let plain = translate_lifted(container, &options, Lift::Off).0;
        let made = translate_lifted(container, &options, Lift::On).0;
        let size = |program: &HostProgram| {
            f64::from(u32::try_from(program.finished.container.len()).unwrap_or(u32::MAX)) / 1024.0
        };
        let plain_size = plain.as_ref().map_or(0.0, size);
        let line = match &made {
            Ok(program) => {
                let lift = match &program.lift {
                    Some(Lifted::Walks(count)) => {
                        lifted += 1;
                        walks += count;
                        format!("{count} walks lifted")
                    }
                    Some(Lifted::Kept(why)) => format!("kept its walks: {why}"),
                    None => String::from("not lifted"),
                };
                let views: Vec<String> = program
                    .structures
                    .iter()
                    .map(|view| format!("t{}={}/{}", view.register, view.slot, view.dword))
                    .collect();
                let checked = match sign_dxil(&program.finished.container) {
                    Some(Ok(_)) => {
                        valid += 1;
                        String::from("validator passes")
                    }
                    Some(Err(messages)) => format!("validator refuses: {}", first_line(&messages)),
                    None => String::from("no validator"),
                };
                format!(
                    "{lift}; structures [{}]; {checked}; {:.1} KiB (walks kept {plain_size:.1} KiB)",
                    views.join(" "),
                    size(program)
                )
            }
            Err(error) => format!("does not translate: {error}"),
        };
        let _ = writeln!(out, "{key:016x}: {line}");
        if let Some(folder) = std::env::var_os("RAVANA_BENCH_LIST") {
            write_listing(Path::new(&folder), *key, container);
        }
    }
    let _ = writeln!(
        out,
        "lift: {lifted} of {} listed programs lifted, {walks} walks as host ray queries, {valid} validated",
        keys.len()
    );
    print!("{out}");
    Ok(())
}

/// Writes the listing of the machine code of the program the container
/// `data`, of key `key`, is translated from into `folder`; nothing where
/// it cannot be had.
fn write_listing(folder: &Path, key: u64, data: &[u8]) {
    let Ok(container) = Container::parse(data) else {
        return;
    };
    let Some(part) = container
        .part(Tag::DXIL)
        .or_else(|| container.part(Tag::ACCC))
    else {
        return;
    };
    let Ok(programs) = native::programs(part) else {
        return;
    };
    for program in programs {
        if let Ok(text) = isa::listing(&program.patched_code(), program.wave64) {
            let _ = std::fs::write(folder.join(format!("{key:016x}.txt")), text);
            return;
        }
    }
}

/// The first line of the validator's `messages` holding an error.
fn first_line(messages: &str) -> &str {
    messages
        .lines()
        .find(|line| line.contains("error"))
        .or_else(|| messages.lines().next())
        .unwrap_or("")
}
