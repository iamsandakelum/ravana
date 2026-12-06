//! Whether this run builds no ray-tracing structures to resolve traced
//! hits against: neither the game's builder runs, nor host structures are
//! built on this card, nor `RAVANA_RT_RESOLVE` keeps the hit resolves.
//! Where none are, the game's own fallback light can stand in,
//! `RAVANA_GI_FALLBACK=1`: the game is told its structures do not stand,
//! so every tracer of its light runs the fallback programs that trace
//! none, and the fill light stays off as where structures are built. The
//! answer asks the card, so it is settled at the first asking after the
//! host's device is made; before that there is none.

use std::sync::OnceLock;

use ravana_core::switches::{Flag, Rule};

/// `RAVANA_GI_FALLBACK`, only with 1: the game's light takes its fallback
/// programs where no structures are built.
static GI_FALLBACK: Flag = Flag::new("RAVANA_GI_FALLBACK", Rule::OnlyIfOne);

/// Whether the game's fallback light was asked for.
pub fn fallback_asked() -> bool {
    GI_FALLBACK.on()
}

/// Whether no structures are built to resolve traced hits against;
/// `None` while the host's device is not made, so the card cannot be
/// asked yet.
pub fn absent() -> Option<bool> {
    static ABSENT: OnceLock<bool> = OnceLock::new();
    if let Some(&absent) = ABSENT.get() {
        return Some(absent);
    }
    crate::host::made()?;
    Some(*ABSENT.get_or_init(|| {
        let absent = !crate::pipeline::left_out::hits_resolvable();
        tracing::info!(target: "d3d12", absent, "whether this run builds no structures to resolve traced hits against");
        absent
    }))
}

/// Whether the game's fallback light is taken: asked for, and no
/// structures built; `None` while that cannot be known yet.
pub fn fallback_taken() -> Option<bool> {
    if fallback_asked() {
        absent()
    } else {
        Some(false)
    }
}
