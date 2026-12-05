//! The game's statements that a range of its graphics heap is written, for
//! the heap fed on the card: the functions whose calls say a range is
//! final, each reached only by direct calls, a pointer or a jump to its
//! start and never inlined, so code put in place of its start sees every
//! call, and the globals and the offsets in the game's structures the code
//! reads to turn the calls' arguments into ranges.

use super::Function;

/// The heap's functions, globals and structure offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapEvents {
    /// `fn(address, length) -> u64`: writes cached heap memory back; the
    /// range is final at the call. The frame heaps' write-back job calls it
    /// with each of heaps 1 to 3 from its base to its bottom cursor, and the
    /// pool region whole.
    pub write_back: Function,
    /// `fn()`: moves each frame heap to its next buffer, on the update
    /// thread while the render thread waits; at its start the ending
    /// frame's bases and cursors still stand.
    pub flip: Function,
    /// `fn(batch, ..) -> u64`: the graphics queue's enqueue of a batch; at
    /// its start the pages on its entries' freed chains are final. A
    /// mid-frame enqueue that keeps its page calls it too, on its thread,
    /// after it closed its lists and trimmed its cursor.
    pub enqueue_lists: Function,
    /// `fn(queue, batch, ..) -> u64`: the compute queues' enqueue, the same
    /// chains.
    pub enqueue_batch: Function,
    /// `fn(queue, batch) -> u64`: a batch never run gives back the pages on
    /// its entries' freed chains, the one release besides the enqueues'.
    pub discard_batch: Function,
    /// `fn(lists, &token, context) -> u64`: a graphics context's mid-frame
    /// enqueue that keeps its page: closes its lists, trims its cursor and
    /// enqueues them on the same thread.
    pub kick: Function,
    /// `fn(lists, &token, context) -> u64`: an asynchronous compute
    /// context's enqueue that keeps its page, handed to a scheduler that
    /// may enqueue it later on another thread.
    pub kick_async: Function,
    /// `fn(context)`: when the context's flag byte says so, closes its
    /// lists keeping its page and enqueues them on the same thread.
    pub end_phase_submit: Function,
    /// The writers of material constants, each `fn(material, ..)`, whose
    /// bytes are final when it returns: every block and the texture-index
    /// table at a material's making; one block, copied when stamped; one
    /// parameter copied from another material's, in place; a texture's
    /// index; and the whole table.
    pub material_create: Function,
    /// See [`HeapEvents::material_create`].
    pub material_set_param: Function,
    /// See [`HeapEvents::material_create`].
    pub material_copy_param: Function,
    /// See [`HeapEvents::material_create`].
    pub material_set_texture: Function,
    /// See [`HeapEvents::material_create`].
    pub material_rebuild_textures: Function,
    /// `fn(material, context, descriptor)`: binds the table and the blocks
    /// the descriptor names, stamping each named handle with the frame
    /// count, once a draw.
    pub material_bind: Function,
    /// `fn(set) -> u64`: writes one record of the record pool when the
    /// set's word at the pool's offset is negative at the call; its low
    /// bits are the record's index.
    pub record_rebuild: Function,
    /// `fn(item, model, ..) -> u64`: writes the draw record at the item's
    /// offset, on every path, which nothing writes back.
    pub draw_record_build: Function,
    /// `fn(view) -> u64`: the first call of a view's finish, on a job
    /// worker, which stores the instances of its entities not culled on the
    /// card into the per-level lists of their items, in frame heap 5; at
    /// its return those lists are final.
    pub view_finish: Function,
    /// Where the view's finish finds its items.
    pub view_items: ViewItems,
    /// The frame heaps' globals.
    pub frame_heaps: FrameHeaps,
    /// The transient pages' globals and offsets.
    pub transient: TransientPages,
    /// The material instances' offsets.
    pub materials: MaterialInstances,
    /// The record pool's global and offsets.
    pub record_pool: RecordPool,
    /// The offset in an item of its draw record's address, and the record's
    /// bytes.
    pub draw_record_at: usize,
    /// See [`HeapEvents::draw_record_at`].
    pub draw_record: usize,
}

/// Where a view's finish finds the instance lists it fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewItems {
    /// The view's index in the view structure.
    pub view_at: usize,
    /// The global table of entity lists by view, and its stride.
    pub lists: usize,
    /// See [`ViewItems::lists`].
    pub list_stride: usize,
    /// In a list: its count and its entries, each of `entry` bytes with
    /// the entity at `entry_entity_at`.
    pub count_at: usize,
    /// See [`ViewItems::count_at`].
    pub entries_at: usize,
    /// See [`ViewItems::count_at`].
    pub entry: usize,
    /// See [`ViewItems::count_at`].
    pub entry_entity_at: usize,
    /// In an entity: the byte and bit that say it is culled on the card.
    pub skip_at: usize,
    /// See [`ViewItems::skip_at`].
    pub skip_bit: u8,
    /// In an entity: its items' count and the items, at most `items_most`,
    /// each with its key at `item_key_at`.
    pub item_count_at: usize,
    /// See [`ViewItems::item_count_at`].
    pub items_at: usize,
    /// See [`ViewItems::item_count_at`].
    pub items_most: usize,
    /// See [`ViewItems::item_count_at`].
    pub item_key_at: usize,
    /// How an item's key names its view and sub-view: the shifts and mask.
    pub view_shift: u32,
    /// See [`ViewItems::view_shift`].
    pub sub_shift: u32,
    /// See [`ViewItems::view_shift`].
    pub sub_mask: u32,
    /// In an item: its per-level lists, `lods` of them, each entry of
    /// `list_entry` bytes, with the record count at `record_count_at`.
    pub lod_lists_at: usize,
    /// See [`ViewItems::lod_lists_at`].
    pub lods: usize,
    /// See [`ViewItems::lod_lists_at`].
    pub list_entry: usize,
    /// See [`ViewItems::lod_lists_at`].
    pub record_count_at: usize,
}

/// The frame heaps' globals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeaps {
    /// Each heap's base, eight bytes a heap.
    pub base: usize,
    /// Each heap's state, eight bytes a heap, its bottom cursor the low
    /// dword.
    pub state: usize,
    /// Each heap's buffers, `buffer_slots` of eight bytes at `buffer_stride`
    /// a heap.
    pub buffers: usize,
    /// See [`FrameHeaps::buffers`].
    pub buffer_stride: usize,
    /// See [`FrameHeaps::buffers`].
    pub buffer_slots: usize,
    /// Each heap's buffer size and buffer count, four bytes a heap each.
    pub sizes: usize,
    /// See [`FrameHeaps::sizes`].
    pub counts: usize,
    /// The heaps the write-back job writes back.
    pub written_back: [usize; 3],
    /// The heaps only the card writes.
    pub cards: [usize; 1],
    /// The pool region's address and size.
    pub pool: usize,
    /// See [`FrameHeaps::pool`].
    pub pool_size: usize,
}

/// The transient pages' globals and offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransientPages {
    /// The pool's base, size, page count and page size.
    pub pool_base: usize,
    /// See [`TransientPages::pool_base`].
    pub pool_size: usize,
    /// See [`TransientPages::pool_base`].
    pub page_count: usize,
    /// See [`TransientPages::pool_base`].
    pub page_size: usize,
    /// In a batch: its first entry; in an entry, the next and the head of
    /// its freed chain; in a page record, the next on that chain and the
    /// page's memory.
    pub batch_entries_at: usize,
    /// See [`TransientPages::batch_entries_at`].
    pub entry_next_at: usize,
    /// See [`TransientPages::batch_entries_at`].
    pub entry_freed_at: usize,
    /// See [`TransientPages::batch_entries_at`].
    pub page_next_at: usize,
    /// See [`TransientPages::batch_entries_at`].
    pub page_memory_at: usize,
    /// In an entry, the head of its chain of pages taken; in a page record,
    /// the next on it.
    pub entry_taken_at: usize,
    /// See [`TransientPages::entry_taken_at`].
    pub page_next_taken_at: usize,
    /// In a context's page state: its page record, cursor and bytes left.
    pub page_at: usize,
    /// See [`TransientPages::page_at`].
    pub cursor_at: usize,
    /// See [`TransientPages::page_at`].
    pub left_at: usize,
    /// The step a cursor is trimmed to before a keep-enqueue.
    pub trim: usize,
    /// In a context: its page state; the flag byte of its end of phase and
    /// the value that enqueues.
    pub context_lists_at: usize,
    /// See [`TransientPages::context_lists_at`].
    pub submit_flag_at: usize,
    /// See [`TransientPages::context_lists_at`].
    pub submit_flag: u8,
}

/// The material instances' offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaterialInstances {
    /// In a material: its handles, each of `handle` bytes with its stamp
    /// at `stamp_at`.
    pub handles_at: usize,
    /// See [`MaterialInstances::handles_at`].
    pub handle: usize,
    /// See [`MaterialInstances::handles_at`].
    pub stamp_at: usize,
    /// In its description: the block count and the blocks' sizes.
    pub block_count_at: usize,
    /// See [`MaterialInstances::block_count_at`].
    pub block_sizes_at: usize,
    /// Its parameters, each of `param_stride` bytes, with its block and its
    /// kind, a constant's being `param_constant`.
    pub params_at: usize,
    /// See [`MaterialInstances::params_at`].
    pub param_stride: usize,
    /// See [`MaterialInstances::params_at`].
    pub param_block_at: usize,
    /// See [`MaterialInstances::params_at`].
    pub param_kind_at: usize,
    /// See [`MaterialInstances::params_at`].
    pub param_constant: u8,
    /// The texture-index table's slot count and the bytes of a slot.
    pub table_slots_at: usize,
    /// See [`MaterialInstances::table_slots_at`].
    pub table_slot: usize,
    /// The global base of the view index.
    pub view_index_base: usize,
    /// In a bind's descriptor: the root, view and textures bytes, and the
    /// root value that binds no constants.
    pub bind_root_at: usize,
    /// See [`MaterialInstances::bind_root_at`].
    pub bind_view_at: usize,
    /// See [`MaterialInstances::bind_root_at`].
    pub bind_textures_at: usize,
    /// See [`MaterialInstances::bind_root_at`].
    pub no_root_constant: u8,
}

/// The record pool's global and offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordPool {
    /// In a set: the word that, negative, says a record is written, and
    /// the mask of its index.
    pub rebuild_at: usize,
    /// See [`RecordPool::rebuild_at`].
    pub index_mask: u64,
    /// The pool's global; in it, the records and their stride; a record's
    /// bytes.
    pub pool: usize,
    /// See [`RecordPool::pool`].
    pub records_at: usize,
    /// See [`RecordPool::pool`].
    pub stride_at: usize,
    /// See [`RecordPool::pool`].
    pub record: usize,
}

/// Three pushes: r15, r14 and r13.
const PUSH_R15_R14_R13: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55];

/// Three pushes: r15, r14 and r12.
const PUSH_R15_R14_R12: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54];

/// Three pushes: r15, r14 and rsi.
const PUSH_R15_R14_RSI: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x56];

/// A function at `offset` that starts with `start`, nothing in it moved.
const fn plain(offset: usize, start: &'static [u8]) -> Function {
    Function {
        offset,
        start,
        moved: &[],
    }
}

/// Build 1.0.2.1's.
pub(crate) const HEAP_EVENTS_1_0_2_1: HeapEvents = HeapEvents {
    write_back: plain(0x4E4_B670, &[0x48, 0x8D, 0x44, 0x0A, 0xFF]),
    flip: Function {
        offset: 0x267_84B0,
        start: &[0x0F, 0xB6, 0x05, 0x4D, 0x5E, 0x13, 0x05],
        moved: &[3],
    },
    enqueue_lists: plain(0x2A_42D0, PUSH_R15_R14_R13),
    enqueue_batch: plain(0x60_7530, PUSH_R15_R14_R13),
    discard_batch: plain(0x1F_6130, PUSH_R15_R14_R13),
    kick: plain(0x5_7300, PUSH_R15_R14_RSI),
    kick_async: plain(0x9_4460, PUSH_R15_R14_RSI),
    end_phase_submit: plain(0x6_0780, &[0x56, 0x53, 0x48, 0x83, 0xEC, 0x28]),
    material_create: plain(0x4F9_66A0, PUSH_R15_R14_R13),
    material_set_param: plain(0x4F9_6890, PUSH_R15_R14_R13),
    material_copy_param: plain(0x128_08C0, PUSH_R15_R14_R12),
    material_set_texture: plain(0x4F6_69B0, PUSH_R15_R14_R12),
    material_rebuild_textures: plain(0x249_A790, &[0x55, 0x41, 0x57, 0x41, 0x56]),
    material_bind: plain(0x4DA_8BD0, PUSH_R15_R14_R13),
    record_rebuild: plain(0x4F3_F640, &[0x41, 0x56, 0x56, 0x57, 0x53]),
    draw_record_build: plain(0x35A_3B80, PUSH_R15_R14_R13),
    view_finish: plain(0x3_1890, PUSH_R15_R14_R13),
    view_items: ViewItems {
        view_at: 0x184,
        lists: 0x856_3F08,
        list_stride: 16,
        count_at: 4,
        entries_at: 8,
        entry: 24,
        entry_entity_at: 8,
        skip_at: 0x33C,
        skip_bit: 4,
        item_count_at: 0x2B0,
        items_at: 0x160,
        items_most: 23,
        item_key_at: 0xA0,
        view_shift: 25,
        sub_shift: 23,
        sub_mask: 3,
        lod_lists_at: 0x28,
        lods: 4,
        list_entry: 4,
        record_count_at: 32,
    },
    frame_heaps: FrameHeaps {
        base: 0x77A_E310,
        state: 0x77A_E340,
        buffers: 0x77A_E1D0,
        buffer_stride: 0x18,
        buffer_slots: 3,
        sizes: 0x77A_E260,
        counts: 0x77A_E280,
        written_back: [1, 2, 3],
        cards: [4],
        pool: 0x77A_E390,
        pool_size: 0x77A_E398,
    },
    transient: TransientPages {
        pool_base: 0x75D_F1B8,
        pool_size: 0x75D_F1D0,
        page_count: 0x75D_F1C8,
        page_size: 0x75D_F1CC,
        batch_entries_at: 0x58,
        entry_next_at: 0x70,
        entry_freed_at: 0x68,
        page_next_at: 0x38,
        page_memory_at: 0x10,
        entry_taken_at: 0x60,
        page_next_taken_at: 0x30,
        page_at: 0x88,
        cursor_at: 0x90,
        left_at: 0x98,
        trim: 0x80,
        context_lists_at: 0x1_2780,
        submit_flag_at: 0xC,
        submit_flag: 1,
    },
    materials: MaterialInstances {
        handles_at: 0x30,
        handle: 16,
        stamp_at: 8,
        block_count_at: 0,
        block_sizes_at: 24,
        params_at: 80,
        param_stride: 16,
        param_block_at: 8,
        param_kind_at: 12,
        param_constant: 3,
        table_slots_at: 3325,
        table_slot: 4,
        view_index_base: 0xA94_3AA8,
        bind_root_at: 0,
        bind_view_at: 1,
        bind_textures_at: 2,
        no_root_constant: 0xFF,
    },
    record_pool: RecordPool {
        rebuild_at: 16,
        index_mask: 0x3F_FFFF,
        pool: 0x8F2_37C8,
        records_at: 16,
        stride_at: 32,
        record: 48,
    },
    draw_record_at: 0x60,
    draw_record: 92,
};

impl HeapEvents {
    /// The functions code is put in the place of, each with its name for
    /// the log, in the order it is put there.
    pub fn functions(&self) -> [(&'static str, Function); 17] {
        [
            ("write-back", self.write_back),
            ("flip", self.flip),
            ("enqueue of lists", self.enqueue_lists),
            ("enqueue of a batch", self.enqueue_batch),
            ("discard of a batch", self.discard_batch),
            ("kick", self.kick),
            ("asynchronous kick", self.kick_async),
            ("end of a phase", self.end_phase_submit),
            ("material making", self.material_create),
            ("material parameter", self.material_set_param),
            ("material parameter copy", self.material_copy_param),
            ("material texture", self.material_set_texture),
            ("material texture table", self.material_rebuild_textures),
            ("material bind", self.material_bind),
            ("record rebuild", self.record_rebuild),
            ("draw record", self.draw_record_build),
            ("view finish", self.view_finish),
        ]
    }

    /// Checks every function of the image at `base` with `holds`, which
    /// says whether the bytes at an address are the ones given: the first
    /// whose start differs, as its offset from the base, or `None` when all
    /// are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }

    /// The globals it reads, as offsets from the image's base.
    pub fn globals(&self) -> [usize; 16] {
        let (frames, pages) = (self.frame_heaps, self.transient);
        [
            self.view_items.lists,
            frames.base,
            frames.state,
            frames.buffers,
            frames.sizes,
            frames.counts,
            frames.pool,
            frames.pool_size,
            pages.pool_base,
            pages.pool_size,
            pages.page_count,
            pages.page_size,
            self.materials.view_index_base,
            self.record_pool.pool,
            frames.base + 8 * frames.cards[0],
            frames.state + 8 * frames.written_back[2],
        ]
    }
}
