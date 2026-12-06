//! How long a card's engines ran this process's work, from the kernel's
//! graphics statistics: an engine's running time read twice tells, over
//! the time between, how busy this process kept it. Each reading is a call
//! into the kernel, for threads that can afford one, never the game's.

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_QUERYSTATISTICS, D3DKMT_QUERYSTATISTICS_ADAPTER, D3DKMT_QUERYSTATISTICS_PROCESS_NODE,
    D3DKMT_QUERYSTATISTICS_QUERY_NODE, D3DKMTQueryStatistics,
};
use windows::Win32::Foundation::LUID;
use windows::Win32::System::Threading::GetCurrentProcess;

/// A card, by the locally unique id its adapter keeps until the PC
/// restarts: the low part and the high part.
pub type Card = (u32, i32);

/// The kernel's id of `card`.
const fn luid(card: Card) -> LUID {
    LUID {
        LowPart: card.0,
        HighPart: card.1,
    }
}

/// How many engines `card` has; none when the kernel does not say.
pub fn engines(card: Card) -> Option<u32> {
    let mut asked = D3DKMT_QUERYSTATISTICS {
        Type: D3DKMT_QUERYSTATISTICS_ADAPTER,
        AdapterLuid: luid(card),
        ..Default::default()
    };
    let status = unsafe { D3DKMTQueryStatistics((&raw mut asked).cast_const()) };
    if !status.is_ok() {
        return None;
    }
    let information = unsafe { asked.QueryResult.AdapterInformation };
    Some(information.NodeCount)
}

/// How long engine `engine` of `card` has run this process's work since
/// the process began, in units of 100 nanoseconds; none when the kernel
/// does not say, as for a process that never made a device on the card.
pub fn running_time(card: Card, engine: u32) -> Option<u64> {
    let mut asked = D3DKMT_QUERYSTATISTICS {
        Type: D3DKMT_QUERYSTATISTICS_PROCESS_NODE,
        AdapterLuid: luid(card),
        hProcess: unsafe { GetCurrentProcess() },
        ..Default::default()
    };
    asked.Anonymous.QueryProcessNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: engine };
    let status = unsafe { D3DKMTQueryStatistics((&raw mut asked).cast_const()) };
    if !status.is_ok() {
        return None;
    }
    let information = unsafe { asked.QueryResult.ProcessNodeInformation };
    u64::try_from(information.RunningTime).ok()
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

    use super::{engines, running_time};

    /// The first adapter's card has engines, and once the process made a
    /// device on it, as the game does, this process's running time on each
    /// reads, never going back between two readings; a card that is not
    /// there has none.
    #[test]
    fn reads_engine_times() {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
        let adapter = unsafe { factory.EnumAdapters1(0) }.unwrap();
        let mut device: Option<ID3D12Device> = None;
        unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &raw mut device) }.unwrap();
        assert!(device.is_some());
        let description = unsafe { adapter.GetDesc1() }.unwrap();
        let card = (
            description.AdapterLuid.LowPart,
            description.AdapterLuid.HighPart,
        );
        let count = engines(card).unwrap();
        assert!(count > 0);
        for engine in 0..count {
            let first = running_time(card, engine).unwrap();
            let second = running_time(card, engine).unwrap();
            assert!(second >= first, "engine {engine}: {first} then {second}");
        }
        assert_eq!(engines((0, 0)), None);
    }
}
