//! Snapshots of what traced draws read, taken by the GPU right where each
//! draw runs: the first descriptors of every table range its programs
//! read, the start of every root view, and its first indices and
//! vertices, copied from the arenas into a buffer read back once the frame
//! is done.

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList7;

use super::Recorder;
use super::barriers::full_barrier;
use super::draw::{COMPUTE, Call, GRAPHICS};
use ravana_shader::native::RootKind;

/// Bytes of the descriptors copied from the start of a table range.
const TABLE_BYTES: u64 = 128;

/// Bytes copied from the start of a root view.
const VIEW_BYTES: u64 = 512;

/// The most bytes of vertices copied.
const VERTEX_BYTES: u64 = 256;

/// Bytes between the pieces in the readback buffer.
const ALIGNMENT: u64 = 256;

/// Bytes copied from before a table's start.
const BEFORE_BYTES: u64 = 128;

/// The memory the buffer V# at title address `at` names, read on the CPU:
/// its first byte, its bytes and its element, as [`crate::view::extent`]
/// gives them; `None` when no V# is there.
fn described_buffer(at: u64) -> Option<(u64, u64, Option<crate::view::Element>)> {
    let address = usize::try_from(at).ok()?;
    if !ravana_sys::vm::readable(address, 16) {
        return None;
    }
    let words = unsafe { std::ptr::with_exposed_provenance::<[u32; 4]>(address).read_unaligned() };
    crate::view::extent(words)
}

/// One piece of a snapshot: what it is, its title address, and its offset
/// and bytes in the readback buffer, or `None` outside the arenas.
pub(crate) type Piece = (String, u64, Option<(u64, u64)>);

/// The bytes the GPU read for one traced draw: what each piece is, where
/// it lies in the readback buffer and how long it is, or that it lies
/// outside the arenas.
#[derive(Debug)]
pub(crate) struct Snapshot {
    /// The draw, as the trace names it.
    pub(crate) draw: String,
    /// Each piece: what it is, its title address, and its offset and bytes
    /// in the buffer, or `None` outside the arenas.
    pub(crate) pieces: Vec<Piece>,
    /// The readback buffer.
    pub(crate) buffer: windows::Win32::Graphics::Direct3D12::ID3D12Resource,
}

impl Recorder {
    /// Copies into a readback buffer, within `list` right before the draw
    /// `call` of the traced frame, what its programs and the input
    /// assembler read, and keeps it for the trace.
    pub(super) fn snapshot(&self, list: &ID3D12GraphicsCommandList7, (name, arguments): Call) {
        if !crate::trace::snapshot_room() {
            return;
        }
        let wanted = self.snapshot_pieces(name, arguments);
        if wanted.is_empty() {
            return;
        }
        let title = crate::title::title();
        let mut total = 0;
        let pieces: Vec<Piece> = wanted
            .into_iter()
            .map(|(label, at, bytes)| {
                let placed = title.resolve(at, bytes).map(|_| {
                    let offset = total;
                    total += bytes.next_multiple_of(ALIGNMENT);
                    (offset, bytes)
                });
                (label, at, placed)
            })
            .collect();
        let Some(device) = crate::host::host().map(|host| host.device().clone()) else {
            return;
        };
        let Ok(buffer) = crate::capture::readback(&device, total.max(ALIGNMENT)) else {
            return;
        };
        full_barrier(list);
        for (_, at, placed) in &pieces {
            let (Some((offset, bytes)), Some(source)) = (
                placed,
                title.resolve(*at, placed.map_or(0, |(_, bytes)| bytes)),
            ) else {
                continue;
            };
            unsafe {
                list.CopyBufferRegion(&buffer, *offset, source.buffer, source.offset, *bytes);
            };
        }
        full_barrier(list);
        crate::trace::snapshot(Snapshot {
            draw: format!(
                "{:#x} {name} {arguments:?}",
                std::ptr::from_ref(self).addr()
            ),
            pieces,
            buffer,
        });
    }

    /// What draw `name` with `arguments` reads that a snapshot copies: for
    /// each stage the first descriptors of each table range and the start
    /// of each root view, then the first indices and vertices.
    fn snapshot_pieces(&self, name: &str, arguments: [i64; 5]) -> Vec<(String, u64, u64)> {
        let state = &self.state;
        let mut pieces: Vec<(String, u64, u64)> = Vec::new();
        let mut add = |label: String, at: u64, bytes: u64| {
            if at != 0 && !pieces.iter().any(|piece| piece.1 == at) {
                pieces.push((label, at, bytes));
            }
        };
        let point = if name == "dispatch" {
            COMPUTE
        } else {
            GRAPHICS
        };
        let root = state.root(point);
        let stages = state
            .pipeline()
            .and_then(|pipeline| pipeline.built())
            .and_then(|built| built.as_ref().ok())
            .map_or(&[][..], |built| built.stages.as_slice());
        for (index, stage) in stages.iter().enumerate() {
            for parameter in stage.layout.iter() {
                let argument = root.argument(usize::from(parameter.slot));
                match parameter.kind {
                    RootKind::Table => {
                        let at = argument.wrapping_add(u64::from(parameter.table_offset) * 4);
                        add(
                            format!("stage {index} r{} table", parameter.base_register),
                            at,
                            TABLE_BYTES,
                        );
                        if parameter.table_offset == 0 {
                            add(
                                String::from("before the table"),
                                argument.wrapping_sub(BEFORE_BYTES),
                                BEFORE_BYTES,
                            );
                        }
                        if let Some((base, bytes, _)) = described_buffer(at) {
                            add(
                                format!("stage {index} r{} buffer", parameter.base_register),
                                base,
                                bytes.min(VIEW_BYTES),
                            );
                        }
                    }
                    RootKind::Descriptor => add(
                        format!("stage {index} r{} view", parameter.base_register),
                        argument,
                        VIEW_BYTES,
                    ),
                    _ => {}
                }
            }
        }
        if point == COMPUTE {
            return pieces;
        }
        let first = u64::try_from(arguments[2]).unwrap_or(0);
        let index = state.index_view();
        let indexed = name == "draw_indexed" && index.va != 0;
        if indexed {
            let size = if index.format == 57 { 2 } else { 4 };
            add(
                String::from("indices"),
                index.va.wrapping_add(first * size),
                (3 * size).max(4),
            );
        }
        if let Some(vertices) = state.vertex_view(0) {
            let stride = u64::from(vertices.stride.max(1));
            let start = if indexed { 0 } else { first };
            let bytes = (3 * stride)
                .min(VERTEX_BYTES)
                .min(u64::from(vertices.bytes));
            add(
                format!("vertices, {} bytes each", vertices.stride),
                vertices.va.wrapping_add(start * stride),
                bytes.max(4),
            );
        }
        pieces
    }
}
