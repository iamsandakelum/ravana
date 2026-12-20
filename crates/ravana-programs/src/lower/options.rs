//! What a lowering is told besides the program: facts about the host it is
//! for, the switches in force, each read once by the caller, and the modes
//! the driver lowers a console wave of 64 lanes in.

use crate::dxil::container::Kind;
use crate::emit::screen_effects::ScreenEffects;
use crate::emit::switches::{GroupSync, LoopLimit, Optimisation};
use crate::lift::{SeeThrough, Steps};
use crate::native::ColourExports;

/// The float forms a host's own operations can stand for, one bit each.
pub mod float_forms {
    /// Maximum and minimum order -0 below +0, as the console's do.
    pub const MAX_MIN: u32 = 1;
    /// A product stands for the legacy product where no factor can be an
    /// infinity or a NaN while the other is 0.
    pub const LEGACY: u32 = 2;
    /// A median of a value and two constants is a clamp by them.
    pub const MED3: u32 = 4;
    /// The fraction never reaches 1.
    pub const FRACT: u32 = 8;
    /// A legacy product's zero keeps its sign exact: +0.
    pub const ZERO_SIGN: u32 = 16;
}

/// What the title's ray-tracing node tests find.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeTests {
    /// The title's structure builder runs, so the structures in its
    /// memory are built: each test reads its node.
    Read,
    /// They are not built: every test misses at once and reads nothing,
    /// a box entering no child and anything else the triangle's miss, so
    /// a walk ends at its first node.
    Missed,
    /// They are not built, and the program's rays only ask whether
    /// something lies on their way: a box enters one child, a stand-in
    /// triangle that every triangle test hits near the ray's end, so a
    /// ray is occluded as the built structures would mostly have it
    /// where such rays are traced; nothing is read.
    Occluded,
}

/// Facts about the host a program is lowered for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each fact is the host's own yes or no, told apart by name"
)]
pub struct HostFacts {
    /// The view heap's slot of a view of nothing, which view indices past
    /// the heap read; 0 for none.
    pub null_slot: u32,
    /// The slots, from 0, a capped card's view heap keeps for the title's
    /// own, a view of nothing at the slot past them and the host's scratch
    /// slots past that whatever the title's heap: a view index of a title
    /// slot at or past it, as a program computes one into the heap or into
    /// a table starting among the title's slots, reads a view of nothing
    /// rather than one of the slots the host keeps there for itself; 0 for
    /// none, on a card that does not cap its heaps.
    pub title_slots: u32,
    /// The first title slot whose reads a program reports, where the host
    /// takes reports: the lanes of each wave that pick a view at or past
    /// it, and those of them past `title_slots`, added at the program's
    /// place in the raw view below the null slot; never in a pixel program
    /// whose depth test does not come before it, nor in one lowered for
    /// lane pairs. 0 for none.
    pub report_from: u32,
    /// The float forms the host's own operations stand for, the bits of
    /// [`float_forms`]; 0 for none.
    pub float_forms: u32,
    /// The view heap's slot of the raw twin of slot 0, a power of two
    /// above every title slot, where the host keeps a raw view of each
    /// slot's bytes at this base plus the slot; 0 for none.
    pub raw_twins: u32,
    /// The most lanes the host's waves have, 0 where unknown: at 32 a
    /// console wave of 64 lanes runs as two host waves.
    pub widest_wave: u32,
    /// Whether the host binds the descriptor tables' lists, at root SRV
    /// [`crate::emit::binding::LISTS_SLOT`], with a host word
    /// [`crate::emit::binding::HostWord::TableList`] giving each table's
    /// place among them: a view a table holds, read at a place the program
    /// names outright, is then the heap slot the word at the table's place
    /// names, rather than the heap slot at the table's place in the heap. A
    /// read at a place the program computes, sampler tables and views
    /// picked from the heap itself are read as before.
    pub table_lists: bool,
    /// Whether a constant buffer a table holds, read through the table's
    /// list, is read as a root constant view the host binds at the
    /// constants' address rather than through a view the list names: the
    /// `k`-th such entry at register
    /// [`crate::emit::binding::TABLE_CBVS`] plus `k`, its reads the rows
    /// any constant view's are. Only an entry whose bindings all declare a
    /// constant buffer and that every read through its list reads as
    /// constants is read so, the first
    /// [`crate::emit::binding::MOST_TABLE_CBVS`] of them; the program names
    /// them to the host ([`crate::lower::LowerOutput::listed`]). Never with
    /// raw twins.
    pub lists_by_address: bool,
    /// Whether the host is an AMD card, whose driver's compiler is given
    /// its own forms of some of the console's code, as the switches keep
    /// them.
    pub amd: bool,
    /// Whether the host is an NVIDIA card, whose vertex, pixel and mesh
    /// programs read their user data at rows the driver cannot know, as
    /// [`LowerSwitches::user_zero`] keeps them
    /// ([`crate::emit::binding::HostWord::Zero`]).
    pub nvidia: bool,
    /// The RDNA generation of an AMD card's chip, 2 for an RX 6000 card;
    /// 0 for a chip the host does not know and for every other card.
    pub rdna: u8,
    /// Whether the host runs under the compatibility layer that runs
    /// Windows programs on Linux, its programs given to the card's Vulkan
    /// driver by the D3D12-to-Vulkan layer's translator, which an AMD card's
    /// forms [`AmdForms::WRITTEN_VIEWS`] answers.
    pub layered: bool,
    /// Whether a program reports its events at its place in the raw view
    /// at [`crate::emit::binding::events_slot`] of the null slot: each lane
    /// cut off at a loop's limit, each meeting of a console wave's halves
    /// that one host wave gives up waiting for the other, and each stepped
    /// walk capped; never in a pixel program whose depth test does not come
    /// before it. Off, a program carries none of it.
    pub events: bool,
    /// Whether the byte of each raw access is held below 2 GiB, as the
    /// host adds a raw view's byte to the view's address without bounding
    /// it, where a byte the program computes that wraps below zero reads or
    /// writes memory no view holds: under the compatibility layer on an
    /// NVIDIA card. Accesses into structured views are left as they are.
    pub bounded_offsets: bool,
    /// Whether a load of a buffer a table's entry holds as a view for
    /// reading of four dwords, raw, by index, of a byte or 16 bits or by a
    /// scalar load, reads the entry's record in the image of the title's
    /// view heap at root SRV [`crate::emit::binding::IMAGE_SLOT`]: where
    /// its kind word says the buffer reads by address, at the address its
    /// descriptor gives, through the copies run and the memory directory,
    /// bounded as the console bounds it; elsewhere as before. The entries
    /// are named to the host ([`crate::lower::LowerOutput::record_reads`]).
    pub buffer_records: bool,
    /// With [`Self::buffer_records`], whether a buffer whose record does
    /// not read by address reads through the view of the buffer handle its
    /// kind word names, the view at [`Self::handle_base`] plus its number,
    /// rather than through the entry's view: raw, of a byte or 16 bits, by
    /// index and by scalar loads as the records' are, and loads through a
    /// format of 32-bit channels too. A record naming no buffer handle, or
    /// one past [`Self::handles`], reads the null of the access's kind past
    /// the handles, so no such load reads a table's list.
    pub buffer_handles: bool,
    /// With [`Self::buffer_records`], the copies run's first split value:
    /// a page entry naming one at or past it names a split page's slot in
    /// the directory past its page entries, one a split value, read for
    /// the sub-page a record's base lies in; 0 reads the page's entry
    /// alone.
    pub split_first: u32,
    /// With [`Self::buffer_records`], the views of the copies run: each
    /// value's view for writing has a twin for reading, a raw view of the
    /// same copy, this many slots past it, at
    /// [`crate::emit::binding::HostWord::CopiesBase`] plus this plus the
    /// value, which loads through records read.
    pub copies_run: u32,
    /// With [`Self::buffer_records`], whether a record whose descriptor's
    /// base lies in the fed graphics heap, as the host words
    /// [`crate::emit::binding::HostWord::FedStart`] and
    /// [`crate::emit::binding::HostWord::FedLength`] give it, reads through
    /// the fed heap's value, the place of its base found with no directory
    /// read where a branch can be made.
    pub fed_path: bool,
    /// Whether a texture a table's entry holds as a view for reading of
    /// eight dwords, loaded, sampled, gathered, asked its size or level of
    /// detail or read as numbers, takes its view from the entry's record in
    /// the image of the title's view heap at root SRV
    /// [`crate::emit::binding::IMAGE_SLOT`]: where its kind word names an
    /// image handle below [`Self::handles`], the view at
    /// [`Self::handle_base`] plus its number; where it names a view of
    /// another kind or a handle past them, the null of the texture's
    /// dimension among the nulls past the handles; where it names none, or
    /// the slot lies past the image, the entry's view as before. The
    /// entries are named to the host
    /// ([`crate::lower::LowerOutput::image_reads`]). Nothing changes
    /// without handles.
    pub image_records: bool,
    /// With [`Self::image_records`] or [`Self::buffer_handles`], the view
    /// heap slot of handle 0 of the region of handles, views made once that
    /// records name by number.
    pub handle_base: u32,
    /// With [`Self::image_records`] or [`Self::buffer_handles`], the
    /// handles the region holds, the nulls of every kind of view from the
    /// slot past them; 0 for no region.
    pub handles: u32,
}

impl HostFacts {
    /// Whether the host takes every one of the AMD card's `forms`, as
    /// `switches` keep them: on an AMD card alone.
    pub const fn takes(&self, switches: &LowerSwitches, forms: AmdForms) -> bool {
        self.amd && switches.amd.keeps(forms)
    }

    /// Whether the host takes every one of the compatibility layer's
    /// `forms`, as `switches` keep them: under the layer alone.
    pub const fn takes_layer(&self, switches: &LowerSwitches, forms: LayerForms) -> bool {
        self.layered && switches.layer.keeps(forms)
    }

    /// Whether a program of `kind` adds the host's zero word to the row of
    /// every other user word it reads
    /// ([`crate::emit::binding::HostWord::Zero`]): a vertex, pixel or mesh
    /// program on an NVIDIA card, unless `switches` leave it out. Compute
    /// programs and other cards read each row the code names.
    pub const fn hides_rows(&self, switches: &LowerSwitches, kind: Kind) -> bool {
        self.nvidia && switches.user_zero && !matches!(kind, Kind::Compute)
    }
}

/// The forms an AMD card's driver is given in place of the plain ones,
/// one bit each, each kept unless its switch is `0`; none applies on
/// another card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AmdForms(u32);

impl AmdForms {
    /// A buffer's size query takes a heap handle of its own, its index
    /// marked as differing between lanes and kept apart from the index of
    /// the handle the buffer's loads take: the driver's compiler fails, a
    /// null read, on a size query through the loads' handle.
    pub const SIZE_HANDLES: Self = Self(1);
    /// A pixel program's heap index the program does not mark as
    /// differing between lanes, nor a constant, is read from the wave's
    /// first lane before its clamp: the driver's compiler takes a uniform
    /// handle's index from a vector register otherwise and can read past
    /// the view heap, which removes the card.
    pub const HEAP_FIRST_LANE: Self = Self(2);
    /// Every view for writing a compute program takes from the heaps is
    /// globally coherent where the program writes memory, meets at a
    /// barrier and reads memory: the card may run a group's waves on two
    /// compute units with caches of their own, so a read after the barrier
    /// could find what its unit's cache held before another wave's write.
    pub const COHERENT_VIEWS: Self = Self(4);
    /// A compute program in console waves of 64 that reads a lane's value
    /// as the wave's first, where its lanes are not lowered as the
    /// console's, asks for host waves of 64, so the host's first lane is
    /// the console wave's rather than a half's, which the card's own choice
    /// of 32 lanes could make it.
    pub const WHOLE_WAVES: Self = Self(8);
    /// Each memory atomic of the console's ray-tracing structure builder,
    /// the programs that keep their root parameters in a user table, comes
    /// after a fence of the memory every group writes, so the leaves and
    /// nodes a group wrote reach memory before the atomic that hands them
    /// to another group is seen.
    pub const BVH_FENCES: Self = Self(16);
    /// A block that only jumps on, reached by one edge of a block that does
    /// not also go where it jumps, is left out as the program is written,
    /// that block going straight on: one exit a loop, as the PC's compiler
    /// writes loops, where the driver's compiler kept values in registers
    /// across an empty block for each exit.
    pub const JOIN_EDGES: Self = Self(32);
    /// A vertex or pixel program in waves of 32 reads the lanes of its own
    /// half of a host wave of 64, each half standing for a console wave of
    /// its own: its masks are its half's word of the host's ballot, its
    /// lane numbers those within the half, and the lanes it reads its
    /// half's, as the driver may run such programs in waves of 64.
    pub const HALF_WAVES: Self = Self(64);
    /// Under the compatibility layer, every view for writing a compute
    /// program [`Self::COHERENT_VIEWS`] takes from the heaps is stored
    /// through once, past its last element, where the card drops the
    /// store: the D3D12-to-Vulkan layer's translator marks a view the
    /// program only reads as never written, and AMD's open-source driver
    /// then kept such a view's loads in a compute unit's cache across the
    /// group's barrier, missing what the group's waves on the other compute
    /// unit wrote.
    pub const WRITTEN_VIEWS: Self = Self(128);
    /// A buffer access through a view picked from the heap reads the view
    /// of nothing where the host's stride table says the slot holds no
    /// buffer view and no constant buffer: AMD's cards can fault reading a
    /// texture's descriptor as a buffer's.
    pub const BUFFER_SLOTS: Self = Self(256);
    /// Every ray query skips procedural primitives, which the host's
    /// structures never hold, unless it skips triangles: the driver's walk
    /// then tests triangles alone.
    pub const TRIANGLE_QUERIES: Self = Self(1024);
    /// A branch on a bit made by negating another takes that other bit,
    /// its targets swapped: AMD's compiler took the wrong way of such a
    /// branch in one program, losing the sun's direct light.
    pub const PLAIN_BRANCHES: Self = Self(2048);
    /// With AMD's own driver, a loop whose closing jump goes back
    /// unconditionally from a block that only one branch reaches counts its
    /// round at that branch, and a lane at the limit leaves by the
    /// branch's other side, the loop's own exit, rather than out of the
    /// program from the closing jump: a second way out of each loop made
    /// the driver's compiler keep the whole program's values live through
    /// its loops.
    pub const LOOP_EXIT: Self = Self(4096);
    /// Every form.
    pub const ALL: Self = Self(7679);

    /// Whether every form of `forms` is kept.
    pub const fn keeps(self, forms: Self) -> bool {
        self.0 & forms.0 == forms.0
    }

    /// The same without the forms of `forms`.
    #[must_use]
    pub const fn without(self, forms: Self) -> Self {
        Self(self.0 & !forms.0)
    }
}

/// The forms a program is given under the compatibility layer that runs
/// Windows programs on Linux, for the D3D12-to-Vulkan layer's translator,
/// one bit each, each kept unless its switch is `0`; none applies on
/// Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayerForms(u32);

impl LayerForms {
    /// No form.
    pub const NONE: Self = Self(0);
    /// Every loop has one latch, the one block its back edges come from:
    /// a block going back to two loops' headers goes to the outer one
    /// through a latch of its own, and a header two blocks go back to is
    /// gone back to through one latch they go to; latches are then written
    /// as blocks of their own. Some builds of the layer's translator end
    /// the process on a block going back to two loops, and some never
    /// finish a loop gone back to from two blocks.
    pub const ONE_LATCH: Self = Self(1);
    /// Every return is made in one block, every other block that returned
    /// going to it. Builds of the layer's translator before its version
    /// 3.2 write a loop left both by returning and by going on to code
    /// reached from outside it so that it is left by neither of the ways
    /// out they declare, which AMD's open-source driver fails on.
    pub const ONE_RETURN: Self = Self(2);
    /// A compute program in waves of a size its group's width is no
    /// multiple of, and its threads are, declares its group as one row,
    /// each thread's place in its group and in the dispatch made from its
    /// flat number, where it reads no quad's lanes: the layer asks Vulkan
    /// for whole waves only of a group whose width is a multiple of a
    /// wave's lanes, and otherwise the driver may make a wave of any of the
    /// group's threads, where the translation reads a wave's lanes as runs
    /// of the group's flat numbers.
    pub const FLAT_GROUPS: Self = Self(4);
    /// A typed texel load through a view declared as four floats whose
    /// channels the program uses as integers somewhere and never as floats
    /// reads four 32-bit unsigned integers through the view declared so:
    /// the layer declares a view read as floats as an image of floats,
    /// which a Vulkan driver may read from a view of an integer format as
    /// floats made of its integers.
    pub const INTEGER_LOADS: Self = Self(8);
    /// Every form.
    pub const ALL: Self = Self(15);

    /// Whether every form of `forms` is kept.
    pub const fn keeps(self, forms: Self) -> bool {
        self.0 & forms.0 == forms.0
    }

    /// The same without the forms of `forms`.
    #[must_use]
    pub const fn without(self, forms: Self) -> Self {
        Self(self.0 & !forms.0)
    }

    /// The forms of this set and of `forms`.
    #[must_use]
    pub const fn union(self, forms: Self) -> Self {
        Self(self.0 | forms.0)
    }
}

/// Programs a switch names by their short hashes, 16 hex digits each with
/// commas between, at most eight of them; or every program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Programs {
    /// Whether it names every program.
    every: bool,
    /// The programs named, 0 in a place none takes.
    keys: [u64; 8],
}

impl Programs {
    /// None.
    pub const NONE: Self = Self {
        every: false,
        keys: [0; 8],
    };

    /// The program whose heap indices an RX 6000 card's driver needs marked
    /// as differing between lanes: a reported driver crash.
    pub const PER_LANE_HEAPS: Self = Self {
        every: false,
        keys: [0x3E28_EBD6_128B_D351, 0, 0, 0, 0, 0, 0, 0],
    };

    /// The programs `text` names: every one where an entry is `all`; else
    /// the keys it lists, 16 hex digits each, commas between, spaces
    /// around each ignored, the first eight taken and anything else left
    /// out; none where it is unset.
    pub fn parse(text: Option<&str>) -> Self {
        let Some(text) = text else {
            return Self::NONE;
        };
        if text
            .split(',')
            .any(|entry| entry.trim().eq_ignore_ascii_case("all"))
        {
            return Self {
                every: true,
                keys: [0; 8],
            };
        }
        let mut keys = [0; 8];
        for (place, key) in keys.iter_mut().zip(crate::lift::listed_keys(text)) {
            *place = key;
        }
        Self { every: false, keys }
    }

    /// Whether it names the program of key `key`.
    pub fn holds(self, key: u64) -> bool {
        self.every || (key != 0 && self.keys.contains(&key))
    }
}

/// The elements of a program's signatures its pipeline leaves out, a bit
/// each by the element's place in the console signature it is read from:
/// of a mesh program the per-vertex and per-primitive outputs the
/// pipeline's pixel program never reads, of that pixel program its inputs
/// of the same names, which it never reads either. An element past the
/// 64th has no bit and stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LeftOut {
    /// The elements that link the two programs left out: a mesh program's
    /// per-vertex outputs, a pixel program's inputs.
    pub elements: u64,
    /// A mesh program's per-primitive outputs left out.
    pub primitives: u64,
}

impl LeftOut {
    /// Nothing left out.
    pub const NONE: Self = Self {
        elements: 0,
        primitives: 0,
    };

    /// The places a mask holds.
    pub const PLACES: usize = 64;

    /// Whether it leaves nothing out.
    pub const fn is_none(self) -> bool {
        self.elements == 0 && self.primitives == 0
    }

    /// Whether `mask` leaves out the element at `place`.
    pub const fn leaves(mask: u64, place: usize) -> bool {
        place < Self::PLACES && mask >> place & 1 != 0
    }

    /// The 16 hex digits the translations it is made with are kept under:
    /// a two-lane hash of the two masks.
    pub fn key(self) -> String {
        let mut hash = crate::fingerprint::Hash128::new();
        for mask in [self.elements, self.primitives] {
            hash.bytes(&mask.to_le_bytes());
        }
        hash.hex()[..16].to_owned()
    }
}

/// The switches a lowering reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches, each one setting"
)]
pub struct LowerSwitches {
    /// The clean-up passes and the lowering's shortcuts.
    pub optimisation: Optimisation,
    /// How many rounds a lane runs a loop from each entry.
    pub loop_limit: LoopLimit,
    /// Whether every join feeding a join an instruction reads must have a
    /// value too, not only the joins read.
    pub strict_joins: bool,
    /// Whether 16-bit float results round to nearest even, as the
    /// console's do, rather than by the host's conversion.
    pub f16_nearest: bool,
    /// Whether a pixel program whose console tests depth before it runs,
    /// and which writes no depth or stencil, asks the host for the same.
    pub early_depth: bool,
    /// Whether a sample at level 0 of a volume through one immediate sampler
    /// that filters linearly and clamps reads eight texels and blends them
    /// in the program, rather than through the sampler.
    pub filter_3d: bool,
    /// Whether a gather at a level, made by hand of four loads, reads the
    /// texels past the level's edges as the address mode of the immediate
    /// sampler it goes through says, the border colour where an axis takes
    /// the border, rather than clamping every axis to the edge whatever
    /// the sampler says.
    pub gather_edges: bool,
    /// Whether a mesh program whose outputs pass the host's 32 KiB even at
    /// its thread count is refused, rather than given those maxima.
    pub mesh_output_strict: bool,
    /// Whether a mesh program sets the vertices and primitives its
    /// allocation request asks for, where every thread of its group asks
    /// alike, rather than its maxima.
    pub mesh_counts: bool,
    /// Whether a mesh program's outputs are stored where their values are
    /// made, rather than at the export, where that keeps what the export
    /// stores.
    pub early_stores: bool,
    /// How far barriers wait for the group.
    pub group_sync: GroupSync,
    /// Whether LDS atomics in a loop no plain LDS access leads into or
    /// stands in take a fence where the halves of a console wave would
    /// otherwise meet.
    pub loop_atomics: bool,
    /// Whether a first-lane read where not every lane of a console wave of
    /// 64 runs takes the host wave's own first lane, rather than being
    /// refused.
    pub firstlane_own: bool,
    /// A first-lane read of a value alike in every lane, made of scalars,
    /// constants and loads from addresses made of them, does not make a
    /// compute program take the console's lanes; on by default.
    pub firstlane_alike: bool,
    /// Whether the host waves of a compute program in waves of 32 lanes
    /// reading other lanes, its group past 32 threads, claim the bases of
    /// their console thread numbers from a counter the group shares, rather
    /// than taking them from their flat ids.
    pub wave_bases: bool,
    /// The tessellation pass stores its mesh records as X by one by one,
    /// for the card to run them as made.
    pub mesh_records: bool,
    /// The atmospheric fog's tile classifier appends no tile past its
    /// grid, each lane whose tile lies past it taken out before it takes
    /// a place in a list.
    pub fog_tile_bounds: bool,
    /// The raster classification's two passes over the sun shadow's
    /// tiles, the count of each class's tiles and the sort into the
    /// classes' lists, give no tile the paired-pixel class of its pair.
    pub shadow_pairs_off: bool,
    /// Whether a compute program that reads its group's id works it out
    /// from a dispatch the host folded past 65,535 groups along X, through
    /// the host word holding the groups asked for, and leaves the groups
    /// past them.
    pub fold_groups: bool,
    /// Whether the constants a compute program's first thread alone stores
    /// to fixed LDS dwords, under a test of its place in the group, are
    /// stored by that thread whether its lane still runs there or not.
    pub first_thread_setup: bool,
    /// Whether, where each console wave's halves meet on their own, a mask
    /// the program starts with, read as a number, is exchanged in its first
    /// block, rather than refused as a mask exchanged after its block.
    pub start_masks: bool,
    /// Whether a whole-wave section's value leaves it through a join only
    /// where something reads that join, rather than through every join
    /// taking it.
    pub section_joins: bool,
    /// Whether a pixel program's float colours, and the floats any program
    /// works out and stores to an image or a typed buffer, halves too,
    /// through joins, moves and choices of them, are 0 where they are a NaN
    /// or an infinity, so one such value does not spread through the game's
    /// blurs, exposure and histories. Not what the console does.
    pub nan_scrub: bool,
    /// Whether a legacy product or multiply-add whose sign of zero no use
    /// in the program can show is made as without the exact sign of zero
    /// the host's float forms keep: the plain product, or the plain fused
    /// multiply-add, where its factors allow it.
    pub zero_signs: bool,
    /// Whether a legacy product whose sign of zero is visible is made as
    /// the plain product when its zero is always +0: both factors finite
    /// and never negative, or a positive constant times a factor that is
    /// never negative.
    pub unsigned_factors: bool,
    /// Measurement only, not exact: whether every legacy product is the
    /// plain product, without the test that gives the console's +0. It
    /// exists to time what those tests cost.
    pub legacy_plain: bool,
    /// Whether the handle of a descriptor at a place no value of the
    /// program moves is made once, at the program's start, and each view
    /// index is clamped by one minimum: past the title slots a capped
    /// card's heap shows to the slot of nothing that ends them, elsewhere
    /// to the null slot.
    pub handles_once: bool,
    /// Whether a loop whose rounds its code states, from a constant to a
    /// constant by a constant step, goes without the round counter that
    /// stops a loop at the stage's limit.
    pub counted_loops: bool,
    /// Whether a lane boolean every path of which to one end passes last
    /// through one node is made as that node's and the rest's, joined by
    /// and for true and by or for false, so the guards of a region share
    /// the region's part.
    pub lane_split: bool,
    /// Whether a byte permute of a constant pattern moves the bytes each
    /// source gives together by one shift and mask.
    pub byte_moves: bool,
    /// Whether compute and mesh programs get the full group shared memory
    /// the console allocates, in 1 KiB blocks, instead of only the size
    /// their record names.
    pub lds_allocation: bool,
    /// Whether an LDS access whose place's making shows it inside the
    /// title's LDS goes without the test of its place.
    pub lds_inside: bool,
    /// Whether the group of a program ruled so zeroes its own shared memory
    /// before anything else, so a read of a dword it never writes gives 0
    /// rather than what an earlier group left there.
    pub lds_zero: bool,
    /// Whether a block closing a loop that each lane of a console wave
    /// leaves on its own counts as one not every lane runs, as a lane that
    /// left does not run it again, so the two host waves of a console wave
    /// never meet or exchange in it: such a loop that reads other lanes
    /// goes round with its whole console wave instead.
    pub lane_loops: bool,
    /// Whether the two host waves of a console wave whose group is that
    /// wave alone take turns at its LDS adds and subtracts that give back
    /// what they found, where its code holds two or more: the lower half's
    /// lanes first, the halves meeting before the upper half's go, so that
    /// every counter is reached in one order, as the console's wave
    /// reaches them, and two counters give a lane places of one rank.
    pub counter_turns: bool,
    /// Whether a first-lane read of a console wave run as two host waves
    /// with no lane of either half in `EXEC` reads the console wave's lane
    /// 0, as the console does, rather than the upper half's first lane.
    pub first_lane_empty: bool,
    /// Whether every lane of a compute program's console wave reads, after
    /// a region skipped where no lane is in `EXEC`, the scalar the region
    /// wrote once any lane ran it, as on the console: in waves of 32 lanes
    /// the join takes the value of a lane that came the wave's way; in
    /// waves of 64 run as two host waves it asks for the branch skipping
    /// the region to be taken by the whole console wave, and in the last
    /// resort takes each lane's own, the program named inexact.
    pub skipped_scalars: bool,
    /// Whether the raster classification's tile count and the tiled
    /// cascade renderer that marks its tiles read the tile flags' `R32_UINT`
    /// view through a handle of one unsigned integer, as the classifier
    /// and its two passes do, rather than of four floats.
    pub tile_words: bool,
    /// Whether the point samples of every program, through a console
    /// sampler that rounds, move up by a 512th of a texel of the level the
    /// host reads, onto the texel the console reads.
    pub rounded_points: bool,
    /// Whether a ray query's least distance below the least normal float,
    /// negative, -0 or a positive subnormal, starts the ray at +0, a NaN
    /// left to make the ray invalid, on every card: Direct3D 12 leaves a
    /// negative start undefined.
    pub ray_start: bool,
    /// Whether an LDS access whose order matters, of a compute program
    /// whose console waves each run as one host wave, takes a fence of the
    /// memory the group shares first, as the console's wave keeps its
    /// lanes' accesses in step.
    pub lds_wave_fence: bool,
    /// A pixel program's quad-mask form, for the draws the console limits
    /// to some pixels of each 2 by 2 quad: the row of the position the
    /// stage before writes, which the program takes its own in where its
    /// signature has none; none for the plain form. The form discards
    /// first each pixel whose place in its quad the host word
    /// [`crate::emit::binding::HostWord::QuadMask`] leaves out, and is never
    /// tested for depth before it runs, as a pixel it discards writes no
    /// depth. The host sets it for those draws alone; no switch reads it.
    pub quad_mask: Option<u32>,
    /// How the console's driver has a pixel program hand each render
    /// target's colour over for the pipeline it is translated for, by the
    /// target's place in the pipeline, as it picks the form from the
    /// target's format: four 32-bit values each unless the host sets it
    /// for a pipeline; no switch reads it.
    pub colour_exports: ColourExports,
    /// The outputs a mesh program, and the inputs a pixel program, are
    /// translated without for a pipeline whose pixel program never reads
    /// them: none unless the host sets it for such a pipeline; no switch
    /// reads it. An export to a row of outputs left out stores nothing.
    pub left_out: LeftOut,
    /// Whether every walk with a body, and every walk without one that
    /// splits its candidates by facing, takes the candidates the card shows
    /// it with its walk's own flags, its body or its facing deciding each
    /// one, counts them, and at 0xFFFF of them, the console walks' own cap,
    /// ends its query's walk with what it committed, in place of the round
    /// counter that stops a lane at the stage's limit; the bodies of the
    /// walks of the 64-bit form take each lane's own value where the
    /// console reads a wave's first lane, as each lane holds a candidate of
    /// its own. With it no query is made opaque and no walk steps or skips,
    /// whatever [`Self::opaque_rays`], [`Self::see_through`],
    /// [`Self::steps`] and the stepping switches say.
    pub candidates: bool,
    /// Whether the queries of the listed programs whose walks of
    /// candidates not opaque hang the card in play take every triangle
    /// as opaque, while [`Self::candidates`] is off.
    pub opaque_rays: bool,
    /// Whether the traced shadows' programs and the traced V-buffers'
    /// 32-bit builds the lift lists last are lifted, while
    /// [`Self::candidates`] is on: their walks have no opaque or stepped
    /// way, so with it off they keep their walks.
    pub lift_traces: bool,
    /// The programs among those whose walks with a body skip the
    /// triangles not opaque instead, so see-through surfaces stop none
    /// of their rays.
    pub see_through: SeeThrough,
    /// The programs among those whose walks with a body that take every
    /// triangle as not opaque step through their candidates instead,
    /// nearest first, an opaque query a step, so their bodies decide as on
    /// the console.
    pub steps: Steps,
    /// Whether the programs [`Self::see_through`] holds step through the
    /// triangles in place of skipping those not opaque: every walk with a
    /// body, an opaque triangle committing without it where the walk keeps
    /// each triangle's own opacity, and every walk that splits its
    /// triangles by facing.
    pub see_through_steps: bool,
    /// Whether the programs [`Self::steps`] holds step through the
    /// triangles of their walks with a body that keep each triangle's own
    /// opacity too, the screen probes' rays culling back faces, an opaque
    /// triangle committing without the body, in place of taking every
    /// triangle as opaque.
    pub steps_bounded: bool,
    /// Whether the bodies of the walks that step through their triangles
    /// take each lane's own value where the console reads a wave's first
    /// lane outside the loops that serve one descriptor at a time, the
    /// descriptors they load there made with each lane's own index:
    /// stepping shows the body every lane's next triangle at once, where
    /// the console's lanes meet their candidates at different node visits,
    /// so the first lane is another's than the console's.
    pub steps_own_lanes: bool,
    /// What the title's ray-tracing node tests find: missed while its
    /// structure builder does not run, as its structures are then never
    /// built, a program of shadow rays meeting a stand-in occluder.
    pub node_tests: NodeTests,
    /// The forms an AMD card's driver is given, as their switches keep
    /// them.
    pub amd: AmdForms,
    /// The forms a program is given under the compatibility layer, as
    /// their switches keep them.
    pub layer: LayerForms,
    /// Whether the vertex, pixel and mesh programs lowered for an NVIDIA
    /// card read their user data at rows the driver cannot know
    /// ([`HostFacts::hides_rows`]); no other card's programs read them so.
    pub user_zero: bool,
    /// The pixel programs that leave at their kills on an AMD card: a lane
    /// whose compare decides that every last export leaves its pixel out is
    /// discarded where the compare is made, rather than running on to the
    /// export.
    pub kills_leave: Programs,
    /// The programs whose every heap index not a constant is marked as
    /// differing between lanes on an AMD card of RDNA 2, as its driver
    /// needs.
    pub per_lane_heaps: Programs,
    /// Whether a pixel program's helper lanes keep their own value at a
    /// first-lane read, as the host's wave operations leave them out; on an
    /// AMD card without it they take the value read, and the program asks
    /// nothing of which lanes are helpers.
    pub helper_lanes: bool,
    /// The screen effects left out: a program the table lists as drawing
    /// one of them draws none of those, where its code holds the words the
    /// table gives. The cache keeps such a translation apart from the
    /// plain one, so the fingerprint leaves this out.
    pub effects_out: ScreenEffects,
}

impl LowerSwitches {
    /// Whether the listed programs' queries are made opaque, or step or
    /// skip as the switches of those say: [`Self::opaque_rays`] while
    /// [`Self::candidates`] is off, never while it is on.
    pub(crate) const fn opaque_queries(&self) -> bool {
        self.opaque_rays && !self.candidates
    }
}

impl Default for LowerSwitches {
    fn default() -> Self {
        Self {
            optimisation: Optimisation::DEFAULT,
            loop_limit: LoopLimit::DEFAULT,
            strict_joins: false,
            f16_nearest: false,
            early_depth: true,
            filter_3d: false,
            gather_edges: true,
            mesh_output_strict: false,
            mesh_counts: true,
            early_stores: true,
            group_sync: GroupSync::DEFAULT,
            loop_atomics: true,
            firstlane_own: false,
            firstlane_alike: true,
            wave_bases: true,
            mesh_records: true,
            fog_tile_bounds: true,
            shadow_pairs_off: false,
            fold_groups: true,
            first_thread_setup: true,
            start_masks: true,
            section_joins: true,
            nan_scrub: true,
            zero_signs: true,
            unsigned_factors: true,
            legacy_plain: false,
            handles_once: true,
            counted_loops: true,
            lane_split: true,
            byte_moves: true,
            lds_allocation: true,
            lds_inside: true,
            lds_zero: true,
            lane_loops: true,
            counter_turns: true,
            first_lane_empty: true,
            skipped_scalars: true,
            tile_words: true,
            rounded_points: true,
            ray_start: true,
            lds_wave_fence: true,
            quad_mask: None,
            colour_exports: ColourExports::default(),
            left_out: LeftOut::NONE,
            candidates: true,
            opaque_rays: true,
            lift_traces: true,
            see_through: SeeThrough::default(),
            steps: Steps::default(),
            see_through_steps: true,
            steps_bounded: true,
            steps_own_lanes: true,
            node_tests: NodeTests::Missed,
            amd: AmdForms::ALL,
            layer: LayerForms::ALL,
            user_zero: true,
            kills_leave: Programs::NONE,
            per_lane_heaps: Programs::PER_LANE_HEAPS,
            helper_lanes: true,
            effects_out: ScreenEffects::NONE,
        }
    }
}

/// The modes the driver lowers a program in, one attempt at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent modes, each one setting"
)]
pub struct LowerModes {
    /// Each host wave of a console wave of 64 lanes acts as a console wave
    /// of its own: no exchanges, no meetings, and masks read as numbers
    /// only by the allocation idiom.
    pub local: bool,
    /// Besides, every other mask read as a number and every lane read and
    /// write taken per host wave.
    pub local_any: bool,
    /// The two host waves of each console wave meet on their own rather
    /// than with the whole group.
    pub pairs: bool,
    /// A first half of an interpolation is evaluated as the whole
    /// interpolation it starts.
    pub first_half: bool,
    /// The forms taken only for a program every other form refuses: a DPP
    /// read of inactive lanes on other paths takes what the host holds
    /// there, LDS atomics count as writes alone when the halves are to meet
    /// around a region, a whole-wave section the run does not follow is
    /// never lowered as it stands, each named inexact where it is used;
    /// and a join of dwords read as a number, in a compute program in waves
    /// of 32 whose host lanes are the console's, takes a lane mask's ballot
    /// word.
    pub last_resort: bool,
    /// Besides, with the last resort, the region of a branch each lane
    /// takes its own way ends where its lanes join again, and an SCC join
    /// of some lane of a mask takes each lane's way in unless such a branch
    /// brings it, named inexact.
    pub bounded: bool,
    /// The program, lowered for waves of 64 lanes, is rewritten so that
    /// each host thread runs two console lanes, a host wave of 32 holding
    /// a whole console wave.
    pub lane_pairs: bool,
    /// With local waves, the group's own barriers order its LDS, so a
    /// console wave's halves never meet around it and exchange nothing: for
    /// a program whose shared dwords one lane writes and another reads
    /// between two of the console's barriers only by atomics or by one lane
    /// alone; the dwords its own arrays take, short of what the console
    /// allocates where it allocates more.
    pub own_barriers: Option<u32>,
    /// The place of the program's typed view of one unsigned 32-bit
    /// channel, whose typed loads and stores go as integers: the
    /// user-data dword holding its table's start and its dword in that
    /// table; none where it has none.
    pub word_view: Option<(u8, u32)>,
    /// The program's point samples at coordinates of the texture's size,
    /// through a console sampler that rounds, move up by a 512th of a
    /// texel of the level the host reads.
    pub rounded_points: bool,
    /// The skips are kept: a mark whose region's loops a console wave
    /// with no lane left would walk by their own tests, as its group
    /// answers together and another wave of the group has a lane, is
    /// refused, so no such wave goes round a loop the console skips.
    pub skips_kept: bool,
}
