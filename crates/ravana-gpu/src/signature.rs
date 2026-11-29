//! Root signatures the game serializes itself. Ravana keeps one as a flat
//! record of its description in the newest layout, which the device takes
//! back in `CreateRootSignature`; no host validation stands between the
//! console's descriptions and the game.
//!
//! The record is little-endian words: the magic, the version asked for,
//! the flags and the parameter and sampler counts; per parameter its type,
//! visibility and three words (range count, constants' register, space and
//! count, or a descriptor's register, space and flags), a table's ranges
//! following as six words each (type, count, base register, space, flags,
//! offset); then each static sampler as fourteen words, flags last.

use std::ffi::c_void;

use windows::core::{GUID, IUnknown, Interface};

use crate::object::{
    E_INVALIDARG, Kind, Object, S_OK, SLOTS, Table, add_ref, hand_over, kind, missing_slots, query,
    release, table,
};

/// The record's first word: `RVRS`.
pub(crate) const MAGIC: u32 = u32::from_le_bytes(*b"RVRS");

/// `IID_ID3DBlob`.
const BLOB_IID: GUID = GUID::from_u128(0x8ba5_fb08_5195_40e2_ac58_0d98_9c3a_0102);

/// `D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE`.
const TABLE: u32 = 0;

/// The most parameters a root signature holds.
const MAX_PARAMETERS: usize = 64;

/// The most ranges Ravana reads from one table.
const MAX_RANGES: usize = 4096;

/// The most static samplers a root signature holds.
const MAX_SAMPLERS: usize = 2032;

/// Bytes of a root parameter.
const PARAMETER_BYTES: usize = 32;

/// The blob's method table.
static BLOB_TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        missing_slots!(kind::BLOB),
        query::<BlobState> as *const (),
        add_ref::<BlobState> as *const (),
        release::<BlobState> as *const (),
    );
    slots[3] = buffer_pointer as *const ();
    slots[4] = buffer_size as *const ();
    slots
});

/// Bytes handed to the game as an `ID3DBlob`.
#[derive(Debug)]
pub(crate) struct BlobState {
    /// The bytes.
    bytes: Box<[u8]>,
}

impl Kind for BlobState {
    const IIDS: &'static [GUID] = &[IUnknown::IID, BLOB_IID];
}

/// `ID3DBlob::GetBufferPointer`.
///
/// # Safety
///
/// `this` is a blob of Ravana's.
unsafe extern "system" fn buffer_pointer(this: *mut c_void) -> *mut c_void {
    let blob = unsafe { Object::<BlobState>::get(this) };
    blob.bytes.as_ptr().cast_mut().cast()
}

/// `ID3DBlob::GetBufferSize`.
///
/// # Safety
///
/// `this` is a blob of Ravana's.
unsafe extern "system" fn buffer_size(this: *mut c_void) -> usize {
    unsafe { Object::<BlobState>::get(this) }.bytes.len()
}

/// `D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS`.
const CONSTANTS: u32 = 1;

/// Reads `N` bytes at `at`.
///
/// # Safety
///
/// `at` is `N` readable bytes.
unsafe fn read<const N: usize>(at: *const u8) -> [u8; N] {
    unsafe { at.cast::<[u8; N]>().read_unaligned() }
}

/// The little-endian word at byte `offset` of `bytes`, 0 past the end.
fn word(bytes: &[u8], offset: usize) -> u32 {
    bytes
        .get(offset..offset + 4)
        .and_then(|field| field.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

/// The pointer at byte `offset` of `bytes`, null past the end.
fn pointer(bytes: &[u8], offset: usize) -> *const u8 {
    let value = bytes
        .get(offset..offset + 8)
        .and_then(|field| field.try_into().ok())
        .map_or(0, u64::from_le_bytes);
    std::ptr::with_exposed_provenance(usize::try_from(value).unwrap_or(0))
}

/// A count read from the game, refused above `limit`.
fn count(value: u32, limit: usize) -> Option<usize> {
    usize::try_from(value).ok().filter(|&count| count <= limit)
}

/// The record of the root parameter at `parameter`, appended to `words`.
///
/// # Safety
///
/// `parameter` is a root parameter of `version` whose pointers are null or
/// hold what they count.
unsafe fn flatten_parameter(
    parameter: *const u8,
    version: u32,
    words: &mut Vec<u32>,
) -> Option<()> {
    let bytes: [u8; PARAMETER_BYTES] = unsafe { read(parameter) };
    let kind = word(&bytes, 0);
    let visibility = word(&bytes, 24);
    if kind != TABLE {
        let third = if kind == CONSTANTS || version > 1 {
            word(&bytes, 16)
        } else {
            0
        };
        words.extend([kind, visibility, word(&bytes, 8), word(&bytes, 12), third]);
        return Some(());
    }
    let ranges = count(word(&bytes, 8), MAX_RANGES)?;
    let first = pointer(&bytes, 16);
    if first.is_null() && ranges > 0 {
        return None;
    }
    words.extend([kind, visibility, u32::try_from(ranges).ok()?, 0, 0]);
    for index in 0..ranges {
        if version == 1 {
            let range: [u8; 20] = unsafe { read(first.wrapping_add(index * 20)) };
            words.extend([
                word(&range, 0),
                word(&range, 4),
                word(&range, 8),
                word(&range, 12),
                0,
                word(&range, 16),
            ]);
        } else {
            let range: [u8; 24] = unsafe { read(first.wrapping_add(index * 24)) };
            words.extend((0..6).map(|field| word(&range, field * 4)));
        }
    }
    Some(())
}

/// The record of the versioned root signature description at `desc`.
///
/// # Safety
///
/// `desc` is a `D3D12_VERSIONED_ROOT_SIGNATURE_DESC` whose pointers are
/// null or hold what they count.
pub(crate) unsafe fn flatten(desc: *const u8) -> Option<Vec<u32>> {
    let bytes: [u8; 48] = unsafe { read(desc) };
    let version = word(&bytes, 0);
    if !(1..=3).contains(&version) {
        return None;
    }
    let parameters = count(word(&bytes, 8), MAX_PARAMETERS)?;
    let first_parameter = pointer(&bytes, 16);
    let samplers = count(word(&bytes, 24), MAX_SAMPLERS)?;
    let first_sampler = pointer(&bytes, 32);
    if (first_parameter.is_null() && parameters > 0) || (first_sampler.is_null() && samplers > 0) {
        return None;
    }
    let mut words = vec![
        MAGIC,
        version,
        word(&bytes, 40),
        u32::try_from(parameters).ok()?,
        u32::try_from(samplers).ok()?,
    ];
    for index in 0..parameters {
        let parameter = first_parameter.wrapping_add(index * PARAMETER_BYTES);
        unsafe { flatten_parameter(parameter, version, &mut words) }?;
    }
    for index in 0..samplers {
        if version == 3 {
            let sampler: [u8; 56] = unsafe { read(first_sampler.wrapping_add(index * 56)) };
            words.extend((0..14).map(|field| word(&sampler, field * 4)));
        } else {
            let sampler: [u8; 52] = unsafe { read(first_sampler.wrapping_add(index * 52)) };
            words.extend((0..13).map(|field| word(&sampler, field * 4)));
            words.push(0);
        }
    }
    Some(words)
}

/// `D3D12SerializeVersionedRootSignature(desc, blob, error blob)`.
///
/// # Safety
///
/// `desc` is null or a description whose pointers are null or hold what
/// they count; `blob` and `error` are null or room for a pointer.
pub(crate) unsafe extern "system" fn serialize(
    desc: *const u8,
    blob: *mut *mut c_void,
    error: *mut *mut c_void,
) -> i32 {
    if !error.is_null() {
        unsafe { error.write(std::ptr::null_mut()) };
    }
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let Some(words) = (unsafe { flatten(desc) }) else {
        tracing::warn!(target: "d3d12", "the game serialized a root signature Ravana cannot read");
        return E_INVALIDARG;
    };
    let bytes: Box<[u8]> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    tracing::debug!(target: "d3d12", parameters = words[3], samplers = words[4], bytes = bytes.len(), "root signature serialized");
    let object = Object::create(&BLOB_TABLE, BlobState { bytes });
    let iid = BLOB_IID;
    let result = unsafe { hand_over::<BlobState>(object, &raw const iid, blob) };
    if result == S_OK || blob.is_null() {
        result
    } else {
        E_INVALIDARG
    }
}

#[cfg(test)]
mod tests {
    use super::{MAGIC, flatten, serialize};

    /// A version 1.1 description: one table of two ranges, one root
    /// constant block and one static sampler, flattened to the record.
    #[test]
    fn flattens_a_description() {
        let ranges: [u32; 12] = [0, 4, 0, 0, 2, 0, 1, 8, 0, 1, 0, 4];
        let mut parameters = [0_u8; 64];
        parameters[0..4].copy_from_slice(&0_u32.to_le_bytes());
        parameters[8..12].copy_from_slice(&2_u32.to_le_bytes());
        parameters[16..24].copy_from_slice(&(ranges.as_ptr() as u64).to_le_bytes());
        parameters[24..28].copy_from_slice(&5_u32.to_le_bytes());
        parameters[32..36].copy_from_slice(&1_u32.to_le_bytes());
        parameters[40..44].copy_from_slice(&3_u32.to_le_bytes());
        parameters[44..48].copy_from_slice(&0_u32.to_le_bytes());
        parameters[48..52].copy_from_slice(&16_u32.to_le_bytes());
        let sampler: [u32; 13] = [0x15, 1, 1, 1, 0, 16, 0, 0, 0, 0x7f7f_ffff, 0, 0, 0];
        let mut desc = [0_u8; 48];
        desc[0..4].copy_from_slice(&2_u32.to_le_bytes());
        desc[8..12].copy_from_slice(&2_u32.to_le_bytes());
        desc[16..24].copy_from_slice(&(parameters.as_ptr() as u64).to_le_bytes());
        desc[24..28].copy_from_slice(&1_u32.to_le_bytes());
        desc[32..40].copy_from_slice(&(sampler.as_ptr() as u64).to_le_bytes());
        desc[40..44].copy_from_slice(&0x1_u32.to_le_bytes());
        let words = unsafe { flatten(desc.as_ptr()) }.unwrap();
        assert_eq!(&words[..5], &[MAGIC, 2, 1, 2, 1]);
        assert_eq!(&words[5..10], &[0, 5, 2, 0, 0]);
        assert_eq!(&words[10..16], &ranges[..6]);
        assert_eq!(&words[22..27], &[1, 0, 3, 0, 16]);
        assert_eq!(words.len(), 27 + 14);
        assert_eq!(words[27], 0x15);
        assert_eq!(words[40], 0);
    }

    /// Serializing hands back a blob holding the record; nonsense is
    /// refused.
    #[test]
    fn serializes_into_a_blob() {
        let mut desc = [0_u8; 48];
        desc[0..4].copy_from_slice(&1_u32.to_le_bytes());
        let mut blob = std::ptr::null_mut();
        let mut error = std::ptr::dangling_mut();
        let result = unsafe { serialize(desc.as_ptr(), &raw mut blob, &raw mut error) };
        assert_eq!(result, 0);
        assert!(error.is_null());
        let size = unsafe { super::buffer_size(blob) };
        assert_eq!(size, 20);
        let first = unsafe { super::buffer_pointer(blob) }.cast::<u32>();
        assert_eq!(unsafe { first.read_unaligned() }, MAGIC);
        unsafe { crate::object::release::<super::BlobState>(blob) };
        desc[0..4].copy_from_slice(&9_u32.to_le_bytes());
        let refused = unsafe { serialize(desc.as_ptr(), &raw mut blob, std::ptr::null_mut()) };
        assert_ne!(refused, 0);
    }
}
