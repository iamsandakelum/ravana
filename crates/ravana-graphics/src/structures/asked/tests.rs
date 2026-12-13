//! The jobs the title asks, kept by address: the last asked at each, no
//! update in place, top level or refused job among them, a copy's taken
//! from its source's, those in memory given back forgotten, the oldest
//! past the most kept forgotten, and none with the switch at 0.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::{Asked, KEPT, asked, at, copied, forget};
use crate::structures::{Inputs, Instances, Job, Refusal, Triangles, UPDATE};

/// A bottom level's job at `destination` spanning `span` bytes, with the
/// console's `flags`, from `source`.
fn bottom(destination: u64, span: u64, flags: u32, source: u64) -> Job {
    Job {
        destination,
        span,
        flags,
        source,
        inputs: Ok(Inputs::Bottom(vec![Triangles::default()])),
    }
}

/// The title address and span the job kept at `place` is built at, and
/// whether it is a rehydrate.
fn kept_at(place: u64) -> Option<(u64, u64, bool)> {
    at(place).map(|job| (job.0.destination, job.0.span, job.1))
}

/// Builds and rehydrates are kept, the last asked at an address standing;
/// an update in place keeps the job before it, an update elsewhere is
/// kept, and top levels and jobs refused at their call are not.
#[test]
fn the_last_bottom_level_asked_at_an_address_is_kept() {
    let base = 0x6E10_0000_0000;
    asked(&[bottom(base, 0x100, 0, 0)], false);
    asked(&[bottom(base, 0x200, 0, 0)], true);
    asked(&[bottom(base, 0x300, UPDATE, base)], false);
    asked(&[bottom(base + 0x1000, 0x400, UPDATE, base)], false);
    let top = Job {
        inputs: Ok(Inputs::Top(Instances::default())),
        ..bottom(base + 0x2000, 0x100, 0, 0)
    };
    let refused = Job {
        inputs: Err(Refusal::Empty),
        ..bottom(base + 0x3000, 0x100, 0, 0)
    };
    asked(&[top, refused], false);
    assert_eq!(kept_at(base), Some((base, 0x200, true)));
    assert_eq!(kept_at(base + 0x1000), Some((base + 0x1000, 0x400, false)));
    assert_eq!(kept_at(base + 0x2000), None);
    assert_eq!(kept_at(base + 0x3000), None);
    forget(base, base + 0x1_0000);
}

/// A copy takes the job asked at its source and is kept at its own
/// address, built there over the span the arena told, else its source's;
/// a copy of an address nothing was asked at takes none and forgets what
/// was kept at its own.
#[test]
fn a_copy_takes_its_sources_job_and_is_kept_at_its_own_address() {
    let base = 0x6E20_0000_0000;
    asked(&[bottom(base, 0x100, 0, 0)], true);
    let source = copied((base + 0x1000, base), Some(0x80)).unwrap();
    assert_eq!((source.0.destination, source.0.span), (base, 0x100));
    assert_eq!(kept_at(base + 0x1000), Some((base + 0x1000, 0x80, true)));
    assert!(copied((base + 0x2000, base + 0x1000), None).is_some());
    assert_eq!(kept_at(base + 0x2000), Some((base + 0x2000, 0x80, true)));
    assert!(copied((base + 0x2000, base + 0x5000), None).is_none());
    assert_eq!(kept_at(base + 0x2000), None);
    forget(base, base + 0x1_0000);
}

/// Memory given back or released forgets the jobs asked in it, and those
/// past it stay.
#[test]
fn memory_given_back_forgets_the_jobs_in_it() {
    let base = 0x6E30_0000_0000;
    let jobs: Vec<Job> = (0..4)
        .map(|place| bottom(base + place * 0x1000, 0x100, 0, 0))
        .collect();
    asked(&jobs, false);
    forget(base + 0x1000, base + 0x3000);
    let kept: Vec<bool> = (0..4)
        .map(|place| at(base + place * 0x1000).is_some())
        .collect();
    assert_eq!(kept, [true, false, false, true]);
    forget(base, base + 0x1_0000);
}

/// Past the most kept, the job asked longest ago is forgotten, one asked
/// again at its address counting as asked anew.
#[test]
fn the_oldest_jobs_go_past_the_most_kept() {
    let mut kept = Asked {
        by_address: BTreeMap::new(),
        by_turn: BTreeMap::new(),
        turn: 0,
    };
    let job = Arc::new((bottom(0, 0x100, 0, 0), false));
    for place in 0..u64::try_from(KEPT).unwrap() {
        kept.put(place, Arc::clone(&job));
    }
    kept.put(0, Arc::clone(&job));
    kept.put(u64::MAX, job);
    assert_eq!(kept.by_address.len(), KEPT);
    assert_eq!(kept.by_turn.len(), KEPT);
    assert!(kept.by_address.contains_key(&0));
    assert!(!kept.by_address.contains_key(&1));
    assert!(kept.by_address.contains_key(&u64::MAX));
}

/// With the switch at 0 nothing is kept and a copy takes no job.
#[test]
fn nothing_is_kept_with_the_switch_at_0() {
    let base = 0x6E40_0000_0000;
    super::UNASKED_TESTED.set(true);
    asked(&[bottom(base, 0x100, 0, 0)], false);
    let copy = copied((base + 0x1000, base), None);
    super::UNASKED_TESTED.set(false);
    assert!(copy.is_none());
    assert_eq!(kept_at(base), None);
    assert_eq!(kept_at(base + 0x1000), None);
}
