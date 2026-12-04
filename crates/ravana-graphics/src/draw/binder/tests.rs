//! Spec 06 3.6 step 8 for one stage, with stand-ins for the heaps, the
//! copies, the host words and the PC list: user data first, then root
//! constant buffer views as root views, root shader-resource and
//! unordered-access views as tables of one view or, direct, as root
//! views; a stage reading Ravana's own slots, or a table with no free
//! slot, drops the call.

use std::sync::Arc;

use ravana_programs::dxil::container::Kind;
use ravana_programs::emit::binding::{UserWord, WordKind};
use ravana_programs::emit::program::Finished;
use ravana_programs::emit::translate::HostProgram;
use ravana_programs::picked::Stores;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_INDEX_BUFFER_VIEW, D3D12_VERTEX_BUFFER_VIEW, ID3D12DescriptorHeap, ID3D12PipelineState,
    ID3D12RootSignature,
};

use super::{Bind, Heaps, Inputs, Recorder, bind_stage, prepare_draw};
use crate::draw::buffers::Copies;
use crate::draw::words::{BoundHeap, HostWords};
use crate::list::state::{DrawState, Root};
use crate::pipeline::host_build::StageBinding;
use crate::pipeline::intern;
use crate::pipeline::root::{RootView, StageRoots, ViewKind};
use crate::pipeline::translation::Translation;

/// Heaps that give one-view tables at handles from `0xD000`, none once
/// `free` runs out.
struct Slots {
    /// Tables still free.
    free: u32,
    /// The tables given: address and whether written.
    given: Vec<(Option<u64>, bool)>,
}

impl Heaps for Slots {
    fn pc_heaps(&mut self, _title: [usize; 2]) -> Vec<ID3D12DescriptorHeap> {
        Vec::new()
    }

    fn bound(&self, _title: usize) -> Option<BoundHeap> {
        None
    }

    fn ready(&mut self, _handle: u64, _dword: u32, _stores: bool) {}

    fn one_view(&mut self, address: Option<u64>, writes: bool) -> Option<u64> {
        self.free = self.free.checked_sub(1)?;
        self.given.push((address, writes));
        Some(0xD000 + 32 * (u64::try_from(self.given.len()).unwrap_or(0) - 1))
    }
}

/// One copy of title memory from `0x1000` to `0x9000` at card address
/// `0x7000_0000`.
struct One;

impl Copies for Slots {
    fn find(&mut self, address: u64, length: u64) -> Option<(u64, u64)> {
        One.find(address, length)
    }

    fn locate(&mut self, address: u64) -> Option<(u64, u64)> {
        One.locate(address)
    }

    fn fill(&mut self, address: u64, length: u64) -> Option<u64> {
        One.fill(address, length)
    }
}

impl Copies for One {
    fn find(&mut self, address: u64, _length: u64) -> Option<(u64, u64)> {
        self.locate(address)
    }

    fn locate(&mut self, address: u64) -> Option<(u64, u64)> {
        (0x1000..0x9000)
            .contains(&address)
            .then(|| (0x7000_0000 + address - 0x1000, 0x9000 - address))
    }

    fn fill(&mut self, _address: u64, _length: u64) -> Option<u64> {
        Some(0x5000_0000)
    }
}

/// Host words that are all 0.
struct Zero;

impl HostWords for Zero {
    fn copies_base(&self) -> u32 {
        0
    }

    fn view_address(&self, _table: u64, _dword: u32) -> Option<u64> {
        None
    }

    fn root_skew(&self, _address: u64) -> u32 {
        0
    }

    fn dispatch_threads(&self) -> u32 {
        0
    }
}

/// A PC list that keeps the root arguments and buffers set.
#[derive(Default)]
struct Kept(Vec<(bool, Bind)>, Vec<u64>, Option<u64>);

impl Recorder for Kept {
    fn heaps(&mut self, _heaps: &[ID3D12DescriptorHeap]) {}

    fn root_signature(&mut self, _compute: bool, _root: &ID3D12RootSignature) {}

    fn pipeline(&mut self, _pipeline: &ID3D12PipelineState) {}

    fn bind(&mut self, compute: bool, bind: Bind) {
        self.0.push((compute, bind));
    }

    fn vertex_buffers(&mut self, views: &[D3D12_VERTEX_BUFFER_VIEW]) {
        self.1 = views.iter().map(|view| view.BufferLocation).collect();
    }

    fn index_buffer(&mut self, view: &D3D12_INDEX_BUFFER_VIEW) {
        self.2 = Some(view.BufferLocation);
    }
}

/// A stage reading a constant at user dword 0 from root slot 0, with the
/// root views `cbvs`, `srvs` and `uavs`.
fn stage(cbvs: Vec<RootView>, srvs: Vec<RootView>, uavs: Vec<RootView>) -> StageBinding {
    let program = HostProgram {
        kind: Kind::Pixel,
        finished: Finished {
            container: Vec::new(),
            user_dwords: 4,
            samplers: 0,
            comparisons: 0,
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            wave_size: None,
            inexact: Vec::new(),
            ordered: Vec::new(),
        },
        user_words: vec![UserWord {
            index: 0,
            slot: 0,
            kind: WordKind::Constants,
            dword: 1,
        }],
        sampler_words: Vec::new(),
        static_samplers: Vec::new(),
        views: Vec::new(),
    };
    StageBinding {
        shader: intern("pixel", &[0xB1; 32]),
        translation: Arc::new(Translation {
            program,
            stores: Stores::default(),
            group: [0; 3],
            resources: Vec::new(),
        }),
        roots: StageRoots {
            user: Some((0, 4)),
            cbvs,
            srvs,
            uavs,
            ordered: None,
        },
    }
}

/// A root view of title `slot` at host `parameter`, tabled when `tabled`.
const fn view(slot: u32, parameter: u32, tabled: bool) -> RootView {
    RootView {
        slot,
        parameter,
        tabled,
    }
}

/// The root arguments the stage reads: constants, a constant buffer, a
/// buffer to read, the faults slot's own, and a buffer to write.
fn roots() -> Vec<Root> {
    let mut roots = vec![Root::None; 254];
    roots[0] = Root::Constants(vec![5, 6]);
    roots[2] = Root::View(0x2000);
    roots[3] = Root::View(0x3010);
    roots[4] = Root::View(0xA000);
    roots
}

/// User data, then the constant buffer as a root view, the buffers to read
/// and write as one-view tables in order; a stage reading title memory by
/// address drops the call until that is bound.
#[test]
fn binds_a_stage() {
    let stage = stage(
        vec![view(2, 1, false)],
        vec![view(3, 2, true)],
        vec![view(4, 4, true)],
    );
    let roots = roots();
    let inputs = Inputs {
        roots: &roots,
        title_heaps: [0, 0],
        compute: false,
        direct: false,
    };
    let mut heaps = Slots {
        free: 8,
        given: Vec::new(),
    };
    let mut kept = Kept::default();
    assert!(bind_stage(
        &stage,
        &inputs,
        [None, None],
        (&mut heaps, &Zero),
        &mut kept
    ));
    assert_eq!(
        kept.0,
        [
            (
                false,
                Bind::Constants {
                    parameter: 0,
                    words: vec![6, 0, 0, 0]
                }
            ),
            (
                false,
                Bind::View {
                    parameter: 1,
                    kind: ViewKind::Cbv,
                    gpu: 0x7000_1000
                }
            ),
            (
                false,
                Bind::Table {
                    parameter: 2,
                    gpu: 0xD000
                }
            ),
            (
                false,
                Bind::Table {
                    parameter: 4,
                    gpu: 0xD020
                }
            ),
        ]
    );
    assert_eq!(heaps.given, [(Some(0x3010), false), (Some(0xA000), true)]);
    let reads_memory = self::stage(Vec::new(), vec![view(254, 2, false)], Vec::new());
    let mut kept = Kept::default();
    assert!(!bind_stage(
        &reads_memory,
        &inputs,
        [None, None],
        (&mut heaps, &Zero),
        &mut kept
    ));
}

/// Direct, root views bind as root views where a copy holds them and are
/// left as they were where none does; without a free slot a table drops
/// the call.
#[test]
fn binds_direct_views_and_drops_without_slots() {
    let stage = stage(
        Vec::new(),
        vec![view(3, 2, true), view(4, 3, true)],
        Vec::new(),
    );
    let roots = roots();
    let direct = Inputs {
        roots: &roots,
        title_heaps: [0, 0],
        compute: true,
        direct: true,
    };
    let mut heaps = Slots {
        free: 0,
        given: Vec::new(),
    };
    let mut kept = Kept::default();
    assert!(bind_stage(
        &stage,
        &direct,
        [None, None],
        (&mut heaps, &Zero),
        &mut kept
    ));
    assert_eq!(
        kept.0[1..],
        [(
            true,
            Bind::View {
                parameter: 2,
                kind: ViewKind::Srv,
                gpu: 0x7000_2010
            }
        )]
    );
    let tabled = Inputs {
        direct: false,
        ..direct
    };
    let mut kept = Kept::default();
    assert!(!bind_stage(
        &stage,
        &tabled,
        [None, None],
        (&mut heaps, &Zero),
        &mut kept
    ));
}

/// Spec 06 3.7 steps 4 and 5: vertex buffers in the slots read, up to the
/// highest, an empty view between; an indexed draw binds its index buffer
/// or is dropped when no copy holds it.
#[test]
fn prepares_draws() {
    let mut state = DrawState::default();
    state.vertex_buffers[0] = [0x2000, 0, 0x100, 16];
    state.vertex_buffers[2] = [0x4000, 0, 0x100, 32];
    state.index_buffer = [0x6000, 0, 0x40, 42];
    let mut kept = Kept::default();
    assert!(prepare_draw(0b101, &state, true, &mut One, &mut kept));
    assert_eq!(kept.1, [0x7000_1000, 0, 0x7000_3000]);
    assert_eq!(kept.2, Some(0x7000_5000));
    state.index_buffer = [0xA000, 0, 0x40, 42];
    let mut kept = Kept::default();
    assert!(!prepare_draw(0b101, &state, true, &mut One, &mut kept));
    assert!(prepare_draw(0b101, &state, false, &mut One, &mut kept));
}
