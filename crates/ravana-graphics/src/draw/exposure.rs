//! The barrier the title leaves out before its exposure histogram's sums,
//! `RAVANA_EXPOSURE_WAIT`, on unless 0. The title clears two 1024-byte
//! histograms with one dispatch (program d511f57ab09c0a90) and then adds
//! into them with another (program 214cae4f6e1ef745), with no barrier
//! between the two. The console runs them one after the other, but the PC
//! may run the second while the first still clears, and the exposure then
//! reads sums of a half-cleared histogram and can run away to white, most
//! often after a scene cut. One global barrier from compute's unordered
//! accesses to compute's goes before each dispatch of the sums, about one a
//! frame; where the device takes no enhanced barriers, a wait for every
//! unordered access.

use std::sync::Once;

use ravana_core::switches::{Flag, Rule};

use super::binder::Call;
use crate::host::Host;
use crate::list::host::HostList;
use crate::pipeline::host_build::HostPipeline;

/// Whether the barrier goes before the exposure histogram's sums:
/// `RAVANA_EXPOSURE_WAIT`, on unless 0.
static EXPOSURE_WAIT: Flag = Flag::new("RAVANA_EXPOSURE_WAIT", Rule::OnUnlessZero);

/// The program that adds into the exposure histograms.
const SUMS: &str = "214cae4f6e1ef745";

/// Whether a call of kind `call` of a pipeline whose stages' programs have
/// the short hashes `shorts` is a dispatch of the exposure histogram's
/// sums.
pub fn sums<'a>(call: Call, mut shorts: impl Iterator<Item = &'a str>) -> bool {
    call == Call::Dispatch && shorts.any(|short| short == SUMS)
}

/// Records on `pc`, of `host`'s device, the barrier before a call of kind
/// `call` by `made` where it is a dispatch of the exposure histogram's sums
/// and the switch is on; the first one is said.
pub fn before(host: &Host, pc: &HostList, call: Call, made: &HostPipeline) {
    static SAID: Once = Once::new();
    let shorts = made.stages.iter().map(|stage| stage.shader.short.as_str());
    if !sums(call, shorts) || !EXPOSURE_WAIT.on() {
        return;
    }
    crate::list::barrier::compute_after_compute(host.device(), pc.list());
    SAID.call_once(|| {
        tracing::info!(target: "d3d12", "a barrier goes before the exposure histogram's sums, which the game leaves out after their clear (RAVANA_EXPOSURE_WAIT)");
    });
}

#[cfg(test)]
mod tests {
    use super::sums;
    use crate::draw::binder::Call;

    /// Only a dispatch of the sums' program is one, whatever other stages
    /// its pipeline holds; a draw of it and the clear's program are not.
    #[test]
    fn knows_the_exposure_sums() {
        assert!(sums(Call::Dispatch, ["214cae4f6e1ef745"].into_iter()));
        assert!(!sums(Call::Dispatch, ["d511f57ab09c0a90"].into_iter()));
        assert!(!sums(Call::Draw, ["214cae4f6e1ef745"].into_iter()));
        assert!(!sums(Call::Dispatch, std::iter::empty()));
    }
}
