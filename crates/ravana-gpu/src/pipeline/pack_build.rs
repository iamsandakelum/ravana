//! Builds the game's own pipelines through the device's deserialize calls,
//! when `RAVANA_GAME_DIR` names the dump: a sample of each kind always,
//! and the whole pack when asked for.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ravana_shader::pack::{self, Pack};
use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;
use windows::core::{GUID, Interface};

use super::make::Pipeline;
use super::{
    PipelineState, deserialize_compute, deserialize_graphics, library, pipeline_of, workers,
};

/// A deserialize call of the device.
type Call = unsafe extern "system" fn(*mut c_void, *const u8, *const GUID, *mut *mut c_void) -> i32;

/// The game's pipeline pack, when `RAVANA_GAME_DIR` names the dump.
fn game_pack() -> Option<Vec<u8>> {
    let directory = std::env::var_os("RAVANA_GAME_DIR")?;
    let archive = std::fs::read(std::path::Path::new(&directory).join("shaders.rpf")).ok()?;
    pack::find(&archive).ok()
}

/// The address and size of `bytes` as a description's pair.
fn pair(bytes: &[u8]) -> [u64; 2] {
    [bytes.as_ptr() as u64, bytes.len() as u64]
}

/// The `DeserializeGraphicsPipelineStateX` description of `record`.
fn graphics_words(record: &pack::Graphics<'_>) -> [u64; 33] {
    let mut words = [0_u64; 33];
    words[1..3].copy_from_slice(&pair(record.packet));
    words[3..5].copy_from_slice(&pair(record.metadata));
    for (slot, stage) in record.stages.iter().enumerate() {
        if let Some(stage) = stage {
            words[5 + 4 * slot..7 + 4 * slot].copy_from_slice(&pair(stage.code));
            words[7 + 4 * slot..9 + 4 * slot].copy_from_slice(&pair(stage.metadata));
        }
    }
    words
}

/// The `DeserializeComputePipelineStateX` description of `record`.
fn compute_words(record: &pack::Compute<'_>) -> [u64; 9] {
    let mut words = [0_u64; 9];
    words[1..3].copy_from_slice(&pair(record.packet));
    words[3..5].copy_from_slice(&pair(record.metadata));
    words[5..7].copy_from_slice(&pair(record.stage.code));
    words[7..9].copy_from_slice(&pair(record.stage.metadata));
    words
}

/// What became of a set of the game's pipelines.
#[derive(Debug, Default)]
struct Tally {
    /// Built.
    built: usize,
    /// Declined at the call.
    declined: usize,
    /// Refused, by reason.
    refused: BTreeMap<String, usize>,
}

/// Makes the pipeline of each description in `words` through `call`,
/// then waits for every one; what became of them.
fn deserialize_all<const N: usize>(call: Call, words: &[[u64; N]]) -> Tally {
    let iid = ID3D12PipelineState::IID;
    let mut tally = Tally::default();
    let mut made: Vec<(*mut c_void, Arc<Pipeline>)> = Vec::new();
    for description in words {
        let mut object: *mut c_void = std::ptr::null_mut();
        let result = unsafe {
            call(
                std::ptr::null_mut(),
                description.as_ptr().cast(),
                &raw const iid,
                &raw mut object,
            )
        };
        match unsafe { pipeline_of(object) } {
            Some(pipeline) if result == 0 => made.push((object, Arc::clone(pipeline))),
            _ => tally.declined += 1,
        }
    }
    for (object, pipeline) in made {
        match pipeline.wait() {
            Ok(_) => tally.built += 1,
            Err(why) => *tally.refused.entry(why.to_string()).or_default() += 1,
        }
        unsafe { crate::object::release::<PipelineState>(object) };
    }
    tally
}

/// A sample of each kind of the game's pipelines builds on this PC, and
/// every one's register image decodes. Skipped without the dump or a
/// Direct3D 12 device.
#[test]
fn pack_pipelines_build() {
    let Some(bytes) = game_pack() else {
        return;
    };
    let pack = Pack::parse(&bytes).unwrap();
    let Some(_card) = crate::host::card() else {
        return;
    };
    let _ = library::wait();
    let compute: Vec<_> = pack
        .compute()
        .take(24)
        .map(|record| compute_words(&record))
        .collect();
    let with = |slot: usize| -> Vec<[u64; 33]> {
        pack.graphics()
            .filter(|record| record.stages[slot].is_some())
            .take(24)
            .map(|record| graphics_words(&record))
            .collect()
    };
    let tallies = [
        deserialize_all(deserialize_compute, &compute),
        deserialize_all(deserialize_graphics, &with(1)),
        deserialize_all(deserialize_graphics, &with(2)),
    ];
    for tally in &tallies {
        assert!(tally.built > 0, "{tally:?}");
        assert_eq!(tally.declined, 0, "{tally:?}");
        assert!(
            tally
                .refused
                .keys()
                .all(|reason| !reason.starts_with("the description")),
            "{tally:?}"
        );
    }
}

/// Every pipeline of the game's pack, built through the deserialize
/// calls: how many build, and why the rest do not. Run with
/// `--ignored`; `RAVANA_PIPELINE_WORKERS` sets the workers.
#[test]
#[ignore = "builds every pipeline of the game's pack, which takes minutes"]
#[expect(clippy::print_stderr, reason = "the report is what the run is for")]
fn aot_builds_pack() {
    let Some(bytes) = game_pack() else {
        return;
    };
    let pack = Pack::parse(&bytes).unwrap();
    let Some(_card) = crate::host::card() else {
        return;
    };
    let started = Instant::now();
    let _ = library::wait();
    let indexed = started.elapsed();
    let compute: Vec<_> = pack
        .compute()
        .map(|record| compute_words(&record))
        .collect();
    let graphics: Vec<_> = pack
        .graphics()
        .map(|record| graphics_words(&record))
        .collect();
    let started = Instant::now();
    let compute = deserialize_all(deserialize_compute, &compute);
    let graphics = deserialize_all(deserialize_graphics, &graphics);
    let taken: Duration = started.elapsed();
    eprintln!("index {indexed:?} · build {taken:?}");
    eprintln!("{}", workers::summary());
    for (name, tally) in [("compute", compute), ("graphics", graphics)] {
        let refused: usize = tally.refused.values().sum();
        eprintln!(
            "{name}: {} built · {refused} refused · {} declined",
            tally.built, tally.declined
        );
        let mut reasons: Vec<_> = tally.refused.into_iter().collect();
        reasons.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        for (reason, count) in reasons {
            eprintln!("  {count:>6}  {reason}");
        }
    }
}
