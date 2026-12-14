//! The PC's memory as the run's rules read it: its tier, told once at the
//! start, which the rules that hold memory back follow.

/// Tells the PC's memory tier, its physical memory, and whether a switch
/// forced the tier.
pub(crate) fn tell() {
    let decided = ravana_sys::memory::decided();
    tracing::info!(target: "host", tier = decided.tier.word(), total_mib = decided.total >> 20, forced = decided.forced, "the PC's memory tier");
}
