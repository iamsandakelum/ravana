//! Copies between the game's buffers and between its textures. Buffers
//! live in title memory, so a copy between them copies between the arenas
//! that hold them; textures copy between their PC textures. A copy whose
//! memory is not in an open arena is dropped and counted.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::Recorder;

/// How long a copy waits for an arena being opened that it reads or
/// writes.
const OPEN_WAIT: Duration = Duration::from_millis(500);

/// Copies recorded, and those dropped, since the last count.
static COPIES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Copies recorded and dropped since the last count.
pub(crate) fn counts() -> [u64; 2] {
    COPIES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// Counts a copy recorded when `recorded`, else one dropped.
fn count(recorded: bool) {
    COPIES[usize::from(!recorded)].fetch_add(1, Ordering::Relaxed);
}

/// Whether PC textures `one` and `other` have the same shape and format
/// family, as a whole copy between them needs.
fn alike(one: &ID3D12Resource, other: &ID3D12Resource) -> bool {
    let (one, other) = (unsafe { one.GetDesc() }, unsafe { other.GetDesc() });
    one.Dimension == other.Dimension
        && one.Width == other.Width
        && one.Height == other.Height
        && one.DepthOrArraySize == other.DepthOrArraySize
        && one.MipLevels == other.MipLevels
        && one.SampleDesc.Count == other.SampleDesc.Count
        && one.Format == other.Format
}

impl Recorder {
    /// Copies `bytes` from title address `source` to title address
    /// `destination` between the arenas holding them; whether it could.
    fn copy_memory(&mut self, destination: u64, source: u64, bytes: u64) -> bool {
        if bytes == 0 {
            return true;
        }
        let title = crate::title::title();
        let (Some(to), Some(from)) = (
            title.resolve_opened(destination, bytes, OPEN_WAIT),
            title.resolve_opened(source, bytes, OPEN_WAIT),
        ) else {
            return false;
        };
        let Some(list) = self.list() else {
            return false;
        };
        unsafe { list.CopyBufferRegion(to.buffer, to.offset, from.buffer, from.offset, bytes) };
        true
    }

    /// `CopyBufferRegion(destination, offset, source, offset, bytes)`.
    ///
    /// # Safety
    ///
    /// Both resources are null or resources of Ravana's.
    pub(crate) unsafe fn copy_buffer(
        &mut self,
        destination: *mut c_void,
        destination_offset: u64,
        source: *mut c_void,
        source_offset: u64,
        bytes: u64,
    ) {
        let addresses = (
            unsafe { crate::resource::buffer_address(destination) },
            unsafe { crate::resource::buffer_address(source) },
        );
        let recorded = match addresses {
            (Some(to), Some(from)) => {
                self.copy_memory(to + destination_offset, from + source_offset, bytes)
            }
            _ => false,
        };
        count(recorded);
    }

    /// `CopyMemoryToMemoryX(destination, source, bytes, flags)`.
    pub(crate) fn copy_memory_x(&mut self, destination: u64, source: u64, bytes: u64) {
        let recorded = self.copy_memory(destination, source, bytes);
        count(recorded);
    }

    /// `CopyResource(destination, source)`: buffers whole between their
    /// arenas, textures between their PC textures.
    ///
    /// # Safety
    ///
    /// Both resources are null or resources of Ravana's.
    pub(crate) unsafe fn copy_resource(&mut self, destination: *mut c_void, source: *mut c_void) {
        let buffers = (
            unsafe { crate::resource::buffer_address(destination) },
            unsafe { crate::resource::buffer_address(source) },
            unsafe { crate::resource::buffer_bytes(source) },
        );
        let recorded = if let (Some(to), Some(from), Some(bytes)) = buffers {
            self.copy_memory(to, from, bytes)
        } else {
            let textures = (
                unsafe { crate::resource::host_texture(destination) },
                unsafe { crate::resource::host_texture(source) },
            );
            match textures {
                (Some(to), Some(from)) if alike(to.resource(), from.resource()) => {
                    self.list().is_some_and(|list| {
                        unsafe { list.CopyResource(to.resource(), from.resource()) };
                        true
                    })
                }
                _ => false,
            }
        };
        count(recorded);
    }
}
