//! Tests of the intro's skip: which movies are skipped and where they
//! stand, the movie's head as the library's code reads it, the wrappers
//! against a stand-in library, and, where `RAVANA_GAME_DIR` names the
//! game's folder, the library's code and the game's imports of it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use super::{
    CLOSE, DECODE, DECODE_MANY, DECODE_WAIT, GO_TO, INTRO, LIBRARY, LOOPS, Movie, NAMES,
    NEXT_FRAME, SET_LOOPING, SET_LOOPING_START, SHOULD_SKIP, SHOULD_SKIP_START, SKIP_CHECK, Shape,
    Step, WAIT, WRAPPERS, close, decode, decode_many, decode_wait, frame_after, go_to, interposed,
    movies, next_frame, skip_check, skips, wait, wrap,
};

/// The stand-in library's calls: the movie and the call's first register
/// after it.
static CALLED: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// The stand-in library's export, each of them: the call noted, and 100
/// more than its first register after the movie as its answer.
extern "system" fn library(movie: *mut Movie, a: usize, _b: usize, _c: usize) -> usize {
    CALLED.lock().unwrap().push((movie.addr(), a));
    a + 100
}

/// A movie of `shape` with `flags`, at its first frame, on the heap.
fn movie(shape: Shape, flags: u32) -> *mut Movie {
    Box::into_raw(Box::new(Movie {
        width: shape.width,
        height: shape.height,
        frames: shape.frames,
        frame: 1,
        last_frame: 1,
        _between: [0; 3],
        flags,
    }))
}

/// The intro alone is skipped, and only where it plays once.
#[test]
fn the_intro_alone_is_skipped() {
    assert!(skips(INTRO, false));
    assert!(!skips(INTRO, true));
    for shape in [
        Shape {
            width: 2560,
            height: 1440,
            frames: 2177,
        },
        Shape {
            frames: 451,
            ..INTRO
        },
        Shape {
            width: 1920,
            height: 1080,
            ..INTRO
        },
    ] {
        assert!(!skips(shape, false), "{shape:?}");
    }
}

/// A movie skipped that plays once stands at its last frame; one that
/// loops moves as the step asks, round to its first after its last.
#[test]
fn a_movie_skipped_stands_at_its_end_or_loops_on() {
    assert_eq!(frame_after(Step::Stay, 3, 450, false), 450);
    assert_eq!(frame_after(Step::Next, 3, 450, false), 450);
    assert_eq!(frame_after(Step::To(7), 3, 450, false), 450);
    assert_eq!(frame_after(Step::Next, 3, 450, true), 4);
    assert_eq!(frame_after(Step::Next, 450, 450, true), 1);
    assert_eq!(frame_after(Step::To(999), 3, 450, true), 450);
    assert_eq!(frame_after(Step::To(0), 3, 450, true), 1);
    assert_eq!(frame_after(Step::Stay, 0, 450, true), 1);
    assert_eq!(
        frame_after(Step::Stay, 0, 0, true),
        1,
        "a movie of no frames"
    );
}

/// The movie's head lies where the library's code reads it: its frames 8
/// bytes in and its frame shown 12, its flags 32 with looping as bit 7.
#[test]
fn the_movies_head_is_as_the_librarys_code_reads_it() {
    assert_eq!(std::mem::offset_of!(Movie, frames), 8);
    assert_eq!(std::mem::offset_of!(Movie, frame), 0xC);
    assert_eq!(std::mem::offset_of!(Movie, last_frame), 0x10);
    assert_eq!(std::mem::offset_of!(Movie, flags), 0x20);
    assert_eq!(
        SHOULD_SKIP_START[SHOULD_SKIP_START.len() - 9..],
        [0x8B, 0x41, 0x0C, 0x83, 0xC0, 0x02, 0x3B, 0x41, 0x08]
    );
    assert_eq!(SET_LOOPING_START[5..8], [0x8B, 0x41, 0x20]);
    assert_eq!(SET_LOOPING_START[12..16], [0x0F, 0xBA, 0xE8, 0x07]);
    assert_eq!(LOOPS, 1 << 7);
}

/// Other libraries' imports and the library's other exports keep their
/// own.
#[test]
fn only_the_librarys_movie_calls_are_wrapped() {
    assert_eq!(
        interposed("other.dll", NAMES[WAIT], 0x1000, &|_| None),
        None
    );
    assert_eq!(
        interposed(LIBRARY, "BinkOpenWithOptions", 0x1000, &|_| None),
        None
    );
}

/// The intro reaches the library with none of its waits, decodes or steps
/// and stands at its last frame, while every other movie reaches it with
/// each call's arguments; the close reaches it for both and forgets the
/// movie. A second library's export is left its own.
#[test]
fn the_intro_is_skipped_and_every_other_movie_plays() {
    let theirs = library as *const () as usize;
    for (index, &wrapper) in WRAPPERS.iter().enumerate() {
        assert_eq!(wrap(index, theirs), Some(wrapper as *const () as usize));
    }
    assert_eq!(wrap(WAIT, theirs + 16), None, "a second library");
    assert_eq!(NAMES[GO_TO], "BinkGoto");
    let intro = movie(INTRO, 0);
    let answers = [
        wait(intro, WAIT, 0, 0),
        skip_check(intro, SKIP_CHECK, 0, 0),
        decode(intro, DECODE, 0, 0),
        decode_many(intro, DECODE_MANY, 0, 0),
        decode_wait(intro, DECODE_WAIT, 0, 0),
        next_frame(intro, NEXT_FRAME, 0, 0),
        go_to(intro, 7, 0, 0),
    ];
    assert_eq!(answers, [0, 0, 0, 1, 1, 0, 0]);
    assert!(
        CALLED.lock().unwrap().is_empty(),
        "nothing reached the library"
    );
    let head = unsafe { &*intro };
    let (frame, last) = (head.frame, head.last_frame);
    assert_eq!((frame, last), (450, 450));
    let other = movie(
        Shape {
            width: 1920,
            height: 1080,
            frames: 450,
        },
        LOOPS,
    );
    for (index, wrapper) in WRAPPERS.iter().enumerate().skip(1) {
        assert_eq!(wrapper(other, index, 0, 0), index + 100);
    }
    let reached: Vec<(usize, usize)> = (1..NAMES.len())
        .map(|index| (other.addr(), index))
        .collect();
    assert_eq!(*CALLED.lock().unwrap(), reached);
    assert_eq!(unsafe { (*other).frame }, 1, "stepped by the library alone");
    assert_eq!(close(intro, CLOSE, 0, 0), 100);
    assert_eq!(close(other, CLOSE, 0, 0), 100);
    assert!(
        movies().as_ref().is_some_and(HashMap::is_empty),
        "both forgotten"
    );
    drop(unsafe { Box::from_raw(intro) });
    drop(unsafe { Box::from_raw(other) });
}

/// The RVA of `name` among `image`'s exports.
fn export_rva(image: &ravana_pe::Image<'_>, name: &str) -> u32 {
    image
        .exports()
        .unwrap()
        .into_iter()
        .find(|export| export.name.as_deref() == Some(name))
        .and_then(|export| match export.target {
            ravana_pe::ExportTarget::Rva(rva) => Some(rva),
            ravana_pe::ExportTarget::Forward(_) => None,
        })
        .unwrap()
}

/// Where `RAVANA_GAME_DIR` names the game's folder, its movie library
/// holds the code the skip reads, and its executable imports every
/// export the skip wraps from it.
#[test]
fn the_games_library_holds_the_code_the_skip_reads() {
    let Some(folder) = std::env::var_os("RAVANA_GAME_DIR") else {
        return;
    };
    let file = std::fs::read_dir(Path::new(&folder))
        .unwrap()
        .filter_map(Result::ok)
        .find(|entry| entry.file_name().eq_ignore_ascii_case(LIBRARY))
        .unwrap()
        .path();
    let data = std::fs::read(file).unwrap();
    let image = ravana_pe::Image::parse(&data).unwrap();
    for (name, start) in [
        (SHOULD_SKIP, SHOULD_SKIP_START.as_slice()),
        (SET_LOOPING, SET_LOOPING_START.as_slice()),
    ] {
        let bytes = image.bytes_at(export_rva(&image, name)).unwrap();
        assert_eq!(&bytes[..start.len()], start, "{name}");
    }
    let game = crate::tests::game_executable().unwrap();
    let executable = ravana_pe::Image::parse(&game).unwrap();
    let imported: Vec<String> = executable
        .imports()
        .unwrap()
        .into_iter()
        .filter(|module| module.name.eq_ignore_ascii_case(LIBRARY))
        .flat_map(|module| module.symbols)
        .filter_map(|import| match import.symbol {
            ravana_pe::Symbol::Name(name) => Some(name),
            ravana_pe::Symbol::Ordinal(_) => None,
        })
        .collect();
    for name in NAMES {
        assert!(imported.iter().any(|import| import == name), "{name}");
    }
}
