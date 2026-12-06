//! Placed views of textures, spec 07 3.7: the title's placed raw views
//! name an address and a resource description and no resource object, so
//! a resource object at that address stands for each, made the first time
//! a view asks for it and kept by the address and the description's
//! words, its two padding words left out as the title leaves stack bytes
//! there.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::formats::{BUFFER, ResourceDescription};
use super::objects::create_at;
use crate::object::S_OK;

/// A placed texture's key: its address and description words, the
/// padding cleared.
pub type Key = (u64, [u32; 14]);

/// The resource objects standing for placed textures, by key.
static PLACED: LazyLock<Mutex<HashMap<Key, usize>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The console's resource description held in `words`, its 14 words in
/// the PC's layout.
pub fn description_of(words: &[u32; 14]) -> ResourceDescription {
    ResourceDescription {
        dimension: words[0],
        alignment: u64::from(words[2]) | u64::from(words[3]) << 32,
        width: u64::from(words[4]) | u64::from(words[5]) << 32,
        height: words[6],
        depth_or_array: u16::try_from(words[7] & 0xFFFF).unwrap_or(0),
        mips: u16::try_from(words[7] >> 16).unwrap_or(0),
        format: words[8],
        samples: words[9],
        quality: words[10],
        layout: words[11],
        flags: words[12],
    }
}

/// The key of the placed texture `words` at `address`: its padding words,
/// 1 and 13, cleared.
pub fn key_of(address: u64, words: &[u32; 14]) -> Key {
    let mut kept = *words;
    kept[1] = 0;
    kept[13] = 0;
    (address, kept)
}

/// The resource object standing for the placed texture `words` at
/// `address`, made the first time it is asked for as a resource at that
/// address in the common state with no clear value, and the same one
/// after; none for a buffer, address 0, a token, which is no address,
/// or a description the device refuses.
pub fn placed_texture(address: u64, words: &[u32; 14]) -> Option<usize> {
    if words[0] == BUFFER || address == 0 || super::tokens::is_token(address) {
        return None;
    }
    let key = key_of(address, words);
    let mut placed = PLACED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&made) = placed.get(&key) {
        return Some(made);
    }
    let description = description_of(&key.1);
    let mut out = std::ptr::null_mut();
    let result = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    if result != S_OK || out.is_null() {
        return None;
    }
    let made = out.expose_provenance();
    placed.insert(key, made);
    Some(made)
}

/// Takes the resource object standing for the placed texture `words` at
/// `address` out of the table, for the caller to let go, as a test's
/// memory may land where an earlier test placed a texture of the same
/// description, whose object would stand for it with its copy.
#[cfg(test)]
pub(crate) fn take(address: u64, words: &[u32; 14]) -> Option<usize> {
    PLACED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&key_of(address, words))
}

/// Placed textures made so far.
pub fn count() -> usize {
    PLACED.lock().unwrap_or_else(PoisonError::into_inner).len()
}
