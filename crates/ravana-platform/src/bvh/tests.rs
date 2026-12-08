use std::ptr::{null, null_mut};

use ravana_graphics::rays::{Geometry as Held, Holds, HostSizes, Shape};
use ravana_graphics::structures::{Inputs as Read, Instances, Refusal};

use super::layout::{
    ARRAY, Batched, Build, Geometry, Inputs, Postbuild, Prebuild, TOP_LEVEL, TRIANGLES, Triangles,
};
use super::{
    S_OK, answers, build, build_batched, check_build, check_result, construct, copy, destruct,
    exports, jobs, prebuild, rehydrate, rehydrate_from, rehydrate_now,
};

/// The address of `value`, as the game's descriptions hold addresses.
fn address<T>(value: *const T) -> u64 {
    u64::try_from(value.expose_provenance()).unwrap()
}

/// What a prebuild of `inputs` tells.
fn told(inputs: &Inputs) -> Prebuild {
    let mut out = Prebuild::default();
    unsafe { prebuild(null_mut(), inputs, null(), &raw mut out) };
    out
}

/// Triangles with `indices` from an index buffer, none when 0, and
/// `vertices`.
fn triangles(indices: u32, vertices: u32) -> Geometry {
    Geometry {
        kind: TRIANGLES,
        flags: 1,
        triangles: Triangles {
            index_format: if indices == 0 { 0 } else { 42 },
            index_count: indices,
            vertex_count: vertices,
            ..Triangles::default()
        },
    }
}

/// Case 13 of spec 15: on a device without DXR, a bottom level of two
/// geometries of 600 and 401 triangles is told 132,352 bytes (128 x 1,001
/// and 4,096, up to a multiple of 256) with 256 of scratch for a build and
/// an update, and a top level of 37 instances 11,264.
#[test]
fn prebuild_without_dxr() {
    let geometries = [triangles(1_800, 700), triangles(0, 1_203)];
    let bottom = Inputs {
        kind: 1,
        flags: 0,
        count: 2,
        layout: ARRAY,
        descriptions: address(geometries.as_ptr()),
    };
    assert_eq!(
        told(&bottom),
        Prebuild {
            result: 132_352,
            scratch: 256,
            update: 256,
        }
    );
    let top = Inputs {
        kind: TOP_LEVEL,
        count: 37,
        ..Inputs::default()
    };
    assert_eq!(told(&top).result, 11_264);
}

/// Case 14 of spec 15: a batched build of one element asking for the
/// compacted (A), current (B), serialized (C) and tools' (D) sizes finds
/// them written when the call returns: A and B the told size, C the told
/// size and 64 more with no bottom levels, D the told size; nothing else
/// is written and the list, never touched, may be null.
#[test]
fn batched_builds_answer_at_once() {
    let mut slots = vec![u64::MAX; 6];
    let base = slots.as_mut_ptr();
    let slot = |index: usize| address(base.wrapping_add(index));
    let asked = [
        Postbuild {
            destination: slot(0),
            kind: 0,
            pad: 0,
        },
        Postbuild {
            destination: slot(1),
            kind: 3,
            pad: 0,
        },
        Postbuild {
            destination: slot(2),
            kind: 2,
            pad: 0,
        },
        Postbuild {
            destination: slot(4),
            kind: 1,
            pad: 0,
        },
    ];
    let element = Batched {
        build: Build {
            destination: 0x10_0000,
            inputs: Inputs {
                kind: TOP_LEVEL,
                count: 37,
                ..Inputs::default()
            },
            ..Build::default()
        },
        postbuild_count: 4,
        postbuild: address(asked.as_ptr()),
        ..Batched::default()
    };
    unsafe { build_batched(null_mut(), null_mut(), 1, &raw const element) };
    let written: Vec<u64> = (0..6)
        .map(|index| unsafe { base.wrapping_add(index).read() })
        .collect();
    assert_eq!(written, [11_264, 11_264, 11_328, 0, 11_264, u64::MAX]);
    drop(slots);
}

/// A single build answers its sizes as a batched one does.
#[test]
fn single_builds_answer_at_once() {
    let mut slot = u64::MAX;
    let asked = Postbuild {
        destination: address(&raw mut slot),
        kind: 0,
        pad: 0,
    };
    let described = Build {
        inputs: Inputs {
            kind: TOP_LEVEL,
            count: 37,
            ..Inputs::default()
        },
        ..Build::default()
    };
    unsafe {
        build(
            null_mut(),
            null_mut(),
            &raw const described,
            1,
            &raw const asked,
        );
    }
    assert_eq!(unsafe { (&raw const slot).read_volatile() }, 11_264);
}

/// Case 15 of spec 15: without host structures, both rehydrates, the
/// processor's and the checks succeed and record nothing, and a copy does
/// nothing, with null lists.
#[test]
fn rehydrates_and_copies_do_nothing() {
    let described = Build::default();
    let source = 0_u64;
    assert_eq!(
        unsafe {
            rehydrate_from(
                null_mut(),
                null_mut(),
                1,
                &raw const described,
                &raw const source,
            )
        },
        S_OK
    );
    assert_eq!(
        unsafe { rehydrate(null_mut(), null_mut(), 1, &raw const described) },
        S_OK
    );
    assert_eq!(
        rehydrate_now(null_mut(), null_mut(), &raw const described),
        S_OK
    );
    assert_eq!(check_build(null_mut(), &raw const described), S_OK);
    copy(null_mut(), null_mut(), 0x10_0000, 0x20_0000, 1);
    check_result(null_mut(), null_mut(), &raw const described);
}

/// The constructor zeroes the game's 24-byte object and gives it back,
/// and the destructor zeroes it, the bytes past it untouched.
#[test]
fn the_object_is_zeroed() {
    let mut object = [0xAA_u8; 32];
    let this = object.as_mut_ptr();
    assert_eq!(unsafe { construct(this, null_mut(), 1) }, this);
    let after: Vec<u8> = (0..32)
        .map(|index| unsafe { this.wrapping_add(index).read() })
        .collect();
    assert_eq!(after[..24], [0; 24]);
    assert_eq!(after[24..], [0xAA; 8]);
    unsafe { this.write_bytes(0x55, 24) };
    unsafe { destruct(this) };
    assert_eq!(unsafe { this.read() }, 0);
}

/// An array of three geometry pointers with a null second keeps three
/// places, the second empty, and the size counts the other two alone.
#[test]
fn pointer_arrays_keep_places() {
    let first = triangles(30, 12);
    let third = triangles(0, 9);
    let pointers = [address(&raw const first), 0, address(&raw const third)];
    let inputs = Inputs {
        kind: 1,
        flags: 0x40,
        count: 3,
        layout: 1,
        descriptions: address(pointers.as_ptr()),
    };
    let shape = unsafe { answers::shape(&inputs) };
    assert_eq!(
        shape.holds,
        Holds::Geometries(vec![
            Some(Held::Triangles {
                indices: 30,
                vertices: 12
            }),
            None,
            Some(Held::Triangles {
                indices: 0,
                vertices: 9
            }),
        ])
    );
    assert_eq!(answers::formula(&shape), 5_888);
}

/// A shape's sizes are told once and then remembered, whatever the host
/// answers later; with no answer, the formula's size and 256 bytes of
/// scratch for a build and an update.
#[test]
fn sizes_are_remembered() {
    let shape = Shape {
        flags: 0x5EED_0000,
        holds: Holds::Instances(3),
    };
    let sized = |result| HostSizes {
        result,
        scratch: 1 << 20,
        update: 4_096,
    };
    assert_eq!(
        answers::told_by(&shape, |_| Some(sized(70_144))),
        sized(70_144)
    );
    assert_eq!(
        answers::told_by(&shape, |_| Some(sized(256))),
        sized(70_144)
    );
    let other = Shape {
        flags: 0x5EED_0001,
        holds: Holds::Instances(3),
    };
    let formula = HostSizes {
        result: 4_864,
        scratch: 256,
        update: 256,
    };
    assert_eq!(answers::told_by(&other, |_| None), formula);
}

/// Where the host answers a shape, a prebuild of it tells the host's own
/// scratch for a build and for an update beside its size, so the game's
/// batching by the scratch it holds paces its builds; where it answers
/// none, spec 15 case 13's 256 bytes stay.
#[test]
fn prebuild_tells_the_hosts_scratch() {
    let geometries = [triangles(3_003, 1_111)];
    let inputs = Inputs {
        kind: 1,
        flags: 0,
        count: 1,
        layout: ARRAY,
        descriptions: address(geometries.as_ptr()),
    };
    let host = HostSizes {
        result: 300_032,
        scratch: 1 << 20,
        update: 4_096,
    };
    assert_eq!(
        answers::told_by(&unsafe { answers::shape(&inputs) }, |_| Some(host)),
        host
    );
    assert_eq!(
        told(&inputs),
        Prebuild {
            result: 300_032,
            scratch: 1 << 20,
            update: 4_096,
        }
    );
}

/// All twelve exports are served, each under its own name.
#[test]
fn twelve_exports() {
    let mut names: Vec<&str> = exports().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names.len(), 12);
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 12);
}

/// A bottom level's job reads its triangles at the call, each transform's
/// 48 bytes with them, the stride's low 15 bits and the corner swap of
/// bit 15 apart; a build's span is the size told for its shape, a
/// rehydrate's the least a structure takes.
#[test]
fn jobs_read_triangles() {
    let transform: [u8; 48] = std::array::from_fn(|index| u8::try_from(index).unwrap());
    let mut first = triangles(36, 20);
    first.triangles.transform = address(transform.as_ptr());
    first.triangles.vertex_format = 6;
    first.triangles.stride = 0x800C;
    first.triangles.vertex_buffer = 0x5000;
    first.triangles.index_buffer = 0x6000;
    let second = triangles(0, 9);
    let geometries = [first, second];
    let build = Build {
        destination: 0x9000_0000,
        inputs: Inputs {
            kind: 1,
            flags: 0x21,
            count: 2,
            layout: ARRAY,
            descriptions: address(geometries.as_ptr()),
        },
        source: 0x9000_0000,
        scratch: 0,
    };
    let job = unsafe { jobs::job(&build, false) };
    assert_eq!(job.destination, 0x9000_0000);
    assert_eq!(job.flags, 0x21);
    assert_eq!(job.source, 0x9000_0000);
    assert_eq!(
        job.span,
        answers::told(&unsafe { answers::shape(&build.inputs) })
    );
    let Ok(Read::Bottom(read)) = job.inputs else {
        panic!("{:?}", job.inputs);
    };
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].transform, Some(transform));
    assert_eq!((read[0].stride, read[0].swap), (12, true));
    assert_eq!(
        (read[0].index_format, read[0].indices, read[0].vertices),
        (42, 36, 20)
    );
    assert_eq!(
        (read[0].vertex_buffer, read[0].index_buffer),
        (0x5000, 0x6000)
    );
    assert_eq!(
        (read[1].transform, read[1].swap, read[1].index_format),
        (None, false, 0)
    );
    assert_eq!(unsafe { jobs::job(&build, true) }.span, 256);
}

/// Boxes, and a null place among pointers to geometries, are refused;
/// a top level reads its instances, laid out one after another or as
/// pointers to them, and an empty one none.
#[test]
fn jobs_refuse_boxes_and_read_instances() {
    let boxes = Geometry {
        kind: 1,
        ..Geometry::default()
    };
    let bottom = |layout, descriptions| Inputs {
        kind: 1,
        flags: 0,
        count: 1,
        layout,
        descriptions,
    };
    assert_eq!(
        jobs::read(&bottom(ARRAY, address(&raw const boxes))),
        Err(Refusal::Boxes)
    );
    let pointers = [0_u64];
    assert_eq!(
        jobs::read(&bottom(1, address(pointers.as_ptr()))),
        Err(Refusal::Unreadable)
    );
    let instances: [[u8; 64]; 2] = [[7; 64], [9; 64]];
    let top = Inputs {
        kind: TOP_LEVEL,
        flags: 0,
        count: 2,
        layout: ARRAY,
        descriptions: address(instances.as_ptr()),
    };
    let laid = Instances {
        at: address(instances.as_ptr()),
        count: 2,
        read: Vec::new(),
    };
    assert_eq!(jobs::read(&top), Ok(Read::Top(laid)));
    let pointed = [
        address(&raw const instances[1]),
        address(&raw const instances[0]),
    ];
    let by_pointer = Inputs {
        layout: 1,
        descriptions: address(pointed.as_ptr()),
        ..top
    };
    let apart = Instances {
        at: 0,
        count: 2,
        read: vec![instances[1], instances[0]],
    };
    assert_eq!(jobs::read(&by_pointer), Ok(Read::Top(apart)));
    let empty = Inputs {
        count: 0,
        descriptions: 0,
        ..top
    };
    assert_eq!(jobs::read(&empty), Ok(Read::Top(Instances::default())));
}
