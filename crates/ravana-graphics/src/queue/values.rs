//! Values the title asked to be written once its lists have run: a plain
//! value, the GPU clock, or the processor's performance counter, stored at
//! the title's address, four bytes or eight, and everyone waiting on that
//! address woken. The GPU clock counts ticks of 10 ns from its first
//! write. The title asks for four GPU times a frame in pairs of 16 bytes,
//! the start in the second eight and the end in the first; all are written
//! when the frame's last work is done, within microseconds, so every pair
//! would say the card did nothing. `RAVANA_GPU_LOAD_MS` (0 by default)
//! makes each pair span that many milliseconds.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::Instant;

use ravana_core::switches::Number;
use windows::Win32::System::Performance::QueryPerformanceCounter;
use windows::Win32::System::Threading::WakeByAddressAll;

/// Milliseconds each start-and-end pair of GPU times spans.
static LOAD_MS: Number = Number::new("RAVANA_GPU_LOAD_MS");

/// When the GPU clock started: its first read.
static CLOCK_START: OnceLock<Instant> = OnceLock::new();

/// GPU clock ticks a millisecond: 100 MHz.
const TICKS_PER_MS: u64 = 100_000;

/// The flags of a 64-bit write that asks for the GPU clock.
const GPU_CLOCK: u32 = 1;

/// The flags of a 64-bit write that asks for the performance counter.
const COUNTER: u32 = 2;

/// What a write stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// The value as given.
    Plain(u64),
    /// The GPU clock.
    GpuClock,
    /// The processor's performance counter.
    Counter,
}

impl Written {
    /// What a 64-bit write with `flags` and `value` stores: flag 1 the GPU
    /// clock, 2 the performance counter, anything else the value.
    pub const fn from_flags(flags: u32, value: u64) -> Self {
        match flags {
            GPU_CLOCK => Self::GpuClock,
            COUNTER => Self::Counter,
            _ => Self::Plain(value),
        }
    }
}

/// The GPU time stored at `address` when the clock reads `ticks` with a
/// load of `load` ticks: in the second eight bytes of a pair (bit 3 of the
/// address set) the start, the clock less the load and at least 1; else
/// the clock.
pub const fn gpu_time(address: usize, ticks: u64, load: u64) -> u64 {
    if address & 8 == 0 {
        return ticks;
    }
    let start = ticks.saturating_sub(load);
    if start == 0 { 1 } else { start }
}

/// The GPU clock now: ticks of 10 ns since its first read.
fn clock_ticks() -> u64 {
    let start = CLOCK_START.get_or_init(Instant::now);
    u64::try_from(start.elapsed().as_nanos() / 10).unwrap_or(u64::MAX)
}

/// The load each pair spans, in ticks.
fn load_ticks() -> u64 {
    u64::try_from(LOAD_MS.or(0))
        .unwrap_or(0)
        .saturating_mul(TICKS_PER_MS)
}

/// The processor's performance counter now.
fn counter() -> u64 {
    let mut count = 0_i64;
    let _ = unsafe { QueryPerformanceCounter(&raw mut count) };
    count.cast_unsigned()
}

/// The value `written` stands for at `address` now.
pub fn value_now(written: Written, address: usize) -> u64 {
    match written {
        Written::Plain(value) => value,
        Written::GpuClock => gpu_time(address, clock_ticks(), load_ticks()),
        Written::Counter => counter(),
    }
}

/// Stores `written` at `address`, its low four bytes when `bytes` is 4,
/// else all eight, and wakes everyone waiting on the address; a write to
/// address 0 is left out. A buffer object it lands in leaves its class.
///
/// # Safety
///
/// `address` is 0 or `bytes` writable bytes of the title's memory.
pub unsafe fn write(address: usize, bytes: usize, written: Written) {
    if address == 0 {
        return;
    }
    crate::memory::uploaded::our_write(address, bytes);
    let value = value_now(written, address);
    if bytes == 4 {
        let low = u32::try_from(value & u64::from(u32::MAX)).unwrap_or(0);
        let target = std::ptr::with_exposed_provenance_mut::<u32>(address);
        unsafe { target.write_unaligned(low) };
    } else {
        let target = std::ptr::with_exposed_provenance_mut::<u64>(address);
        unsafe { target.write_unaligned(value) };
    }
    unsafe { WakeByAddressAll(std::ptr::with_exposed_provenance::<c_void>(address)) };
}
