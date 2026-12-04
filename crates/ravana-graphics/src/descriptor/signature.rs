//! Root and command signatures. The title's root-signature descriptions
//! are the PC's, so the PC's own serializer and deserializer, found once
//! in System32's `d3d12.dll`, do the work; the console's flags in bits 24
//! to 31 are cleared first, and the blobs and deserializers they give
//! work as the console's, their methods in the same slots. A root
//! signature object keeps its blob, though PC pipelines take the root
//! signatures their translation makes. A command signature keeps its
//! stride and arguments, copied out of title memory, for the lists that
//! execute indirectly.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandSignature, ID3D12DeviceChild, ID3D12Object, ID3D12Pageable, ID3D12RootSignature,
};
use windows::core::{GUID, Interface};

use crate::object::{self, Answers, E_INVALIDARG, E_NOTIMPL, Kind, Object, Table, unwritten_slots};

/// The bits of the flags the PC knows.
pub const PC_FLAGS: u32 = 0x00FF_FFFF;

/// The bytes of a root-signature description.
pub const DESCRIPTION_BYTES: usize = 40;

/// The bytes of a versioned root-signature description.
pub const VERSIONED_BYTES: usize = 48;

/// Where a description's flags lie.
const FLAGS_AT: usize = 32;

/// Where a versioned description's description lies.
const VERSIONED_AT: usize = 8;

/// `D3D12SerializeRootSignature`.
type Serialize =
    unsafe extern "system" fn(*const c_void, u32, *mut *mut c_void, *mut *mut c_void) -> i32;

/// `D3D12SerializeVersionedRootSignature`.
type SerializeVersioned =
    unsafe extern "system" fn(*const c_void, *mut *mut c_void, *mut *mut c_void) -> i32;

/// `D3D12CreateRootSignatureDeserializer`.
type Deserializer =
    unsafe extern "system" fn(*const c_void, usize, *const GUID, *mut *mut c_void) -> i32;

/// The PC's root-signature functions.
#[derive(Debug, Clone, Copy)]
struct Exports {
    /// The serializer.
    serialize: Serialize,
    /// The versioned serializer.
    serialize_versioned: SerializeVersioned,
    /// The deserializer maker.
    deserializer: Deserializer,
}

/// The PC's functions, looked up once; `None` remembered when they could
/// not be found.
static EXPORTS: OnceLock<Option<Exports>> = OnceLock::new();

/// The PC's root-signature functions, warning once when they cannot be
/// found.
fn exports() -> Option<Exports> {
    *EXPORTS.get_or_init(|| {
        let found = ravana_sys::library::load_system32("d3d12.dll").and_then(|module| {
            let find = |name| ravana_sys::library::procedure(module, name);
            let serialize = find("D3D12SerializeRootSignature")?;
            let serialize_versioned = find("D3D12SerializeVersionedRootSignature")?;
            let deserializer = find("D3D12CreateRootSignatureDeserializer")?;
            let serialize = unsafe { std::mem::transmute::<usize, Serialize>(serialize) };
            let serialize_versioned =
                unsafe { std::mem::transmute::<usize, SerializeVersioned>(serialize_versioned) };
            let deserializer = unsafe { std::mem::transmute::<usize, Deserializer>(deserializer) };
            Some(Exports {
                serialize,
                serialize_versioned,
                deserializer,
            })
        });
        if found.is_none() {
            tracing::warn!(target: "d3d12", "the PC's root-signature functions were not found: root signatures cannot be made");
        }
        found
    })
}

/// `bytes` with the console's flags at `at` cleared.
pub fn without_console_flags<const N: usize>(mut bytes: [u8; N], at: usize) -> [u8; N] {
    if let Some(field) = bytes.get_mut(at..at + 4) {
        let flags = u32::from_le_bytes([field[0], field[1], field[2], field[3]]);
        let kept = flags & PC_FLAGS;
        if kept != flags {
            tracing::debug!(target: "d3d12", flags = format_args!("{flags:#x}"), "a root signature's console flags are cleared");
        }
        field.copy_from_slice(&kept.to_le_bytes());
    }
    bytes
}

/// `D3D12SerializeRootSignature(description, version, blob, errors)`:
/// invalid for no description, leaving blob and errors as they are.
///
/// # Safety
///
/// `description` is null or 40 readable bytes laid out as the PC's;
/// `blob` and `errors` are as the PC's function takes them.
pub unsafe extern "system" fn serialize(
    description: *const [u8; DESCRIPTION_BYTES],
    version: u32,
    blob: *mut *mut c_void,
    errors: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let Some(exports) = exports() else {
        return E_NOTIMPL;
    };
    let copy = without_console_flags(unsafe { description.read_unaligned() }, FLAGS_AT);
    unsafe { (exports.serialize)(copy.as_ptr().cast(), version, blob, errors) }
}

/// `D3D12SerializeVersionedRootSignature(description, blob, errors)`: as
/// [`serialize`], the description after the version word.
///
/// # Safety
///
/// `description` is null or 48 readable bytes laid out as the PC's;
/// `blob` and `errors` are as the PC's function takes them.
pub unsafe extern "system" fn serialize_versioned(
    description: *const [u8; VERSIONED_BYTES],
    blob: *mut *mut c_void,
    errors: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let Some(exports) = exports() else {
        return E_NOTIMPL;
    };
    let copy = without_console_flags(
        unsafe { description.read_unaligned() },
        VERSIONED_AT + FLAGS_AT,
    );
    unsafe { (exports.serialize_versioned)(copy.as_ptr().cast(), blob, errors) }
}

/// `D3D12CreateRootSignatureDeserializer(blob, size, iid, out)`: the
/// PC's, as our blobs are its serialization; invalid for no blob, size 0,
/// no id or no out pointer.
///
/// # Safety
///
/// `blob` is null or `size` readable bytes; `iid` is null or an id; `out`
/// is null or room for a pointer.
pub unsafe extern "system" fn create_deserializer(
    blob: *const c_void,
    size: usize,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if blob.is_null() || size == 0 || iid.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    let Some(exports) = exports() else {
        return E_NOTIMPL;
    };
    unsafe { (exports.deserializer)(blob, size, iid, out) }
}

/// A root signature: its blob.
#[derive(Debug)]
pub struct RootSignature {
    /// The blob, copied out of title memory.
    blob: Vec<u8>,
}

impl RootSignature {
    /// The blob.
    pub fn blob(&self) -> &[u8] {
        &self.blob
    }
}

impl Answers for RootSignature {
    const KIND: Kind = Kind::RootSignature;
    const IDS: &'static [GUID] = &[
        ID3D12RootSignature::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

/// The root signatures' table.
pub(crate) static ROOT_TABLE: Table = Table({
    let mut slots = object::table(
        unwritten_slots!(Kind::RootSignature),
        object::query::<RootSignature> as *const (),
        object::release::<RootSignature> as *const (),
    );
    slots[7] = object::get_device::<RootSignature> as *const ();
    slots
});

/// `CreateRootSignature(nodes, blob, size, iid, out)`, device slot 0x80:
/// the blob copied; invalid for no blob or size 0.
///
/// # Safety
///
/// `blob` is null or `size` readable bytes; `iid` is null or an id; `out`
/// is null or room for a pointer.
pub unsafe extern "system" fn create_root_signature(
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
    let made = Object::boxed(&ROOT_TABLE, RootSignature { blob });
    unsafe { object::give::<RootSignature>(made, iid, out) }
}

/// A command signature's description as the title gives it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CommandDescription {
    /// The bytes between records.
    pub stride: u32,
    /// How many arguments.
    pub count: u32,
    /// The arguments, 16 bytes each.
    pub arguments: *const [u32; 4],
    /// The nodes it is for.
    pub node_mask: u32,
}

/// A command signature: the stride and the arguments, each a type and up
/// to three fields.
#[derive(Debug)]
pub struct CommandSignature {
    /// The bytes between records.
    stride: u32,
    /// The arguments.
    arguments: Vec<[u32; 4]>,
}

impl Answers for CommandSignature {
    const KIND: Kind = Kind::CommandSignature;
    const IDS: &'static [GUID] = &[
        ID3D12CommandSignature::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

/// The command signatures' table.
pub(crate) static COMMAND_TABLE: Table = Table({
    let mut slots = object::table(
        unwritten_slots!(Kind::CommandSignature),
        object::query::<CommandSignature> as *const (),
        object::release::<CommandSignature> as *const (),
    );
    slots[7] = object::get_device::<CommandSignature> as *const ();
    slots
});

/// `CreateCommandSignature(description, root signature, iid, out)`,
/// device slot 0x148: the stride and arguments copied; invalid for no
/// description, or arguments counted but not given.
///
/// # Safety
///
/// `description` is null or a description whose arguments are readable;
/// `iid` is null or an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_command_signature(
    _device: *mut c_void,
    description: *const CommandDescription,
    _root: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { description.read_unaligned() };
    let arguments = if description.count == 0 {
        Vec::new()
    } else if description.arguments.is_null() {
        return E_INVALIDARG;
    } else {
        let count = usize::try_from(description.count).unwrap_or(0);
        (0..count)
            .map(|index| unsafe { description.arguments.wrapping_add(index).read_unaligned() })
            .collect()
    };
    let signature = CommandSignature {
        stride: description.stride,
        arguments,
    };
    let made = Object::boxed(&COMMAND_TABLE, signature);
    unsafe { object::give::<CommandSignature>(made, iid, out) }
}

/// The stride and arguments of the command signature at `signature`;
/// `None` for none.
///
/// # Safety
///
/// `signature` is null or a live command signature.
pub unsafe fn layout<'a>(signature: *const c_void) -> Option<(u32, &'a [[u32; 4]])> {
    if signature.is_null() {
        return None;
    }
    let signature = unsafe { Object::<CommandSignature>::state(signature) };
    Some((signature.stride, &signature.arguments))
}
