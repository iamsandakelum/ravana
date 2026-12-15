//! An AMD card in the log, for the first runs on one: its device id,
//! revision and chip with its RDNA generation, the generation unknown for
//! an id the table lacks; the driver that runs it, and AMD's driver
//! version where that is AMD's own; and the lanes the driver gives each
//! stage's waves, which tiny programs measure once, on a thread of their
//! own, as the device is made, unless `RAVANA_AMD_WAVE_PROBE=0`.

#[cfg(test)]
mod tests;

use std::time::Instant;

use ravana_core::switches::{Flag, Rule};
use ravana_d3d::probe::{Chip, Driver, driver_of};
use ravana_d3d::waves::{self, Makers};
use ravana_programs::probes;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::{DXGI_ADAPTER_DESC1, IDXGIAdapter3};

use crate::adapter::wide;

/// Whether an AMD card's waves are measured as its device is made: on
/// unless `0`.
static WAVE_PROBE: Flag = Flag::new("RAVANA_AMD_WAVE_PROBE", Rule::OnUnlessZero);

/// Ravana's own writer of the wave probe's programs.
pub(crate) const MAKERS: Makers = Makers {
    compute: probes::compute,
    vertex: probes::vertex,
    pixel: probes::pixel,
    mesh: probes::mesh,
    quiet_pixel: probes::quiet_pixel,
    space: probes::WORDS_SPACE,
};

/// What the log says of the card's chip: its generation and name, or that
/// the table lacks it.
fn chip_words(chip: Option<Chip>) -> String {
    chip.map_or_else(|| String::from("unknown"), |chip| chip.to_string())
}

/// Tells the log of the AMD card `description` describes, on `adapter`,
/// and starts the wave probe on `device`, whose waves have `lanes` lanes at
/// the least and most, mesh programs among them when `meshes`.
pub(crate) fn tell(
    device: &ID3D12Device,
    (description, adapter): (&DXGI_ADAPTER_DESC1, Option<&IDXGIAdapter3>),
    lanes: (u32, u32),
    meshes: bool,
) {
    let name = wide(&description.Description);
    let chip = Chip::of(description.DeviceId, &name);
    let driver = Driver::running();
    let version = adapter
        .filter(|_| driver == Driver::Own)
        .and_then(|adapter| driver_of(adapter));
    tracing::info!(target: "d3d12", device = format_args!("{:#06x}", description.DeviceId), revision = format_args!("{:#04x}", description.Revision), chip = %chip_words(chip), rdna = chip.map_or(0, |chip| chip.rdna), gfx = chip.map_or(0, |chip| chip.gfx), driver = driver.words(), version = %version.map_or_else(|| String::from("not told"), |version| version.to_string()), "the AMD card");
    if WAVE_PROBE.on() {
        probe_waves(device, lanes, meshes);
    }
}

/// Measures the lanes of `device`'s waves, which have `lanes` lanes at the
/// least and most, mesh programs among them when `meshes`, on a thread of
/// its own, and tells the log what each probe found.
fn probe_waves(device: &ID3D12Device, lanes: (u32, u32), meshes: bool) {
    let device = device.clone();
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana wave probe"))
        .spawn(move || {
            let started = Instant::now();
            match waves::measure(&device, lanes, meshes, &MAKERS) {
                Ok(seen) => {
                    tracing::info!(target: "d3d12", ms = started.elapsed().as_millis(), lanes = %waves::told(&seen), "the lanes the driver gives each stage's waves");
                }
                Err(error) => {
                    tracing::warn!(target: "d3d12", %error, "the lanes of the card's waves could not be measured");
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(target: "d3d12", %error, "no thread measures the lanes of the card's waves");
    }
}
