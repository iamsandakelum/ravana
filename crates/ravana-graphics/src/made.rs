//! The device's creators as its table holds them: each calls its creator
//! with the title's arguments and, with `RAVANA_LOG_CREATES=1`, logs the
//! answer in one line, so that a run shows what every creation gave back,
//! where it was written and who asked.

use std::ffi::c_void;

use windows::core::GUID;

use crate::descriptor::signature::CommandDescription;
use crate::list::object::{ListDescription, QueryHeapDescription};
use crate::object::{room_before, tell_made};
use crate::pipeline::{ComputeHead, GraphicsHead, StreamHead};
use crate::queue::{ConsoleDescription, Description};
use crate::resource::HeapProperties;
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::HeapDescription;

/// The stand-in `$name` for the creator `$creator`, told as `$text`: it
/// takes the creator's arguments, notes what the room `$out` holds, calls
/// the creator and tells its answer with the room before and after.
macro_rules! told {
    ($name:ident, $creator:path, $text:literal, $out:ident, ($($arg:ident: $kind:ty),* $(,)?)) => {
        #[doc = concat!("`", $text, "`, its answer told with `RAVANA_LOG_CREATES=1`.")]
        ///
        /// # Safety
        ///
        /// The title's arguments, as the creator takes them.
        pub(crate) unsafe extern "system" fn $name($($arg: $kind),*) -> i32 {
            let before = room_before($out);
            let result = unsafe { $creator($($arg),*) };
            tell_made($text, result, $out, before);
            result
        }
    };
}

told!(queue, crate::queue::create, "CreateCommandQueue (0x40)", out, (
    device: *mut c_void,
    description: *const Description,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(allocator, crate::list::object::create_allocator, "CreateCommandAllocator (0x48)", out, (
    device: *mut c_void,
    list_type: u32,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(graphics, crate::pipeline::create_graphics, "CreateGraphicsPipelineState (0x50)", out, (
    device: *mut c_void,
    description: *const GraphicsHead,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(compute, crate::pipeline::create_compute, "CreateComputePipelineState (0x58)", out, (
    device: *mut c_void,
    description: *const ComputeHead,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(list, crate::list::object::create_list, "CreateCommandList (0x60)", out, (
    device: *mut c_void,
    nodes: u32,
    list_type: u32,
    allocator: *mut c_void,
    pipeline: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(descriptor_heap, crate::descriptor::heap::create, "CreateDescriptorHeap (0x70)", out, (
    device: *mut c_void,
    description: *const [u32; 4],
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(root_signature, crate::descriptor::signature::create_root_signature, "CreateRootSignature (0x80)", out, (
    device: *mut c_void,
    nodes: u32,
    blob: *const u8,
    size: usize,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(committed, crate::resource::objects::create_committed, "CreateCommittedResource (0xd8)", out, (
    device: *mut c_void,
    properties: *const HeapProperties,
    flags: u32,
    description: *const ResourceDescription,
    state: u32,
    clear: *const [u32; 5],
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(heap, crate::resource::objects::create_heap, "CreateHeap (0xe0)", out, (
    device: *mut c_void,
    description: *const HeapDescription,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(placed, crate::resource::objects::create_placed, "CreatePlacedResource (0xe8)", out, (
    device: *mut c_void,
    heap: *mut c_void,
    offset: u64,
    description: *const ResourceDescription,
    state: u32,
    clear: *const [u32; 5],
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(fence, crate::fence::create, "CreateFence (0x120)", out, (
    device: *mut c_void,
    initial: u64,
    flags: u32,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(query_heap, crate::list::object::create_query_heap, "CreateQueryHeap (0x138)", out, (
    device: *mut c_void,
    description: *const QueryHeapDescription,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(command_signature, crate::descriptor::signature::create_command_signature, "CreateCommandSignature (0x148)", out, (
    device: *mut c_void,
    description: *const CommandDescription,
    root: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(queue_x, crate::queue::create_x, "the console's queue (0x180)", out, (
    device: *mut c_void,
    description: *const ConsoleDescription,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(compute_x, crate::pipeline::create_compute_x, "the console's compute pipeline (0x1f0)", out, (
    device: *mut c_void,
    description: *const ComputeHead,
    count: u32,
    extensions: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(list_x, crate::list::object::create_list_x, "the console's list (0x248)", out, (
    device: *mut c_void,
    description: *const ListDescription,
    allocator: *mut c_void,
    pipeline: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(committed_x, crate::resource::objects::create_committed, "CreateCommittedResourceX (0x260)", out, (
    device: *mut c_void,
    properties: *const HeapProperties,
    flags: u32,
    description: *const ResourceDescription,
    state: u32,
    clear: *const [u32; 5],
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(stream, crate::pipeline::create_stream, "CreatePipelineState (0x2b0)", out, (
    device: *mut c_void,
    description: *const StreamHead,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(committed_3, crate::resource::objects::create_committed_3, "CreateCommittedResource3 (0x3f8)", out, (
    device: *mut c_void,
    properties: *const HeapProperties,
    flags: u32,
    description: *const ResourceDescription,
    layout: u32,
    clear: *const [u32; 5],
    session: *mut c_void,
    castable_count: u32,
    castable: *const u32,
    iid: *const GUID,
    out: *mut *mut c_void,
));

told!(at, crate::resource::objects::create_at, "the resource at an address (0x428)", out, (
    device: *mut c_void,
    address: u64,
    description: *const ResourceDescription,
    layout: u32,
    clear: *const [u32; 5],
    iid: *const GUID,
    out: *mut *mut c_void,
));
