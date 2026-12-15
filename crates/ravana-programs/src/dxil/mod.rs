//! DXIL, the LLVM 3.7 dialect the PC's Direct3D 12 takes: modules built in
//! memory, written as bitcode, and wrapped in the container the runtime
//! reads, under the hash it checks.

mod bitstream;
mod bounds;
pub mod container;
mod entry;
mod exits;
mod flat;
mod fold;
mod gates;
mod greatest;
mod live;
mod module;
pub mod op;
mod pairs;
pub mod signature;
mod texels;
mod tidy;
mod usage;
mod write;

pub use entry::{Bound, Entry, GeometryState, MeshOutputs, Signatures};
pub(crate) use flat::flat_group;
pub(crate) use module::Op;
pub use module::{
    Atomic, Attributes, Binary, Block, Cast, Metadata, Module, Predicate, Type, Value,
};
pub(crate) use pairs::Counter;
pub use tidy::Passes;
pub use usage::{Need, Usage};

#[cfg(test)]
mod branches_tests;
#[cfg(test)]
mod ray_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::container::{self, BoundResource, Kind, Validation};
    use super::module::{Instruction, Op};
    use super::op::{Operation, properties};
    use super::{Binary, Block, Bound, Entry, Module, Type, Value};
    use crate::container::{Container, Tag};

    /// Appends `op` giving `ty` to `block` as it is, without the folding
    /// the builder does.
    pub(crate) fn raw(module: &mut Module, block: Block, ty: Type, op: Op) -> Value {
        let at = u32::try_from(module.instructions.len()).unwrap();
        module.instructions.push(Instruction { ty, op });
        module.blocks[block.0 as usize].instructions.push(at);
        Value::Instruction(at)
    }

    /// The body of a program storing `id × 2 + 7` at byte `id × 4` of the
    /// raw buffer bound at `u0`; its entry function.
    fn doubling_body(module: &mut Module) -> Value {
        let int = module.int(32);
        let bit = module.int(1);
        let byte = module.int(8);
        let void = module.void();
        let handle = module.handle_type();
        let binding = module.binding_type();
        let props = module.properties_type();
        let main = module.entry("main");
        let entry = module.block();
        let from_binding = module.operation(
            Operation::CreateHandleFromBinding,
            void,
            handle,
            &[binding, int, bit],
        );
        let annotate = module.operation(Operation::AnnotateHandle, void, handle, &[handle, props]);
        let thread = module.operation(Operation::ThreadId, int, int, &[int]);
        let store = module.operation(
            Operation::RawBufferStore,
            int,
            void,
            &[handle, int, int, int, int, int, int, byte, int],
        );
        let zero = module.i32(0);
        let class = module.i8(1);
        let range = module.aggregate(binding, &[zero, zero, zero, class]);
        let no = module.bool(false);
        let bound = module.call_operation(
            entry,
            from_binding,
            Operation::CreateHandleFromBinding,
            &[range, zero, no],
        );
        let kind = module.i32(properties::RAW_BUFFER | properties::WRITABLE);
        let described = module.aggregate(props, &[kind, zero]);
        let target = module.call_operation(
            entry,
            annotate,
            Operation::AnnotateHandle,
            &[bound, described],
        );
        let id = module.call_operation(entry, thread, Operation::ThreadId, &[zero]);
        let [one, two, four, seven] = [1, 2, 4, 7].map(|value| module.i32(value));
        let doubled = module.binary(entry, Binary::Shl, id, one);
        let value = module.binary(entry, Binary::Add, doubled, seven);
        let offset = module.binary(entry, Binary::Shl, id, two);
        let undef = module.undef(int);
        let mask = module.i8(1);
        module.call_operation(
            entry,
            store,
            Operation::RawBufferStore,
            &[
                target, offset, undef, value, undef, undef, undef, mask, four,
            ],
        );
        module.ret(entry);
        main
    }

    /// The doubling program of 64 threads a group, as a container.
    pub(crate) fn doubling_program() -> Vec<u8> {
        compute_program(doubling_body)
    }

    /// The compute program of 64 threads a group whose entry function and
    /// body `body` makes, reading and writing the raw buffer bound at
    /// `u0`, as a container.
    pub(crate) fn compute_program(body: impl FnOnce(&mut Module) -> Value) -> Vec<u8> {
        let mut module = Module::new();
        let main = body(&mut module);
        let int = module.int(32);
        let ty = module.structure(Some("struct.RWByteAddressBuffer"), &[int]);
        let uav = module.raw_buffer_uav(Bound {
            id: 0,
            ty,
            register: 0,
            space: 0,
        });
        let resources = module.resource_lists(&[], &[uav], &[], &[]);
        let flags = module.usage().shader_flags();
        module.describe(&Entry {
            function: main,
            name: "main",
            kind: Kind::Compute,
            signatures: None,
            resources: Some(resources),
            flags,
            threads: Some([64, 1, 1]),
            wave_size: None,
            mesh: None,
            geometry: None,
        });
        let program = container::program(Kind::Compute, &module.bitcode());
        let resources = [BoundResource {
            class: 7,
            space: 0,
            lower: 0,
            upper: 0,
            kind: properties::RAW_BUFFER,
        }];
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
        let features = container::features(0);
        container::build(&[
            (Tag::SFI0, &features),
            (Tag::ISG1, &signature),
            (Tag::OSG1, &signature),
            (Tag::PSV0, &validation),
            (Tag::HASH, &container::NO_HASH),
            (Tag::DXIL, &program),
        ])
    }

    /// `container` as the validator signs it, which must take it.
    ///
    /// # Panics
    ///
    /// Panics when the validator refuses the container or no `dxil.dll`
    /// loads.
    pub(crate) fn signed(container: &[u8]) -> Vec<u8> {
        match ravana_d3d::sign_dxil(container) {
            Some(Ok(signed)) => signed,
            Some(Err(error)) => panic!("the validator refuses the program: {error}"),
            None => panic!("no dxil.dll loads: install the Windows SDK or set RAVANA_DXIL"),
        }
    }

    /// The program's container reads back with its parts and bitcode, and
    /// the validator takes it with the same digest.
    #[test]
    fn writes_a_container() {
        let bytes = doubling_program();
        let parsed = Container::parse(&bytes).unwrap();
        let program = parsed.part(Tag::DXIL).unwrap();
        assert_eq!(&program[8..12], b"DXIL");
        assert_eq!(&program[24..28], b"BC\xC0\xDE");
        assert_eq!(parsed.part(Tag::PSV0).unwrap().len(), 96);
        assert_eq!(parsed.digest, container::hash(&bytes[20..]));
        assert_eq!(signed(&bytes), bytes);
    }

    /// The runtime takes the container and the GPU runs it: every thread
    /// stores its value. Skipped without a Direct3D 12 device.
    #[test]
    fn runs_on_the_gpu() {
        use ravana_d3d::{Buffer, ComputeProgram, Gpu, MemoryKind, RootParameter};
        let Ok(mut gpu) = Gpu::new() else {
            return;
        };
        let code = doubling_program();
        let program =
            ComputeProgram::from_dxil(&gpu, &code, &[RootParameter::Uav(0)], false).unwrap();
        let output = Buffer::committed(&gpu, MemoryKind::System, 1024, true).unwrap();
        gpu.run(|commands| {
            commands.use_program(&program);
            commands.root_uav(0, &output);
            commands.dispatch(4, 1, 1);
        })
        .unwrap();
        let mut bytes = vec![0; 1024];
        assert!(output.read(0, &mut bytes));
        for (id, word) in (0_u32..).zip(bytes.as_chunks::<4>().0) {
            assert_eq!(u32::from_le_bytes(*word), id * 2 + 7, "thread {id}");
        }
    }
}
