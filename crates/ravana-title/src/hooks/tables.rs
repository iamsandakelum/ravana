//! The game's fills of descriptor tables: a flush that needs a table takes
//! it from its context's transient page, copies one 32-byte record into
//! it for each entry of the table's layout from the context's arrays of
//! views, and binds it in the same flush on the same thread; nothing
//! writes the table after its fill. Graphics and compute have one fill
//! each, reached only through a jump from a wrapper that moves the context
//! to its page state.

use super::Function;

/// Where a table's layout keeps what the fill reads, as offsets in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableLayout {
    /// The table's slot count, two bytes.
    pub count_at: usize,
    /// The fill's run of shader resource views, a byte.
    pub resources_at: usize,
    /// The fill's run of unordered access views, a byte.
    pub unordered_at: usize,
    /// The fill's run of constant views, a byte.
    pub constants_at: usize,
    /// The first entry, four bytes each, the runs one after another: the
    /// entry's slot in the table at bit [`TableLayout::slot_shift`].
    pub entries_at: usize,
    /// Where an entry keeps its slot in the table, ten bits.
    pub slot_shift: u32,
}

/// The fills of descriptor tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableFills {
    /// `fill(page_state, layout, table)` for graphics: copies the table's
    /// records to the processor address `table`, as `layout` lays it out.
    pub graphics: Function,
    /// The same for compute.
    pub compute: Function,
    /// How a layout is read.
    pub layout: TableLayout,
}

/// Eight pushes: r15, r14, r13, r12, rsi, rdi, rbp and rbx.
const PUSH_EIGHT: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
];

/// Build 1.0.2.1's.
pub(super) const TABLE_FILLS_1_0_2_1: TableFills = TableFills {
    graphics: Function {
        offset: 0x4D9_EFD0,
        start: PUSH_EIGHT,
        moved: &[],
    },
    compute: Function {
        offset: 0x4EE_C8E0,
        start: PUSH_EIGHT,
        moved: &[],
    },
    layout: TableLayout {
        count_at: 8,
        resources_at: 11,
        unordered_at: 13,
        constants_at: 15,
        entries_at: 24,
        slot_shift: 16,
    },
};

impl TableFills {
    /// The fills code is put in the place of, each with its name for the
    /// log.
    pub fn functions(&self) -> [(&'static str, Function); 2] {
        [
            ("graphics table fill", self.graphics),
            ("compute table fill", self.compute),
        ]
    }

    /// Checks every fill of the image at `base` with `holds`: the first
    /// whose start differs, as its offset from the base, or `None`.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}
