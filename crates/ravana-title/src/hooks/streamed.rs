//! The game's fills of vertex copies: three functions write the vertices of
//! a vertex buffer's editable copy on the processor, the one write the game
//! makes into streamed memory after a resource's placement. Each takes the
//! copy's owner first; when it returns, the owner's current copy and that
//! copy's vertex buffer object name the bytes written.

use super::Function;

/// The fills of vertex copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VertexCopyFills {
    /// `fill(owner, ...)`: from the owner's own source, from an editor, and
    /// the third form; each with at most four integer arguments.
    pub fills: [Function; 3],
    /// In an owner: its current copy, eight bytes, none before one is made.
    pub copy_at: usize,
    /// In a copy: its vertex buffer object, eight bytes, none when its
    /// making failed.
    pub buffer_at: usize,
}

/// Eight pushes: r15, r14, r13, r12, rsi, rdi, rbp and rbx.
const PUSH_EIGHT: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
];

/// Build 1.0.2.1's.
pub(super) const VERTEX_COPY_FILLS_1_0_2_1: VertexCopyFills = VertexCopyFills {
    fills: [
        Function {
            offset: 0x9B_1CC0,
            start: PUSH_EIGHT,
            moved: &[],
        },
        Function {
            offset: 0xF8_33E0,
            start: PUSH_EIGHT,
            moved: &[],
        },
        Function {
            offset: 0x336_1680,
            start: PUSH_EIGHT,
            moved: &[],
        },
    ],
    copy_at: 32,
    buffer_at: 32,
};

impl VertexCopyFills {
    /// The fills code is put in the place of, each with its name for the
    /// log.
    pub fn functions(&self) -> [(&'static str, Function); 3] {
        [
            ("vertex copy fill", self.fills[0]),
            ("vertex copy fill from an editor", self.fills[1]),
            ("vertex copy fill, third form", self.fills[2]),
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
