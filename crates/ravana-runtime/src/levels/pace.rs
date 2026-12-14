//! The game's per-frame limits on its mip jobs, scaled while its frames run
//! slow (`RAVANA_LEVEL_PACE`). The eligibility check refuses a request once
//! the job's fresh loads or entries reach the game's limits for a frame;
//! while the frame rate stands under the interval the title paces to, by
//! the scale `ravana_graphics::pacing::limits` keeps, the check is handed a
//! copy of the job whose two counts are lowered so that its own comparison
//! with each limit L refuses exactly from L times the scale on. The job and
//! the limits in the game's memory are left as they are, and the job entry
//! added after the check counts in the job itself.

use ravana_title::hooks::JobCounts;

/// The most bytes of a job copied for the check.
pub(crate) const MOST_BYTES: usize = 0x100;

/// Counts from which on the check sees them as they are: limits of 65,536
/// and more, such as those of a load, compare as the game has them.
const AS_THEY_ARE: u32 = 1 << 16;

/// `count` as the check sees it under a scale of `quarters` quarters of the
/// game's limits: for a limit L under 65,536 it reaches L exactly where
/// `count` reaches L times `quarters` over four, rounded down; counts of
/// 65,536 and more as they are.
pub(crate) fn scaled(count: u32, quarters: u32) -> u32 {
    if count >= AS_THEY_ARE || quarters == 0 {
        count
    } else {
        (4 * count + 3) / quarters
    }
}

/// The copy of the job at `job`, whose counts lie at `counts`, that the
/// check is handed under a scale of `quarters`: its bytes the check reads,
/// fresh loads and entries scaled; none where the job cannot be read or
/// is larger than [`MOST_BYTES`].
pub(crate) fn scaled_job(job: usize, counts: JobCounts, quarters: u32) -> Option<[u8; MOST_BYTES]> {
    let mut copy = [0_u8; MOST_BYTES];
    let bytes = copy.get_mut(..counts.bytes)?;
    if job == 0 || !ravana_sys::safe::read(job, bytes) {
        return None;
    }
    for at in [counts.fresh, counts.entries] {
        let word = copy.get_mut(at..at + 4)?;
        let count = u32::from_le_bytes(word.try_into().ok()?);
        word.copy_from_slice(&scaled(count, quarters).to_le_bytes());
    }
    Some(copy)
}

/// Asks `check` about the job at `job`, whose counts lie at `counts`: of a
/// copy scaled by `quarters` when there are some and the job can be read,
/// else of the job itself. Its answer, and whether it was of a copy.
pub(crate) fn ask(
    job: usize,
    counts: JobCounts,
    quarters: Option<u32>,
    check: impl FnOnce(usize) -> u64,
) -> (u64, bool) {
    let copy = quarters.and_then(|quarters| scaled_job(job, counts, quarters));
    match copy {
        Some(copy) => (check(copy.as_ptr().expose_provenance()), true),
        None => (check(job), false),
    }
}

#[cfg(test)]
mod tests {
    use ravana_title::hooks::JobCounts;

    use super::{MOST_BYTES, ask, scaled, scaled_job};

    /// The supported build's job counts.
    const COUNTS: JobCounts = JobCounts {
        entries: 0x70,
        pages: 0x74,
        fresh: 0x90,
        bytes: 0x94,
    };

    /// Limits small and large, those of 65,536 and more among them.
    const LIMITS: [u32; 11] = [
        0,
        1,
        3,
        127,
        128,
        512,
        1536,
        16_383,
        1 << 16,
        1 << 20,
        u32::MAX,
    ];

    /// The u32 at `at` of `bytes`.
    fn word(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    /// For every scale from one to four times and limits small and large,
    /// a scaled count reaches the limit exactly where the count reaches the
    /// limit times the scale, rounded down; limits of 65,536 and more
    /// compare as they are.
    #[test]
    fn scaled_counts_reach_each_limit_at_the_scaled_limit() {
        for quarters in 4..=16 {
            for limit in LIMITS {
                let reached = if limit >= 1 << 16 {
                    limit
                } else {
                    limit * quarters / 4
                };
                for count in [
                    0,
                    reached.saturating_sub(1),
                    reached,
                    reached.saturating_add(1),
                    u32::MAX,
                ] {
                    assert_eq!(
                        scaled(count, quarters) >= limit,
                        count >= reached,
                        "{quarters} {limit} {count}"
                    );
                }
            }
        }
    }

    /// The check is handed a copy with the fresh loads and entries scaled
    /// and every other byte as the job holds it, and the job is left as it
    /// was; with no scale it is handed the job itself.
    #[test]
    fn the_check_reads_a_scaled_copy_and_the_job_stays() {
        let mut job = [0xA5_u8; COUNTS.bytes];
        job[0x70..0x74].copy_from_slice(&1536_u32.to_le_bytes());
        job[0x74..0x78].copy_from_slice(&1025_u32.to_le_bytes());
        job[0x90..0x94].copy_from_slice(&381_u32.to_le_bytes());
        let before = job;
        let at = job.as_ptr().addr();
        let mut seen = Vec::new();
        let (answer, copied) = ask(at, COUNTS, Some(12), |handed| {
            let start = std::ptr::with_exposed_provenance::<u8>(handed);
            let bytes = unsafe { std::slice::from_raw_parts(start, COUNTS.bytes) };
            seen = bytes.to_vec();
            u64::from(handed != at)
        });
        assert_eq!((answer, copied), (1, true));
        assert_eq!(job, before);
        assert_eq!(word(&seen, 0x70), 512);
        assert_eq!(word(&seen, 0x74), 1025);
        assert_eq!(word(&seen, 0x90), 127);
        assert!(
            seen.iter()
                .enumerate()
                .filter(|(at, _)| !(0x70..0x78).contains(at) && !(0x90..0x94).contains(at))
                .all(|(_, &byte)| byte == 0xA5)
        );
        let (answer, copied) = ask(at, COUNTS, None, |handed| u64::from(handed == at));
        assert_eq!((answer, copied), (1, false));
    }

    /// A job that cannot be read, or larger than a copy holds, is handed
    /// to the check as it is.
    #[test]
    fn a_job_not_read_is_handed_as_it_is() {
        assert!(scaled_job(0, COUNTS, 8).is_none());
        let large = JobCounts {
            bytes: MOST_BYTES + 4,
            ..COUNTS
        };
        let job = [0_u8; MOST_BYTES + 4];
        assert!(scaled_job(job.as_ptr().addr(), large, 8).is_none());
        let (_, copied) = ask(0, COUNTS, Some(8), |_| 0);
        assert!(!copied);
    }
}
