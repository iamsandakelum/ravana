//! Spec 09 3.18's structure builder: its pipelines known by a compute
//! stage alone, and its stages run all or none, off until a new pipeline
//! comes when one cannot be made, and resting for a frame and the next.

use std::cell::Cell;
use std::sync::Arc;

use super::{Builder, decide, of_builder};
use crate::pipeline::intern;
use crate::pipeline::record::Record;

/// A record of no stages.
fn record() -> Arc<Record> {
    Arc::new(Record::new(Vec::new(), None))
}

/// No stages, a stage that is not compute, two stages, and a compute
/// container that does not read are none of the builder's.
#[test]
fn builder_pipelines_are_one_compute_stage() {
    assert!(!of_builder(&[]));
    assert!(!of_builder(&[intern("pixel", &[1; 24])]));
    assert!(!of_builder(&[intern("compute", &[2; 24])]));
    assert!(!of_builder(&[
        intern("compute", &[3; 24]),
        intern("compute", &[4; 24])
    ]));
}

/// With no pipeline the builder does not run; with one that cannot be
/// made it stays off, and nothing is made again, until the title makes
/// another; then all are made and it runs, and while whole it runs
/// without making anything; resting, it runs again two frames on.
#[test]
fn stages_run_all_or_none() {
    let mut builder = Builder::default();
    let asked = Cell::new(0);
    let made_but_first = |record: &Arc<Record>, first: &Arc<Record>| {
        asked.set(asked.get() + 1);
        !Arc::ptr_eq(record, first)
    };
    assert!(!decide(&mut builder, 10, |_| true));
    let first = record();
    builder.records.extend([Arc::clone(&first), record()]);
    assert!(!decide(&mut builder, 10, |record| made_but_first(
        record, &first
    )));
    assert_eq!((asked.get(), builder.off_at), (2, 2));
    assert!(!decide(&mut builder, 11, |record| made_but_first(
        record, &first
    )));
    assert_eq!(asked.get(), 2);
    builder.records.push(record());
    assert!(decide(&mut builder, 12, |_| {
        asked.set(asked.get() + 1);
        true
    }));
    assert_eq!((asked.get(), builder.off_at, builder.whole), (5, 0, true));
    assert!(decide(&mut builder, 12, |_| false));
    builder.rests_until = 14;
    assert!(!decide(&mut builder, 12, |_| true));
    assert!(!decide(&mut builder, 13, |_| true));
    assert!(decide(&mut builder, 14, |_| true));
}
