//! The mesh programs past the PC's 32 KiB over the corpus, each by its
//! short hash, its output bytes and its record's name, with the pixel
//! programs the pipeline pack pairs it with. While
//! `RAVANA_MESH_UNREAD_OUTPUTS` is on, as in play, each pair is translated
//! as the runtime takes it, the mesh program without the outputs its pixel
//! program never reads and the pixel program without its inputs of those
//! names, and both forms go through the validator: the pairs whose mesh
//! form fits and those still past the cap are counted, with those whose
//! pixel program reads every output that could go and the forms that do
//! not translate, each pair's mesh form's bytes listed, and the forms'
//! bytes folded into a digest of their own, so the corpus's digest stays
//! the plain translations'.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_d3d::sign_dxil;
use ravana_programs::archive::Record;
use ravana_programs::emit::translate::{Options, translate_ranked};
use ravana_programs::emit::unread::{OUTPUT_BYTES, output_bytes, unread};
use ravana_programs::lower::options::LeftOut;

use crate::corpus::workers;
use crate::lowering::card_options;
use crate::pipelines::Pipelines;

/// A mesh program the validator finds past the output cap, as the corpus
/// translated it.
#[derive(Debug, Clone)]
pub(crate) struct Capped {
    /// Its key, the first 16 hex digits of its container's BLAKE3.
    pub(crate) short: String,
    /// Its record's name.
    pub(crate) name: String,
    /// Its container.
    pub(crate) data: Vec<u8>,
    /// Its translation's container.
    pub(crate) program: Vec<u8>,
}

/// What the validator says of a form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// It passes.
    Pass,
    /// It fails.
    Fail,
    /// No validator could check it.
    Unchecked,
}

impl Verdict {
    /// What the validator says of the PC container `program`.
    fn of(program: &[u8]) -> Self {
        match sign_dxil(program) {
            Some(Ok(_)) => Self::Pass,
            Some(Err(_)) => Self::Fail,
            None => Self::Unchecked,
        }
    }
}

/// What a pair of a mesh program past the cap and a pixel program came to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// Not translated, the switch at 0.
    Whole,
    /// The pixel program's container was not found, or does not translate.
    Missing,
    /// The pixel program reads every output that could go.
    Read,
    /// A form does not translate, and why.
    Refused(String),
    /// Both forms made: the mesh form's output bytes, and what the
    /// validator says of the mesh form and of the pixel form, where the
    /// pixel program declares what goes.
    Made(u32, [Option<Verdict>; 2]),
}

/// A pair's pixel program's short hash, what the pair came to and the
/// digest of its forms' bytes.
type Paired = (String, Outcome, [u8; 16]);

/// The first 16 bytes of the BLAKE3 of `bytes`.
fn digest(bytes: &[u8]) -> [u8; 16] {
    let mut digest = [0; 16];
    digest.copy_from_slice(&blake3::hash(bytes).as_bytes()[..16]);
    digest
}

/// `bytes` in lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The translation of the container `data` with `options` told the
/// signature elements `left_out` leaves out, its PC container; why not.
fn left_out_form(data: &[u8], options: &Options, left_out: LeftOut) -> Result<Vec<u8>, String> {
    let mut told = *options;
    told.switches.left_out = left_out;
    translate_ranked(data, &told)
        .0
        .map(|program| program.finished.container)
        .map_err(|error| error.to_string())
}

/// What the pair of `mesh` with the pixel program of the container
/// `pixel` comes to with `options`, translated where `on`, and the digest
/// of its forms' bytes.
fn pair(mesh: &Capped, pixel: &[u8], options: &Options, on: bool) -> (Outcome, [u8; 16]) {
    let mut folded = [0; 16];
    if !on {
        return (Outcome::Whole, folded);
    }
    let Ok(plain) = translate_ranked(pixel, options).0 else {
        return (Outcome::Missing, folded);
    };
    let Some(found) = unread(&mesh.data, &mesh.program, pixel, &plain.finished.container) else {
        return (Outcome::Read, folded);
    };
    let mesh_form = match left_out_form(&mesh.data, options, found.mesh) {
        Ok(form) => form,
        Err(why) => return (Outcome::Refused(why), folded),
    };
    let pixel_form = if found.pixel.is_none() {
        None
    } else {
        match left_out_form(pixel, options, found.pixel) {
            Ok(form) => Some(form),
            Err(why) => return (Outcome::Refused(why), folded),
        }
    };
    for form in std::iter::once(&mesh_form).chain(&pixel_form) {
        for (into, byte) in folded.iter_mut().zip(digest(form)) {
            *into ^= byte;
        }
    }
    let after = output_bytes(&mesh_form).unwrap_or(u32::MAX);
    let verdicts = [
        Some(Verdict::of(&mesh_form)),
        pixel_form.as_deref().map(Verdict::of),
    ];
    (Outcome::Made(after, verdicts), folded)
}

/// Every pair of `meshes`, by their digests, with the pixel programs the
/// pack's `pipelines` pair them with, worked on every core: each pixel
/// program's container unpacked from its record among `records`, which
/// `places` finds by its digest, and what the pair came to, translated
/// where `on`.
fn pairs(
    (records, places): (&[Record<'_>], &HashMap<[u8; 16], usize>),
    meshes: &BTreeMap<[u8; 16], Capped>,
    pipelines: &Pipelines,
    on: bool,
) -> BTreeMap<([u8; 16], [u8; 16]), Paired> {
    let wanted: Vec<([u8; 16], [u8; 16])> = meshes
        .keys()
        .flat_map(|&mesh| pipelines.pixels_of(mesh).map(move |pixel| (mesh, pixel)))
        .collect();
    let options = card_options();
    let next = AtomicUsize::new(0);
    let made = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..workers() {
            scope.spawn(|| {
                while let Some(&(mesh, pixel)) = wanted.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let container = places
                        .get(&pixel)
                        .and_then(|&at| records.get(at))
                        .and_then(|record| record.unpack().ok());
                    let paired = match (meshes.get(&mesh), container) {
                        (Some(capped), Some(data)) => {
                            let short = blake3::hash(&data).to_hex()[..16].to_string();
                            let (outcome, folded) = pair(capped, &data, &options, on);
                            (short, outcome, folded)
                        }
                        _ => (hex(&pixel[..8]), Outcome::Missing, [0; 16]),
                    };
                    made.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert((mesh, pixel), paired);
                }
            });
        }
    });
    made.into_inner().unwrap_or_else(PoisonError::into_inner)
}

/// The counts of the pairs `made`: the forms made of meshes and of pixel
/// programs, the validator's passes, fails and forms unchecked, the pairs
/// fitting and still past the cap, those whose pixel program reads every
/// output that could go, those refused and those whose pixel program is
/// missing.
fn counts(made: &BTreeMap<([u8; 16], [u8; 16]), Paired>) -> [usize; 10] {
    let mut counts = [0; 10];
    for (_, outcome, _) in made.values() {
        match outcome {
            Outcome::Made(after, verdicts) => {
                counts[0] += 1;
                counts[1] += usize::from(verdicts[1].is_some());
                for verdict in verdicts.iter().flatten() {
                    let slot = match verdict {
                        Verdict::Pass => 2,
                        Verdict::Fail => 3,
                        Verdict::Unchecked => 4,
                    };
                    counts[slot] += 1;
                }
                counts[5 + usize::from(*after > OUTPUT_BYTES)] += 1;
            }
            Outcome::Read => counts[7] += 1,
            Outcome::Refused(_) => counts[8] += 1,
            Outcome::Missing => counts[9] += 1,
            Outcome::Whole => {}
        }
    }
    counts
}

/// Writes to `out` the rows of the mesh programs past the cap `meshes`,
/// by their digests, with the pixel programs the pack's `pipelines` pair
/// them with, found among `records` by `places`: each pair translated
/// without what its pixel program never reads where the switch is on as in
/// play, the counts, the digest of the forms' bytes, and a row for each
/// mesh program.
pub(crate) fn report(
    out: &mut String,
    (records, places): (&[Record<'_>], &HashMap<[u8; 16], usize>),
    meshes: &BTreeMap<[u8; 16], Capped>,
    pipelines: &Pipelines,
) {
    let on = ravana_graphics::pipeline::unread::on();
    let made = pairs((records, places), meshes, pipelines, on);
    let paired = meshes
        .keys()
        .filter(|&&mesh| made.keys().any(|&(of, _)| of == mesh))
        .count();
    let _ = writeln!(
        out,
        "mesh programs past the output cap {}: {paired} paired with a pixel program by the pipeline pack in {} pairs, {} in no pair",
        meshes.len(),
        made.len(),
        meshes.len() - paired
    );
    if on {
        let [
            meshes_made,
            pixels_made,
            pass,
            fail,
            unchecked,
            fitting,
            over,
            read,
            refused,
            missing,
        ] = counts(&made);
        let _ = writeln!(
            out,
            "  without the outputs their pixel programs never read: {meshes_made} mesh and {pixels_made} pixel forms, validator {pass} pass, {fail} fail, {unchecked} unchecked; {fitting} pairs fit, {over} still past the cap; {read} whose pixel program reads every output that could go, {refused} refused, {missing} whose pixel program is missing"
        );
        let folded = made.values().fold([0_u8; 16], |mut sum, (_, _, folded)| {
            for (into, byte) in sum.iter_mut().zip(folded) {
                *into ^= byte;
            }
            sum
        });
        let _ = writeln!(out, "  their forms' bytes digest {}", hex(&folded));
    } else {
        let _ = writeln!(
            out,
            "  every pair keeps its outputs whole: RAVANA_MESH_UNREAD_OUTPUTS is 0"
        );
    }
    for (&mesh, capped) in meshes {
        let pixels: Vec<String> = made
            .range((mesh, [0; 16])..=(mesh, [0xFF; 16]))
            .map(|(_, (short, outcome, _))| match outcome {
                Outcome::Made(after, _) => format!("{short} {after}"),
                Outcome::Whole => short.clone(),
                Outcome::Read => format!("{short} reads them all"),
                Outcome::Refused(why) => format!("{short} refused: {why}"),
                Outcome::Missing => format!("{short} missing"),
            })
            .collect();
        let _ = writeln!(
            out,
            "  {} {} bytes {}: {}",
            capped.short,
            output_bytes(&capped.program).unwrap_or(0),
            capped.name,
            if pixels.is_empty() {
                String::from("no pair")
            } else {
                pixels.join(", ")
            }
        );
    }
}
