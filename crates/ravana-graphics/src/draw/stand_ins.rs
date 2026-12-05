//! What a bind binds where the title gave nothing, so no program reads an
//! unset root view: for each device, 64 KiB of zeros, all a root constant
//! view can read, where the title's root argument names no memory or
//! nothing can hold what it names. The descriptor heaps' stand-ins are the
//! PC heap's, through `descriptor::pc::heaps_for`.

use std::sync::{Mutex, PoisonError};

use windows::core::Interface;

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// The bytes of zeros a root view reads where it names nothing: what a
/// constant view can index.
const ZERO_BYTES: usize = 64 << 10;

/// Each device's zeros, by the device's identity.
static ZEROS: Mutex<Vec<(usize, Buffer)>> = Mutex::new(Vec::new());

/// The identity of `host`'s device.
fn device_of(host: &Host) -> usize {
    host.device().as_raw().addr()
}

/// The card address of 64 KiB of zeros on `host`'s device, made at first
/// ask; none when the device refuses the buffer.
pub fn zeros(host: &Host) -> Option<u64> {
    let key = device_of(host);
    let mut made = ZEROS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, buffer)) = made.iter().find(|(device, _)| *device == key) {
        return Some(buffer.gpu);
    }
    let buffer = factory::make(host, Kind::Upload, u64::try_from(ZERO_BYTES).ok()?)?;
    if buffer.cpu != 0 {
        let at = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
        unsafe { at.write_bytes(0, ZERO_BYTES) };
    }
    let gpu = buffer.gpu;
    made.push((key, buffer));
    Some(gpu)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
    };

    use super::zeros;
    use crate::host::Host;

    /// On WARP: the zeros are one buffer whose address is asked back
    /// alike.
    #[test]
    fn stands_in() {
        let factory: IDXGIFactory4 =
            unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
        let adapter: IDXGIAdapter1 = unsafe { factory.EnumWarpAdapter() }.unwrap();
        let host = Host::on(Some(&adapter)).unwrap();
        let first = zeros(&host).unwrap();
        assert_ne!(first, 0);
        assert_eq!(zeros(&host), Some(first));
    }
}
