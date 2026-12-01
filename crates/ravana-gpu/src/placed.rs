//! Textures the game places in its own memory and views with no resource
//! (`CreatePlacedRaw*ViewX`). Where a texture the GPU writes starts at the
//! view's address with the same size, the view shows that texture, since
//! the title's memory under it goes stale; elsewhere Ravana makes a
//! resource of its own over the memory, once for each address and
//! description, so the texture is made, uploaded, refreshed when the
//! memory changes, and viewed like any texture the game makes. The
//! description's padding words are left out of the key, so stack garbage
//! there never makes a texture again.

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

/// How many placed views of textures the GPU writes in another format are
/// described in the log.
const HIDDEN_LOGGED: u64 = 8;

/// A placed texture's address and description, padding left out.
type Key = (u64, [u32; 14]);

/// The resources made over placed textures, by address and description,
/// as addresses.
static PLACED: Mutex<Option<HashMap<Key, usize>>> = Mutex::new(None);

/// A texture the GPU writes: its resource, and where the resource keeps
/// its state, as addresses.
#[derive(Debug, Clone, Copy)]
struct Written {
    /// The resource.
    resource: usize,
    /// Its state.
    state: usize,
}

/// The textures the GPU writes, by the title address each starts at.
static WRITTEN: Mutex<Option<HashMap<u64, Vec<Written>>>> = Mutex::new(None);

/// Placed textures made so far.
static MADE: AtomicU64 = AtomicU64::new(0);

/// Placed views shown through a texture the GPU writes, so far.
static ALIASED: AtomicU64 = AtomicU64::new(0);

/// Placed views of textures the GPU writes in a format their PC texture
/// cannot show, so far.
static HIDDEN: AtomicU64 = AtomicU64::new(0);

/// Placed textures and views so far.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placed {
    /// Textures made over the game's memory.
    pub(crate) made: u64,
    /// Views shown through a texture the GPU writes.
    pub(crate) aliased: u64,
    /// Views of textures the GPU writes in a format their PC texture
    /// cannot show.
    pub(crate) hidden: u64,
}

/// The placed textures and views so far.
pub(crate) fn counts() -> Placed {
    Placed {
        made: MADE.load(Ordering::Relaxed),
        aliased: ALIASED.load(Ordering::Relaxed),
        hidden: HIDDEN.load(Ordering::Relaxed),
    }
}

/// Notes `resource`, a texture the GPU writes keeping its state at
/// `state`, as starting at title address `address`.
pub(crate) fn note_written(address: u64, resource: *mut c_void, state: usize) {
    let mut written = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    written
        .get_or_insert_with(HashMap::new)
        .entry(address)
        .or_default()
        .push(Written {
            resource: resource.expose_provenance(),
            state,
        });
}

/// Forgets the texture the GPU writes that keeps its state at `state` and
/// starts at title address `address`.
pub(crate) fn forget_written(address: u64, state: usize) {
    let mut written = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(map) = written.as_mut() else {
        return;
    };
    if let Some(list) = map.get_mut(&address) {
        list.retain(|entry| entry.state != state);
        if list.is_empty() {
            map.remove(&address);
        }
    }
}

/// The resource a placed view of console format `format` shows of the
/// texture of description `desc` the game placed at title address
/// `address`: a texture the GPU writes there at that size, or else one of
/// Ravana's over the memory, made the first time.
///
/// # Errors
///
/// Returns why the view shows nothing.
pub(crate) fn resource(
    desc: [u32; 14],
    address: u64,
    format: u32,
) -> Result<*mut c_void, &'static str> {
    if address == 0 {
        return Err("it has no address");
    }
    let mut key = desc;
    for word in PADDING {
        key[word] = 0;
    }
    if let Some(shown) = written_at(&key, address, format) {
        return shown;
    }
    let mut placed = PLACED.lock().unwrap_or_else(PoisonError::into_inner);
    let map = placed.get_or_insert_with(HashMap::new);
    if let Some(&resource) = map.get(&(address, key)) {
        return Ok(std::ptr::with_exposed_provenance_mut(resource));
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
        return Err("Ravana cannot make it");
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
    Ok(out)
}

/// What a placed view of console format `format` shows of description
/// `key` at `address` when a texture the GPU writes starts there at the
/// same size: that texture when its PC texture shows the format, else
/// nothing; `None` when no such texture starts there.
fn written_at(
    key: &[u32; 14],
    address: u64,
    format: u32,
) -> Option<Result<*mut c_void, &'static str>> {
    let written = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    let found = written.as_ref()?.get(&address)?;
    let width = u64::from(key[4]) | u64::from(key[5]) << 32;
    let mut sized = None;
    for entry in found {
        let resource = std::ptr::with_exposed_provenance_mut::<c_void>(entry.resource);
        let Some(host) = (unsafe { crate::resource::written_texture(resource) }) else {
            continue;
        };
        let pc = unsafe { host.resource().GetDesc() };
        if pc.Width != width
            || pc.Height != key[6]
            || u32::from(pc.DepthOrArraySize) != key[7] & 0xFFFF
        {
            continue;
        }
        if host.shows(format) {
            ALIASED.fetch_add(1, Ordering::Relaxed);
            return Some(Ok(resource));
        }
        sized = Some(pc.Format.0);
    }
    let own = sized?;
    if HIDDEN.fetch_add(1, Ordering::Relaxed) < HIDDEN_LOGGED {
        tracing::debug!(
            target: "d3d12",
            address = format_args!("{address:#x}"),
            width,
            height = key[6],
            format,
            gpu_format = own,
            "a placed view of a texture the GPU writes in a format its PC texture cannot show"
        );
    }
    Some(Err(
        "the GPU writes it in a format its PC texture cannot show",
    ))
}

/// Description `desc` in 8-byte words, aligned as a [`ResourceDesc`].
fn aligned(desc: &[u32; 14]) -> [u64; 7] {
    std::array::from_fn(|index| u64::from(desc[index * 2]) | u64::from(desc[index * 2 + 1]) << 32)
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
    use windows::core::Interface;

    use super::resource;
    use crate::resource::ResourceState;

    /// A 64x64 2D texture of console format `format` with resource flags
    /// `flags`, its padding words holding garbage.
    const fn texture(format: u32, flags: u32) -> [u32; 14] {
        [
            3,
            0xDEAD,
            0,
            0,
            64,
            0,
            64,
            1 | 1 << 16,
            format,
            1,
            0,
            0,
            flags,
            0xBEEF,
        ]
    }

    /// A texture the GPU writes made at title address `address` from
    /// description `desc`.
    fn written(address: u64, desc: [u32; 14]) -> *mut c_void {
        let iid = ID3D12Resource::IID;
        let aligned = super::aligned(&desc);
        let mut out: *mut c_void = std::ptr::null_mut();
        let made = unsafe {
            crate::resource::create_at_address(
                std::ptr::null_mut(),
                address,
                aligned.as_ptr().cast(),
                0,
                std::ptr::null(),
                &raw const iid,
                &raw mut out,
            )
        };
        assert_eq!(made, crate::object::S_OK);
        out
    }

    /// One resource stands for each placed texture whatever its padding
    /// words hold, and a placed view of it names a group of views.
    #[test]
    fn places_one_texture_per_address_and_description() {
        let Some(host) = crate::host::card() else {
            return;
        };
        crate::title::attach_for_tests(host.device());
        let memory = crate::own::copy(&vec![0; 65_536], 65_536).unwrap();
        let desc = texture(28, 0);
        let first = resource(desc, memory, 28).unwrap();
        let mut padded = desc;
        padded[1] = 7;
        padded[13] = 9;
        assert_eq!(resource(padded, memory, 28), Ok(first));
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

    /// A placed view over a texture the GPU writes at the same size shows
    /// that texture in a format of its family or one it casts to, nothing
    /// in another, and Ravana's own texture once it is gone.
    #[test]
    fn shows_textures_the_gpu_writes() {
        let Some(host) = crate::host::card() else {
            return;
        };
        crate::title::attach_for_tests(host.device());
        let memory = crate::own::copy(&vec![0; 65_536], 65_536).unwrap();
        let gpu = written(memory, texture(42, 5));
        assert_eq!(resource(texture(41, 0), memory, 41), Ok(gpu));
        if crate::texture::relaxed_casting() {
            assert_eq!(resource(texture(67, 0), memory, 67), Ok(gpu));
        }
        assert!(resource(texture(28, 0), memory, 28).is_err());
        assert_eq!(unsafe { crate::object::release::<ResourceState>(gpu) }, 0);
        let own = resource(texture(41, 0), memory, 41).unwrap();
        assert!(unsafe { crate::resource::written_texture(own) }.is_none());
    }
}
