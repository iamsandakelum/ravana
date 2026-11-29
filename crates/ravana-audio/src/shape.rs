//! The SHAPE units' context arrays (`AcpHalAllocateShapeContexts`): for
//! each unit of the audio hardware, an array of contexts in audio memory
//! that the game writes and the hardware works from. The XMA decoder works
//! from the XMA array; the other units are not used by the game's mixer.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use crate::{E_FAIL, E_INVALIDARG, E_OUTOFMEMORY, S_OK, heap, xma};

/// Units with context arrays: rate conversion, EQ and compression, filter
/// and volume, DMA, XMA and PCM.
const UNITS: usize = 6;

/// The XMA unit's place among them.
const XMA_UNIT: usize = 4;

/// Bytes per context of each unit.
const CONTEXT_BYTES: [usize; UNITS] = [32, 256, 256, 16, 64, 256];

/// What the game asks for and gets back.
#[repr(C, packed)]
#[derive(Debug)]
pub(crate) struct Request {
    /// Contexts wanted of each unit.
    counts: [u32; UNITS],
    /// The arrays' host addresses.
    arrays: [*mut c_void; UNITS],
    /// The arrays' device addresses.
    devices: [u32; UNITS],
}

/// The arrays' host addresses while they exist.
static ARRAYS: Mutex<Option<[usize; UNITS]>> = Mutex::new(None);

/// `AcpHalAllocateShapeContexts(request)`: the arrays, zeroed, from audio
/// memory.
///
/// # Safety
///
/// `request` is null or the game's request.
pub(crate) unsafe extern "system" fn allocate(request: *mut Request) -> i32 {
    if request.is_null() {
        return E_INVALIDARG;
    }
    let mut arrays = ARRAYS.lock().unwrap_or_else(PoisonError::into_inner);
    if arrays.is_some() {
        return E_FAIL;
    }
    let counts_at = unsafe { &raw const (*request).counts };
    let counts = unsafe { counts_at.read_unaligned() };
    let mut hosts = [0_usize; UNITS];
    let mut devices = [0_u32; UNITS];
    for (unit, (&count, &bytes)) in counts.iter().zip(&CONTEXT_BYTES).enumerate() {
        if count == 0 {
            continue;
        }
        let Some((host, device)) = heap::take(count as usize * bytes, 256) else {
            hosts
                .iter()
                .filter(|&&host| host != 0)
                .for_each(|&host| heap::give_back(host));
            return E_OUTOFMEMORY;
        };
        if let (Some(slot), Some(device_slot)) = (hosts.get_mut(unit), devices.get_mut(unit)) {
            *slot = host.expose_provenance();
            *device_slot = device;
        }
    }
    let pointers = hosts.map(std::ptr::with_exposed_provenance_mut::<c_void>);
    let arrays_at = unsafe { &raw mut (*request).arrays };
    let devices_at = unsafe { &raw mut (*request).devices };
    unsafe { arrays_at.write_unaligned(pointers) };
    unsafe { devices_at.write_unaligned(devices) };
    *arrays = Some(hosts);
    xma::attach(hosts[XMA_UNIT], counts[XMA_UNIT]);
    tracing::debug!(target: "audio", ?counts, "SHAPE contexts made");
    S_OK
}

/// `AcpHalReleaseShapeContexts`.
pub(crate) extern "system" fn release() -> i32 {
    let Some(hosts) = ARRAYS.lock().unwrap_or_else(PoisonError::into_inner).take() else {
        return E_FAIL;
    };
    xma::detach();
    hosts
        .iter()
        .filter(|&&host| host != 0)
        .for_each(|&host| heap::give_back(host));
    S_OK
}
