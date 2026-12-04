//! What dispatches and mesh dispatches ask of the card, spec 06 3.8. A
//! dispatch whose flags carry the console's bit for thread dimensions
//! counts threads, not groups: the groups are the threads over the
//! program's group size on each axis, rounded up, as taken as groups a
//! stage of the ray-tracing structure builder ran up to 64 times its
//! threads. A dispatch runs at most 65,535 groups along each axis, what
//! the PC's cards take, and mesh dispatches are one-dimensional.

/// The console's dispatch initiator bit saying the counts are threads.
pub const THREAD_DIMENSIONS: u32 = 0x20;

/// The most groups a dispatch runs along an axis.
pub const MOST_GROUPS: u32 = 65_535;

/// The most groups a mesh dispatch runs along X.
pub const MOST_MESH_GROUPS: u32 = MOST_GROUPS;

/// The groups of a dispatch of `threads` in groups of `group` threads:
/// each axis's threads over its group size, rounded up.
pub fn groups(threads: [u32; 3], group: [u32; 3]) -> [u32; 3] {
    let mut groups = [0; 3];
    for ((out, threads), size) in groups.iter_mut().zip(threads).zip(group) {
        *out = threads.div_ceil(size.max(1));
    }
    groups
}

/// The groups a dispatch of `groups` runs, each axis cut at 65,535, and
/// whether any was.
pub fn cut_groups(groups: [u32; 3]) -> ([u32; 3], bool) {
    let cut = groups.map(|count| count.min(MOST_GROUPS));
    (cut, cut != groups)
}

/// Whether a dispatch with `flags` counts threads, unless `switched_off`.
pub const fn counts_threads(flags: u32, switched_off: bool) -> bool {
    flags & THREAD_DIMENSIONS != 0 && !switched_off
}

/// The groups along X a mesh dispatch of `x` runs, and whether it was
/// cut.
pub const fn mesh_groups(x: u32) -> (u32, bool) {
    if x > MOST_MESH_GROUPS {
        (MOST_MESH_GROUPS, true)
    } else {
        (x, false)
    }
}

#[cfg(test)]
mod tests {
    use super::{counts_threads, cut_groups, groups, mesh_groups};

    /// Spec 06 case 26: threads over the group size, rounded up per axis.
    #[test]
    fn thread_counted_dispatches() {
        assert_eq!(groups([8847, 1, 1], [64, 1, 1]), [139, 1, 1]);
        assert_eq!(groups([74, 1, 1], [64, 1, 1]), [2, 1, 1]);
        assert_eq!(groups([32, 1, 1], [32, 1, 1]), [1, 1, 1]);
        assert_eq!(groups([0, 12, 9], [64, 4, 4]), [0, 3, 3]);
        assert!(counts_threads(0x20, false));
        assert!(!counts_threads(0x20, true) && !counts_threads(0x10, false));
        assert_eq!(mesh_groups(70_000), (65_535, true));
        assert_eq!(mesh_groups(12), (12, false));
    }

    /// Each axis of a dispatch is cut at 65,535 groups, the others kept.
    #[test]
    fn cuts_dispatches() {
        assert_eq!(cut_groups([70_000, 3, 65_536]), ([65_535, 3, 65_535], true));
        assert_eq!(cut_groups([65_535, 1, 2]), ([65_535, 1, 2], false));
    }
}
