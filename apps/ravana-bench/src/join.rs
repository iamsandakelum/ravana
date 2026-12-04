//! `ravana-bench join <game folder> <spec cache folder> <out.csv> <spec log>...`:
//! the programs the spec build translated set beside this translator's and
//! the old one's, for gate M1. The spec build's logs name each program of a
//! pipeline they make by the first eight bytes of its container's BLAKE3, and
//! its cache keeps the programs under names derived some other way, each file
//! starting with `VSH1`, the stage and the size; only those twelve bytes are
//! read. So the comparison is of the same set of programs, not program by
//! program: the cache's sizes by stage, beside this translator's and the old
//! one's for the archive's containers the logs name. The report gives, by
//! stage, the count, median, 90th percentile and largest size of each; the
//! CSV has a row a named container: its BLAKE3, the digest of its `HASH`
//! part as the old runtime's logs name programs, its record's name, the
//! stage and the two sizes, none where one was not made.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result, bail};
use ravana_programs::archive::{self, Record};
use ravana_programs::container::{Container, Tag};
use ravana_programs::emit::translate::translate;
use ravana_programs::native::{self, Stage};

use crate::lowering::{card_options, old_size};

/// The game's shader archive, in its folder.
const ARCHIVE: &str = "shaders.rpf";

/// The magic of the spec build's cache files.
const MAGIC: &[u8; 4] = b"VSH1";

/// The stages of the cache files, by their number there.
const STAGES: [&str; 8] = ["ls", "hs", "es", "gs", "vs", "ps", "ms", "cs"];

/// The stages a container is translated from, with the cache's names.
const TRANSLATED: [(Stage, &str); 4] = [
    (Stage::Vs, "vs"),
    (Stage::Ps, "ps"),
    (Stage::Ms, "ms"),
    (Stage::Cs, "cs"),
];

/// Hex digits of a program as the spec build's logs name it.
const NAMED: usize = 16;

/// The sizes of the programs of the spec build's cache in `folder`, by
/// stage.
///
/// # Errors
///
/// Returns an error when the folder cannot be read.
fn cached(folder: &Path) -> Result<BTreeMap<&'static str, Vec<u64>>> {
    let mut found: BTreeMap<&'static str, Vec<u64>> = BTreeMap::new();
    for shelf in
        std::fs::read_dir(folder).with_context(|| format!("reading {}", folder.display()))?
    {
        let Ok(files) = std::fs::read_dir(shelf?.path()) else {
            continue;
        };
        for file in files.flatten() {
            let mut head = [0_u8; 12];
            let read = std::fs::File::open(file.path())
                .and_then(|mut opened| opened.read_exact(&mut head));
            if read.is_err() || &head[..4] != MAGIC {
                continue;
            }
            let word = |at: usize| {
                u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]])
            };
            if let Some(&stage) = usize::try_from(word(4))
                .ok()
                .and_then(|stage| STAGES.get(stage))
            {
                found.entry(stage).or_default().push(u64::from(word(8)));
            }
        }
    }
    Ok(found)
}

/// The programs the spec build's log `text` names in the pipelines it
/// makes: the hex of each in a `shaders=[...]` field, after its stage.
pub(crate) fn named(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for line in text.lines() {
        let Some(at) = line.find("shaders=[") else {
            continue;
        };
        let list = &line[at + "shaders=[".len()..];
        let list = list.split(']').next().unwrap_or_default();
        for program in list.split(", ") {
            if let Some(hex) = program.split_whitespace().last()
                && hex.len() == NAMED
                && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                found.insert(hex.to_ascii_lowercase());
            }
        }
    }
    found
}

/// The digest the `HASH` part of `container` holds, as hex in its byte
/// order, the way the old runtime's logs name programs; empty where it has
/// none.
pub(crate) fn hash_hex(container: &[u8]) -> String {
    Container::parse(container)
        .ok()
        .and_then(|parsed| parsed.hash())
        .map_or_else(String::new, |digest| {
            digest.iter().fold(String::new(), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            })
        })
}

/// One container the spec build's logs name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Joined {
    /// The BLAKE3 of the container, as hex.
    pub(crate) blake3: String,
    /// The digest its `HASH` part holds, as hex.
    pub(crate) digest: String,
    /// The archive record's name.
    pub(crate) name: String,
    /// The stage translated, as the cache names it.
    pub(crate) stage: &'static str,
    /// This translator's size, where it translates the container.
    pub(crate) ours: Option<u64>,
    /// The old translator's, where it translates the container.
    pub(crate) old: Option<u64>,
}

/// The stage translated from `data` and this translator's and the old one's
/// sizes; none for a container without a translated stage.
fn sizes(data: &[u8]) -> Option<(&'static str, Option<u64>, Option<u64>)> {
    let container = Container::parse(data).ok()?;
    let part = [Tag::DXIL, Tag::STAT, Tag::ACCC]
        .into_iter()
        .find_map(|tag| container.part(tag))?;
    let programs = native::programs(part).ok()?;
    let (index, stage) = programs.iter().enumerate().find_map(|(index, program)| {
        TRANSLATED
            .iter()
            .find(|(stage, _)| *stage == program.stage)
            .map(|&(_, name)| (index, name))
    })?;
    let options = card_options();
    let ours = std::panic::catch_unwind(|| translate(data, &options))
        .ok()
        .and_then(Result::ok)
        .map(|program| program.finished.container.len() as u64);
    Some((stage, ours, old_size(data, index)))
}

/// The records `next` hands out whose containers `wanted` names, joined.
fn work(
    records: &[Record<'_>],
    next: &AtomicUsize,
    wanted: &BTreeSet<String>,
    joined: &Mutex<BTreeMap<String, Joined>>,
) {
    while let Some(record) = records.get(next.fetch_add(1, Ordering::Relaxed)) {
        let Ok(container) = record.unpack() else {
            continue;
        };
        let blake3 = blake3::hash(&container).to_hex().to_string();
        if !blake3
            .get(..NAMED)
            .is_some_and(|head| wanted.contains(head))
        {
            continue;
        }
        if joined
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&blake3)
        {
            continue;
        }
        let Some((stage, ours, old)) = sizes(&container) else {
            continue;
        };
        let digest = hash_hex(&container);
        let name = record.name.map_or_else(
            || format!("record at {:#x}", record.offset),
            ToOwned::to_owned,
        );
        joined
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                blake3.clone(),
                Joined {
                    blake3,
                    digest,
                    name,
                    stage,
                    ours,
                    old,
                },
            );
    }
}

/// `bytes` in KiB.
#[expect(
    clippy::cast_precision_loss,
    reason = "program sizes are far below 2^52 bytes"
)]
fn kib(bytes: u64) -> f64 {
    bytes as f64 / 1024.0
}

/// The count, median, 90th percentile and largest of `sizes`, in KiB.
fn spread(mut sizes: Vec<u64>) -> String {
    sizes.sort_unstable();
    let at = |share: usize| {
        sizes
            .get(sizes.len().saturating_sub(1) * share / 100)
            .map_or(0.0, |&size| kib(size))
    };
    format!(
        "{} programs, median {:.1} KiB, p90 {:.1}, max {:.1}",
        sizes.len(),
        at(50),
        at(90),
        sizes.last().map_or(0.0, |&size| kib(size))
    )
}

/// The report of the spec build's `cache` sizes and `joined`, stage by
/// stage and over all stages.
pub(crate) fn report(cache: &BTreeMap<&'static str, Vec<u64>>, joined: &[Joined]) -> String {
    let mut out = String::new();
    let mut stages: BTreeSet<&str> = cache.keys().copied().collect();
    stages.extend(joined.iter().map(|row| row.stage));
    let all = "all";
    for stage in stages.into_iter().chain([all]) {
        let of = |row: &&Joined| stage == all || row.stage == stage;
        let spec: Vec<u64> = cache
            .iter()
            .filter(|(name, _)| stage == all || **name == stage)
            .flat_map(|(_, sizes)| sizes.iter().copied())
            .collect();
        let ours: Vec<u64> = joined
            .iter()
            .filter(of)
            .filter_map(|row| row.ours)
            .collect();
        let old: Vec<u64> = joined.iter().filter(of).filter_map(|row| row.old).collect();
        let _ = writeln!(
            out,
            "{stage}\n  spec build's cache: {}\n  ours, the programs its logs name: {}\n  old translator, the same: {}",
            spread(spec),
            spread(ours),
            spread(old)
        );
    }
    out
}

/// The rows of `joined` as CSV.
pub(crate) fn csv(joined: &[Joined]) -> String {
    let mut out = String::from("blake3,digest,name,stage,our_bytes,old_bytes\n");
    let shown = |size: Option<u64>| size.map_or_else(String::new, |size| size.to_string());
    for row in joined {
        let _ = writeln!(
            out,
            "{},{},{},{},{},{}",
            row.blake3,
            row.digest,
            row.name.replace(',', ";"),
            row.stage,
            shown(row.ours),
            shown(row.old)
        );
    }
    out
}

/// Runs `ravana-bench join` with the arguments after its name.
///
/// # Errors
///
/// Returns an error for arguments it does not take, or a folder or file it
/// cannot read or write.
pub(crate) fn run(args: &[String]) -> Result<()> {
    let [game, cache, out, logs @ ..] = args else {
        bail!("usage: ravana-bench join <game folder> <spec cache folder> <out.csv> <spec log>...");
    };
    if logs.is_empty() {
        bail!("usage: ravana-bench join <game folder> <spec cache folder> <out.csv> <spec log>...");
    }
    let mut wanted = BTreeSet::new();
    for log in logs {
        wanted.extend(named(
            &std::fs::read_to_string(log).with_context(|| format!("reading {log}"))?,
        ));
    }
    let cache = cached(Path::new(cache))?;
    let path = Path::new(game).join(ARCHIVE);
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let records: Vec<Record<'_>> = archive::records(&data).collect();
    let next = AtomicUsize::new(0);
    let joined = Mutex::new(BTreeMap::new());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| work(&records, &next, &wanted, &joined));
        }
    });
    let joined: Vec<Joined> = joined
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_values()
        .collect();
    std::fs::write(out, csv(&joined)).with_context(|| format!("writing {out}"))?;
    print!(
        "the spec build's logs name {} programs, {} containers of the archive\n{}",
        wanted.len(),
        joined.len(),
        report(&cache, &joined)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Joined, csv, hash_hex, named, report};

    /// A named container of `stage` with this translator's and the old
    /// one's sizes.
    fn row(stage: &'static str, ours: Option<u64>, old: Option<u64>) -> Joined {
        Joined {
            blake3: String::from("ab"),
            digest: String::from("cd"),
            name: String::from("A_Program, wrapped"),
            stage,
            ours,
            old,
        }
    }

    /// The logs' pipeline lines name their programs by sixteen hex digits
    /// after the stage; the report gives each side's count and median by
    /// stage and over all; the CSV keeps every row, names made safe and
    /// missing sizes empty.
    #[test]
    fn names_reports_and_writes_rows() {
        let log = "    4.017  INFO   host       host pipeline  shaders=[vertex A59924ecd59ce5dd, pixel a820d0c3bdb59905]\n    5.000  INFO   host       host pipeline  shaders=[compute ebe4e53f031f5249]\n    6.000  INFO   host       something else  shaders=[compute short]";
        let found = named(log);
        assert_eq!(found.len(), 3);
        assert!(found.contains("a59924ecd59ce5dd"));
        let cache = BTreeMap::from([("ps", vec![1024, 3072]), ("cs", vec![2048])]);
        let rows = [
            row("ps", Some(2048), Some(4096)),
            row("cs", None, Some(8192)),
        ];
        let text = report(&cache, &rows);
        assert!(text.contains("ps\n  spec build's cache: 2 programs, median 1.0 KiB"));
        assert!(text.contains("ours, the programs its logs name: 1 programs, median 2.0 KiB"));
        assert!(text.contains("all\n  spec build's cache: 3 programs"));
        let table = csv(&rows);
        assert_eq!(table.lines().count(), 3);
        assert!(table.contains("ab,cd,A_Program; wrapped,cs,,8192"));
    }

    /// A container's digest is the one its `HASH` part holds after the
    /// part's flags, in byte order, not the one in its header; a container
    /// without the part, or no container at all, has none.
    #[test]
    fn digests_come_from_the_hash_part() {
        let container = |parts: &[(&[u8; 4], Vec<u8>)]| {
            let table = 0x20 + 4 * parts.len();
            let total = table + parts.iter().map(|(_, data)| 8 + data.len()).sum::<usize>();
            let mut out = b"DXBC".to_vec();
            out.extend([0xEE; 16]);
            out.extend([1, 0, 0, 0]);
            out.extend(u32::try_from(total).unwrap_or(0).to_le_bytes());
            out.extend(u32::try_from(parts.len()).unwrap_or(0).to_le_bytes());
            let mut offset = table;
            for (_, data) in parts {
                out.extend(u32::try_from(offset).unwrap_or(0).to_le_bytes());
                offset += 8 + data.len();
            }
            for (tag, data) in parts {
                out.extend(*tag);
                out.extend(u32::try_from(data.len()).unwrap_or(0).to_le_bytes());
                out.extend(data);
            }
            out
        };
        let mut hash = vec![0; 4];
        hash.extend(1..=16);
        let with = container(&[(b"SFI0", vec![0; 8]), (b"HASH", hash)]);
        assert_eq!(hash_hex(&with), "0102030405060708090a0b0c0d0e0f10");
        assert_eq!(hash_hex(&container(&[(b"SFI0", vec![0; 8])])), "");
        assert_eq!(hash_hex(b"not a container"), "");
    }
}
