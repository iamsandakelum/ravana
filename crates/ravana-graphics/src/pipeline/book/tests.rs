//! Spec 09 3.17's book in a folder of its own: a graphics pipeline and a
//! compute one noted, their shared shader held once, read back by number
//! into records of the same keys; a torn tail cut when the book opens; an
//! entry that does not read whole refused.

use std::io::Write as _;

use std::time::Duration;

use super::{
    Entry, PIPELINES, flush, note_in, open_in, pipeline_record, read_book, read_entry, record_of,
    recorded,
};
use crate::pipeline::intern;
use crate::pipeline::record::Record;
use crate::pipeline::state::GraphicsState;

/// A folder of the test's own under the temporary folder.
fn folder(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("ravana-book-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

/// A graphics pipeline and a compute one sharing no key, their vertex
/// shader's container noted once, are read back in order and made into
/// records of the same keys and states; a torn tail is cut as the book
/// opens again, which then knows both keys.
#[test]
fn keeps_and_reads_back() {
    let folder = folder("keeps");
    let vertex = intern("vertex", &[0xA1; 40]);
    let pixel = intern("pixel", &[0xA2; 44]);
    let compute = intern("compute", &[0xA3; 48]);
    let state = GraphicsState {
        target_count: 2,
        topology: 3,
        ..GraphicsState::default()
    };
    let graphics = Record::new(vec![vertex.clone(), pixel], Some(state.clone()));
    let dispatch = Record::new(vec![compute], None);
    let mut open = open_in(&folder).unwrap();
    for record in [&graphics, &dispatch, &graphics] {
        note_in(&mut open, record.key(), record.stages(), record.state());
    }
    assert!(flush(&mut open));
    let (entries, shaders) = read_book(&folder).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(shaders.len(), 3);
    assert_eq!(entries[0].key, graphics.key());
    assert_eq!(entries[1].state, None);
    let made = record_of(&folder, &entries[0], &shaders).unwrap();
    assert_eq!(made.key(), graphics.key());
    assert_eq!(made.state(), Some(&state));
    assert_eq!(made.stages()[0].bytes, vertex.bytes);
    let compute_made = record_of(&folder, &entries[1], &shaders).unwrap();
    assert_eq!(compute_made.key(), dispatch.key());
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(folder.join(PIPELINES))
        .unwrap();
    file.write_all(&[9, 0, 0]).unwrap();
    drop(file);
    let reopened = open_in(&folder).unwrap();
    assert_eq!(reopened.keys.len(), 2);
    let (entries, _) = read_book(&folder).unwrap();
    assert_eq!(entries.len(), 2);
    let _ = std::fs::remove_dir_all(&folder);
}

/// An entry reads back whole or not at all: a state flag other than 0 or
/// 1, bytes over after no state, or a cut stage refuse it.
#[test]
fn refuses_broken_entries() {
    let stages = [(0_u8, [7_u8; 32])];
    let record = pipeline_record([3; 16], &stages, None);
    let entry = read_entry(&record[4..]).unwrap();
    assert_eq!(
        entry,
        Entry {
            key: [3; 16],
            stages: stages.to_vec(),
            state: None,
        }
    );
    let mut flagged = record[4..].to_vec();
    *flagged.last_mut().unwrap() = 2;
    assert_eq!(read_entry(&flagged), None);
    let mut over = record[4..].to_vec();
    over.push(0);
    assert_eq!(read_entry(&over), None);
    assert_eq!(read_entry(&record[4..30]), None);
}

/// A recording run is recorded once its book has taken nothing new for 20 s
/// after the later of its first frame and its last new pipeline, never
/// before its first frame, and always after 4 minutes.
#[test]
fn records_until_quiet() {
    let seconds = Duration::from_secs;
    assert!(!recorded(seconds(100), None, seconds(5)));
    assert!(recorded(seconds(240), None, seconds(5)));
    assert!(!recorded(seconds(29), Some(seconds(10)), seconds(5)));
    assert!(recorded(seconds(30), Some(seconds(10)), seconds(5)));
    assert!(!recorded(seconds(69), Some(seconds(10)), seconds(50)));
    assert!(recorded(seconds(70), Some(seconds(10)), seconds(50)));
}
