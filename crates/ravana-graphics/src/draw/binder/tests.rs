//! Spec 06 3.6 step 8 and 3.6.2 for one stage, with stand-ins for the
//! heaps, the copies, the host words and the PC list: user data first,
//! then root constant buffer views as root views, root shader-resource and
//! unordered-access views as tables of one view or, direct, as root
//! views; tables made afresh or from the mirrored slots; Ravana's own
//! slots bound with title memory by address and the stride table; tables
//! read through lists, their lists bound together; a stage reading buffers
//! through their records bound with the address map unreadied and the view
//! heap's image; a table, list, root view
//! or own slot that cannot be had drops the call, counted by program when it
//! was for want of scratch slots.

use std::sync::Arc;

use ravana_programs::dxil::container::Kind;
use ravana_programs::emit::binding::{HostWord, LISTS_SLOT, StructureView, UserWord, WordKind};
use ravana_programs::emit::program::Finished;
use ravana_programs::emit::translate::HostProgram;
use ravana_programs::native::{Binding, ResourceKind, RootKind};
use ravana_programs::picked::Stores;
use ravana_programs::trace::View;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_INDEX_BUFFER_VIEW, D3D12_VERTEX_BUFFER_VIEW, ID3D12DescriptorHeap, ID3D12PipelineState,
    ID3D12RootSignature,
};

use super::{
    Bind, Fresh, Heaps, Inputs, Recorder, Table, bind_stage, ordered_tables, prepare_draw, table_of,
};
use crate::descriptor::scratch::dropped_for;
use crate::draw::buffers::{Copies, Held};
use crate::draw::plan::{Entry, SlotPlan, TablePlan};
use crate::draw::records::Image;
use crate::draw::words::{BoundHeap, HostWords};
use crate::list::state::{DrawState, Root};
use crate::memory::address::{Ready, ReadyInputs, Use};
use crate::pipeline::host_build::StageBinding;
use crate::pipeline::intern;
use crate::pipeline::root::{RootView, StageRoots, TableCbv, ViewKind};
use crate::pipeline::translation::Translation;

/// Where the stand-ins' zeros lie on the card.
const ZEROS: u64 = 0x2E20_0000;

/// The card address the tests' host top levels lie at, or'ed with the
/// title address a structure view names.
const STRUCTURE: u64 = 0x5000_0000_0000;

/// What the double gives the instance array of the top level at an
/// address: the address with this bit.
const ARRAY: u64 = 0x6000_0000_0000;

/// What the double gives the pool of copies.
const POOL: u64 = 0x7000_0000_0000;

/// Where the stand-ins write the first call's tables' lists on the card,
/// each later call's 256 bytes on.
const LISTS: u64 = 0x4C00_0000;

/// The title view heap the stand-ins bind: its first descriptor's handle.
const HEAP: u64 = 0x10_0000;

/// The view heap as user data count in it: 1,000 descriptors.
const BOUND: BoundHeap = BoundHeap {
    start: HEAP,
    descriptor: 32,
    count: 1000,
};

/// Heaps that give one-view tables at handles from `0xD000`, none once
/// `free` runs out; a view heap mirroring `mirrored` slots, making
/// `tables` tables afresh at most, the first at byte offset `0x80_0000`;
/// and title memory by address and a stride table when given them.
#[derive(Default)]
struct Slots {
    /// Tables of one view still free.
    free: u32,
    /// The tables of one view given: address and whether written.
    given: Vec<(Option<u64>, bool)>,
    /// The slots the view heap mirrors; none without one.
    mirrored: Option<u32>,
    /// Tables it may still make afresh.
    tables: u32,
    /// The tables made afresh: first handle, descriptors, those picked,
    /// whether the stage stores.
    made: Vec<(u64, u32, Vec<u32>, bool)>,
    /// The entries readied: table handle and dword.
    readied: Vec<(u64, u32)>,
    /// What title memory by address gives.
    memory: Option<Ready>,
    /// What title memory by address was asked with.
    asked: Vec<Asked>,
    /// The stride table's card address.
    strides: Option<u64>,
    /// The addresses root unordered views were declared written from.
    declared: Vec<u64>,
    /// The view heap's null slot; none without one.
    null: Option<u32>,
    /// Whether a table it cannot make afresh was refused scratch slots, as
    /// a take of the ring notes it.
    refuses: bool,
    /// Whether it gives tables' lists: the first table's words from 5,000
    /// on, each later table's 100 on.
    listing: bool,
    /// The tables whose lists it gave: first handle and descriptors.
    lists: Vec<(u64, u32)>,
    /// Whether it writes calls' lists for the card.
    placing: bool,
    /// The calls' lists it wrote.
    placed: Vec<Vec<u32>>,
    /// The table entries whose constants it bound as root constant views,
    /// by table and number.
    rooted: Vec<(Option<u64>, u32)>,
    /// The table entries it made each table of constant views of, by table
    /// and number.
    tabled: Vec<Vec<(Option<u64>, u32)>>,
    /// What title memory by address gives a stage reading records.
    records: Option<Ready>,
    /// How many times a stage reading records bound it.
    recorded: u32,
    /// The image of the view heap and the fed heap it gives.
    image: Image,
    /// The table entries whose records read by address: table handle and
    /// dword.
    by_record: Vec<(u64, u32)>,
    /// The handles it gives tables of Ravana's own views at, for a view heap
    /// with an image and for one without; none where it gives none.
    own_tables: Option<[u64; 2]>,
    /// How many times a bind made its list live among the lists reading
    /// handles.
    handles_read: u32,
}

/// The handle the stand-ins give the table of Ravana's own views of a view
/// heap with an image.
const OWN: u64 = 0x0A0A_0000;

/// The handle they give it for a view heap with no image.
const OWN_UNIMAGED: u64 = 0x0A0B_0000;

/// What title memory by address was asked with.
#[derive(Debug, PartialEq, Eq)]
struct Asked {
    /// The root views' addresses.
    roots: Vec<u64>,
    /// The root unordered views' addresses stored to.
    written: Vec<u64>,
    /// The root constants.
    constants: Vec<Vec<u32>>,
    /// The addresses of buffer views.
    views: Vec<u64>,
    /// The use.
    used: Use,
    /// The thread-group size.
    group: [u32; 3],
}

impl Heaps for Slots {
    fn pc_heaps(&mut self, _title: [usize; 2]) -> Option<[&'static ID3D12DescriptorHeap; 2]> {
        None
    }

    fn bound(&self, _title: usize) -> Option<BoundHeap> {
        None
    }

    fn ready(&mut self, handle: u64, dword: u32, _stores: bool) {
        self.readied.push((handle, dword));
    }

    fn one_view(&mut self, address: Option<u64>, writes: bool) -> Option<u64> {
        self.free = self.free.checked_sub(1)?;
        self.given.push((address, writes));
        Some(0xD000 + 32 * (u64::try_from(self.given.len()).unwrap_or(0) - 1))
    }

    fn declare(&mut self, address: u64) {
        self.declared.push(address);
    }

    fn mirrored(&self) -> Option<u32> {
        self.mirrored
    }

    fn null_slot(&self) -> Option<u32> {
        self.null
    }

    fn fresh(&mut self, table: &Fresh<'_>) -> Option<u32> {
        let Some(left) = self.tables.checked_sub(1) else {
            crate::descriptor::scratch::note_take(self.refuses);
            return None;
        };
        self.tables = left;
        self.made.push((
            table.handle,
            table.count,
            table.selected.to_vec(),
            table.stores,
        ));
        Some(0x80_0000 + 0x1000 * (u32::try_from(self.made.len()).unwrap_or(0) - 1))
    }

    fn list(&mut self, table: &Fresh<'_>) -> Option<Arc<[u32]>> {
        if !self.listing {
            crate::descriptor::scratch::note_take(self.refuses);
            return None;
        }
        let first = 5000 + 100 * u32::try_from(self.lists.len()).unwrap_or(0);
        self.lists.push((table.handle, table.count));
        Some((first..first + table.count).collect())
    }

    fn place_lists(&mut self, words: &[u32]) -> Option<u64> {
        if !self.placing {
            return None;
        }
        self.placed.push(words.to_vec());
        Some(LISTS + 0x100 * (u64::try_from(self.placed.len()).unwrap_or(0) - 1))
    }

    fn strides(&mut self, _sweep: bool) -> Option<u64> {
        self.strides
    }

    fn zeros(&mut self) -> Option<u64> {
        Some(ZEROS)
    }

    fn table_constants(&mut self, table: Option<u64>, number: u32) -> Option<u64> {
        self.rooted.push((table, number));
        Some(0x7700_0000 + table? + u64::from(number) * 0x100)
    }

    fn constant_table(&mut self, entries: &[(Option<u64>, u32)]) -> Option<u64> {
        self.tabled.push(entries.to_vec());
        Some(0xE000)
    }

    fn structure(&mut self, address: Option<u64>) -> Option<u64> {
        Some(address.unwrap_or(0) | STRUCTURE)
    }

    fn array(&mut self, address: Option<u64>) -> Option<u64> {
        Some(address.unwrap_or(0) | ARRAY)
    }

    fn pool(&mut self) -> Option<u64> {
        Some(POOL)
    }

    fn record_memory(&mut self) -> Option<Ready> {
        self.recorded += 1;
        self.records
    }

    fn image(&mut self) -> Image {
        self.image
    }

    fn by_record(&self, handle: u64, dword: u32) -> bool {
        self.by_record.contains(&(handle, dword))
    }

    fn read_handles(&mut self) {
        self.handles_read += 1;
    }

    fn own_table(&mut self, image: &Image) -> Option<u64> {
        self.own_tables.map(|[imaged, unimaged]| {
            if image.gpu.is_some() {
                imaged
            } else {
                unimaged
            }
        })
    }

    fn memory(&mut self, inputs: &ReadyInputs<'_>) -> Option<Ready> {
        self.asked.push(Asked {
            roots: inputs.roots.to_vec(),
            written: inputs.written.to_vec(),
            constants: inputs
                .constants
                .iter()
                .map(|words| words.to_vec())
                .collect(),
            views: inputs.views.to_vec(),
            used: inputs.used,
            group: inputs.group,
        });
        self.memory
    }
}

/// One copy of title memory from `0x1000` to `0x9000` at card address
/// `0x7000_0000`, in a buffer of 1 MiB.
struct One;

impl Copies for Slots {
    fn find(&mut self, address: u64, length: u64) -> Option<(u64, u64)> {
        One.find(address, length)
    }

    fn locate(&mut self, address: u64) -> Option<Held> {
        One.locate(address)
    }

    fn fill(&mut self, address: u64, length: u64) -> Option<u64> {
        One.fill(address, length)
    }
}

impl Copies for One {
    fn find(&mut self, address: u64, _length: u64) -> Option<(u64, u64)> {
        self.locate(address).map(|held| (held.gpu, held.rest))
    }

    fn locate(&mut self, address: u64) -> Option<Held> {
        (0x1000..0x9000).contains(&address).then(|| Held {
            gpu: 0x7000_0000 + address - 0x1000,
            rest: 0x9000 - address,
            room: 0x10_0000 - (address - 0x1000),
        })
    }

    fn fill(&mut self, _address: u64, _length: u64) -> Option<u64> {
        Some(0x5000_0000)
    }
}

/// Host words that are all 0, but for buffer view addresses: the table's
/// handle and dword, joined.
struct Zero;

impl HostWords for Zero {
    fn copies_base(&self) -> u32 {
        0
    }

    fn view_address(&self, table: u64, dword: u32) -> Option<u64> {
        Some(table << 8 | u64::from(dword))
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
    fn heaps(&mut self, _heaps: [&ID3D12DescriptorHeap; 2]) {}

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

/// The root views of a stage: constant buffers, shader-resource and
/// unordered-access views.
type Views = (Vec<RootView>, Vec<RootView>, Vec<RootView>);

/// A stage of four user dwords reading `words`, the table entries
/// `resources`, the root views `views` and the views `picked` picks by a
/// root constant, whose programs store nothing.
fn program_stage(
    words: Vec<UserWord>,
    resources: Vec<Binding>,
    views: Views,
    picked: Vec<View>,
) -> StageBinding {
    stage_storing(words, resources, views, (picked, Stores::default()))
}

/// [`program_stage`] whose programs store as `stores` says.
fn stage_storing(
    words: Vec<UserWord>,
    resources: Vec<Binding>,
    (cbvs, srvs, uavs): Views,
    (picked, stores): (Vec<View>, Stores),
) -> StageBinding {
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
            structures: Vec::new(),
            copies: Vec::new(),
            wave_size: None,
            inexact: Vec::new(),
            ordered: Vec::new(),
        },
        user_words: words,
        sampler_words: Vec::new(),
        static_samplers: Vec::new(),
        views: picked,
        structures: Vec::new(),
        lift: None,
        listed: Vec::new(),
        list_reads: Some(Vec::new()),
        record_reads: Vec::new(),
        image_reads: Vec::new(),
        effects: None,
    };
    StageBinding {
        shader: intern("pixel", &[0xB1; 32]),
        plan: TablePlan::of(&resources, &program.views),
        translation: Arc::new(Translation::held_whole(program, stores, [0; 3], resources)),
        roots: StageRoots {
            user: Some((0, 4)),
            cbvs,
            srvs,
            uavs,
            structures: Vec::new(),
            copies: Vec::new(),
            ordered: None,
            table_cbvs: Vec::new(),
            own: None,
        },
    }
}

/// A user word at `index` of `kind` from root `slot` at `dword`.
const fn word(index: u32, slot: u32, kind: WordKind, dword: u32) -> UserWord {
    UserWord {
        index,
        slot,
        kind,
        dword,
    }
}

/// A stage reading a constant at user dword 0 from root slot 0, with the
/// root views `cbvs`, `srvs` and `uavs`.
fn stage(cbvs: Vec<RootView>, srvs: Vec<RootView>, uavs: Vec<RootView>) -> StageBinding {
    program_stage(
        vec![word(0, 0, WordKind::Constants, 1)],
        Vec::new(),
        (cbvs, srvs, uavs),
        Vec::new(),
    )
}

/// A table entry of `kind` at dword `offset` of the table in root `slot`.
fn entry(slot: u8, offset: u32, kind: ResourceKind) -> Binding {
    Binding {
        kind,
        root: RootKind::Table,
        table_offset: offset,
        lower_bound: 0,
        stride: 32,
        descriptor_dwords: 8,
        user_data: 0,
        slot,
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

/// Inputs of `roots` for a draw, root views tabled.
const fn inputs(roots: &[Root]) -> Inputs<'_> {
    Inputs {
        roots,
        title_heaps: [0, 0],
        compute: false,
        direct: false,
    }
}

/// User data, then the constant buffers as root views, the one the title
/// set none for reading zeros, the buffers to read and write as one-view
/// tables in order; a stage reading title memory by address that cannot be
/// readied drops the call.
#[test]
fn binds_a_stage() {
    let stage = stage(
        vec![view(2, 1, false), view(5, 8, false)],
        vec![view(3, 2, true)],
        vec![view(4, 4, true)],
    );
    let roots = roots();
    let inputs = inputs(&roots);
    let mut heaps = Slots {
        free: 8,
        ..Slots::default()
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
            root_view(1, ViewKind::Cbv, 0x7000_1000),
            root_view(8, ViewKind::Cbv, ZEROS),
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

/// The constant buffers a stage reads from its tables' entries as root
/// constant views bind after its root views: a root one at the card
/// address the heaps give for its table's entry, and those its layout put
/// in a table of constant views together, at the handle of the views the
/// heaps make of them, in their order.
#[test]
fn binds_table_constants_read_as_root_views() {
    let mut stage = stage(Vec::new(), Vec::new(), Vec::new());
    let tabled = |entry: (u8, u32), place: u32| TableCbv {
        entry,
        parameter: 6,
        tabled: Some(place),
    };
    stage.roots.table_cbvs = vec![
        TableCbv {
            entry: (10, 2),
            parameter: 5,
            tabled: None,
        },
        tabled((11, 0), 0),
        tabled((12, 3), 1),
    ];
    let mut roots = roots();
    roots[10] = Root::Table(0x9000);
    roots[11] = Root::Table(0x9400);
    roots[12] = Root::Table(0x9800);
    let inputs = inputs(&roots);
    let mut heaps = Slots::default();
    let mut kept = Kept::default();
    assert!(bind_stage(
        &stage,
        &inputs,
        [None, None],
        (&mut heaps, &Zero),
        &mut kept
    ));
    assert_eq!(
        kept.0[1..],
        [
            root_view(5, ViewKind::Cbv, 0x7700_9200),
            (
                false,
                Bind::Table {
                    parameter: 6,
                    gpu: 0xE000
                }
            ),
        ]
    );
    assert_eq!(heaps.rooted, [(Some(0x9000), 2)]);
    assert_eq!(heaps.tabled, [vec![(Some(0x9400), 0), (Some(0x9800), 3)]]);
}

/// The root unordered views of a stage that stores are declared written
/// from their addresses, tabled on 16 bytes and direct alike, after they
/// are bound; a tabled one off 16 bytes, which binds nothing, a root
/// shader-resource view and the views of a stage that does not store are
/// not.
#[test]
fn root_unordered_views_of_stores_are_declared() {
    let mut roots = roots();
    roots[4] = Root::View(0x4000);
    roots[5] = Root::View(0x3014);
    let both = |storing_stage: bool, direct: bool| {
        let stores = Stores {
            any: storing_stage,
            by_address: false,
        };
        let stage = stage_storing(
            vec![word(0, 0, WordKind::Constants, 1)],
            Vec::new(),
            (
                Vec::new(),
                vec![view(3, 2, !direct)],
                vec![view(4, 3, !direct), view(5, 4, !direct)],
            ),
            (Vec::new(), stores),
        );
        let mut heaps = Slots {
            free: 8,
            ..Slots::default()
        };
        let inputs = Inputs {
            direct,
            ..inputs(&roots)
        };
        assert!(bind_stage(
            &stage,
            &inputs,
            [None, None],
            (&mut heaps, &Zero),
            &mut Kept::default()
        ));
        heaps.declared
    };
    assert_eq!(both(true, false), [0x4000]);
    assert_eq!(both(true, true), [0x4000, 0x3014]);
    assert_eq!(both(false, false), [] as [u64; 0]);
    assert_eq!(both(false, true), [] as [u64; 0]);
}

/// Direct, root views bind as root views where a copy holds them, and a
/// constant one no copy holds binds the title's bytes filled; a root
/// shader-resource or unordered view with no copy behind it drops the
/// call, as nothing bounds what it reads, and so does a table without a
/// free slot.
#[test]
fn binds_direct_views_and_drops_without_slots() {
    let reads = stage(
        vec![view(4, 1, false)],
        vec![view(3, 2, true)],
        vec![view(2, 3, true)],
    );
    let roots = roots();
    let direct = Inputs {
        compute: true,
        direct: true,
        ..inputs(&roots)
    };
    let mut heaps = Slots::default();
    let mut kept = Kept::default();
    assert!(bind_stage(
        &reads,
        &direct,
        [None, None],
        (&mut heaps, &Zero),
        &mut kept
    ));
    let view_at = |parameter, kind, gpu| {
        (
            true,
            Bind::View {
                parameter,
                kind,
                gpu,
            },
        )
    };
    assert_eq!(
        kept.0[1..],
        [
            view_at(1, ViewKind::Cbv, 0x5000_0000),
            view_at(2, ViewKind::Srv, 0x7000_2010),
            view_at(3, ViewKind::Uav, 0x7000_1000),
        ]
    );
    let reads_nowhere = stage(
        Vec::new(),
        vec![view(3, 2, true), view(4, 3, true)],
        Vec::new(),
    );
    let writes_nowhere = stage(Vec::new(), Vec::new(), vec![view(9, 4, true)]);
    for dropped in [&reads_nowhere, &writes_nowhere] {
        assert!(!bind_stage(
            dropped,
            &direct,
            [None, None],
            (&mut heaps, &Zero),
            &mut Kept::default()
        ));
    }
    let tabled = Inputs {
        direct: false,
        ..direct
    };
    assert!(!bind_stage(
        &reads_nowhere,
        &tabled,
        [None, None],
        (&mut heaps, &Zero),
        &mut Kept::default()
    ));
}

/// What a program reads of the table in root slot 1: entries at the
/// dwords of `offsets`, a constant buffer when `cbv`, and the views
/// `views` picks.
fn slot_plan(offsets: &[u32], cbv: bool, views: Vec<View>) -> SlotPlan {
    let entries: Vec<Entry> = offsets
        .iter()
        .map(|&offset| Entry {
            offset,
            kind: if cbv {
                ResourceKind::Cbv
            } else {
                ResourceKind::Srv
            },
        })
        .collect();
    SlotPlan {
        slot: 1,
        cbv,
        uav: false,
        highest: offsets.iter().copied().max().unwrap_or(0),
        descriptors: offsets
            .iter()
            .enumerate()
            .map(|(place, &offset)| (offset / 8, place))
            .collect(),
        entries,
        views,
        given: Vec::new(),
        given_key: 0,
        listed: None,
        listed_key: 0,
        records: Vec::new(),
        images: Vec::new(),
    }
}

/// Spec 06 3.6.2 steps 1 and 3.1 to 3.2: a table within the mirrored
/// slots without constant buffers is mirrored; one holding a constant
/// buffer, or reaching past the mirrored slots, is made afresh over as
/// many descriptors as it reads, those a root constant picks among them;
/// off a descriptor's boundary, or reaching past the heap, it is skipped,
/// read as the null slot where it starts past the mirrored slots; without
/// a view heap holding it, mirrored.
#[test]
fn decides_tables() {
    let roots = vec![Root::Constants(vec![0, 3])];
    let plain = slot_plan(&[0, 8], false, Vec::new());
    let constants = slot_plan(&[0, 8], true, Vec::new());
    let mirrored = Some(100);
    let at = |descriptor: u64| HEAP + 32 * descriptor;
    assert_eq!(
        table_of(&plain, at(2), &roots, Some(BOUND), mirrored),
        Table::Mirrored
    );
    assert_eq!(
        table_of(&constants, at(2), &roots, Some(BOUND), mirrored),
        Table::Fresh {
            count: 2,
            selected: Vec::new()
        }
    );
    assert_eq!(
        table_of(&plain, at(99), &roots, Some(BOUND), mirrored),
        Table::Fresh {
            count: 2,
            selected: Vec::new()
        }
    );
    assert_eq!(
        table_of(&constants, at(2) + 4, &roots, Some(BOUND), mirrored),
        Table::Skipped
    );
    assert_eq!(
        table_of(&constants, at(999), &roots, Some(BOUND), mirrored),
        Table::Null
    );
    assert_eq!(
        table_of(&constants, at(150) + 4, &roots, Some(BOUND), mirrored),
        Table::Null
    );
    assert_eq!(
        table_of(&plain, at(99) + 4, &roots, Some(BOUND), mirrored),
        Table::Skipped
    );
    let picking = slot_plan(
        &[0],
        true,
        vec![View {
            table: 1,
            constant: 0,
            dword: 1,
            offset: 64,
            shift: 5,
        }],
    );
    assert_eq!(
        table_of(&picking, at(2), &roots, Some(BOUND), mirrored),
        Table::Fresh {
            count: 6,
            selected: vec![5]
        }
    );
    assert_eq!(
        table_of(&constants, at(2), &roots, None, mirrored),
        Table::Mirrored
    );
    assert_eq!(
        table_of(&constants, at(2), &roots, Some(BOUND), None),
        Table::Mirrored
    );
    assert_eq!(
        table_of(&constants, 0x10, &roots, Some(BOUND), mirrored),
        Table::Mirrored
    );
}

/// A table holding a constant buffer is made afresh and its user word
/// gives the place of its slots; a mirrored one has its entries readied
/// and its word its offset in the heap; with no scratch slots left the
/// call is dropped.
#[test]
fn makes_tables_afresh() {
    let stage = program_stage(
        vec![
            word(0, 1, WordKind::Table, 0),
            word(1, 2, WordKind::Table, 0),
        ],
        vec![
            entry(1, 0, ResourceKind::Cbv),
            entry(1, 8, ResourceKind::Srv),
            entry(2, 8, ResourceKind::Srv),
        ],
        (Vec::new(), Vec::new(), Vec::new()),
        Vec::new(),
    );
    let mut roots = vec![Root::None; 3];
    roots[1] = Root::Table(HEAP + 32 * 4);
    roots[2] = Root::Table(HEAP + 32 * 10);
    let inputs = inputs(&roots);
    let mut heaps = Slots {
        mirrored: Some(100),
        tables: 1,
        ..Slots::default()
    };
    let mut kept = Kept::default();
    assert!(bind_stage(
        &stage,
        &inputs,
        [Some(BOUND), None],
        (&mut heaps, &Zero),
        &mut kept
    ));
    assert_eq!(heaps.made, [(HEAP + 32 * 4, 2, Vec::new(), false)]);
    assert_eq!(heaps.readied, [(HEAP + 32 * 10, 8)]);
    assert_eq!(
        kept.0,
        [(
            false,
            Bind::Constants {
                parameter: 0,
                words: vec![0x80_0000, 32 * 10, 0, 0]
            }
        )]
    );
    let mut kept = Kept::default();
    assert!(!bind_stage(
        &stage,
        &inputs,
        [Some(BOUND), None],
        (&mut heaps, &Zero),
        &mut kept
    ));
    assert_eq!(kept.0.len(), 0);
}

/// A call dropped as its table made afresh found no scratch slots is
/// counted by the stage's program; one dropped for anything else is not.
#[test]
fn calls_dropped_for_want_of_slots_are_counted_by_program() {
    let stage = StageBinding {
        shader: intern("pixel", &[0x5C; 32]),
        ..program_stage(
            vec![word(0, 1, WordKind::Table, 0)],
            vec![entry(1, 0, ResourceKind::Cbv)],
            (Vec::new(), Vec::new(), Vec::new()),
            Vec::new(),
        )
    };
    let program = stage.shader.short.clone();
    let mut roots = vec![Root::None; 2];
    roots[1] = Root::Table(HEAP + 32 * 4);
    let inputs = inputs(&roots);
    let before = dropped_for(&program);
    let mut refusing = Slots {
        mirrored: Some(100),
        refuses: true,
        ..Slots::default()
    };
    let refused = bind_stage(
        &stage,
        &inputs,
        [Some(BOUND), None],
        (&mut refusing, &Zero),
        &mut Kept::default(),
    );
    let counted = dropped_for(&program) - before;
    let mut failing = Slots {
        mirrored: Some(100),
        ..Slots::default()
    };
    let failed = bind_stage(
        &stage,
        &inputs,
        [Some(BOUND), None],
        (&mut failing, &Zero),
        &mut Kept::default(),
    );
    let still = dropped_for(&program) - before;
    assert!(!refused && !failed);
    assert_eq!((counted, still), (1, 1));
}

/// Title slots past the mirrored ones have no slot of their own: a table
/// starting there that cannot be made afresh, off a descriptor's
/// boundary, has its user word give the null slot, readying nothing,
/// while one there that can be is made afresh and its word gives the
/// place of its slots; without a null slot the first is read where it
/// lies.
#[test]
fn reads_tables_past_the_mirrored_slots_as_the_null_slot() {
    let stage = program_stage(
        vec![
            word(0, 1, WordKind::Table, 0),
            word(1, 2, WordKind::Table, 0),
        ],
        vec![
            entry(1, 0, ResourceKind::Srv),
            entry(2, 0, ResourceKind::Srv),
        ],
        (Vec::new(), Vec::new(), Vec::new()),
        Vec::new(),
    );
    let mut roots = vec![Root::None; 3];
    roots[1] = Root::Table(HEAP + 32 * 150 + 16);
    roots[2] = Root::Table(HEAP + 32 * 120);
    let inputs = inputs(&roots);
    let mut words = Vec::new();
    for null in [Some(999), None] {
        let mut heaps = Slots {
            mirrored: Some(100),
            tables: 1,
            null,
            ..Slots::default()
        };
        let mut kept = Kept::default();
        assert!(bind_stage(
            &stage,
            &inputs,
            [Some(BOUND), None],
            (&mut heaps, &Zero),
            &mut kept
        ));
        assert_eq!(heaps.made, [(HEAP + 32 * 120, 1, Vec::new(), false)]);
        assert_eq!(heaps.readied, [] as [(u64, u32); 0]);
        words.push(kept.0);
    }
    let constants = |first: u32| {
        vec![(
            false,
            Bind::Constants {
                parameter: 0,
                words: vec![first, 0x80_0000, 0, 0],
            },
        )]
    };
    assert_eq!(words, [constants(999 * 32), constants(32 * 150 + 16)]);
}

/// Tables a program reads through lists: each listed table's list taken for
/// the descriptors its bindings declare, the stage's lists written together
/// and bound at the lists' root view, each table's list word the place of
/// its list in steps of 32, and nothing of a listed table readied by the
/// binder, as its list readies it; a table also read the plain way is made
/// as before, its own word its offset. A stage whose listed table is not
/// bound writes no lists and binds zeros there. A list that cannot be had,
/// or the memory for the lists, drops the call, counted by the program only
/// when it was for want of scratch slots.
#[test]
fn reads_tables_through_lists() {
    let stage = StageBinding {
        shader: intern("pixel", &[0x6D; 32]),
        ..program_stage(
            vec![
                word(0, 1, WordKind::Host(HostWord::TableList), 0),
                word(1, 2, WordKind::Host(HostWord::TableList), 0),
                word(2, 2, WordKind::Table, 0),
            ],
            vec![
                entry(1, 0, ResourceKind::Srv),
                entry(1, 16, ResourceKind::Srv),
                entry(2, 8, ResourceKind::Srv),
            ],
            (Vec::new(), vec![view(LISTS_SLOT, 6, false)], Vec::new()),
            Vec::new(),
        )
    };
    let mut roots = vec![Root::None; 3];
    roots[1] = Root::Table(HEAP + 32 * 4);
    roots[2] = Root::Table(HEAP + 32 * 10);
    let inputs = inputs(&roots);
    let mut heaps = Slots {
        mirrored: Some(100),
        listing: true,
        placing: true,
        ..Slots::default()
    };
    let mut kept = Kept::default();
    assert!(bind_stage(
        &stage,
        &inputs,
        [Some(BOUND), None],
        (&mut heaps, &Zero),
        &mut kept
    ));
    assert_eq!(heaps.lists, [(HEAP + 32 * 4, 3), (HEAP + 32 * 10, 2)]);
    assert_eq!(heaps.placed, [vec![5000, 5001, 5002, 5100, 5101]]);
    assert_eq!(heaps.readied, [(HEAP + 32 * 10, 8)]);
    assert_eq!(heaps.made.len(), 0);
    let words = Bind::Constants {
        parameter: 0,
        words: vec![0, 3 * 32, 32 * 10, 0],
    };
    assert_eq!(kept.0, [(false, words), root_view(6, ViewKind::Srv, LISTS)]);
    let unbound = vec![Root::None; 3];
    let mut quiet = Slots {
        listing: true,
        placing: true,
        ..Slots::default()
    };
    let none = Bind::Constants {
        parameter: 0,
        words: vec![0; 4],
    };
    assert_eq!(
        bound(&stage, &self::inputs(&unbound), &mut quiet),
        Some(vec![(false, none), root_view(6, ViewKind::Srv, ZEROS)])
    );
    assert_eq!(quiet.placed.len(), 0);
    let program = stage.shader.short.clone();
    let before = dropped_for(&program);
    let mut refusing = Slots {
        mirrored: Some(100),
        refuses: true,
        placing: true,
        ..Slots::default()
    };
    let mut unplaced = Slots {
        mirrored: Some(100),
        listing: true,
        ..Slots::default()
    };
    let refused = bind_stage(
        &stage,
        &inputs,
        [Some(BOUND), None],
        (&mut refusing, &Zero),
        &mut Kept::default(),
    );
    let counted = dropped_for(&program) - before;
    let unwritten = bind_stage(
        &stage,
        &inputs,
        [Some(BOUND), None],
        (&mut unplaced, &Zero),
        &mut Kept::default(),
    );
    let still = dropped_for(&program) - before;
    assert!(!refused && !unwritten);
    assert_eq!((counted, still), (1, 1));
    assert_eq!(unplaced.lists.len(), 2);
}

/// A root view a draw binds at host `parameter`.
fn root_view(parameter: u32, kind: ViewKind, gpu: u64) -> (bool, Bind) {
    (
        false,
        Bind::View {
            parameter,
            kind,
            gpu,
        },
    )
}

/// What binding `stage` from `inputs` asking `heaps` records; none when
/// the call is dropped.
fn bound(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    heaps: &mut Slots,
) -> Option<Vec<(bool, Bind)>> {
    let mut kept = Kept::default();
    bind_stage(stage, inputs, [None, None], (heaps, &Zero), &mut kept).then_some(kept.0)
}

/// Ravana's own slots: a stage reading title memory by address asks for
/// it with every root constant and the buffer views its user words take
/// the address of, reading only, and binds the directory, the fault buffer
/// and the run's first slot in its user words; both strides slots bind the
/// stride table. Without title memory, or without a stride table, the call
/// is dropped.
#[test]
fn binds_own_slots() {
    let stage = program_stage(
        vec![
            word(0, 0, WordKind::Constants, 1),
            word(1, 1, WordKind::Host(HostWord::ViewAddressLow), 8),
            word(2, 1, WordKind::Host(HostWord::ViewAddressHigh), 8),
            word(3, 0, WordKind::Host(HostWord::CopiesBase), 0),
        ],
        Vec::new(),
        (
            Vec::new(),
            vec![view(254, 5, false), view(255, 6, false)],
            vec![view(253, 7, false)],
        ),
        Vec::new(),
    );
    let mut roots = roots();
    roots[1] = Root::Table(0x1234);
    let inputs = inputs(&roots);
    let mut heaps = Slots {
        memory: Some(Ready {
            directory: 0xD1D1_0000,
            faults: 0xFA00_0000,
            slot_base: 77,
        }),
        strides: Some(0x5757_0000),
        ..Slots::default()
    };
    let kept = bound(&stage, &inputs, &mut heaps).unwrap();
    assert_eq!(
        heaps.asked,
        [Asked {
            roots: Vec::new(),
            written: Vec::new(),
            constants: vec![vec![5, 6]],
            views: vec![0x1234 << 8 | 8],
            used: Use::Reads,
            group: [0; 3],
        }]
    );
    let words = Bind::Constants {
        parameter: 0,
        words: vec![6, 0x0012_3408, 0, 77],
    };
    assert_eq!(
        kept,
        [
            (false, words),
            root_view(5, ViewKind::Srv, 0xD1D1_0000),
            root_view(6, ViewKind::Srv, 0x5757_0000),
            root_view(7, ViewKind::Uav, 0xFA00_0000),
        ]
    );
    heaps.memory = None;
    assert_eq!(bound(&stage, &inputs, &mut heaps), None);
    let strides_only = self::stage(Vec::new(), vec![view(252, 3, false)], Vec::new());
    heaps.strides = None;
    assert_eq!(bound(&strides_only, &inputs, &mut heaps), None);
}

/// A stage of eight user dwords reading `words`, three shader views of the
/// table at root slot 1, the first and the last through their records, the
/// image, the directory and the fault list through the table of Ravana's
/// own views at parameter 5.
fn reading_records(words: Vec<UserWord>) -> StageBinding {
    let resources = vec![
        entry(1, 0, ResourceKind::Srv),
        entry(1, 8, ResourceKind::Srv),
        entry(1, 16, ResourceKind::Srv),
    ];
    let none = (Vec::new(), Vec::new(), Vec::new());
    let mut stage = program_stage(words, resources.clone(), none, Vec::new());
    let mut program = stage.translation.program.clone();
    program.finished.root_srvs = vec![246, 254];
    program.finished.root_uavs = vec![253];
    stage.translation = Arc::new(Translation::held_whole(
        program,
        Stores::default(),
        [0; 3],
        resources,
    ));
    stage.roots.user = Some((0, 8));
    stage.roots.own = Some(5);
    stage.plan = std::mem::take(&mut stage.plan).records(&[(1, 0), (1, 2)]);
    stage
}

/// A stage reading buffers through their records makes its list live among
/// the lists reading handles, as its records may name buffer handles, and
/// binds the address map with nothing readied, the table of Ravana's own
/// views of the view heap bound and its image, and its words: the table's byte in the view heap,
/// the copies' base, the fed heap's start and bytes, and the image's
/// slots; a table no bound view heap holds reads its records from the
/// image's end. A table read where it lies readies its entries but those
/// its program reads through records whose records read by address. A
/// program guessing addresses too is readied as before first; a heap with
/// no image binds its own table of no image, its slots 0; a map or a table
/// that cannot be had drops the call.
#[test]
fn binds_what_records_read() {
    let words = vec![
        word(0, 1, WordKind::Host(HostWord::TableRecords), 0),
        word(1, 0, WordKind::Host(HostWord::CopiesBase), 0),
        word(2, 0, WordKind::Host(HostWord::FedStart), 0),
        word(3, 0, WordKind::Host(HostWord::FedLength), 0),
        word(4, 0, WordKind::Host(HostWord::ImageSlots), 0),
        word(5, 2, WordKind::Host(HostWord::TableRecords), 0),
    ];
    let stage = reading_records(words.clone());
    let table = HEAP + 3 * 32;
    let mut roots = roots();
    roots[1] = Root::Table(table);
    roots[2] = Root::Table(0x9000_0000);
    let inputs = inputs(&roots);
    let map = Ready {
        directory: 0xD1D1_0000,
        faults: 0xFA00_0000,
        slot_base: 77,
    };
    let mut heaps = Slots {
        records: Some(map),
        image: Image {
            gpu: Some(0x1A1A_0000),
            slots: 1000,
            fed_start: 0x00E0_0000,
            fed_length: 4096,
        },
        mirrored: Some(1000),
        by_record: vec![(table, 0)],
        own_tables: Some([OWN, OWN_UNIMAGED]),
        ..Slots::default()
    };
    let owned = |gpu: u64| (false, Bind::Table { parameter: 5, gpu });
    let words_bound = |image_slots: u32| Bind::Constants {
        parameter: 0,
        words: vec![
            96,
            77,
            0x00E0_0000,
            4096,
            image_slots,
            image_slots * 32,
            0,
            0,
        ],
    };
    assert_eq!(
        held_bound(&stage, &inputs, &mut heaps).unwrap(),
        [(false, words_bound(1000)), owned(OWN)]
    );
    assert_eq!((heaps.asked.len(), heaps.recorded), (0, 1));
    assert_eq!(heaps.readied, [(table, 8), (table, 16)]);
    assert_eq!(heaps.handles_read, 1);
    let mut guessing_words = words;
    guessing_words.push(word(6, 1, WordKind::Host(HostWord::ViewAddressLow), 8));
    let guessing = reading_records(guessing_words);
    heaps.memory = Some(map);
    assert!(held_bound(&guessing, &inputs, &mut heaps).is_some());
    assert_eq!((heaps.asked.len(), heaps.recorded), (1, 2));
    heaps.image.gpu = None;
    heaps.image.slots = 0;
    assert_eq!(
        held_bound(&stage, &inputs, &mut heaps).unwrap(),
        [(false, words_bound(0)), owned(OWN_UNIMAGED)]
    );
    heaps.own_tables = None;
    assert_eq!(held_bound(&stage, &inputs, &mut heaps), None);
    heaps.own_tables = Some([OWN, OWN_UNIMAGED]);
    heaps.records = None;
    assert_eq!(held_bound(&stage, &inputs, &mut heaps), None);
}

/// What binding `stage` from `inputs` asking `heaps` records, the view heap
/// bound being [`BOUND`]; none when the call is dropped.
fn held_bound(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    heaps: &mut Slots,
) -> Option<Vec<(bool, Bind)>> {
    let mut kept = Kept::default();
    let heaps_bound = [Some(BOUND), None];
    bind_stage(stage, inputs, heaps_bound, (heaps, &Zero), &mut kept).then_some(kept.0)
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

/// Each stage with a table of rasterizer-ordered views has it bound at the
/// view heap's start, as its programs index it by heap slot; a stage
/// without one binds nothing for it.
#[test]
fn binds_ordered_tables_at_the_view_heap() {
    let mut ordered = stage(Vec::new(), Vec::new(), Vec::new());
    ordered.roots.ordered = Some(5);
    let plain = stage(Vec::new(), Vec::new(), Vec::new());
    assert_eq!(
        ordered_tables(&[plain, ordered], 0x7000),
        [Bind::Table {
            parameter: 5,
            gpu: 0x7000,
        }]
    );
    assert_eq!(
        ordered_tables(&[stage(Vec::new(), Vec::new(), Vec::new())], 0x7000),
        []
    );
}

/// A stage whose ray queries trace structure views binds each host top
/// level, after its root views, at its root SRV: the one at the title
/// address the view in its table names, read through the host words; a
/// view whose table the title did not bind names none, and the empty top
/// level stands in.
#[test]
fn binds_host_top_levels() {
    let mut stage = stage(Vec::new(), Vec::new(), Vec::new());
    let traced = [
        StructureView {
            register: 248,
            slot: 1,
            dword: 8,
        },
        StructureView {
            register: 249,
            slot: 6,
            dword: 24,
        },
    ];
    let base = Arc::clone(&stage.translation);
    let mut program = base.program.clone();
    program.structures = traced.to_vec();
    stage.translation = Arc::new(Translation::held_whole(
        program,
        base.stores,
        base.group,
        base.resources.clone(),
    ));
    stage.roots.structures = vec![view(248, 3, false), view(249, 4, false)];
    let mut roots = roots();
    roots[1] = Root::Table(HEAP);
    let inputs = inputs(&roots);
    let mut heaps = Slots::default();
    let mut kept = Kept::default();
    assert!(bind_stage(
        &stage,
        &inputs,
        [None, None],
        (&mut heaps, &Zero),
        &mut kept
    ));
    assert_eq!(
        kept.0[1..],
        [
            root_view(3, ViewKind::Srv, (HEAP << 8 | 8) | STRUCTURE),
            root_view(4, ViewKind::Srv, STRUCTURE),
        ]
    );
}

/// A stage reading its hits' corners binds, after its host top levels,
/// the instance array of the top level each structure view binds, at its
/// root UAV from 240, and the pool of copies at 244.
#[test]
fn binds_copies_of_the_triangles() {
    let mut stage = stage(Vec::new(), Vec::new(), Vec::new());
    let base = Arc::clone(&stage.translation);
    let mut program = base.program.clone();
    program.structures = vec![
        StructureView {
            register: 248,
            slot: 1,
            dword: 8,
        },
        StructureView {
            register: 249,
            slot: 6,
            dword: 24,
        },
    ];
    stage.translation = Arc::new(Translation::held_whole(
        program,
        base.stores,
        base.group,
        base.resources.clone(),
    ));
    stage.roots.structures = vec![view(248, 3, false), view(249, 4, false)];
    stage.roots.copies = vec![
        view(240, 5, false),
        view(244, 6, false),
        view(241, 7, false),
    ];
    let mut roots = roots();
    roots[1] = Root::Table(HEAP);
    let inputs = inputs(&roots);
    let mut heaps = Slots::default();
    let mut kept = Kept::default();
    assert!(bind_stage(
        &stage,
        &inputs,
        [None, None],
        (&mut heaps, &Zero),
        &mut kept
    ));
    assert_eq!(
        kept.0[3..],
        [
            root_view(5, ViewKind::Uav, (HEAP << 8 | 8) | ARRAY),
            root_view(6, ViewKind::Uav, POOL),
            root_view(7, ViewKind::Uav, ARRAY),
        ]
    );
}
