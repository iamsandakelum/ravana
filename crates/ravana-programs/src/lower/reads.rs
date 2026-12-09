//! What a translation reads of its descriptor tables, for a check that runs
//! a program on made-up views: each descriptor a table or the view heap
//! holds at a place the program names outright, with what the program takes
//! it as; each table or heap the program picks views from at places it
//! computes, with what it takes them as and, where the program takes the
//! index from a root constant or a constant buffer it names outright, where
//! from; and why a program reads views no such list can give, one control
//! flow chooses among others or title memory reached by address. Nothing is
//! noted unless a caller collects it, on its thread, around the
//! translations it makes.

use std::cell::RefCell;
use std::collections::BTreeSet;

use super::descriptor::Need;
use crate::dxil::op::properties;

/// What a program takes a view as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ViewNeed {
    /// A buffer of raw dwords, for writing where `writable`.
    Raw {
        /// Whether the program writes through it.
        writable: bool,
    },
    /// A buffer of four 32-bit floats an element.
    Typed {
        /// Whether the program writes through it.
        writable: bool,
    },
    /// A buffer of structures of `stride` bytes.
    Structured {
        /// The bytes of a structure.
        stride: u32,
        /// Whether the program writes through it.
        writable: bool,
    },
    /// A constant buffer.
    Constant,
    /// A texture of the resource kind `kind` whose elements are `element`,
    /// as the module's handles name them.
    Texture {
        /// The resource kind.
        kind: u32,
        /// The element: its component type in the low byte, its count above.
        element: u32,
        /// Whether the program writes through it.
        writable: bool,
    },
    /// A sampler, one that compares where `comparison`.
    Sampler {
        /// Whether it compares.
        comparison: bool,
    },
}

impl ViewNeed {
    /// What the lowering's `need` asks of a view.
    pub(super) const fn of(need: Need) -> Self {
        match need {
            Need::Raw { unordered } => Self::Raw {
                writable: unordered,
            },
            Need::Typed { unordered } | Need::TypedWord { unordered } => Self::Typed {
                writable: unordered,
            },
            Need::Structured { stride, unordered } => Self::Structured {
                stride,
                writable: unordered,
            },
            Need::Constant => Self::Constant,
            Need::Texture {
                kind,
                unordered,
                element,
                ..
            } => Self::Texture {
                kind: kind & !(properties::WRITABLE | properties::RASTERIZER_ORDERED),
                element,
                writable: unordered,
            },
        }
    }

    /// Whether the program writes through the view.
    pub const fn writable(self) -> bool {
        match self {
            Self::Raw { writable }
            | Self::Typed { writable }
            | Self::Structured { writable, .. }
            | Self::Texture { writable, .. } => writable,
            Self::Constant | Self::Sampler { .. } => false,
        }
    }
}

/// A descriptor a program reads at a place it names outright.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TableRead {
    /// The title's root parameter of the table, whose start a user word
    /// gives; none for the view heap or the sampler heap itself, which
    /// starts at 0.
    pub table: Option<u32>,
    /// The byte the descriptor lies at past the table's start.
    pub byte: u32,
    /// What the program takes it as.
    pub need: ViewNeed,
}

/// Where the index of descriptors a program picks at places it computes
/// comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IndexSource {
    /// A root constant: the title's root parameter and the dword in it.
    Root {
        /// The title's root parameter.
        parameter: u32,
        /// The dword in it.
        dword: u32,
    },
    /// A dword of a constant buffer whose descriptor a table or the heap
    /// holds at a place the program names outright.
    Constants {
        /// The title's root parameter of the table; none for the heap.
        table: Option<u32>,
        /// The descriptor's byte past the table's start.
        byte: u32,
        /// The dword of the constant buffer.
        dword: u32,
    },
}

/// The index of descriptors a program picks at places it computes: where
/// it comes from, and how far it is shifted left before the place's
/// constant byte is added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PickedIndex {
    /// Where it comes from.
    pub source: IndexSource,
    /// The bits it is shifted left by.
    pub shift: u32,
}

/// Descriptors a program reads at places it computes, in a table or a
/// heap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PickedRead {
    /// The title's root parameter of the table, whose start a user word
    /// gives; none for the view heap or the sampler heap itself.
    pub table: Option<u32>,
    /// The constant part of the byte the descriptors lie at past the
    /// table's start, to which the computed part is added.
    pub byte: u32,
    /// What the program takes them as.
    pub need: ViewNeed,
    /// Where the computed part comes from, where it is a root constant or a
    /// constant buffer's dword named outright, shifted or not; none for
    /// any other.
    pub index: Option<PickedIndex>,
}

/// What the translations made while collecting read of their tables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reads {
    /// The descriptors read at places named outright.
    pub tables: BTreeSet<TableRead>,
    /// The tables and heaps descriptors are read from at places computed.
    pub picked: BTreeSet<PickedRead>,
    /// Why some view was read no such list can give, the first such reason
    /// met; none where every view is listed.
    pub unseen: Option<&'static str>,
}

thread_local! {
    /// What this thread's translations read, while a caller collects it.
    static COLLECTED: RefCell<Option<Reads>> = const { RefCell::new(None) };
}

/// What `work` gives, with what the translations it made on this thread
/// read of their tables.
pub fn collected<T>(work: impl FnOnce() -> T) -> (T, Reads) {
    let before = COLLECTED.with(|collected| collected.replace(Some(Reads::default())));
    let made = work();
    let reads = COLLECTED
        .with(|collected| collected.replace(before))
        .unwrap_or_default();
    (made, reads)
}

/// Notes that a translation read `read`, where reads are collected.
pub(super) fn note(read: TableRead) {
    COLLECTED.with(|collected| {
        if let Some(reads) = collected.borrow_mut().as_mut() {
            reads.tables.insert(read);
        }
    });
}

/// Notes that a translation read `read`, a descriptor at a place it
/// computes, where reads are collected.
pub(super) fn picked(read: PickedRead) {
    COLLECTED.with(|collected| {
        if let Some(reads) = collected.borrow_mut().as_mut() {
            reads.picked.insert(read);
        }
    });
}

/// Notes that a translation read a view no list can give, for `reason`,
/// where reads are collected.
pub(super) fn unseen(reason: &'static str) {
    COLLECTED.with(|collected| {
        if let Some(reads) = collected.borrow_mut().as_mut() {
            reads.unseen.get_or_insert(reason);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{PickedRead, Reads, TableRead, ViewNeed, collected, note, picked, unseen};

    /// Reads are kept only while collected, the first reason a view is
    /// unseen kept, and what was collected before comes back after.
    #[test]
    fn collects_only_around_work() {
        let read = TableRead {
            table: Some(2),
            byte: 32,
            need: ViewNeed::Constant,
        };
        let chosen = PickedRead {
            table: None,
            byte: 64,
            need: ViewNeed::Raw { writable: false },
            index: None,
        };
        note(read);
        picked(chosen);
        let ((), outer) = collected(|| {
            note(read);
            picked(chosen);
            let ((), inner) = collected(|| unseen("first"));
            assert_eq!(inner.unseen, Some("first"));
            unseen("second");
            unseen("third");
        });
        assert_eq!(outer.tables.into_iter().collect::<Vec<_>>(), [read]);
        assert_eq!(outer.picked.into_iter().collect::<Vec<_>>(), [chosen]);
        assert_eq!(outer.unseen, Some("second"));
        let ((), after) = collected(|| ());
        assert_eq!(after, Reads::default());
        assert!(ViewNeed::Raw { writable: true }.writable());
        assert!(!ViewNeed::Sampler { comparison: true }.writable());
    }
}
