//! The display frames go to and the route they take, kept from the old
//! runtime where it costs nothing (spec 04 9.5): the display the window is
//! on is looked at at the first present and every 150 after, its refresh
//! rate and range kept for the pacing, and the route frames take to it is
//! logged when it changes: straight out of the swap chain, which needs the
//! display on the adapter that draws, a window filling it and frames the
//! desktop does not compose, or composed by the desktop first.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::{
    DXGI_FRAME_PRESENTATION_MODE_COMPOSED, DXGI_FRAME_STATISTICS_MEDIA, DXGI_OUTPUT_DESC,
    IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGISwapChain3, IDXGISwapChainMedia,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
use windows::core::Interface;

use super::display::{self, Display};

/// Presents between looks at the display.
const LOOK_EVERY: u32 = 150;

/// What decides the route frames take to a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Way {
    /// Whether the display hangs off the adapter that draws.
    same_adapter: bool,
    /// Whether the window covers the display exactly.
    fills: bool,
    /// How the last frames were shown, as the swap chain tells it.
    composition: Option<i32>,
}

impl Way {
    /// Whether frames go straight out of the swap chain.
    fn direct(self) -> bool {
        self.same_adapter
            && self.fills
            && self.composition != Some(DXGI_FRAME_PRESENTATION_MODE_COMPOSED.0)
    }
}

/// The swap chain and window a look is about, and the device drawing.
#[derive(Debug, Clone, Copy)]
pub struct Showing<'a> {
    /// The swap chain.
    pub chain: &'a IDXGISwapChain3,
    /// The factory it came from.
    pub factory: &'a IDXGIFactory1,
    /// The device that draws.
    pub device: &'a ID3D12Device,
    /// The window, as an address.
    pub window: usize,
}

/// The display frames go to as last looked at, and the route logged.
#[derive(Debug, Default)]
pub struct Route {
    /// Presents since the last look.
    since: u32,
    /// The display, once found.
    screen: Option<Display>,
    /// The route last logged: whether straight out, and the display's
    /// device name.
    logged: Option<(bool, String)>,
}

impl Route {
    /// Whether frames went straight out of the swap chain to the display
    /// when last looked at.
    fn direct(&self) -> bool {
        self.logged.as_ref().is_some_and(|(direct, _)| *direct)
    }

    /// The display frames of `showing` go to, looked at again at the first
    /// present and every `LOOK_EVERY` after, and whether frames go
    /// straight out to it; `None` until one is found.
    pub fn screen(&mut self, showing: Showing<'_>) -> Option<(&Display, bool)> {
        self.since += 1;
        if self.screen.is_none() || self.since >= LOOK_EVERY {
            self.since = 0;
            self.look(showing);
        }
        let direct = self.direct();
        self.screen.as_ref().map(|screen| (screen, direct))
    }

    /// Looks at the display `showing`'s swap chain is on, keeps it, and
    /// logs the route frames take to it when that changed.
    fn look(&mut self, showing: Showing<'_>) {
        let Ok(output) = (unsafe { showing.chain.GetContainingOutput() }) else {
            return;
        };
        let Ok(description) = (unsafe { output.GetDesc() }) else {
            return;
        };
        let device = display::text(&description.DeviceName);
        let Some(screen) = display::named(showing.factory, &device) else {
            return;
        };
        let way = way(showing, &output, &description);
        let direct = way.direct();
        let known = self
            .logged
            .as_ref()
            .is_some_and(|(was, at)| *was == direct && *at == device);
        if !known {
            let route = if direct { "direct scanout" } else { "composed" };
            tracing::info!(
                target: "d3d12",
                display = screen.name,
                device,
                adapter = screen.adapter,
                width = screen.size.0,
                height = screen.size.1,
                refresh_hz = screen.refresh,
                variable_hz = ?screen.range.map(|(lowest, highest)| format!("{lowest}-{highest}")),
                same_adapter = way.same_adapter,
                fills = way.fills,
                composition = ?way.composition,
                "presented through: {route}"
            );
            self.logged = Some((direct, device));
        }
        self.screen = Some(screen);
    }
}

/// What decides the route frames of `showing` take to `output`, described
/// by `description`.
fn way(showing: Showing<'_>, output: &IDXGIOutput, description: &DXGI_OUTPUT_DESC) -> Way {
    let own = unsafe { showing.device.GetAdapterLuid() };
    let same_adapter = unsafe { output.GetParent::<IDXGIAdapter1>() }
        .ok()
        .and_then(|adapter| unsafe { adapter.GetDesc1() }.ok())
        .is_some_and(|adapter| {
            adapter.AdapterLuid.LowPart == own.LowPart
                && adapter.AdapterLuid.HighPart == own.HighPart
        });
    let mut area = RECT::default();
    let handle = HWND(std::ptr::with_exposed_provenance_mut(showing.window));
    let fills = unsafe { GetWindowRect(handle, &raw mut area) }.is_ok()
        && area == description.DesktopCoordinates;
    let mut media = DXGI_FRAME_STATISTICS_MEDIA::default();
    let composition = showing
        .chain
        .cast::<IDXGISwapChainMedia>()
        .ok()
        .and_then(|chain| unsafe { chain.GetFrameStatisticsMedia(&raw mut media) }.ok())
        .map(|()| media.CompositionMode.0);
    Way {
        same_adapter,
        fills,
        composition,
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Dxgi::{
        DXGI_FRAME_PRESENTATION_MODE_COMPOSED, DXGI_FRAME_PRESENTATION_MODE_OVERLAY,
    };

    use super::Way;

    /// Frames go straight out only from the adapter that draws to a display
    /// the window fills, and not once the swap chain says they were
    /// composed; one that tells nothing leaves it to the other two.
    #[test]
    fn knows_the_route() {
        let way = Way {
            same_adapter: true,
            fills: true,
            composition: None,
        };
        assert!(way.direct());
        let overlay = Some(DXGI_FRAME_PRESENTATION_MODE_OVERLAY.0);
        assert!(
            Way {
                composition: overlay,
                ..way
            }
            .direct()
        );
        let composed = Some(DXGI_FRAME_PRESENTATION_MODE_COMPOSED.0);
        assert!(
            !Way {
                composition: composed,
                ..way
            }
            .direct()
        );
        assert!(
            !Way {
                fills: false,
                ..way
            }
            .direct()
        );
        assert!(
            !Way {
                same_adapter: false,
                ..way
            }
            .direct()
        );
    }
}
