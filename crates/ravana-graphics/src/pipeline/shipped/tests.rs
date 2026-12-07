//! The book of the game's compute pipelines: containers cut to their own
//! size, found as they are in an executable, kept once, and written as the
//! book of created pipelines is, keyed as the title's creation keys them.

use ravana_programs::container::Tag;

use super::{book_of, computes, cut, images_of, once, raw, write_book};
use crate::pipeline::book;
use crate::pipeline::intern;
use crate::pipeline::record::Record;

/// A folder of the test's own under the temporary folder, empty.
fn folder(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("ravana-shipped-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

/// A container of `parts`.
fn container(parts: &[(Tag, &[u8])]) -> Vec<u8> {
    let table = 0x20 + 4 * parts.len();
    let total = table + parts.iter().map(|(_, data)| 8 + data.len()).sum::<usize>();
    let mut out = b"DXBC".to_vec();
    out.extend([0; 16]);
    out.extend(1_u16.to_le_bytes());
    out.extend(0_u16.to_le_bytes());
    out.extend(u32::try_from(total).unwrap().to_le_bytes());
    out.extend(u32::try_from(parts.len()).unwrap().to_le_bytes());
    let mut offset = table;
    for (_, data) in parts {
        out.extend(u32::try_from(offset).unwrap().to_le_bytes());
        offset += 8 + data.len();
    }
    for (tag, data) in parts {
        out.extend(tag.0);
        out.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
        out.extend(*data);
    }
    out
}

/// A container is cut to its own size, the bytes after it left out; bytes
/// that start none give nothing.
#[test]
fn containers_are_cut_to_their_size() {
    let one = container(&[(Tag(*b"TEST"), &[1, 2, 3])]);
    let mut longer = one.clone();
    longer.extend([0xEE; 40]);
    assert_eq!(cut(&longer), Some(one.as_slice()));
    assert_eq!(cut(&one[..one.len() - 1]), None);
    assert_eq!(cut(b"not a container at all, not one"), None);
}

/// The containers an executable holds as they are come in order, each cut
/// to its size, a marker that starts none passed over.
#[test]
fn an_executable_gives_its_containers_in_order() {
    let first = container(&[(Tag(*b"ONE "), &[1; 12])]);
    let second = container(&[(Tag(*b"TWO "), &[2; 20]), (Tag(*b"MORE"), &[3; 4])]);
    let mut image = vec![0x90; 100];
    image.extend(&first);
    image.extend(b"DXBC but nothing after it reads");
    image.extend(&second);
    image.extend([0xCC; 64]);
    assert_eq!(raw(&image), vec![first.as_slice(), second.as_slice()]);
}

/// Each container is kept once, where it first comes: the archive's
/// before the executable's.
#[test]
fn containers_are_kept_once() {
    let (a, b, c) = (vec![1_u8; 40], vec![2_u8; 40], vec![3_u8; 40]);
    let kept = once(
        vec![a.clone(), b.clone(), a.clone()],
        vec![b.as_slice(), c.as_slice()],
    );
    assert_eq!(kept, vec![a, b, c]);
}

/// A container without a program of the console's is not a compute
/// program's.
#[test]
fn containers_without_programs_compute_nothing() {
    assert!(!computes(&container(&[(Tag(*b"TEST"), &[0; 16])])));
    assert!(!computes(b"DXBC"));
}

/// The book written holds each container once as a compute shader and a
/// compute pipeline of it, keyed as the title's creation of it keys it,
/// read back as the book of created pipelines is, its record keyed alike.
#[test]
fn the_book_reads_as_the_runtimes() {
    let folder = folder("book");
    let containers = vec![
        container(&[(Tag(*b"TEST"), &[7; 24])]),
        container(&[(Tag(*b"TEST"), &[8; 24])]),
    ];
    write_book(&folder, &containers).unwrap();
    let (entries, shaders) = book::read_book(&folder).unwrap();
    assert_eq!(entries.len(), 2);
    for (entry, bytes) in entries.iter().zip(&containers) {
        let key = Record::new(vec![intern("compute", bytes)], None).key();
        let hash = *blake3::hash(bytes).as_bytes();
        assert_eq!(entry.key, key);
        assert_eq!(entry.stages, vec![(5, hash)]);
        assert_eq!(entry.state, None);
        let record = book::record_of(&folder, entry, &shaders).unwrap();
        assert_eq!(record.key(), key);
        assert_eq!(record.stages()[0].stage, "compute");
    }
    assert!(!folder.join("known-shaders.bin.partial").exists());
    let (shaders_file, pipelines_file) = book_of(&containers);
    assert_eq!(
        std::fs::read(folder.join(book::SHADERS)).unwrap(),
        shaders_file
    );
    assert_eq!(
        std::fs::read(folder.join(book::PIPELINES)).unwrap(),
        pipelines_file
    );
    let _ = std::fs::remove_dir_all(&folder);
}

/// The images read are the executable and then the libraries beside it in
/// name order, Ravana's own left out and other files with them.
#[test]
fn images_are_the_executable_and_the_games_libraries() {
    let folder = folder("images");
    std::fs::create_dir_all(&folder).unwrap();
    for name in [
        "game.exe",
        "b.dll",
        "A.DLL",
        "ravana_runtime.dll",
        "notes.txt",
    ] {
        std::fs::write(folder.join(name), [0]).unwrap();
    }
    let names: Vec<String> = images_of(&folder.join("game.exe"))
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["game.exe", "A.DLL", "b.dll"]);
    let _ = std::fs::remove_dir_all(&folder);
}
