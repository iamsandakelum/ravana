//! The mesh outputs a pixel program never reads: a PC mesh program's
//! output bytes, as the validator counts them, from its signatures and the
//! maxima its validation data gives, none for another kind of program; and
//! what a pipeline pairing a mesh program past the host's 32 KiB with a
//! pixel program leaves out of each, by semantic name and index whatever
//! their case, the system values and what the pixel program reads kept;
//! nothing where the outputs fit or the pixel program reads every
//! arbitrary output.

use super::{OUTPUT_BYTES, Unread, output_bytes, output_size, unread};
use crate::container::Tag;
use crate::dxil::container::{Kind, MeshValidation, Validation, build, validation};
use crate::dxil::signature::{Component, Element, Interpolation, Semantic, part};
use crate::lower::options::LeftOut;

/// An element `name` of `index` and `semantic` at `row`, four floats, its
/// columns `used` read or written.
fn element(name: &str, index: u32, semantic: Semantic, row: u32, used: u8) -> Element {
    Element {
        name: name.to_owned(),
        index,
        semantic,
        component: Component::F32,
        interpolation: Interpolation::Linear,
        rows: 1,
        columns: 4,
        start: Some((row, 0)),
        used,
    }
}

/// The position at row 0, then `TEXCOORD0` to `TEXCOORD<count - 1>` at
/// rows 1 on, the texture coordinates of `read` marked read or written.
fn texcoords(count: u32, read: impl Fn(u32) -> bool) -> Vec<Element> {
    std::iter::once(element("SV_Position", 0, Semantic::Position, 0, 0xF))
        .chain((0..count).map(|index| {
            let used = if read(index) { 0xF } else { 0 };
            element("TEXCOORD", index, Semantic::Arbitrary, index + 1, used)
        }))
        .collect()
}

/// `LAYER0` at `row`, per primitive where a mesh program writes it,
/// marked read or written where `read`.
fn layer(row: u32, read: bool) -> Vec<Element> {
    vec![element(
        "LAYER",
        0,
        Semantic::Arbitrary,
        row,
        if read { 0xF } else { 0 },
    )]
}

/// The PC container of a mesh program of 128 threads writing `outputs` per
/// vertex and `primitives` per primitive, at most `counts` vertices and
/// primitives.
fn mesh_program(outputs: &[Element], primitives: &[Element], counts: [u16; 2]) -> Vec<u8> {
    let data = validation(&Validation {
        kind: Kind::Mesh,
        threads: [128, 1, 1],
        wave_size: None,
        resources: &[],
        inputs: &[],
        outputs,
        primitives,
        writes_special: false,
        sample_frequency: false,
        mesh: Some(MeshValidation {
            group_shared: 0,
            vertices: counts[0],
            primitives: counts[1],
            topology: 2,
        }),
        geometry: None,
    });
    build(&[
        (Tag::OSG1, &part(outputs, false)),
        (Tag::PSG1, &part(primitives, false)),
        (Tag::PSV0, &data),
    ])
}

/// The PC container of a pixel program reading `inputs`.
fn pixel_program(inputs: &[Element]) -> Vec<u8> {
    let data = validation(&Validation {
        kind: Kind::Pixel,
        threads: [0; 3],
        wave_size: None,
        resources: &[],
        inputs,
        outputs: &[],
        primitives: &[],
        writes_special: false,
        sample_frequency: false,
        mesh: None,
        geometry: None,
    });
    build(&[(Tag::ISG1, &part(inputs, true)), (Tag::PSV0, &data)])
}

/// The console container of a mesh program writing `outputs` and
/// `primitives`.
fn console_mesh(outputs: &[Element], primitives: &[Element]) -> Vec<u8> {
    build(&[
        (Tag::OSG1, &part(outputs, false)),
        (Tag::PSG1, &part(primitives, false)),
    ])
}

/// The console container of a pixel program reading `inputs`.
fn console_pixel(inputs: &[Element]) -> Vec<u8> {
    build(&[(Tag::ISG1, &part(inputs, true))])
}

/// What the pipeline pairing a mesh program writing the position, 20
/// texture coordinates and a layer, at most `counts` vertices and
/// primitives, with a pixel program declaring the same names, the
/// coordinates in capitals or not and the layer after them, and reading
/// those `read` holds and the layer where `layered`, leaves out.
fn paired(counts: [u16; 2], read: impl Fn(u32) -> bool + Copy, layered: bool) -> Option<Unread> {
    let outputs = texcoords(20, |_| true);
    let primitives = layer(0, true);
    let mut inputs = texcoords(20, read);
    inputs.extend(layer(21, layered));
    for (place, input) in inputs.iter_mut().enumerate() {
        if place % 2 == 1 {
            input.name = input.name.to_ascii_lowercase();
        }
    }
    unread(
        &console_mesh(&outputs, &primitives),
        &mesh_program(&outputs, &primitives, counts),
        &console_pixel(&inputs),
        &pixel_program(&inputs),
    )
}

/// The places `first` to `last` as a mask.
const fn places(first: u32, last: u32) -> u64 {
    (u64::MAX >> (63 - last)) & !((1 << first) - 1)
}

/// Output bytes count each count rounded up to 32 vertices or primitives,
/// four bytes a component: 84 per-vertex components and one per-primitive
/// at 128 come to 43,520 bytes, at 100 and 33 to 43,264; a pixel program
/// or bytes that are no container have none.
#[test]
fn counts_output_bytes_as_the_validator() {
    let outputs = texcoords(20, |_| true);
    let primitives = vec![Element {
        columns: 1,
        ..layer(0, true)[0].clone()
    }];
    assert_eq!(output_size([84, 1], [128, 128]), 43_520);
    assert_eq!(
        output_bytes(&mesh_program(&outputs, &primitives, [128, 128])),
        Some(43_520)
    );
    assert_eq!(
        output_bytes(&mesh_program(&outputs, &primitives, [100, 33])),
        Some(4 * (84 * 128 + 64))
    );
    assert_eq!(output_bytes(&pixel_program(&outputs)), None);
    assert_eq!(output_bytes(b"no container"), None);
}

/// A mesh program past 32 KiB paired with a pixel program reading
/// `TEXCOORD0` to `TEXCOORD3` and not the layer leaves out `TEXCOORD4` to
/// `TEXCOORD19` and the layer, by places in its own signatures, and the
/// pixel program the inputs of the same names, written in lowercase or
/// not; the position, which the pixel program does not read, stays. Each
/// leaves out nothing of the other's lists.
#[test]
fn leaves_out_what_the_pixel_program_never_reads() {
    let found = paired([128, 128], |index| index < 4, false).unwrap();
    assert_eq!(found.bytes, 4 * (84 + 4) * 128);
    assert_eq!(
        found.mesh,
        LeftOut {
            elements: places(5, 20),
            primitives: 1,
        }
    );
    assert_eq!(
        found.pixel,
        LeftOut {
            elements: places(5, 21),
            primitives: 0,
        }
    );
    let layered = paired([128, 128], |index| index < 4, true).unwrap();
    assert_eq!(layered.mesh.primitives, 0);
    assert_eq!(layered.pixel.elements, places(5, 20));
}

/// Nothing is left out where the mesh program's outputs fit 32 KiB, at
/// most 64 vertices and primitives, nor where the pixel program reads
/// every texture coordinate and the layer.
#[test]
fn leaves_out_nothing_where_it_fits_or_all_is_read() {
    assert!(output_size([84, 4], [64, 64]) <= OUTPUT_BYTES);
    assert_eq!(paired([64, 64], |index| index < 4, false), None);
    assert_eq!(paired([128, 128], |_| true, true), None);
}

/// A mask holds the places of its bits up to the 64th, and keys with 16
/// hex digits that tell the two lists apart.
#[test]
fn masks_hold_places_and_keys() {
    let mask = places(3, 63);
    assert!(LeftOut::leaves(mask, 3) && LeftOut::leaves(mask, 63));
    assert!(!LeftOut::leaves(mask, 2) && !LeftOut::leaves(mask, 64));
    let elements = LeftOut {
        elements: 0b10,
        primitives: 0,
    };
    let primitives = LeftOut {
        elements: 0,
        primitives: 0b10,
    };
    assert!(LeftOut::NONE.is_none() && !elements.is_none());
    assert_eq!(elements.key().len(), 16);
    assert_ne!(elements.key(), primitives.key());
}

/// An output whose name a pixel program's input past the 64th place has
/// stays, as that input cannot be left out: a pixel program declaring a
/// layer and 63 other inputs before its texture coordinates leaves the mesh
/// program's outputs whole where it reads the layer, and only the layer out
/// of both where it does not.
#[test]
fn keeps_outputs_whose_inputs_have_no_place() {
    let outputs = texcoords(20, |_| true);
    let primitives = layer(0, true);
    let pixel = |layered: bool| {
        let mut inputs = layer(0, layered);
        inputs.extend((1..64).map(|index| element("PAD", index, Semantic::Arbitrary, index, 0xF)));
        inputs.extend((0..20).map(|index| {
            let used = if index < 4 { 0xF } else { 0 };
            element("TEXCOORD", index, Semantic::Arbitrary, 64 + index, used)
        }));
        unread(
            &console_mesh(&outputs, &primitives),
            &mesh_program(&outputs, &primitives, [128, 128]),
            &console_pixel(&inputs),
            &pixel_program(&inputs),
        )
    };
    assert_eq!(pixel(true), None);
    let found = pixel(false).unwrap();
    assert_eq!(
        found.mesh,
        LeftOut {
            elements: 0,
            primitives: 1,
        }
    );
    assert_eq!(
        found.pixel,
        LeftOut {
            elements: 1,
            primitives: 0,
        }
    );
}
