//! The card the title's work runs on: the first hardware adapter whose
//! description holds `RAVANA_ADAPTER` (in any case, trimmed; empty counts
//! as unset), else the hardware adapter with the most video memory of its
//! own, the first of equals. Windows' first adapter is often the
//! processor's own graphics, where a device made without naming an
//! adapter would run.

use ravana_core::switches::Text;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1,
    IDXGIFactory1,
};

/// Text the chosen adapter's description holds.
static NAMED: Text = Text::new("RAVANA_ADAPTER");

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

/// Which of `cards` (names and own memory, in Windows' order) is chosen:
/// the first whose name holds `named` in any case, else the one with the
/// most own memory, the first of equals.
pub fn choose(cards: &[(&str, u64)], named: Option<&str>) -> Option<usize> {
    let named = named
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_lowercase);
    let by_name = named.and_then(|named| {
        cards
            .iter()
            .position(|(name, _)| name.to_lowercase().contains(&named))
    });
    by_name.or_else(|| {
        cards
            .iter()
            .enumerate()
            .fold(
                None,
                |best: Option<(usize, u64)>, (index, &(_, memory))| match best {
                    Some((_, most)) if memory <= most => best,
                    _ => Some((index, memory)),
                },
            )
            .map(|(index, _)| index)
    })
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
    let index = choose(&listed, NAMED.get())?;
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
