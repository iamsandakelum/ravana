//! The view table read with no lock: every kind of view in words and back,
//! entries read at their generation and none at another, patterns read once
//! written, and readers never seeing half of an entry its writer rewrites.

use std::sync::atomic::{AtomicBool, Ordering};

use super::{Read, from_words, read_entry, read_pattern, to_words, write_entry, write_pattern};
use crate::descriptor::view::TitleView;

/// One view of each kind.
fn views() -> [TitleView; 7] {
    let words = |base: u32| -> [u32; 10] {
        std::array::from_fn(|at| base + u32::try_from(at).unwrap_or(0))
    };
    [
        TitleView::Constant {
            address: 0x1234_5678_9ABC,
            size: 0x400,
        },
        TitleView::Resource {
            resource: 0x7FF0_1234_5000,
            description: Some(words(10)),
        },
        TitleView::Resource {
            resource: 0x7FF0_1234_6000,
            description: None,
        },
        TitleView::Unordered {
            resource: 0x7FF0_1234_7000,
            counter: 0x7FF0_1234_8000,
            description: Some(words(40)),
        },
        TitleView::PcSampler(std::array::from_fn(|at| {
            90 + u32::try_from(at).unwrap_or(0)
        })),
        TitleView::ConsoleSampler(std::array::from_fn(|at| {
            200 + u32::try_from(at).unwrap_or(0)
        })),
        TitleView::Placed {
            unordered: true,
            resource: std::array::from_fn(|at| 300 + u32::try_from(at).unwrap_or(0)),
            view: std::array::from_fn(|at| 400 + u32::try_from(at).unwrap_or(0)),
        },
    ]
}

/// Every kind of view comes back from its words as it went in, and words
/// of no kind give none.
#[test]
fn views_go_to_words_and_back() {
    for view in views() {
        assert_eq!(from_words(&to_words(&view)), Some(view));
    }
    assert_eq!(from_words(&[0; super::VIEW_WORDS]), None);
}

/// An entry is read at the generation it was written with, none at
/// another; an entry never written and one past every page are not read;
/// a pattern is read once written.
#[test]
fn entries_and_patterns_are_read_as_written() {
    let [constant, resource, ..] = views();
    write_entry(4_190_001, 3, &constant);
    assert_eq!(read_entry(4_190_001, 3), Read::View(constant.clone()));
    assert_eq!(read_entry(4_190_001, 4), Read::Gone);
    write_entry(4_190_001, 4, &resource);
    assert_eq!(read_entry(4_190_001, 4), Read::View(resource));
    assert_eq!(read_entry(4_190_001, 3), Read::Gone);
    assert_eq!(read_entry(4_190_002, 1), Read::Locked);
    assert_eq!(read_entry(u32::MAX, 1), Read::Locked);
    assert_eq!(read_pattern(4_192_001), None);
    let pattern = (true, [5; 14], [6; 16]);
    write_pattern(4_192_001, pattern);
    assert_eq!(read_pattern(4_192_001), Some(pattern));
}

/// Readers of an entry its writer rewrites again and again, between two
/// views at two generations, see one of them whole at its generation, or
/// none, never words of one with the generation or words of the other.
#[test]
fn readers_never_see_half_an_entry() {
    let [_, resource, _, unordered, ..] = views();
    write_entry(4_191_001, 1, &resource);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !done.load(Ordering::Acquire) {
                    for generation in [1, 2] {
                        match read_entry(4_191_001, generation) {
                            Read::View(view) if generation == 1 => assert_eq!(view, resource),
                            Read::View(view) => assert_eq!(view, unordered),
                            Read::Gone | Read::Locked => {}
                        }
                    }
                }
            });
        }
        for round in 0..20_000_u32 {
            if round % 2 == 0 {
                write_entry(4_191_001, 2, &unordered);
            } else {
                write_entry(4_191_001, 1, &resource);
            }
        }
        done.store(true, Ordering::Release);
    });
}
