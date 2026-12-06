//! The game's functions that make its processor's view of a texture the
//! card writes, which Ravana replaces whole so that each view takes the
//! texture's read-back buffer where the game took the texture's own
//! memory: an ocean region map's view, the water query's views of the
//! region maps, a water target's pointer, the clearing of the first set of
//! water targets through their pointers, and a water query item's making;
//! the one call of the water query's step that asks for a texture's
//! memory, retargeted; and a read-back item's copy into its destination
//! and the destination's freeing, run through Ravana first, so an item over
//! a texture the card writes copies into a block of Ravana's.

use super::Function;

/// A direct call in the game's code: where it is and its five bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallSite {
    /// Its offset from the image's base.
    pub offset: usize,
    /// Its five bytes: the call's opcode and its displacement.
    pub bytes: [u8; 5],
}

/// The game's functions the replacements call, by offset from the image's
/// base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyBackCalls {
    /// `fn(format) -> bits`: a format's bits per element.
    pub bits: usize,
    /// `fn() -> id`: the calling thread's id, which the game keeps in its
    /// thread's block.
    pub thread_id: usize,
    /// `fn(object, format, width, height, lifetime, cpu, _)`: a water target
    /// made.
    pub target_create: usize,
    /// `fn(object, format, size, lifetime, bind)`: a square water target
    /// made.
    pub square_target_create: usize,
    /// `fn(buffer, layout)`: one of a water query item's two plain buffers.
    pub item_buffer: usize,
    /// The three fills of the water query's processor sampler views, in the
    /// order its setup calls them.
    pub view_fills: [usize; 3],
    /// `fn(begin)`: a graphics context's list begun, given the context's
    /// place at [`CopyBackGlobals::list_begin_at`].
    pub list_begin: usize,
}

/// The globals and offsets the replacements read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyBackGlobals {
    /// The region map views' layout object.
    pub region_layout: usize,
    /// The three sampler views the water query's setup needs filled, whose
    /// first eight bytes it tests.
    pub views: [usize; 3],
    /// What the setup puts at its query's +0xD0.
    pub query_sampler: usize,
    /// The float the setup puts at its query's +0xD8.
    pub query_scale: usize,
    /// The game's index of its thread storage.
    pub thread_index: usize,
    /// In a thread's block of the game's: the thread id kept.
    pub thread_id_at: usize,
    /// In a thread's block of the game's: whether the thread id is kept.
    pub thread_id_set_at: usize,
    /// In a graphics context of the game's: its list, none until begun.
    pub list_at: usize,
    /// In a graphics context of the game's: what its list's beginning
    /// takes.
    pub list_begin_at: usize,
}

/// The functions Ravana replaces for the copies back, those it runs first,
/// the call it retargets, and what they use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyBack {
    /// `fn(view, rtgt, _)`: a region map's processor view.
    pub view_init: Function,
    /// `fn(query, slots, f32, f32, f32) -> byte`: the water query's views of
    /// the region maps; its one caller drops the result.
    pub views_setup: Function,
    /// `fn(object, format, width, height, cpu)`: a water target with its
    /// processor pointer at +0x10.
    pub target_view: Function,
    /// `fn()`: the first set's ten water targets zeroed through their
    /// pointers.
    pub targets_clear: Function,
    /// `fn(item, layout)`: one of the 32 water query items, its target at
    /// +0x278 and the target's texture at +0x288.
    pub item_create: Function,
    /// The water query step's call of `fn(memory, resource) -> address`, a
    /// texture's memory, read right after.
    pub query_read: CallSite,
    /// `fn(context, item)`: a read-back item's copy into its destination at
    /// +0x50, nothing without one: the copy of its texture's memory at +0x30,
    /// as many bytes as +0x24 says, recorded in the context's list, which
    /// is begun first when there is none.
    pub item_copy: Function,
    /// `fn(item)`: a read-back item's destination at +0x50, if any, freed
    /// to the game's heap and cleared.
    pub item_free: Function,
    /// The game's functions the replacements call.
    pub calls: CopyBackCalls,
    /// The globals and offsets the replacements read.
    pub globals: CopyBackGlobals,
}

/// Build 1.0.2.1's.
pub(super) const COPY_BACK_1_0_2_1: CopyBack = CopyBack {
    view_init: Function {
        offset: 0x1FE_2E30,
        start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20],
        moved: &[],
    },
    views_setup: Function {
        offset: 0x4F4_1850,
        start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53],
        moved: &[],
    },
    target_view: Function {
        offset: 0x291_3410,
        start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x38],
        moved: &[],
    },
    targets_clear: Function {
        offset: 0x5EB_EA10,
        start: &[
            0x48, 0x83, 0xEC, 0x28, 0x48, 0x63, 0x05, 0xBD, 0x57, 0x7F, 0x01,
        ],
        moved: &[7],
    },
    item_create: Function {
        offset: 0x292_60E0,
        start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30],
        moved: &[],
    },
    query_read: CallSite {
        offset: 0x149_1356,
        bytes: [0xE8, 0xE5, 0x15, 0xB4, 0x03],
    },
    item_copy: Function {
        offset: 0x97_9650,
        start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30],
        moved: &[],
    },
    item_free: Function {
        offset: 0x1F7_9130,
        start: &[0x56, 0x48, 0x83, 0xEC, 0x20],
        moved: &[],
    },
    calls: CopyBackCalls {
        bits: 0x4D9_F3C0,
        thread_id: 0x63F0,
        target_create: 0x291_34E0,
        square_target_create: 0x291_34B0,
        item_buffer: 0x1FB_66C0,
        view_fills: [0xB_4760, 0xB_46E0, 0xB_4670],
        list_begin: 0x18_8430,
    },
    globals: CopyBackGlobals {
        region_layout: 0x7EC_8940,
        views: [0x7ED_03D0, 0x7EC_8950, 0x7ED_0410],
        query_sampler: 0x7EC_8678,
        query_scale: 0xA91_D740,
        thread_index: 0x6E0_8B2C,
        thread_id_at: 0x1438,
        thread_id_set_at: 0x1440,
        list_at: 0x1_27C8,
        list_begin_at: 0x1_2780,
    },
};

impl CopyBack {
    /// The functions Ravana replaces, in the order it replaces them, each
    /// with its name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 5] {
        [
            ("the water query item's making", self.item_create),
            ("the region map view's making", self.view_init),
            ("the water query's views", self.views_setup),
            ("the water target's view", self.target_view),
            ("the water targets' clearing", self.targets_clear),
        ]
    }

    /// The read-back item's functions Ravana runs first, each going on to
    /// the game's own for what is not Ravana's, in the order it places
    /// them, each with its name for the log.
    pub fn items(&self) -> [(&'static str, Function); 2] {
        [
            ("the read-back item's copy", self.item_copy),
            ("the read-back item's freeing", self.item_free),
        ]
    }

    /// Checks every function's start and the call site in the image at
    /// `base` with `holds`, which says whether the bytes at an address are
    /// the ones given: the first that differs, as its offset from the base,
    /// or `None`.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .iter()
            .chain(self.items().iter())
            .map(|&(_, function)| function)
            .find(|function| !holds(base + function.offset, function.start))
            .map(|function| function.offset)
            .or_else(|| {
                (!holds(base + self.query_read.offset, &self.query_read.bytes))
                    .then_some(self.query_read.offset)
            })
    }
}
