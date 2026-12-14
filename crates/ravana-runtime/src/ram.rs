//! The PC's memory as the run's rules read it: the caps a test run puts
//! on it, its tier, told once at the start, which the rules that hold
//! memory back follow, and Ravana's heap set to give back what it no
//! longer holds.

/// Puts in place the caps a test run asks for; tells the PC's memory
/// tier, its physical memory, and whether a switch forced the tier; sets
/// Ravana's heap to give back what it no longer holds, as the tier asks,
/// and tells the options it then has.
pub(crate) fn start() {
    crate::caps::apply();
    let decided = ravana_sys::memory::decided();
    tracing::info!(target: "host", tier = decided.tier.word(), total_mib = decided.total >> 20, forced = decided.forced, "the PC's memory tier");
    if crate::allocator::give_back_start(decided.tier) {
        let [delay_ms, pages_kept, commit_on_demand] = crate::allocator::give_back_options();
        tracing::info!(target: "host", delay_ms, pages_kept, commit_on_demand, "Ravana's heap gives back what it no longer holds");
    }
}
