//! Ray queries in the programs Ravana writes: a program that traces one
//! ray a thread through the structure bound at `t0` and stores what its
//! query committed is taken by the validator, and on a card with ray
//! tracing finds the triangle a ray crosses and misses with a ray beside
//! it.

use super::container::{self, BoundResource, Kind, Validation};
use super::op::{Operation, properties};
use super::tests::signed;
use super::{Binary, Bound, Cast, Entry, Module};
use crate::container::Tag;

/// The body of a program whose thread `id` traces a ray from
/// `(0.25 + 1.75 × id, 0.25, -1)` along `+z`, from 0 to 10, through the
/// structure at `t0`, and stores at byte `id × 8` of the raw buffer at `u0`
/// its query's committed status and distance; its entry function.
fn tracing_body(module: &mut Module) -> super::Value {
    let int = module.int(32);
    let bit = module.int(1);
    let byte = module.int(8);
    let float = module.float();
    let void = module.void();
    let handle = module.handle_type();
    let binding = module.binding_type();
    let props = module.properties_type();
    let main = module.entry("main");
    let entry = module.block();
    let walk = module.block();
    let done = module.block();
    let from_binding = module.operation(
        Operation::CreateHandleFromBinding,
        void,
        handle,
        &[binding, int, bit],
    );
    let annotate = module.operation(Operation::AnnotateHandle, void, handle, &[handle, props]);
    let thread = module.operation(Operation::ThreadId, int, int, &[int]);
    let allocate = module.operation(Operation::AllocateRayQuery, void, int, &[int]);
    let trace = module.operation(
        Operation::RayQueryTraceRayInline,
        void,
        void,
        &[
            int, handle, int, int, float, float, float, float, float, float, float, float,
        ],
    );
    let proceed = module.operation(Operation::RayQueryProceed, bit, bit, &[int]);
    let status = module.operation(Operation::RayQueryCommittedStatus, int, int, &[int]);
    let distance = module.operation(Operation::RayQueryCommittedRayT, float, float, &[int]);
    let store = module.operation(
        Operation::RawBufferStore,
        int,
        void,
        &[handle, int, int, int, int, int, int, byte, int],
    );
    let zero = module.i32(0);
    let no = module.bool(false);
    let structure_range = {
        let class = module.i8(0);
        module.aggregate(binding, &[zero, zero, zero, class])
    };
    let output_range = {
        let class = module.i8(1);
        module.aggregate(binding, &[zero, zero, zero, class])
    };
    let bound = module.call_operation(
        entry,
        from_binding,
        Operation::CreateHandleFromBinding,
        &[structure_range, zero, no],
    );
    let structure_kind = module.i32(properties::ACCELERATION_STRUCTURE);
    let structure_props = module.aggregate(props, &[structure_kind, zero]);
    let structure = module.call_operation(
        entry,
        annotate,
        Operation::AnnotateHandle,
        &[bound, structure_props],
    );
    let bound = module.call_operation(
        entry,
        from_binding,
        Operation::CreateHandleFromBinding,
        &[output_range, zero, no],
    );
    let output_kind = module.i32(properties::RAW_BUFFER | properties::WRITABLE);
    let output_props = module.aggregate(props, &[output_kind, zero]);
    let output = module.call_operation(
        entry,
        annotate,
        Operation::AnnotateHandle,
        &[bound, output_props],
    );
    let id = module.call_operation(entry, thread, Operation::ThreadId, &[zero]);
    let across = module.cast(entry, Cast::UiToFp, id, float);
    let step = module.f32(1.75_f32.to_bits());
    let quarter = module.f32(0.25_f32.to_bits());
    let moved = module.binary(entry, Binary::FMul, across, step);
    let x = module.binary(entry, Binary::FAdd, moved, quarter);
    let flags = module.i32(0);
    let mask = module.i32(0xFF);
    let query = module.call_operation(entry, allocate, Operation::AllocateRayQuery, &[flags]);
    let [behind, none, ahead, far] =
        [-1.0_f32, 0.0, 1.0, 10.0].map(|value| module.f32(value.to_bits()));
    module.call_operation(
        entry,
        trace,
        Operation::RayQueryTraceRayInline,
        &[
            query, structure, flags, mask, x, quarter, behind, none, none, none, ahead, far,
        ],
    );
    module.jump(entry, walk);
    let more = module.call_operation(walk, proceed, Operation::RayQueryProceed, &[query]);
    module.branch(walk, more, walk, done);
    let committed =
        module.call_operation(done, status, Operation::RayQueryCommittedStatus, &[query]);
    let t = module.call_operation(done, distance, Operation::RayQueryCommittedRayT, &[query]);
    let t_bits = module.cast(done, Cast::Bitcast, t, int);
    let three = module.i32(3);
    let offset = module.binary(done, Binary::Shl, id, three);
    let undef = module.undef(int);
    let both = module.i8(3);
    let four = module.i32(4);
    module.call_operation(
        done,
        store,
        Operation::RawBufferStore,
        &[
            output, offset, undef, committed, t_bits, undef, undef, both, four,
        ],
    );
    module.ret(done);
    main
}

/// The tracing program of 64 threads a group, as a container.
fn tracing_program() -> Vec<u8> {
    let mut module = Module::new();
    let main = tracing_body(&mut module);
    let int = module.int(32);
    let structure_type = module.structure(Some("struct.RaytracingAccelerationStructure"), &[int]);
    let output_type = module.structure(Some("struct.RWByteAddressBuffer"), &[int]);
    let structure = module.acceleration_structure(Bound {
        id: 0,
        ty: structure_type,
        register: 0,
        space: 0,
    });
    let output = module.raw_buffer_uav(Bound {
        id: 0,
        ty: output_type,
        register: 0,
        space: 0,
    });
    let resources = module.resource_lists(&[structure], &[output], &[], &[]);
    let usage = module.usage();
    module.describe(&Entry {
        function: main,
        name: "main",
        kind: Kind::Compute,
        signatures: None,
        resources: Some(resources),
        flags: usage.shader_flags(),
        threads: Some([64, 1, 1]),
        wave_size: None,
        mesh: None,
        geometry: None,
    });
    let program = container::program(Kind::Compute, &module.bitcode());
    let resources = [
        BoundResource {
            class: 4,
            space: 0,
            lower: 0,
            upper: 0,
            kind: properties::ACCELERATION_STRUCTURE,
        },
        BoundResource {
            class: 7,
            space: 0,
            lower: 0,
            upper: 0,
            kind: properties::RAW_BUFFER,
        },
    ];
    let validation = container::validation(&Validation {
        kind: Kind::Compute,
        threads: [64, 1, 1],
        wave_size: None,
        resources: &resources,
        inputs: &[],
        outputs: &[],
        primitives: &[],
        writes_special: false,
        sample_frequency: false,
        mesh: None,
        geometry: None,
    });
    let signature = container::empty_signature();
    let features = container::features(usage.features());
    container::build(&[
        (Tag::SFI0, &features),
        (Tag::ISG1, &signature),
        (Tag::OSG1, &signature),
        (Tag::PSV0, &validation),
        (Tag::HASH, &container::NO_HASH),
        (Tag::DXIL, &program),
    ])
}

/// The validator takes a program of ray queries, its shader flags and
/// features naming ray-tracing tier 1.1.
#[test]
fn ray_queries_validate() {
    let mut module = Module::new();
    tracing_body(&mut module);
    let usage = module.usage();
    assert_eq!(usage.shader_flags() & 0x200_0000, 0x200_0000);
    assert_eq!(usage.features() & 0x10_0000, 0x10_0000);
    let bytes = tracing_program();
    assert_eq!(signed(&bytes), bytes);
}

/// On a card with ray tracing, the ray of thread 0 crosses the triangle
/// (0, 0, 0), (1, 0, 0), (0, 1, 0) at a distance of 1, a committed
/// triangle, and the rays of the threads after it, beside it, commit
/// nothing. Skipped without a card that builds structures.
#[test]
fn ray_queries_find_triangles_on_the_card() {
    use ravana_d3d::{Buffer, ComputeProgram, Gpu, MemoryKind, RootParameter, TopLevel};
    let Ok(mut gpu) = Gpu::new() else {
        return;
    };
    let Ok(top) =
        TopLevel::of_triangles(&mut gpu, &[[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]])
    else {
        return;
    };
    let code = tracing_program();
    let program = ComputeProgram::from_dxil(
        &gpu,
        &code,
        &[RootParameter::Srv(0), RootParameter::Uav(0)],
        false,
    )
    .unwrap();
    let output = Buffer::committed(&gpu, MemoryKind::System, 512, true).unwrap();
    gpu.run(|commands| {
        commands.use_program(&program);
        commands.root_structure(0, &top);
        commands.root_uav(1, &output);
        commands.dispatch(1, 1, 1);
    })
    .unwrap();
    let mut bytes = vec![0; 512];
    assert!(output.read(0, &mut bytes));
    let words: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    assert_eq!((words[0], f32::from_bits(words[1])), (1, 1.0));
    for id in 1..64 {
        assert_eq!(words[id * 2], 0, "thread {id}");
    }
}
