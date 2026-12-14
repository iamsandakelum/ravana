//! The PC's memory as the run's rules read it: the caps a test run puts
//! on it, and its tier, told once at the start, which the rules that hold
//! memory back follow.

/// Puts in place the caps a test run asks for; tells the PC's memory
/// tier, its physical memory, and whether a switch forced the tier.
pub(crate) fn start() {
    crate::caps::apply();
    let decided = ravana_sys::memory::decided();
    tracing::info!(target: "host", tier = decided.tier.word(), total_mib = decided.total >> 20, forced = decided.forced, "the PC's memory tier");
}
