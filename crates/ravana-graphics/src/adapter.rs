//! The card the title's work runs on: of the hardware adapters in Windows'
//! order, the one the probe's rule picks, [`ravana_d3d::probe::chosen`],
//! so the launch screen, the doctor and the game's process all name the
//! card the device is made on.

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1,
    IDXGIFactory1,
};

/// A hardware adapter, its description and its own video memory.
#[derive(Debug, Clone)]
pub struct Card {
    /// The adapter.
    pub adapter: IDXGIAdapter1,
    /// Its description.
    pub name: String,
    /// Its own video memory, in bytes.
    pub own_memory: u64,
}

/// The hardware adapters, in Windows' order.
fn cards() -> Vec<Card> {
    let Ok(factory) =
        (unsafe { CreateDXGIFactory2::<IDXGIFactory1>(DXGI_CREATE_FACTORY_FLAGS(0)) })
    else {
        return Vec::new();
    };
    (0_u32..)
        .map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok())
        .filter_map(|adapter| {
            let description = unsafe { adapter.GetDesc1() }.ok()?;
            let software =
                description.Flags & u32::try_from(DXGI_ADAPTER_FLAG_SOFTWARE.0).ok()? != 0;
            (!software).then(|| Card {
                name: wide(&description.Description),
                own_memory: u64::try_from(description.DedicatedVideoMemory).unwrap_or(0),
                adapter,
            })
        })
        .collect()
}

/// The chosen card; `None` when there is no hardware adapter.
pub fn chosen() -> Option<Card> {
    let mut cards = cards();
    let listed: Vec<(&str, u64)> = cards
        .iter()
        .map(|card| (card.name.as_str(), card.own_memory))
        .collect();
    let index = ravana_d3d::probe::chosen(&listed)?;
    Some(cards.swap_remove(index))
}

/// The text of the UTF-16 `units`, up to their first zero.
pub(crate) fn wide(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}
