//! Spec 09 3.17's book in a folder of its own: a graphics pipeline and a
//! compute one noted, their shared shader held once, read back by number
//! into records of the same keys; a quad-mask variant's entry read back as
//! the variant; a torn tail cut when the book opens; an
//! entry that does not read whole refused; the book's files counted as a
//! recording starts as the open book counts them; the containers a flush
//! appends read back where they lie, their hashes checked.

use std::io::Write as _;

use std::time::Duration;

use super::{
    Entry, PIPELINES, SHADERS, WHOLE, flush, held_on_disk, lies_at, note_in, open_in,
    pipeline_record, read_back, read_book, read_entry, record_of, recorded, whole, whole_count,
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
    assert_eq!(made.stages()[0].container(), vertex.container());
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

/// An entry of a pipeline's stages and state under its quad-mask variant's
/// key, as the warm adds one, reads back as the variant; under a key that
/// is neither the pipeline's nor its variant's it does not read.
#[test]
fn reads_back_quad_mask_variants() {
    let folder = folder("variants");
    let state = GraphicsState {
        target_count: 1,
        topology: 3,
        sample_mask: 0b0101,
        ..GraphicsState::default()
    };
    let graphics = Record::new(
        vec![intern("vertex", &[0xB4; 40]), intern("pixel", &[0xB5; 44])],
        Some(state.clone()),
    );
    let mut open = open_in(&folder).unwrap();
    let masked = graphics.masked();
    for key in [graphics.key(), masked.key(), [9; 16]] {
        note_in(&mut open, key, graphics.stages(), graphics.state());
    }
    assert!(flush(&mut open));
    let (entries, shaders) = read_book(&folder).unwrap();
    assert_eq!(entries.len(), 3);
    let plain = record_of(&folder, &entries[0], &shaders).unwrap();
    assert!(!plain.quad_mask());
    let variant = record_of(&folder, &entries[1], &shaders).unwrap();
    assert!(variant.quad_mask());
    assert_eq!(variant.key(), masked.key());
    assert_eq!(variant.key_hex(), graphics.masked_key_hex());
    assert_eq!(variant.state(), Some(&state));
    assert_eq!(variant.stages().len(), 2);
    assert!(record_of(&folder, &entries[2], &shaders).is_none());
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

/// A recording run is recorded once its book has taken nothing new for 30 s
/// after the later of the render phases' making and its last new pipeline,
/// never before the render phases, and always after 5 minutes.
#[test]
fn records_until_quiet() {
    let seconds = Duration::from_secs;
    assert!(!recorded(seconds(200), None, seconds(5)));
    assert!(recorded(seconds(300), None, seconds(5)));
    assert!(!recorded(seconds(39), Some(seconds(10)), seconds(5)));
    assert!(recorded(seconds(40), Some(seconds(10)), seconds(5)));
    assert!(!recorded(seconds(79), Some(seconds(10)), seconds(50)));
    assert!(recorded(seconds(80), Some(seconds(10)), seconds(50)));
}

/// A book is whole once the file beside it says so.
#[test]
fn whole_once_marked() {
    let folder = folder("whole");
    std::fs::create_dir_all(&folder).unwrap();
    assert!(!whole(&folder));
    std::fs::write(folder.join(WHOLE), "3\n").unwrap();
    assert!(whole(&folder));
}

/// A recording run counts the book its files hold as it starts, as the
/// book counts them once open: each key once, a torn tail left out; a
/// folder with no book counts none. The count of a whole book reads from
/// the file beside it, and one that does not read gives none.
#[test]
fn counts_the_book_on_disk() {
    let folder = folder("counts");
    assert_eq!(held_on_disk(&folder), None);
    std::fs::create_dir_all(&folder).unwrap();
    let stages = [(0_u8, [7_u8; 32])];
    let mut bytes = Vec::new();
    for key in [[1; 16], [2; 16], [1; 16]] {
        bytes.extend(pipeline_record(key, &stages, None));
    }
    bytes.extend([9, 0, 0]);
    std::fs::write(folder.join(PIPELINES), &bytes).unwrap();
    assert_eq!(held_on_disk(&folder), Some(2));
    assert_eq!(open_in(&folder).unwrap().keys.len(), 2);
    assert_eq!(whole_count(&folder), None);
    std::fs::write(folder.join(WHOLE), "88798\n").unwrap();
    assert_eq!(whole_count(&folder), Some(88_798));
    std::fs::write(folder.join(WHOLE), "whole\n").unwrap();
    assert_eq!(whole_count(&folder), None);
    let _ = std::fs::remove_dir_all(&folder);
}

/// The containers a flush appends are known on disk where their bytes lie:
/// handed to the read-back index, each reads back whole, its hash checked,
/// and a hash the book does not hold reads back nothing.
#[test]
fn reads_back_the_containers_it_holds() {
    let folder = folder("reads-back");
    let vertex = intern("vertex", &[0xB1; 52]);
    let pixel = intern("pixel", &[0xB2; 56]);
    let graphics = Record::new(
        vec![vertex.clone(), pixel.clone()],
        Some(GraphicsState::default()),
    );
    let mut open = open_in(&folder).unwrap();
    open.on_disk.clear();
    note_in(
        &mut open,
        graphics.key(),
        graphics.stages(),
        graphics.state(),
    );
    assert!(open.on_disk.is_empty());
    assert!(flush(&mut open));
    assert_eq!(open.on_disk.len(), 2);
    for shader in [&vertex, &pixel] {
        let &(at, bytes) = open.on_disk.get(&shader.hash).unwrap();
        lies_at(&folder.join(SHADERS), shader.hash, at, bytes);
        assert_eq!(read_back(&shader.hash).as_deref(), shader.held().as_deref());
    }
    assert_eq!(read_back(&[0x5A; 32]), None);
    let _ = std::fs::remove_dir_all(&folder);
}
