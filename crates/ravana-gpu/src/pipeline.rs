//! Root signatures, pipeline states, query heaps and command signatures.
//! Pipelines keep the 32 bytes after the header that the game's state flush
//! copies into a list; until the shader translation builds host pipelines,
//! they are descriptions only.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandSignature, ID3D12PipelineState, ID3D12QueryHeap, ID3D12RootSignature,
};
use windows::core::{GUID, Interface};

use crate::object::{
    E_INVALIDARG, Kind, Object, PAGEABLE, Table, add_ref, hand_over, kind, missing_slots, query,
    release, table,
};

/// The root signature's method table.
static ROOT_TABLE: Table = Table(table(
    missing_slots!(kind::ROOT_SIGNATURE),
    query::<RootSignatureState> as *const (),
    add_ref::<RootSignatureState> as *const (),
    release::<RootSignatureState> as *const (),
));

/// The pipeline's method table.
static PIPELINE_TABLE: Table = Table(table(
    missing_slots!(kind::PIPELINE),
    query::<PipelineState> as *const (),
    add_ref::<PipelineState> as *const (),
    release::<PipelineState> as *const (),
));

/// The query heap's method table.
static QUERY_TABLE: Table = Table(table(
    missing_slots!(kind::QUERY_HEAP),
    query::<QueryHeapState> as *const (),
    add_ref::<QueryHeapState> as *const (),
    release::<QueryHeapState> as *const (),
));

/// The command signature's method table.
static SIGNATURE_TABLE: Table = Table(table(
    missing_slots!(kind::COMMAND_SIGNATURE),
    query::<CommandSignatureState> as *const (),
    add_ref::<CommandSignatureState> as *const (),
    release::<CommandSignatureState> as *const (),
));

/// A root signature: its serialized form, kept for translating pipelines.
#[derive(Debug)]
pub(crate) struct RootSignatureState {
    /// The serialized root signature.
    #[expect(dead_code, reason = "read by the pipeline translation")]
    blob: Vec<u8>,
}

impl Kind for RootSignatureState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        ID3D12RootSignature::IID,
    ];
}

/// Which kind of pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipelineKind {
    /// A graphics pipeline.
    Graphics,
    /// A compute pipeline.
    Compute,
    /// One made from a state stream.
    Stream,
}

/// A pipeline state.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct PipelineState {
    /// The 32 bytes the game copies into a list, at offset 0x10.
    packet: [u32; 8],
    /// Which kind it is.
    kind: PipelineKind,
}

impl Kind for PipelineState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12PipelineState::IID,
    ];
}

/// A query heap.
#[derive(Debug)]
pub(crate) struct QueryHeapState {
    /// Query type, count and node mask.
    #[expect(dead_code, reason = "read by the query translation")]
    desc: [u32; 3],
}

impl Kind for QueryHeapState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12QueryHeap::IID,
    ];
}

/// A command signature.
#[derive(Debug)]
pub(crate) struct CommandSignatureState {
    /// Bytes per indirect command.
    #[expect(dead_code, reason = "read by the indirect draw translation")]
    stride: u32,
}

impl Kind for CommandSignatureState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12CommandSignature::IID,
    ];
}

/// `CreateRootSignature(nodes, blob, size, iid, out)`.
///
/// # Safety
///
/// `blob` is null or `size` readable bytes; `out` is null or room for a
/// pointer.
pub(crate) unsafe extern "system" fn create_root_signature(
    _device: *mut c_void,
    _nodes: u32,
    blob: *const u8,
    size: usize,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if blob.is_null() || size == 0 {
        return E_INVALIDARG;
    }
    let blob = unsafe { std::slice::from_raw_parts(blob, size) }.to_vec();
    let root = Object::create(&ROOT_TABLE, RootSignatureState { blob });
    unsafe { hand_over::<RootSignatureState>(root, iid, out) }
}

/// Makes a pipeline of `kind`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe fn make(kind: PipelineKind, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    let pipeline = Object::create(
        &PIPELINE_TABLE,
        PipelineState {
            packet: [0; 8],
            kind,
        },
    );
    unsafe { hand_over::<PipelineState>(pipeline, iid, out) }
}

/// `CreateGraphicsPipelineState(desc, iid, out)`.
///
/// # Safety
///
/// `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_graphics(
    _device: *mut c_void,
    desc: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    unsafe { make(PipelineKind::Graphics, iid, out) }
}

/// `CreateComputePipelineState(desc, iid, out)`.
///
/// # Safety
///
/// `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_compute(
    _device: *mut c_void,
    desc: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    unsafe { make(PipelineKind::Compute, iid, out) }
}

/// `CreateComputePipelineStateX(desc, extension count, extensions, iid,
/// out)`.
///
/// # Safety
///
/// `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_compute_x(
    device: *mut c_void,
    desc: *const c_void,
    _extension_count: u32,
    _extensions: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { create_compute(device, desc, iid, out) }
}

/// `CreatePipelineState(stream desc, iid, out)`.
///
/// # Safety
///
/// `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_stream(
    _device: *mut c_void,
    desc: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    unsafe { make(PipelineKind::Stream, iid, out) }
}

/// `CreateQueryHeap(desc, iid, out)`.
///
/// # Safety
///
/// `desc` is null or a description; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_query_heap(
    _device: *mut c_void,
    desc: *const [u32; 3],
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let desc = unsafe { desc.read_unaligned() };
    let heap = Object::create(&QUERY_TABLE, QueryHeapState { desc });
    unsafe { hand_over::<QueryHeapState>(heap, iid, out) }
}

/// `CreateCommandSignature(desc, root signature, iid, out)`.
///
/// # Safety
///
/// `desc` is null or a description, whose first field is the stride; `out`
/// is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_command_signature(
    _device: *mut c_void,
    desc: *const u32,
    _root: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let stride = unsafe { desc.read_unaligned() };
    let signature = Object::create(&SIGNATURE_TABLE, CommandSignatureState { stride });
    unsafe { hand_over::<CommandSignatureState>(signature, iid, out) }
}

#[cfg(test)]
mod tests {
    use super::PipelineState;

    /// The packet the game copies follows the header.
    #[test]
    fn packet_follows_the_header() {
        assert_eq!(16 + std::mem::offset_of!(PipelineState, packet), 0x10);
    }
}
