//! How long a card's engines ran this process's work, from the kernel's
//! graphics statistics: an engine's running time read twice tells, over
//! the time between, how busy this process kept it; and what each engine
//! does, as its driver describes it, so the 3D engine's time can be told
//! from that of the compute and copy engines beside it. Each reading is a
//! call into the kernel, for threads that can afford one, never the game's.

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_CLOSEADAPTER, D3DKMT_NODEMETADATA, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO,
    D3DKMT_QUERYSTATISTICS, D3DKMT_QUERYSTATISTICS_ADAPTER, D3DKMT_QUERYSTATISTICS_PROCESS_NODE,
    D3DKMT_QUERYSTATISTICS_QUERY_NODE, D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid,
    D3DKMTQueryAdapterInfo, D3DKMTQueryStatistics, DXGK_ENGINE_TYPE_3D, DXGK_ENGINE_TYPE_COPY,
    KMTQAITYPE_NODEMETADATA,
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

/// What an engine of a card does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The 3D engine, which runs the graphics queues' draws and dispatches.
    Graphics,
    /// An engine for compute queues alone: of no fixed type, its driver
    /// naming it for compute, as NVIDIA's `Compute_0` and `Compute_1`.
    Compute,
    /// A copy engine.
    Copy,
    /// Anything else: video, overlay and the like.
    Other,
}

/// An engine of a card, as its driver describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engine {
    /// The number its running time is read under.
    pub node: u32,
    /// What it does.
    pub kind: Kind,
    /// Its driver's name for it, such as `3D` or `Compute_0`.
    pub name: String,
}

/// The kind of an engine of the type `engine_type` its driver names `name`.
fn kind_of(engine_type: i32, name: &str) -> Kind {
    match engine_type {
        kind if kind == DXGK_ENGINE_TYPE_3D.0 => Kind::Graphics,
        kind if kind == DXGK_ENGINE_TYPE_COPY.0 => Kind::Copy,
        _ if name.to_ascii_lowercase().starts_with("compute") => Kind::Compute,
        _ => Kind::Other,
    }
}

/// Each engine of `card` its driver describes, in the order their running
/// times are read, an engine the kernel says nothing of left out; none
/// when the kernel does not say how many engines the card has or does not
/// open it.
pub fn described(card: Card) -> Option<Vec<Engine>> {
    let count = engines(card)?;
    let mut open = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: luid(card),
        hAdapter: 0,
    };
    if !unsafe { D3DKMTOpenAdapterFromLuid(&raw mut open) }.is_ok() {
        return None;
    }
    let engines: Vec<Engine> = (0..count)
        .filter_map(|engine| describe(open.hAdapter, engine))
        .collect();
    let close = D3DKMT_CLOSEADAPTER {
        hAdapter: open.hAdapter,
    };
    let _ = unsafe { D3DKMTCloseAdapter(&raw const close) };
    Some(engines)
}

/// Engine `engine` of the card open as `adapter`, as its driver describes
/// it; none when the kernel does not say.
fn describe(adapter: u32, engine: u32) -> Option<Engine> {
    let mut metadata = D3DKMT_NODEMETADATA {
        NodeOrdinalAndAdapterIndex: engine & 0xFFFF,
        ..Default::default()
    };
    let mut asked = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: KMTQAITYPE_NODEMETADATA,
        pPrivateDriverData: (&raw mut metadata).cast(),
        PrivateDriverDataSize: u32::try_from(size_of::<D3DKMT_NODEMETADATA>()).ok()?,
    };
    if !unsafe { D3DKMTQueryAdapterInfo(&raw mut asked) }.is_ok() {
        return None;
    }
    let units = metadata.NodeData.FriendlyName;
    let length = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    let name = String::from_utf16_lossy(&units[..length]);
    Some(Engine {
        node: engine,
        kind: kind_of(metadata.NodeData.EngineType.0, &name),
        name,
    })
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

    use super::{
        DXGK_ENGINE_TYPE_3D, DXGK_ENGINE_TYPE_COPY, Kind, described, engines, kind_of, running_time,
    };

    /// Engines are known by their type, the compute engines of no fixed type
    /// by their names.
    #[test]
    fn tells_engines_apart() {
        assert_eq!(kind_of(DXGK_ENGINE_TYPE_3D.0, "3D"), Kind::Graphics);
        assert_eq!(kind_of(DXGK_ENGINE_TYPE_COPY.0, "Copy"), Kind::Copy);
        assert_eq!(kind_of(0, "Compute_0"), Kind::Compute);
        assert_eq!(kind_of(0, "Security"), Kind::Other);
        assert_eq!(kind_of(2, "Video Decode"), Kind::Other);
    }

    /// The first adapter's card has engines, each described under its own
    /// number, and once the process made a device on it, as the game does,
    /// this process's running time on each reads, never going back between
    /// two readings; a card that is not there has none.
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
        let kinds = described(card).unwrap();
        assert!(kinds.len() <= usize::try_from(count).unwrap());
        assert!(kinds.windows(2).all(|pair| pair[0].node < pair[1].node));
        assert!(kinds.iter().all(|engine| engine.node < count));
        assert!(
            kinds.iter().any(|engine| engine.kind == Kind::Graphics),
            "{kinds:?}"
        );
        for engine in 0..count {
            let first = running_time(card, engine).unwrap();
            let second = running_time(card, engine).unwrap();
            assert!(second >= first, "engine {engine}: {first} then {second}");
        }
        assert_eq!(engines((0, 0)), None);
        assert_eq!(described((0, 0)), None);
    }
}
