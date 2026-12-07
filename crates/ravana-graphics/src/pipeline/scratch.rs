//! Pipeline slot 11 (0x58): what a pipeline tells of the scratch memory a
//! wave of its programs takes from a ring the title sets on its lists. The
//! answer is a blob whose first dword is a wave's scratch in KiB; a caller
//! sizes its ring from the largest, its waves' worth, and sets it on a list
//! before each dispatch of a pipeline that takes any. Ravana's translations
//! keep whatever their programs spill in the host's own memory and read no
//! ring of the title's, so every pipeline tells none, as the console tells
//! for programs that enable no scratch: the caller then makes no ring and
//! sets none.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::core::{GUID, Interface};

use crate::object::{self, Answers, E_POINTER, Kind, Object, Table, unwritten_slots};

/// The bytes of the blob a pipeline answers with: the scratch dword, then
/// zeros.
const BLOB_BYTES: usize = 64;

/// The scratch a wave of a pipeline's programs takes from the title's
/// ring, in KiB: none.
pub const WAVE_SCRATCH_KIB: u32 = 0;

/// A blob of bytes the title reads through `GetBufferPointer`.
#[derive(Debug)]
pub struct Blob {
    /// The bytes, in dwords so that the first lies aligned.
    words: Box<[u32]>,
}

impl Answers for Blob {
    const KIND: Kind = Kind::Blob;
    const IDS: &'static [GUID] = &[ID3DBlob::IID];
}

/// `GetBufferPointer()`: the blob's first byte.
///
/// # Safety
///
/// `this` is a live blob.
unsafe extern "system" fn pointer(this: *mut c_void) -> *mut c_void {
    let blob = unsafe { Object::<Blob>::state(this) };
    blob.words.as_ptr().cast_mut().cast()
}

/// `GetBufferSize()`: the blob's bytes.
///
/// # Safety
///
/// `this` is a live blob.
unsafe extern "system" fn size(this: *mut c_void) -> usize {
    let blob = unsafe { Object::<Blob>::state(this) };
    size_of_val(&*blob.words)
}

/// The blobs' table: the interface answers, references, and the bytes'
/// pointer and size at 3 and 4.
pub(crate) static TABLE: Table = Table({
    let mut slots = unwritten_slots!(Kind::Blob);
    slots[0] = object::query::<Blob> as *const ();
    slots[1] = object::add_ref as *const ();
    slots[2] = object::release::<Blob> as *const ();
    slots[3] = pointer as *const ();
    slots[4] = size as *const ();
    slots
});

/// Pipeline slot 11 (0x58), `(word, word, blob out)`, the two words 0 as
/// callers pass them: a new blob, the title's one reference to it, whose
/// first dword is [`WAVE_SCRATCH_KIB`]; `E_POINTER` for no room.
///
/// # Safety
///
/// `out` is null or room for a pointer.
pub unsafe extern "system" fn wave_scratch(
    _this: *mut c_void,
    _first: u32,
    _second: u32,
    out: *mut *mut c_void,
) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    let mut words = vec![0_u32; BLOB_BYTES / 4].into_boxed_slice();
    if let Some(first) = words.first_mut() {
        *first = WAVE_SCRATCH_KIB;
    }
    let made = Object::boxed(&TABLE, Blob { words });
    unsafe { object::hand_out(made, out) }
}
