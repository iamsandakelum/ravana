//! The root signatures of the game's graphics pipelines as the host lays
//! them out, over the corpus: each graphics pipeline of the pipeline pack
//! by its first stage, the vertex program or the mesh program the geometry
//! slot holds, and its pixel stage where it has one, both found by the
//! digests their containers' `HASH` parts hold among the programs the
//! corpus translated, and laid out from those translations. The row counts
//! the pipelines laid out and those a stage of which has no translation,
//! the spread of their dwords, and those past the 64 a root signature holds,
//! which the device refuses, and those the serializer refuses, which does
//! not count dwords: the runtime drops either's draws. Then
//! their user data's dwords in all, and the constant buffers of their
//! tables' entries laid out as root views and those left to tables of
//! constant views for want of room, which a draw fills afresh.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;

use ravana_graphics::pipeline::root::{Visibility, layout};
use ravana_programs::dxil::container::Kind;
use ravana_programs::emit::translate::HostProgram;
use ravana_programs::pack::{self, Pack, Slot};

/// The dwords a root signature holds at the most.
const MOST_DWORDS: u32 = 64;

/// The dwords from which a root signature is counted as near the most.
const NEAR_DWORDS: u32 = 60;

/// The graphics pipelines of the pack, each once: its first stage's digest
/// and its pixel stage's where it has one.
#[derive(Debug, Default)]
pub(crate) struct Pipelines {
    /// The pipelines' stages.
    stages: BTreeSet<([u8; 16], Option<[u8; 16]>)>,
    /// Whether the archive held a pack.
    found: bool,
}

impl Pipelines {
    /// The graphics pipelines of the pack inside the archive `archive`;
    /// none when it holds no pack.
    pub(crate) fn of(archive: &[u8]) -> Self {
        let mut pipelines = Self::default();
        let Ok(bytes) = pack::find(archive) else {
            return pipelines;
        };
        let Ok(pack) = Pack::parse(&bytes) else {
            return pipelines;
        };
        pipelines.found = true;
        for graphics in pack.graphics() {
            let digest = |wanted: Slot| {
                Slot::ALL
                    .iter()
                    .zip(&graphics.stages)
                    .find(|&(&slot, _)| slot == wanted)
                    .and_then(|(_, stage)| stage.as_ref())
                    .and_then(|stage| pack::stage_digest(stage.metadata))
            };
            if let Some(first) = digest(Slot::Vertex).or_else(|| digest(Slot::Geometry)) {
                pipelines.stages.insert((first, digest(Slot::Pixel)));
            }
        }
        pipelines
    }

    /// The digests of the pixel stages of the pipelines whose first stage
    /// has the digest `first`, each once.
    pub(crate) fn pixels_of(&self, first: [u8; 16]) -> impl Iterator<Item = [u8; 16]> + '_ {
        self.stages
            .range((first, None)..=(first, Some([0xFF; 16])))
            .filter_map(|&(_, pixel)| pixel)
    }

    /// Writes to `out` the row of the pipelines laid out from `kept`, the
    /// translations of the corpus's vertex, mesh and pixel programs by
    /// their digests; nothing where the archive held no pack.
    pub(crate) fn report(&self, out: &mut String, kept: &HashMap<[u8; 16], HostProgram>) {
        if !self.found {
            return;
        }
        let mut dwords = Vec::new();
        let mut missing = 0_u64;
        let mut refused = 0_u64;
        let mut user = 0_u64;
        let mut entries = [0_u64; 2];
        for &(first, pixel) in &self.stages {
            let Some(first) = kept.get(&first) else {
                missing += 1;
                continue;
            };
            let visibility = if first.kind == Kind::Mesh {
                Visibility::Mesh
            } else {
                Visibility::Vertex
            };
            let mut stages = vec![(visibility, first)];
            match pixel.map(|pixel| kept.get(&pixel)) {
                Some(Some(pixel)) => stages.push((Visibility::Pixel, pixel)),
                Some(None) => {
                    missing += 1;
                    continue;
                }
                None => {}
            }
            let laid = layout(&stages, true, false, false);
            dwords.push(laid.dwords());
            refused += u64::from(laid.serialize().is_err());
            for stage in &laid.stages {
                user += stage.user.map_or(0, |(_, words)| u64::from(words));
                for cbv in &stage.table_cbvs {
                    entries[usize::from(cbv.tabled.is_some())] += 1;
                }
            }
        }
        dwords.sort_unstable();
        let at = |share: usize| dwords.get(dwords.len() * share / 100).copied().unwrap_or(0);
        let near = dwords.iter().filter(|&&used| used >= NEAR_DWORDS).count();
        let past = dwords.iter().filter(|&&used| used > MOST_DWORDS).count();
        let _ = writeln!(
            out,
            "pipelines of the pack laid out: {} graphics, {missing} with a stage not translated; root signatures median {} dwords, p99 {}, max {}, {near} at {NEAR_DWORDS} or more, {past} past {MOST_DWORDS}, {refused} the serializer refuses",
            dwords.len(),
            at(50),
            at(99),
            dwords.last().copied().unwrap_or(0),
        );
        let [rooted, tabled] = entries;
        let _ = writeln!(
            out,
            "  their user data {user} dwords in all; table constant buffers {rooted} as root views, {tabled} in tables of constant views"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use ravana_programs::dxil::container::Kind;
    use ravana_programs::emit::program::Finished;
    use ravana_programs::emit::translate::HostProgram;

    use super::Pipelines;

    /// A translation of `kind` reading `user` dwords of user data and
    /// binding nothing else.
    fn program(kind: Kind, user: u32) -> HostProgram {
        HostProgram {
            kind,
            finished: Finished {
                container: Vec::new(),
                user_dwords: user,
                samplers: 0,
                comparisons: 0,
                root_cbvs: Vec::new(),
                root_srvs: Vec::new(),
                root_uavs: Vec::new(),
                structures: Vec::new(),
                copies: Vec::new(),
                wave_size: None,
                inexact: Vec::new(),
                ordered: Vec::new(),
            },
            user_words: Vec::new(),
            sampler_words: Vec::new(),
            static_samplers: Vec::new(),
            views: Vec::new(),
            structures: Vec::new(),
            lift: None,
            listed: Vec::new(),
            list_reads: Some(Vec::new()),
            record_reads: Vec::new(),
            image_reads: Vec::new(),
            effects: None,
        }
    }

    /// Each pipeline is laid out from its stages' translations, a first
    /// stage alone where it has no pixel stage; one a stage of which has no
    /// translation is counted apart; one whose two stages' user data pass
    /// 64 dwords is counted past them, though the serializer, which counts
    /// no dwords, takes it.
    #[test]
    fn lays_out_the_pack_pipelines() {
        let kept = HashMap::from([
            ([1; 16], program(Kind::Mesh, 20)),
            ([2; 16], program(Kind::Pixel, 30)),
            ([3; 16], program(Kind::Vertex, 40)),
        ]);
        let pipelines = Pipelines {
            stages: BTreeSet::from([
                ([1; 16], Some([2; 16])),
                ([3; 16], Some([2; 16])),
                ([3; 16], None),
                ([1; 16], Some([9; 16])),
            ]),
            found: true,
        };
        let mut out = String::new();
        pipelines.report(&mut out, &kept);
        assert_eq!(
            out,
            "pipelines of the pack laid out: 3 graphics, 1 with a stage not translated; root signatures median 50 dwords, p99 70, max 70, 1 at 60 or more, 1 past 64, 0 the serializer refuses\n  their user data 160 dwords in all; table constant buffers 0 as root views, 0 in tables of constant views\n"
        );
        let mut none = String::new();
        Pipelines::default().report(&mut none, &kept);
        assert_eq!(none, String::new());
    }
}
