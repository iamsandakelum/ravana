//! The wave probe: on WARP and this machine's card each probe that runs
//! finds waves of sizes the card says it has, one asking for a size finding
//! that size; the log's words.

use std::sync::PoisonError;

use ravana_d3d::Gpu;
use ravana_d3d::probe::{Chip, device_capabilities};
use ravana_d3d::waves::{PROBES, Probe, Seen, measure, told};

use super::{MAKERS, WAVE_PROBE, chip_words};

/// The mesh tier of tier 1.
const MESH_TIER_1: i32 = 10;

/// On WARP and on this card every probe that runs finds waves, each of a
/// size between the least and most the device says its waves have; one
/// asking for a size finds that size alone; on a device whose waves have
/// one size every probe finds it; a probe asking for a size the device
/// runs no waves of, or a mesh probe on a device without mesh programs,
/// is not run.
#[test]
fn the_probe_measures_the_lanes() {
    let _card = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    for gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        let capabilities = device_capabilities(gpu.device());
        let lanes = (capabilities.wave_lanes_min, capabilities.wave_lanes_max);
        let meshes = capabilities.mesh_shader_tier >= MESH_TIER_1;
        let seen = measure(gpu.device(), lanes, meshes, &MAKERS).unwrap();
        let sizes = (lanes.0..=lanes.1)
            .filter(|lanes| lanes.is_power_of_two())
            .fold(0, |bits, lanes| bits | lanes);
        for (probe, seen) in PROBES.iter().zip(seen) {
            let found = match seen {
                Seen::Lanes(bits) => bits,
                Seen::Skipped => {
                    assert!(!probe.runs(lanes, meshes), "{probe} on {lanes:?}");
                    continue;
                }
                Seen::Refused => panic!("{probe} refused on {lanes:?}"),
            };
            assert!(probe.runs(lanes, meshes), "{probe} on {lanes:?}");
            assert_ne!(found, 0, "{probe} on {lanes:?}");
            assert_eq!(found & !sizes, 0, "{probe} found {found:#x} on {lanes:?}");
            if let Probe::Compute {
                asked: Some(asked), ..
            } = probe
            {
                assert_eq!(found, *asked, "{probe} on {lanes:?}");
            }
            if lanes.0 == lanes.1 {
                assert_eq!(found, lanes.0, "{probe} on {lanes:?}");
            }
        }
    }
}

/// The log names each probe with what it found: the sizes its waves had,
/// joined by `+`, `none`, `not run` or `refused`; an unknown chip says so.
#[test]
fn the_log_says_what_each_probe_found() {
    let seen = [
        Seen::Lanes(64),
        Seen::Lanes(32),
        Seen::Lanes(64),
        Seen::Lanes(32),
        Seen::Lanes(32 | 64),
        Seen::Lanes(0),
        Seen::Refused,
    ];
    assert_eq!(
        told(&seen),
        "compute of 64 64, compute of 32 32, compute of 64 asking 64 64, \
         compute of 64 asking 32 32, vertex 32+64, pixel none, mesh refused"
    );
    assert_eq!(Seen::Skipped.to_string(), "not run");
    assert_eq!(chip_words(None), "unknown");
    assert_eq!(chip_words(Chip::of_id(0x73FF)), "RDNA 2, Navi 23");
}

/// The probe runs unless its switch is `0`.
#[test]
fn the_probe_is_on_by_default() {
    assert_eq!(
        WAVE_PROBE.on(),
        std::env::var("RAVANA_AMD_WAVE_PROBE").as_deref() != Ok("0")
    );
}
