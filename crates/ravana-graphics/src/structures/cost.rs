//! What the card is estimated to spend on structure work, in nanoseconds,
//! a floor the card's measured time is held to: a bottom level built whole
//! 15 us and 20 ns a triangle, 50 million triangles a second; an update
//! 5 ns a triangle; a top level 50 ns an instance; and a copy or a
//! compaction its bytes at 20 GB/s. The budget a frame gives structure
//! work and the chunks a level's builds are cut into are counted in it
//! (`budget`).

use super::{Inputs, Job, Triangles};

/// What a bottom level built whole takes besides its triangles.
const BUILD: u64 = 15_000;

/// What a build takes a triangle.
const BUILD_TRIANGLE: u64 = 20;

/// What an update takes a triangle.
const REFIT_TRIANGLE: u64 = 5;

/// What a top level takes an instance.
const INSTANCE: u64 = 50;

/// The bytes a copy moves a nanosecond.
const COPY_BYTES: u64 = 20;

/// The triangles `triangles` holds: a third of its indices, or of its
/// vertices where it has no indices.
pub(super) fn triangles_of(triangles: &Triangles) -> u64 {
    let corners = if triangles.index_format == 0 {
        triangles.vertices
    } else {
        triangles.indices
    };
    u64::from(corners / 3)
}

/// A bottom level of `triangles` built whole, or updated when `refit`.
pub(super) const fn bottom(triangles: u64, refit: bool) -> u64 {
    if refit {
        REFIT_TRIANGLE.saturating_mul(triangles)
    } else {
        BUILD.saturating_add(BUILD_TRIANGLE.saturating_mul(triangles))
    }
}

/// A top level of `instances`.
pub(super) const fn top(instances: u64) -> u64 {
    INSTANCE.saturating_mul(instances)
}

/// A copy or a compaction of `bytes`.
pub(super) const fn copy(bytes: u64) -> u64 {
    bytes / COPY_BYTES
}

/// `job`, run as an update when `refit`.
pub(super) fn of_job(job: &Job, refit: bool) -> u64 {
    match &job.inputs {
        Ok(Inputs::Bottom(geometries)) => bottom(
            geometries
                .iter()
                .map(triangles_of)
                .fold(0, u64::saturating_add),
            refit,
        ),
        Ok(Inputs::Top(instances)) => top(u64::from(instances.count)),
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::{bottom, copy, of_job, top, triangles_of};
    use crate::structures::{Inputs, Instances, Job, Refusal, Triangles};

    /// A bottom level of `indices` indices, or `vertices` vertices without
    /// them, at `destination`.
    fn bottom_job(destination: u64, (indices, vertices): (u32, u32)) -> Job {
        let triangles = Triangles {
            index_format: if indices == 0 { 0 } else { 57 },
            indices,
            vertices,
            ..Triangles::default()
        };
        Job {
            destination,
            span: 4096,
            flags: 0,
            source: 0,
            inputs: Ok(Inputs::Bottom(vec![triangles, triangles])),
        }
    }

    /// A build is 15 us and 20 ns a triangle, an update 5 ns a triangle, a
    /// top level 50 ns an instance and a copy its bytes at 20 GB/s; a
    /// geometry's triangles are a third of its indices, or of its vertices
    /// without them; a refused job costs nothing, and no sum wraps.
    #[test]
    fn work_is_estimated_by_its_kind() {
        assert_eq!(bottom(1_000, false), 35_000);
        assert_eq!(bottom(1_000, true), 5_000);
        assert_eq!(top(4_096), 204_800);
        assert_eq!(copy(1 << 20), 52_428);
        let indexed = Triangles {
            index_format: 57,
            indices: 301,
            vertices: 9,
            ..Triangles::default()
        };
        assert_eq!(triangles_of(&indexed), 100);
        let plain = Triangles {
            vertices: 30,
            ..indexed
        };
        assert_eq!(
            triangles_of(&Triangles {
                index_format: 0,
                ..plain
            }),
            10
        );
        assert_eq!(of_job(&bottom_job(0x1000, (300, 12)), false), 19_000);
        assert_eq!(of_job(&bottom_job(0x1000, (0, 30)), true), 100);
        let tops = Job {
            inputs: Ok(Inputs::Top(Instances {
                count: 10,
                ..Instances::default()
            })),
            ..bottom_job(0x2000, (0, 0))
        };
        assert_eq!(of_job(&tops, false), 500);
        let refused = Job {
            inputs: Err(Refusal::Boxes),
            ..bottom_job(0x3000, (0, 0))
        };
        assert_eq!(of_job(&refused, false), 0);
        assert_eq!(bottom(u64::MAX, false), u64::MAX);
    }
}
