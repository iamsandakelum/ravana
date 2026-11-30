//! Tests of requests: the layout, zlib, BCPack against tables of uniform
//! models, and a replay of recorded BCPack requests against the dump.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ravana_formats::bcpack::{TABLES_BYTES, TABLES_FILE, Tables};
use zlib_rs::{DeflateConfig, ReturnCode, compress_bound, compress_slice};

use super::{
    BCPACK, E_NOTIMPL, INVALID_DATA, MEMORY_SOURCE, PAGE_DESTINATION, Request, Scratch, ZLIB,
    carry_out, execute, inflate,
};

/// A BCPack stream of one BC4 block for the uniform tables: endpoints 10
/// and -3, pixel `p` at position `p mod 8` along the line.
const STREAM: [u8; 104] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x04, 0x04, 0x03, 0x03, 0x03, 0x03,
    0x01, 0x01, 0x01, 0x01, 0x40, 0x40, 0x40, 0x40, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x14, 0x05, 0x20, 0x68, 0xB0, 0xF8, 0x02, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x03, 0x03, 0x03, 0x03, 0x40, 0x40, 0x40, 0x40, 0x00, 0x00, 0x00, 0x00,
    0x20, 0x68, 0xB0, 0xF8, 0x00, 0x00, 0x00, 0x00,
];

/// The block [`STREAM`] unpacks to.
const BLOCK: [u8; 8] = [0x8A, 0x7D, 0xD0, 0x58, 0x3F, 0xD0, 0x58, 0x3F];

/// Source bytes a replay reads at most, its requests spread over the
/// record.
const REPLAY_BUDGET: u64 = 16 << 20;

/// Tables of uniform models and rank tables that pass residuals through.
#[expect(
    clippy::unnecessary_wraps,
    reason = "it stands in for the imported tables"
)]
fn uniform() -> Option<&'static Tables> {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    Some(TABLES.get_or_init(|| {
        let mut bytes = Vec::with_capacity(TABLES_BYTES);
        for model in 0..128_u32 {
            let group = model / 16;
            for bucket in 0..9 {
                let frequency: u16 = if bucket < group + 2 {
                    1 << (15 - group)
                } else {
                    0
                };
                bytes.extend(frequency.to_le_bytes());
            }
        }
        let pairs: Vec<u8> = (0..64_u8)
            .map(|value| (value & 7) | (value >> 3 & 7) << 4)
            .collect();
        bytes.extend(0..=255_u8);
        bytes.extend(&pairs);
        bytes.extend(0..=255_u8);
        bytes.extend(&pairs);
        bytes.extend(&pairs);
        bytes.resize(TABLES_BYTES, 0);
        Tables::parse(&bytes).unwrap()
    }))
}

/// No tables, as before they are imported.
fn none() -> Option<&'static Tables> {
    None
}

/// The imported tables in Ravana's home.
fn imported() -> Option<&'static Tables> {
    static TABLES: OnceLock<Option<Tables>> = OnceLock::new();
    TABLES
        .get_or_init(|| {
            let home = std::env::var_os("RAVANA_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("LOCALAPPDATA").map(|base| Path::new(&base).join("Ravana"))
                })?;
            let bytes = std::fs::read(home.join("data").join(TABLES_FILE)).ok()?;
            Tables::parse(&bytes).ok()
        })
        .as_ref()
}

/// A request of `options` from the memory `source` to `out`, with
/// `intermediate` bytes between its stages.
fn request(options: u64, source: &[u8], out: &mut [u8], intermediate: u32) -> Request {
    Request {
        options: options | MEMORY_SOURCE,
        destination: out.as_mut_ptr().cast(),
        page_offset: 0,
        destination_size: u32::try_from(out.len()).unwrap(),
        source: source.as_ptr().cast(),
        offset: 0,
        source_size: u32::try_from(source.len()).unwrap(),
        intermediate_size: intermediate,
        tag: 0,
        name: std::ptr::null(),
    }
}

/// The request is the console's 0x48 bytes.
#[test]
fn layout() {
    assert_eq!(size_of::<Request>(), 0x48);
}

/// A zlib stream inflates; damage is reported.
#[test]
fn inflates_zlib() {
    let packed = [
        0x78, 0x9C, 0xCB, 0x48, 0xCD, 0xC9, 0xC9, 0x07, 0x00, 0x06, 0x2C, 0x02, 0x15,
    ];
    let mut out = [0_u8; 16];
    assert_eq!(inflate(&packed, &mut out), Ok(5));
    assert_eq!(&out[..5], b"hello");
    assert!(inflate(&packed[..6], &mut out).is_err());
}

/// A memory-to-memory zlib request writes its destination.
#[test]
fn memory_request() {
    let packed: [u8; 13] = [
        0x78, 0x9C, 0xCB, 0x48, 0xCD, 0xC9, 0xC9, 0x07, 0x00, 0x06, 0x2C, 0x02, 0x15,
    ];
    let mut out = [0_u8; 5];
    execute(
        &request(ZLIB, &packed, &mut out, 0),
        &mut Scratch::default(),
    )
    .unwrap();
    assert_eq!(&out, b"hello");
}

/// A BC4 request unpacks into its destination.
#[test]
fn bcpack_requests_unpack_into_the_destination() {
    let mut out = [0_u8; 8];
    let request = request(4 << 1, &STREAM, &mut out, 0);
    carry_out(&request, &mut Scratch::default(), uniform).unwrap();
    assert_eq!(out, BLOCK);
}

/// A request that is zlib and BCPack inflates into its intermediate room
/// first, then unpacks.
#[test]
fn zlib_then_bcpack() {
    let mut room = vec![0_u8; compress_bound(STREAM.len())];
    let (deflated, code) = compress_slice(&mut room, &STREAM, DeflateConfig::default());
    assert_eq!(code, ReturnCode::Ok);
    let mut out = [0_u8; 8];
    let request = request(ZLIB | 4 << 1, deflated, &mut out, 256);
    carry_out(&request, &mut Scratch::default(), uniform).unwrap();
    assert_eq!(out, BLOCK);
}

/// BC2, requests made before the tables are imported, and damaged
/// streams fail.
#[test]
fn bcpack_needs_its_tables_a_format_and_whole_data() {
    let mut out = [0_u8; 8];
    let mut scratch = Scratch::default();
    let early = request(4 << 1, &STREAM, &mut out, 0);
    assert_eq!(carry_out(&early, &mut scratch, none), Err(E_NOTIMPL));
    let bc2 = request(2 << 1, &STREAM, &mut out, 0);
    assert_eq!(carry_out(&bc2, &mut scratch, uniform), Err(E_NOTIMPL));
    let damaged = request(4 << 1, &STREAM[..20], &mut out, 0);
    assert_eq!(
        carry_out(&damaged, &mut scratch, uniform),
        Err(INVALID_DATA)
    );
}

/// Replays the BCPack requests of the record `RAVANA_STORAGE_RECORD` names
/// against the dump `RAVANA_GAME_DIR` names, with the imported tables:
/// every request from a file unpacks.
#[test]
#[expect(clippy::print_stderr, reason = "the tally is what the run is for")]
fn replays_recorded_requests() {
    let (Some(record), Some(game)) = (
        std::env::var_os("RAVANA_STORAGE_RECORD"),
        std::env::var_os("RAVANA_GAME_DIR"),
    ) else {
        return;
    };
    assert!(imported().is_some(), "the BCPack tables are not imported");
    let text = std::fs::read_to_string(record).unwrap();
    let lines: Vec<Vec<&str>> = text
        .lines()
        .map(|line| line.split('\t').collect())
        .collect();
    let files: Vec<&Vec<&str>> = lines
        .iter()
        .filter(|fields| fields[5] != "memory")
        .collect();
    let total: u64 = files
        .iter()
        .map(|fields| fields[2].parse::<u64>().unwrap())
        .sum();
    let stride = usize::try_from(total / REPLAY_BUDGET + 1).unwrap();
    let mut tally: BTreeMap<String, [u64; 4]> = BTreeMap::new();
    let mut failures = Vec::new();
    let mut scratch = Scratch::default();
    for fields in files.iter().step_by(stride) {
        let options = u64::from_str_radix(fields[0].trim_start_matches("0x"), 16).unwrap();
        let [offset, size, intermediate, room] = [1, 2, 3, 4].map(|at| fields[at].parse().unwrap());
        let mut source = vec![0; usize::try_from(size).unwrap()];
        let mut file = File::open(Path::new(&game).join(fields[5])).unwrap();
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.read_exact(&mut source).unwrap();
        let mut out = vec![0_u8; usize::try_from(room).unwrap()];
        let options = options & !(PAGE_DESTINATION | MEMORY_SOURCE);
        let replayed = request(
            options,
            &source,
            &mut out,
            u32::try_from(intermediate).unwrap(),
        );
        let result = carry_out(&replayed, &mut scratch, imported);
        let zlib = if options & ZLIB == 0 { "" } else { " zlib" };
        let kind = format!("BC{}{zlib}", (options & BCPACK) >> 1);
        let entry = tally.entry(kind).or_default();
        entry[0] += 1;
        entry[1] += size;
        entry[2] += room;
        if let Err(code) = result {
            entry[3] += 1;
            failures.push(format!("{} {code:#010x}", fields.join(" ")));
        }
    }
    eprintln!(
        "{} requests recorded, {} from memory; every {stride} replayed",
        lines.len(),
        lines.len() - files.len()
    );
    for (kind, [count, size, room, failed]) in &tally {
        eprintln!(
            "  {kind:<10} {count:>6} requests {size:>11} B packed {room:>11} B out {failed:>4} failed"
        );
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
