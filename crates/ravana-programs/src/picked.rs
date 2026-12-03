//! What the runtime asks of a shader about its stores, outside translation:
//! whether its code can store to buffer memory and whether it can store by
//! address, read from the code as the console ships it; and whether it
//! stores through a buffer view it picks from the view heap by an index it
//! works out. A write through such a view stays on the card where the host
//! cannot see it, so the host must find what those views name and keep
//! title memory from being copied over them. The last question builds the
//! program form and traces its descriptors, which takes tens of
//! milliseconds; the runtime asks it on a thread of its own.

use std::collections::BTreeSet;

use crate::container::{Container, Tag};
use crate::front::{build, user_table};
use crate::isa::{self, Encoding};
use crate::lanes::form::LaneForm;
use crate::native::{self, RootKind, Stage};
use crate::trace::{self, Base, Role, Source, Trace};

/// What a program's code can store to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stores {
    /// Whether it can store to buffer memory: a buffer, scalar, flat or
    /// global store or atomic or an instruction of those kinds Ravana does
    /// not know, or a jump to an address in registers.
    pub any: bool,
    /// Whether it can store by address: a flat or global store or atomic,
    /// or an instruction of those kinds Ravana does not know.
    pub by_address: bool,
}

impl Stores {
    /// Storing anywhere, as code that does not decode may.
    const EVERYWHERE: Self = Self {
        any: true,
        by_address: true,
    };
}

/// What the code of `native`, as the console ships it, can store to; code
/// that does not decode can store anywhere. Image stores do not count, as
/// they never reach a buffer's copy, nor does scratch memory.
pub fn stores(native: &native::Program) -> Stores {
    let Ok(instructions) = isa::decode(&native.code) else {
        return Stores::EVERYWHERE;
    };
    let mut found = Stores::default();
    for instruction in &instructions {
        let name = instruction.name();
        let unknown = instruction.op().is_none();
        let writes = unknown
            || ((name.contains("store") || name.contains("atomic")) && !name.contains("scratch"));
        match instruction.encoding {
            Encoding::Mubuf | Encoding::Mtbuf | Encoding::Smem => found.any |= writes,
            Encoding::Flat | Encoding::Global => {
                found.any |= writes;
                found.by_address |= writes;
            }
            Encoding::Sop1 => {
                found.any |= unknown || matches!(name, "s_setpc_b64" | "s_swappc_b64");
            }
            _ => {}
        }
    }
    found
}

/// The place in the layout of `native`'s view heap parameter; none when it
/// has none.
fn view_heap(native: &native::Program) -> Option<usize> {
    native
        .layout
        .iter()
        .position(|parameter| parameter.kind == RootKind::ResourceHeap)
}

/// Whether `native` has the view heap among its root parameters.
pub fn has_view_heap(native: &native::Program) -> bool {
    view_heap(native).is_some()
}

/// Whether `native` stores through a buffer view it picks from the view
/// heap: a vertex, pixel, compute or mesh program with the view heap among
/// its parameters, some buffer store or atomic of which has a descriptor
/// loaded or fetched, along some way its words can come, from the heap's
/// parameter or at an address it works out. The program form is built with
/// a user table's loads replaced and traced without a lane form, then with
/// one where that fails; a program that cannot be told is taken to.
pub fn stores_through_picked_views(native: &native::Program) -> bool {
    if !matches!(native.stage, Stage::Vs | Stage::Ps | Stage::Cs | Stage::Ms) {
        return false;
    }
    let Some(heap) = view_heap(native) else {
        return false;
    };
    let Ok(mut program) = build(&native.patched_code(), native.wave64, native.vgprs) else {
        return true;
    };
    user_table::replace_loads(&mut program, native);
    let traced = trace::trace(&program, &native.layout, native.stage, None).or_else(|_| {
        let lanes = LaneForm::of(&program, &BTreeSet::new(), &BTreeSet::new()).ok();
        trace::trace(&program, &native.layout, native.stage, lanes.as_ref())
    });
    let Ok(traced) = traced else {
        return true;
    };
    traced.descriptors.iter().any(|descriptor| {
        let op = program.op(descriptor.site);
        let name = op.machine.name();
        descriptor.role == Role::Resource
            && matches!(op.machine.encoding, Encoding::Mubuf | Encoding::Mtbuf)
            && (name.contains("store") || name.contains("atomic"))
            && picked(&descriptor.source, &traced, heap)
    })
}

/// Whether some leaf of `source` is a load or fetch from the view heap's
/// parameter, the `heap`th of the layout, or at an address with a computed
/// part, or one whose address `traced` lacks.
fn picked(source: &Source, traced: &Trace, heap: usize) -> bool {
    match source {
        Source::Loaded { load, .. } | Source::Fetched { load, .. } => {
            traced.accesses.get(load).is_none_or(|address| {
                address.base == Base::Parameter(heap) || address.computed.is_some()
            })
        }
        Source::Constant(_) | Source::Built { .. } => false,
        Source::Join { edges, .. } => edges.iter().any(|edge| picked(edge, traced, heap)),
        Source::LaneJoin { edges, .. } => edges
            .iter()
            .flatten()
            .any(|edge| picked(edge, traced, heap)),
        Source::Select { set, clear, .. } | Source::Lanes { set, clear, .. } => {
            picked(set, traced, heap) || picked(clear, traced, heap)
        }
    }
}

/// The native programs of the console container `data`: those of its
/// `DXIL` part, else of its `ACCC` part; none when it has neither or they
/// do not read.
fn programs_of(data: &[u8]) -> Option<Vec<native::Program>> {
    let container = Container::parse(data).ok()?;
    let part = [Tag::DXIL, Tag::ACCC]
        .into_iter()
        .find_map(|tag| container.part(tag))?;
    native::programs(part).ok()
}

/// What the programs of the console container `data` can store to; a
/// container that does not read or has no programs can store anywhere.
pub fn container_stores(data: &[u8]) -> Stores {
    match programs_of(data) {
        Some(programs) if !programs.is_empty() => {
            programs
                .iter()
                .map(stores)
                .fold(Stores::default(), |all, one| Stores {
                    any: all.any || one.any,
                    by_address: all.by_address || one.by_address,
                })
        }
        _ => Stores::EVERYWHERE,
    }
}

/// Whether some program of the console container `data` stores through a
/// buffer view it picks from the view heap; a container that does not read
/// is taken to.
pub fn container_stores_through_picked_views(data: &[u8]) -> bool {
    programs_of(data).is_none_or(|programs| programs.iter().any(stores_through_picked_views))
}

#[cfg(test)]
mod tests {
    use super::{Stores, has_view_heap, stores, stores_through_picked_views};
    use crate::encode::{
        LITERAL, code, global, int, mimg, mubuf, smem, smem_offset, sop1, sopp, vop1,
    };
    use crate::native::{self, Dispatch, RootKind, RootParameter, Stage, StageIo};

    /// The SGPRs a descriptor's address is built in.
    const ADDRESS: u32 = 12;

    /// The first SGPR a descriptor is loaded into.
    const LOADED: u32 = 16;

    /// The user-data dword the view heap's or table's start is in.
    const START: u8 = 6;

    /// A compute program running `words`, with root constants in s0 to s3
    /// and, at user data 6, the view heap where `heap`, else a table.
    fn program(words: &[u32], heap: bool) -> native::Program {
        let kind = if heap {
            RootKind::ResourceHeap
        } else {
            RootKind::Table
        };
        native::Program {
            stage: Stage::Cs,
            wave64: false,
            vgprs: 8,
            sgprs: 32,
            lds_bytes: 0,
            layout: vec![
                RootParameter {
                    kind: RootKind::Constants,
                    table_offset: 0,
                    dwords: 4,
                    base_register: 0,
                    user_data: 0,
                    slot: 0,
                },
                RootParameter {
                    kind,
                    table_offset: 0,
                    dwords: 1,
                    base_register: 0,
                    user_data: START,
                    slot: 1,
                },
            ],
            bindings: Vec::new(),
            io: StageIo::Compute(Dispatch {
                rsrc2: 7 << 1,
                threads: [32, 1, 1],
            }),
            code: code(words),
        }
    }

    /// The words loading a buffer descriptor from the view heap or table at
    /// user data 6, at the byte root constant 1 holds where `computed`,
    /// else at byte 32, then `access` through it, then the end.
    fn through_descriptor(computed: bool, access: &str) -> Vec<u32> {
        let mut words = vec![
            sop1("s_mov_b32", ADDRESS, u32::from(START)),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ];
        if computed {
            words.extend(smem_offset("s_load_dwordx4", LOADED, ADDRESS, 0, 1));
        } else {
            words.extend(smem("s_load_dwordx4", LOADED, ADDRESS, 32));
        }
        words.push(vop1("v_mov_b32", 1, int(0)));
        words.extend(mubuf(access, 1, 0, LOADED, int(0), 0));
        words.push(sopp("s_endpgm", 0));
        words
    }

    /// Spec 05 3.32 and spec 10 3.20: a buffer store or atomic through a
    /// descriptor loaded from the view heap, at a constant byte or one the
    /// program works out, stores through a picked view; so does one through
    /// a table's descriptor at a byte it works out; a load, a table's
    /// descriptor at a constant byte, and any program without the view heap
    /// among its parameters do not.
    #[test]
    fn finds_stores_through_picked_views() {
        let cases = [
            (true, true, "buffer_store_dword", true),
            (true, false, "buffer_store_dword", true),
            (true, true, "buffer_atomic_add", true),
            (true, true, "buffer_load_dword", false),
            (false, true, "buffer_store_dword", true),
            (false, false, "buffer_store_dword", false),
        ];
        for (heap, computed, access, picked) in cases {
            let mut native = program(&through_descriptor(computed, access), heap);
            if !heap {
                native.layout.push(RootParameter {
                    kind: RootKind::ResourceHeap,
                    table_offset: 0,
                    dwords: 1,
                    base_register: 0,
                    user_data: 7,
                    slot: 2,
                });
            }
            assert!(has_view_heap(&native));
            assert_eq!(
                stores_through_picked_views(&native),
                picked,
                "heap {heap}, computed {computed}, {access}"
            );
        }
        let without = program(&through_descriptor(true, "buffer_store_dword"), false);
        assert!(!has_view_heap(&without));
        assert!(!stores_through_picked_views(&without));
    }

    /// Spec 10 3.20, store detection: buffer and scalar stores and atomics
    /// store; global ones store by address too; a jump to an address in
    /// registers stores; image stores and loads do not; code that does not
    /// decode stores anywhere.
    #[test]
    fn detects_stores() {
        let end = sopp("s_endpgm", 0);
        let none = Stores::default();
        let buffer = Stores {
            any: true,
            by_address: false,
        };
        let everywhere = Stores {
            any: true,
            by_address: true,
        };
        let cases: [(Vec<u32>, Stores); 6] = [
            (
                [
                    mubuf("buffer_store_dword", 1, 0, LOADED, int(0), 0).to_vec(),
                    vec![end],
                ]
                .concat(),
                buffer,
            ),
            (
                [smem("s_atomic_add", 1, ADDRESS, 0).to_vec(), vec![end]].concat(),
                buffer,
            ),
            (
                [
                    global("global_store_dword", 1, 2, 125, 0).to_vec(),
                    vec![end],
                ]
                .concat(),
                everywhere,
            ),
            (vec![sop1("s_setpc_b64", 0, ADDRESS)], buffer),
            (
                [mimg("image_store", 1, 2, LOADED, 0).to_vec(), vec![end]].concat(),
                none,
            ),
            (
                [
                    mubuf("buffer_load_dword", 1, 0, LOADED, int(0), 0).to_vec(),
                    vec![sop1("s_mov_b32", 1, LITERAL), 7, end],
                ]
                .concat(),
                none,
            ),
        ];
        for (words, expected) in cases {
            assert_eq!(stores(&program(&words, true)), expected, "{words:x?}");
        }
        let mut ragged = program(&[end], true);
        ragged.code.push(0);
        assert_eq!(stores(&ragged), everywhere);
    }
}
