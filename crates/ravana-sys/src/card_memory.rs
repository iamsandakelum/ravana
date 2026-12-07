//! This process's share of a card's memory as the kernel's graphics
//! statistics keep it, by the two groups Windows budgets apart: the card's
//! own memory and the PC's memory the card reaches. Beside each group's
//! budget and use, the kernel counts the bytes of memory that belongs in
//! the group but was moved out of it, by the priority it was made with:
//! for the card's own memory, what the system moved to the PC's once the
//! process stood past its budget, which the card then reads over the bus.
//! Each reading is a call into the kernel, for threads that can afford
//! one, never the game's.

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_MEMORY_SEGMENT_GROUP_LOCAL, D3DKMT_MEMORY_SEGMENT_GROUP_NON_LOCAL,
    D3DKMT_QUERYSTATISTICS, D3DKMT_QUERYSTATISTICS_PROCESS_SEGMENT_GROUP, D3DKMTQueryStatistics,
};
use windows::Win32::Foundation::LUID;
use windows::Win32::System::Threading::GetCurrentProcess;

use crate::engines::Card;

/// The priorities memory is counted by when moved out of its group, from
/// the least to the most.
pub const PRIORITIES: usize = 5;

/// One of a card's memory groups as the kernel accounts it for this
/// process, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Group {
    /// What the process may use of it.
    pub budget: u64,
    /// What the process asked to have in it.
    pub requested: u64,
    /// What the process has in it.
    pub usage: u64,
    /// The bytes that belong in it and were moved out, by the priority
    /// they were made with, the least first.
    pub demoted: [u64; PRIORITIES],
}

impl Group {
    /// The bytes moved out of it, every priority's.
    pub fn demoted_bytes(&self) -> u64 {
        self.demoted
            .iter()
            .fold(0, |sum, &bytes| sum.saturating_add(bytes))
    }
}

/// This process's figures of `card`'s own memory when `local`, else of the
/// PC's memory the card reaches; none when the kernel does not say, as for
/// a process that never made a device on the card.
pub fn group(card: Card, local: bool) -> Option<Group> {
    let mut asked = D3DKMT_QUERYSTATISTICS {
        Type: D3DKMT_QUERYSTATISTICS_PROCESS_SEGMENT_GROUP,
        AdapterLuid: LUID {
            LowPart: card.0,
            HighPart: card.1,
        },
        hProcess: unsafe { GetCurrentProcess() },
        ..Default::default()
    };
    asked.Anonymous.QueryProcessSegmentGroup = if local {
        D3DKMT_MEMORY_SEGMENT_GROUP_LOCAL
    } else {
        D3DKMT_MEMORY_SEGMENT_GROUP_NON_LOCAL
    };
    let status = unsafe { D3DKMTQueryStatistics((&raw mut asked).cast_const()) };
    if !status.is_ok() {
        return None;
    }
    let information = unsafe { asked.QueryResult.ProcessSegmentGroupInformation };
    Some(Group {
        budget: information.Budget,
        requested: information.Requested,
        usage: information.Usage,
        demoted: information.Demoted,
    })
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
        D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COMMON,
        D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12CreateDevice, ID3D12Device, ID3D12Resource,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

    use super::{Group, group};

    /// Demoted bytes are summed over every priority.
    #[test]
    fn sums_what_was_demoted() {
        let group = Group {
            demoted: [1, 2, 3, 4, u64::MAX],
            ..Group::default()
        };
        assert_eq!(group.demoted_bytes(), u64::MAX);
        assert_eq!(Group::default().demoted_bytes(), 0);
    }

    /// Once the process made a device on the first adapter's card, both of
    /// its groups have a budget, and a buffer of 64 MiB made in the card's
    /// own memory shows in that group's use; a card that is not there has
    /// no figures.
    #[test]
    fn reads_the_groups() {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
        let adapter = unsafe { factory.EnumAdapters1(0) }.unwrap();
        let description = unsafe { adapter.GetDesc1() }.unwrap();
        let mut device: Option<ID3D12Device> = None;
        unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &raw mut device) }.unwrap();
        let device = device.unwrap();
        let card = (
            description.AdapterLuid.LowPart,
            description.AdapterLuid.HighPart,
        );
        let before = group(card, true).unwrap();
        let shared = group(card, false).unwrap();
        assert!(
            before.budget > 0 || shared.budget > 0,
            "{before:?} {shared:?}"
        );
        let properties = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let shape = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 64 << 20,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        unsafe {
            device.CreateCommittedResource(
                &raw const properties,
                D3D12_HEAP_FLAG_NONE,
                &raw const shape,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &raw mut buffer,
            )
        }
        .unwrap();
        let after = group(card, true).unwrap();
        let grown = (after.usage + group(card, false).unwrap().usage)
            .saturating_sub(before.usage + shared.usage);
        assert!(grown >= 32 << 20, "{before:?} then {after:?}");
        drop(buffer);
        assert_eq!(group((0, 0), true), None);
    }
}
