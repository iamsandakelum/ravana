//! The console's audio hardware for the game. Its middleware mixes in
//! software and plays through the PC's own audio stack; what it needs from
//! the console is the hardware underneath:
//!
//! - `acphal.dll`: audio memory the hardware reaches by 32-bit addresses,
//!   the SHAPE units' context arrays, and the coprocessor's command and
//!   message queues, with the XMA decoder behind them;
//! - `xapu.dll`: the Opus decoder and sample-rate converter;
//! - `chad.dll`: the DSP that convolves reverb and in-world speakers.
//!
//! Opus decoding and DSP convolution run on worker threads of their own,
//! not on the game's audio mixer thread.

mod acp;
mod apu;
mod dsp;
mod heap;
mod shape;
mod stats;
mod workers;
mod xma;

pub use workers::take as take_audio_work;

/// `S_OK`.
const S_OK: i32 = 0;

/// `E_FAIL`.
const E_FAIL: i32 = 0x8000_4005_u32.cast_signed();

/// `E_NOTIMPL`.
const E_NOTIMPL: i32 = 0x8000_4001_u32.cast_signed();

/// `E_POINTER`.
const E_POINTER: i32 = 0x8000_4003_u32.cast_signed();

/// `E_INVALIDARG`.
const E_INVALIDARG: i32 = 0x8007_0057_u32.cast_signed();

/// `E_OUTOFMEMORY`.
const E_OUTOFMEMORY: i32 = 0x8007_000E_u32.cast_signed();

/// The address of Ravana's implementation of `name` imported from `dll`
/// (lowercase, with or without `.dll`), if Ravana has one.
pub fn find(dll: &str, name: &str) -> Option<usize> {
    let module = dll.strip_suffix(".dll").unwrap_or(dll);
    let function = match (module, name) {
        ("acphal", "ApuCreateHeap") => heap::create as *const (),
        ("acphal", "ApuAlloc") => heap::alloc as *const (),
        ("acphal", "ApuFree") => heap::free as *const (),
        ("acphal", "ApuMapVirtualAddress") => heap::device_address as *const (),
        ("acphal", "ApuMapApuAddress") => heap::host_address as *const (),
        ("acphal", "ApuIsVirtualAddressValid") => heap::is_valid as *const (),
        ("acphal", "AcpHalAllocateShapeContexts") => shape::allocate as *const (),
        ("acphal", "AcpHalReleaseShapeContexts") => shape::release as *const (),
        ("acphal", "AcpHalCreate") => acp::create as *const (),
        ("xapu", "XApuConnect") => apu::connect as *const (),
        ("xapu", "XApuDisconnect") => apu::disconnect as *const (),
        ("xapu", "XApuEnqueueCommand") => apu::enqueue as *const (),
        ("xapu", "XApuDequeueResult") => apu::dequeue as *const (),
        ("xapu", "XApuGetResultCount") => apu::result_count as *const (),
        ("chad", "XDspConnectWithMaximumStreamLimit") => dsp::connect as *const (),
        ("chad", "XDspDisconnect") => dsp::disconnect as *const (),
        ("chad", "XDspActivate") => dsp::activate as *const (),
        ("chad", "XDspDeactivate") => dsp::deactivate as *const (),
        ("chad", "XDspSubmitCommand") => dsp::submit as *const (),
        _ => return None,
    };
    Some(function.addr())
}

#[cfg(test)]
mod tests {
    use super::find;

    /// Every audio import the game makes resolves; others do not.
    #[test]
    fn resolves() {
        for name in [
            "ApuCreateHeap",
            "ApuAlloc",
            "ApuFree",
            "ApuMapVirtualAddress",
            "ApuMapApuAddress",
            "ApuIsVirtualAddressValid",
            "AcpHalAllocateShapeContexts",
            "AcpHalReleaseShapeContexts",
            "AcpHalCreate",
        ] {
            assert!(find("acphal.dll", name).is_some(), "{name}");
        }
        assert!(find("xapu", "XApuEnqueueCommand").is_some());
        assert!(find("chad.dll", "XDspSubmitCommand").is_some());
        assert!(find("acphal.dll", "ApuHeapGetState").is_none());
    }
}
