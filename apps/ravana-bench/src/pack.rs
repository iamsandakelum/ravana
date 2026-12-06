//! `ravana-bench pack <game folder>`: the graphics pipelines the shader
//! archive's pipeline pack ships, read as a warm reads them: how many
//! records there are, how many have every state's description found and
//! from where, how many have every stage's container found in the archive
//! by its digest, how many make a creation stream, and how long each part
//! took.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use ravana_programs::archive;
use ravana_programs::pack::states::{Named, Source};
use ravana_programs::pack::{self, Pack, effects, stream};

/// The game's shader archive, in its folder.
const ARCHIVE: &str = "shaders.rpf";

/// Reads the pack and prints what came of it.
///
/// # Errors
///
/// Returns an error when the archive cannot be read or holds no pack.
pub(crate) fn run(game_dir: &Path) -> Result<()> {
    let path = game_dir.join(ARCHIVE);
    let started = Instant::now();
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let read = started.elapsed();
    let unpacking = Instant::now();
    let bytes = pack::find(&data).map_err(|error| anyhow!("no pipeline pack: {error}"))?;
    let pack = Pack::parse(&bytes).map_err(|error| anyhow!("the pipeline pack: {error}"))?;
    let unpacked = unpacking.elapsed();
    let reading = Instant::now();
    let effects = effects::states(&data);
    let effects_read = reading.elapsed();
    let naming = Instant::now();
    let named = Named::find(&pack, &effects);
    let naming = naming.elapsed();
    let indexing = Instant::now();
    let containers: HashMap<[u8; 16], archive::Record<'_>> = archive::records(&data)
        .filter_map(|record| record.hash_digest().map(|digest| (digest, record)))
        .collect();
    let indexed = indexing.elapsed();
    let mut found_by: BTreeMap<Source, usize> = BTreeMap::new();
    for place in named.sources.values() {
        *found_by.entry(*place).or_default() += 1;
    }
    let (mut records, mut all_named, mut paired, mut streams) = (0, 0, 0, 0);
    let mut missing: BTreeMap<stream::Unnamed, usize> = BTreeMap::new();
    for record in pack.graphics() {
        records += 1;
        if named.names(&record) {
            all_named += 1;
        }
        let digests = stream::digests(&record);
        if digests
            .first
            .is_some_and(|digest| containers.contains_key(&digest))
            && digests
                .pixel
                .is_none_or(|digest| containers.contains_key(&digest))
        {
            paired += 1;
        }
        match stream::stream(&record, &named, &[], false, None) {
            Ok(_) => streams += 1,
            Err(why) => *missing.entry(why).or_default() += 1,
        }
    }
    println!(
        "pack: {records} graphics records, {} compute; {} effects' state lists, {} containers by digest",
        pack.counts().compute,
        effects.len(),
        containers.len()
    );
    println!(
        "pack: states named {} depth-stencil, {} rasteriser, {} blend, found by {found_by:?}",
        named.depth.len(),
        named.raster.len(),
        named.blend.len()
    );
    println!(
        "pack: {all_named} records with every state named, {streams} streams, missing {missing:?}; {paired} with every stage's container found"
    );
    println!(
        "pack: read {:.2} s, pack unpacked {:.2} s, effects {:.2} s, states named {:.2} s, containers indexed {:.2} s",
        read.as_secs_f64(),
        unpacked.as_secs_f64(),
        effects_read.as_secs_f64(),
        naming.as_secs_f64(),
        indexed.as_secs_f64()
    );
    Ok(())
}
