//! Textures the game places in its own memory and views with no resource
//! (`CreatePlacedRaw*ViewX`): Ravana makes a resource of its own over the
//! memory, once for each address and description, so the texture is made,
//! uploaded, refreshed when the memory changes, and viewed like any texture
//! the game makes. The description's padding words are left out of the
//! key, so stack garbage there never makes a texture again.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use crate::object::S_OK;
use crate::resource::ResourceDesc;

/// The padding words of a resource description: after its dimension, and
/// at its end.
const PADDING: [usize; 2] = [1, 13];

/// How many placed textures are described in the log.
const LOGGED: u64 = 16;

/// A placed texture's address and description, padding left out.
type Key = (u64, [u32; 14]);

/// The resources made over placed textures, by address and description,
/// as addresses.
static PLACED: Mutex<Option<HashMap<Key, usize>>> = Mutex::new(None);

/// Placed textures made so far.
static MADE: AtomicU64 = AtomicU64::new(0);

/// The resource of Ravana's over the texture of description `desc` the
/// game placed at title address `address`, made the first time; `None`
/// when no resource can be made of it.
pub(crate) fn resource(desc: [u32; 14], address: u64) -> Option<*mut c_void> {
    if address == 0 {
        return None;
    }
    let mut key = desc;
    for word in PADDING {
        key[word] = 0;
    }
    let mut placed = PLACED.lock().unwrap_or_else(PoisonError::into_inner);
    let map = placed.get_or_insert_with(HashMap::new);
    if let Some(&resource) = map.get(&(address, key)) {
        return Some(std::ptr::with_exposed_provenance_mut(resource));
    }
    let iid = ID3D12Resource::IID;
    let aligned = aligned(&key);
    let mut out: *mut c_void = std::ptr::null_mut();
    let made = unsafe {
        crate::resource::create_at_address(
            std::ptr::null_mut(),
            address,
            aligned.as_ptr().cast::<ResourceDesc>(),
            0,
            std::ptr::null(),
            &raw const iid,
            &raw mut out,
        )
    };
    if made != S_OK || out.is_null() {
        return None;
    }
    map.insert((address, key), out.expose_provenance());
    if MADE.fetch_add(1, Ordering::Relaxed) < LOGGED {
        let callers = crate::watch::callers();
        tracing::debug!(
            target: "d3d12",
            address = format_args!("{address:#x}"),
            resource = format_args!("{:#x}", out.addr()),
            dimension = key[0],
            width = u64::from(key[4]) | u64::from(key[5]) << 32,
            height = key[6],
            layers = key[7] & 0xFFFF,
            mips = key[7] >> 16,
            format = key[8],
            layout = format_args!("{:#x}", key[11]),
            flags = format_args!("{:#x}", key[12]),
            callers = format_args!("{callers:#x?}"),
            "a placed texture"
        );
    }
    Some(out)
}

/// Description `desc` in 8-byte words, aligned as a [`ResourceDesc`].
fn aligned(desc: &[u32; 14]) -> [u64; 7] {
    std::array::from_fn(|index| u64::from(desc[index * 2]) | u64::from(desc[index * 2 + 1]) << 32)
}

/// Placed textures made so far.
pub(crate) fn made() -> u64 {
    MADE.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::resource;

    /// One resource stands for each placed texture whatever its padding
    /// words hold, and a placed view of it names a group of views.
    #[test]
    fn places_one_texture_per_address_and_description() {
        let Some(host) = crate::host::host() else {
            return;
        };
        crate::title::attach_for_tests(host.device());
        let memory = crate::own::copy(&vec![0; 65_536], 65_536).unwrap();
        let desc: [u32; 14] = [
            3,
            0xDEAD,
            0,
            0,
            64,
            0,
            64,
            1 | 1 << 16,
            28,
            1,
            0,
            0,
            0,
            0xBEEF,
        ];
        let first = resource(desc, memory).unwrap();
        let mut padded = desc;
        padded[1] = 7;
        padded[13] = 9;
        assert_eq!(resource(padded, memory), Some(first));
        let low = u32::try_from(memory & 0xFFFF_FFFF).unwrap();
        let high = u32::try_from(memory >> 32).unwrap();
        let view: [u32; 16] = [28, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0, low, high, 0, 0, 0, 0];
        let slot = Box::new([0_u32; 8]);
        let at = std::ptr::from_ref(slot.as_ref()).expose_provenance() as u64;
        unsafe {
            crate::descriptor::create_placed_shader_resource_view(
                std::ptr::null_mut(),
                &raw const desc,
                &raw const view,
                at,
            );
        }
        let nothing =
            crate::group::NULL_GROUPS + u32::try_from(crate::group::NULL_VIEWS.len()).unwrap();
        assert!(
            crate::group::named(&slot).is_some_and(|(group, written)| group >= nothing && !written)
        );
    }
}
