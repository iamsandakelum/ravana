//! Full barriers around the dispatches of the game's two light gathers
//! that trace the host's structures, on an AMD card of RDNA 2 to 4,
//! `RAVANA_AMD_GATHER_BARRIERS`, on unless 0: the screen probes' gather
//! (program 3592426e3e9142d8) and the irradiance cache's (program
//! b58eb3ca6ee46427). Each dispatch of either gets one full barrier before
//! it and one after it, so it overlaps no other work on the GPU: AMD's
//! driver can hang the GPU on a gather's indirect execution that overlaps
//! the dispatches around it, within a second of the first as the world
//! first shows, which loses the card. A dispatch with these barriers never
//! joins a run of indirect executions, so each keeps its own two. The
//! first is said.

use std::sync::Once;

use ravana_core::switches::{Flag, Rule};

use super::binder::Call;
use crate::host::Host;
use crate::list::host::HostList;
use crate::pipeline::host_build::HostPipeline;

/// Whether an AMD card of RDNA 2 to 4 puts full barriers around the light
/// gathers' dispatches: `RAVANA_AMD_GATHER_BARRIERS`, on unless 0.
static GATHER_BARRIERS: Flag = Flag::new("RAVANA_AMD_GATHER_BARRIERS", Rule::OnUnlessZero);

/// The light gathers, by short hash: the screen probes' and the
/// irradiance cache's.
const GATHERS: [&str; 2] = ["3592426e3e9142d8", "b58eb3ca6ee46427"];

/// Whether a card of RDNA generation `rdna`, 0 for a card not AMD's or a
/// chip the table lacks, with the switch as `switch` says, puts the
/// barriers around a dispatch of the program of short hash `short`, which
/// traces the host's structures as `traces` says: on RDNA 2 to 4, for the
/// two gathers tracing them.
pub fn around(rdna: u8, switch: bool, short: &str, traces: bool) -> bool {
    switch && traces && (2..=4).contains(&rdna) && GATHERS.contains(&short)
}

/// Whether this card may put the barriers around a dispatch of a pipeline
/// whose stages' programs have the short hashes `shorts`, whatever they
/// trace: such a dispatch runs alone, never in a run of executions.
pub fn may_stand<'a>(mut shorts: impl Iterator<Item = &'a str>) -> bool {
    let rdna = crate::host::made().map_or(0, Host::rdna);
    let switch = GATHER_BARRIERS.on();
    shorts.any(|short| around(rdna, switch, short, true))
}

/// Records on `pc`, of `host`'s device, a full barrier at a call of kind
/// `call` by `made`, before it or after it, where it is a dispatch of a
/// gather tracing the host's structures that gets them; the first is said.
pub fn at(host: &Host, pc: &HostList, call: Call, made: &HostPipeline) {
    static SAID: Once = Once::new();
    let gather = call == Call::Dispatch
        && made.stages.first().is_some_and(|stage| {
            around(
                host.rdna(),
                GATHER_BARRIERS.on(),
                &stage.shader.short,
                !stage.roots.structures.is_empty(),
            )
        });
    if !gather {
        return;
    }
    crate::list::barrier::everything(host.device(), pc.list());
    SAID.call_once(|| {
        tracing::info!(target: "d3d12", rdna = host.rdna(), "on an AMD card full barriers go before and after the light gathers that trace the host's structures (RAVANA_AMD_GATHER_BARRIERS)");
    });
}

#[cfg(test)]
mod tests {
    use super::around;

    /// Only the two gathers tracing the host's structures get the
    /// barriers, only on RDNA 2 to 4 and with the switch on.
    #[test]
    fn only_the_gathers_get_barriers_on_rdna_2_to_4() {
        for rdna in 2..=4 {
            assert!(around(rdna, true, "3592426e3e9142d8", true));
            assert!(around(rdna, true, "b58eb3ca6ee46427", true));
        }
        assert!(!around(4, false, "3592426e3e9142d8", true));
        assert!(!around(4, true, "3592426e3e9142d8", false));
        assert!(!around(4, true, "f22a76fcb967ee59", true));
        assert!(!around(1, true, "3592426e3e9142d8", true));
        assert!(!around(0, true, "b58eb3ca6ee46427", true));
    }
}
