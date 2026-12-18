use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use super::names::{Image, Named, Source};
use super::profile::{Group, Plan, Profile, Telling, Told, class_of};
use super::tally::{Counts, Ranked, State, Tally, percent, short, told};
use super::{DEPTH, Frames, Waits};
use crate::library;

/// Frames standing at `at` with the function starts `starts`, innermost
/// first.
fn frames(at: &[u64], starts: &[u64]) -> Frames {
    let mut frames = Frames::default();
    for (depth, (&at, &start)) in at.iter().zip(starts).enumerate() {
        frames.at[depth] = at;
        frames.starts[depth] = start;
    }
    frames.depth = at.len().min(DEPTH);
    frames
}

/// Names the test's functions: 0x100 and 0x180 both `copy` in `a.dll`,
/// 0x200 `apply` in `a.dll`, 0x300 `start` in `b.dll`, a leaf's place at
/// 0x405 `leaf` in `b.dll`, anything else by its address.
fn test_names(at: u64, _leaf: bool) -> Named {
    let (name, module) = match at {
        0x100 | 0x180 => ("copy", "a.dll"),
        0x200 => ("apply", "a.dll"),
        0x300 => ("start", "b.dll"),
        0x405 => ("leaf", "b.dll"),
        _ => ("other", "c.dll"),
    };
    Named {
        name: name.to_owned(),
        module: module.to_owned(),
        offset: at,
        known: true,
    }
}

/// A tally of class 0's samples: 6 in `copy` (two starts named alike)
/// under `apply`, 3 in `apply` itself, 1 in a leaf under `apply`, and 2
/// waiting in a leaf, one under `apply`, every stack ending at `start`;
/// and one missed.
fn tallied(stacks: bool) -> Tally {
    let mut tally = Tally::new(2, stacks);
    for _ in 0..4 {
        let walked = frames(&[0x110, 0x210, 0x310], &[0x100, 0x200, 0x300]);
        tally.add(0, State::Busy, &walked, 1000, 10);
    }
    for _ in 0..2 {
        let walked = frames(&[0x190, 0x210, 0x310], &[0x180, 0x200, 0x300]);
        tally.add(0, State::Busy, &walked, 1000, 10);
    }
    for _ in 0..3 {
        let walked = frames(&[0x220, 0x310], &[0x200, 0x300]);
        tally.add(0, State::Busy, &walked, 1000, 10);
    }
    let leaf = frames(&[0x405, 0x220, 0x310], &[0, 0x200, 0x300]);
    tally.add(0, State::Busy, &leaf, 1000, 10);
    let waiting = frames(&[0x500, 0x230, 0x310], &[0, 0x200, 0x300]);
    tally.add(0, State::Waiting, &waiting, 3000, 20);
    let waiting = frames(&[0x500, 0x310], &[0, 0x300]);
    tally.add(0, State::Waiting, &waiting, 3000, 20);
    tally.missed(0);
    tally
}

/// The names and counts of `ranked`.
fn pairs(ranked: &[Ranked]) -> Vec<(&str, u64)> {
    ranked
        .iter()
        .map(|ranked| (ranked.name.as_str(), ranked.count))
        .collect()
}

/// Samples count for their class, busy or waiting, with the ticks they
/// stand for and their stopped time; the innermost rank merges the
/// functions named alike and orders by count, then name; the rank
/// anywhere leaves out the functions on every stack, `apply` and `start`
/// here, and counts them; the modules rank the innermost functions' and
/// the waits rank the waiting stacks by the same rule, which leaves out
/// the wait's leaf and `start`; a class with no sample has no report.
#[test]
fn ranks_merge_names_and_leave_out_what_every_stack_holds() {
    let tally = tallied(false);
    let reports = tally.reports(10, &mut test_names);
    assert_eq!(reports.len(), 1);
    let report = &reports[0];
    assert_eq!(report.class, 0);
    assert_eq!(report.counts.walked, 12);
    assert_eq!(report.counts.waiting, 2);
    assert_eq!(report.counts.busy(), 10);
    assert_eq!(report.counts.missed, 1);
    assert_eq!(report.counts.weight, 10 * 1000 + 2 * 3000);
    assert_eq!(report.counts.busy_weight, 10 * 1000);
    assert_eq!(report.counts.stopped, 10 * 10 + 2 * 20);
    assert_eq!(
        pairs(&report.innermost),
        [("copy", 6), ("apply", 3), ("leaf", 1)]
    );
    assert_eq!(pairs(&report.modules), [("a.dll", 9), ("b.dll", 1)]);
    assert_eq!(pairs(&report.anywhere), [("copy", 6), ("leaf", 1)]);
    assert_eq!(report.on_every_stack, 2);
    assert_eq!(pairs(&report.waits), [("apply", 1)]);
    let shortest = tally.reports(1, &mut test_names);
    assert_eq!(pairs(&shortest[0].innermost), [("copy", 6)]);
}

/// A name loses its generic arguments and keeps its last three parts, and
/// a rank is told as names and shares apart by commas.
#[test]
fn ranks_are_told_short() {
    assert_eq!(
        short("ravana_graphics::draw::run::impl$5::list_words<ravana_graphics::x::Y<u8>>"),
        "run::impl$5::list_words"
    );
    assert_eq!(short("mi_malloc"), "mi_malloc");
    assert_eq!(
        short("ntdll.dll!NtWaitForSingleObject"),
        "ntdll.dll!NtWaitForSingleObject"
    );
    assert_eq!(
        short("ravana_runtime.dll+0x1a2b"),
        "ravana_runtime.dll+0x1a2b"
    );
    assert_eq!(percent(1, 3), "33.3");
    assert_eq!(percent(0, 0), "0.0");
    let ranked = [
        Ranked {
            name: String::from("a::b::c::d"),
            count: 3,
        },
        Ranked {
            name: String::from("e"),
            count: 1,
        },
    ];
    assert_eq!(told(&ranked, 8), "b::c::d:37.5,e:12.5");
}

/// A function on 99 in a hundred busy stacks is left out of the rank
/// anywhere, as one on all of them is, and one on 98 stays.
#[test]
fn a_function_on_nearly_every_stack_is_left_out() {
    let mut tally = Tally::new(1, false);
    for sample in 0..100 {
        let at: &[u64] = match sample {
            0 => &[0x310],
            1 => &[0x110, 0x310],
            _ => &[0x110, 0x220, 0x310],
        };
        let starts: Vec<u64> = at.iter().map(|&at| at & !0xFF).collect();
        tally.add(0, State::Busy, &frames(at, &starts), 1000, 0);
    }
    let reports = tally.reports(10, &mut test_names);
    assert_eq!(pairs(&reports[0].anywhere), [("apply", 98)]);
    assert_eq!(reports[0].on_every_stack, 2);
}

/// Stacks are kept up to their limit, those past it counted, and a tally
/// that keeps none keeps none.
#[test]
fn stacks_are_kept_by_class_state_and_functions() {
    let tally = tallied(true);
    let mut stacks: Vec<(usize, State, Vec<u32>, u64)> = tally
        .stacks()
        .map(|(class, state, functions, count)| (class, state, functions.to_vec(), count))
        .collect();
    stacks.sort();
    assert_eq!(stacks.len(), 6);
    let busy: u64 = stacks
        .iter()
        .filter(|stack| stack.1 == State::Busy)
        .map(|stack| stack.3)
        .sum();
    assert_eq!(busy, 10);
    assert_eq!(tally.left_out(), 0);
    let first = &stacks[0];
    let names: Vec<String> = first
        .2
        .iter()
        .map(|&number| {
            let (at, leaf) = tally.key(number).unwrap();
            test_names(at, leaf).name
        })
        .collect();
    assert!(names.ends_with(&[String::from("apply"), String::from("start")]));
    assert_eq!(tallied(false).stacks().count(), 0);
}

/// A tally written and read back gives the same reports, its functions
/// named as written, the same stacks and the same header.
#[test]
fn a_written_tally_reads_back() {
    let tally = tallied(true);
    let header = super::tally::Header {
        classes: vec![String::from("list"), String::from("line")],
        seconds: 12.5,
        ticks: 11_000,
        image: Image {
            base: 0x1_8000_0000,
            end: 0x1_8200_0000,
            path: std::path::PathBuf::from(r"C:\cache\ravana_runtime.dll"),
        },
        pdb: Some(std::path::PathBuf::from(r"C:\build\ravana_runtime.pdb")),
    };
    let text = tally.write(&header, &mut test_names);
    let written = Tally::read(&text).unwrap();
    assert_eq!(written.header, header);
    let functions = written.functions.clone();
    let read = written.tally.reports(10, &mut |number, _| {
        functions[usize::try_from(number).unwrap()].clone()
    });
    assert_eq!(read, tally.reports(10, &mut test_names));
    assert_eq!(written.tally.stacks().count(), tally.stacks().count());
    assert!(Tally::read("something else\t1").is_err());
    assert!(Tally::read(&text.replace("class\t0", "class\tzero")).is_err());
}

/// A sample counts in its group's class, or in the other class the group
/// names where no frame lies in the image.
#[test]
fn samples_outside_the_image_count_elsewhere() {
    let group = Group {
        class: 2,
        elsewhere: Some(3),
        threads: Vec::new(),
        each_tick: None,
    };
    let image = 0x1000..0x2000;
    let inside = frames(&[0x500, 0x1500, 0x9000], &[0x500, 0x1400, 0x9000]);
    let outside = frames(&[0x500, 0x9000], &[0x500, 0x9000]);
    assert_eq!(class_of(&group, &inside, &image), 2);
    assert_eq!(class_of(&group, &outside, &image), 3);
    let plain = Group {
        elsewhere: None,
        ..group
    };
    assert_eq!(class_of(&plain, &outside, &image), 2);
}

/// A thread standing in a waiting system call's stub waits; one past the
/// stub does not.
#[test]
fn threads_in_waiting_calls_wait() {
    let native = library::loaded("ntdll.dll").unwrap();
    let stub = library::procedure(native, "NtWaitForSingleObject").unwrap() as u64;
    let waits = Waits::system();
    assert!(waits.holds(stub + 0x14));
    assert!(!waits.holds(stub + 0x40));
}

/// Spins in a loop of its own, no call in it, until `stop`.
#[inline(never)]
fn spinning_here(stop: &AtomicBool) -> u64 {
    let mut turns = 0_u64;
    while !stop.load(Ordering::Relaxed) {
        let mut paused = 0_u32;
        while paused < 200_000 {
            unsafe { core::arch::asm!("pause", options(nomem, nostack)) };
            paused += 1;
        }
        turns += 1;
    }
    turns
}

/// A profile of two threads of the test's own, one spinning in a known
/// function and one waiting on a channel, names the spinning thread's
/// function from the test's PDB as the one it stood in, finds the other
/// waiting, and writes a tally that reads back with the same counts, its
/// stacks walked from the spinning function through to the thread's
/// start in the native layer.
#[test]
fn a_spinning_thread_is_sampled_and_named() {
    let stop = Arc::new(AtomicBool::new(false));
    let (ids, gathered) = mpsc::channel();
    let spinning = Arc::clone(&stop);
    let spun_ids = ids.clone();
    let spinner = std::thread::spawn(move || {
        spun_ids.send((0, crate::cpu::current_thread_id())).unwrap();
        spinning_here(&spinning)
    });
    let (wake, woken) = mpsc::channel::<()>();
    let waiter = std::thread::spawn(move || {
        ids.send((1, crate::cpu::current_thread_id())).unwrap();
        woken.recv().unwrap();
    });
    let mut threads = [0_u32; 2];
    for _ in 0..2 {
        let (class, id): (usize, u32) = gathered.recv().unwrap();
        threads[class] = id;
    }
    let own =
        Image::holding((spinning_here as fn(&AtomicBool) -> u64 as *const ()).expose_provenance())
            .unwrap();
    let folder = own.path.parent().unwrap().to_path_buf();
    let file = std::env::temp_dir().join(format!("ravana-samples-{}.tsv", std::process::id()));
    let told: Arc<Mutex<(Option<Source>, Option<Telling>)>> = Arc::default();
    let hearing = Arc::clone(&told);
    let plan = Plan {
        classes: vec![String::from("first"), String::from("second")],
        image: own,
        folders: vec![folder],
        period: Duration::from_millis(1),
        every: Duration::from_secs(60),
        most: 5,
        file: Some(file.clone()),
        groups: Box::new(move || {
            (0..2)
                .map(|class| Group {
                    class,
                    elsewhere: None,
                    threads: vec![threads[class]],
                    each_tick: None,
                })
                .collect()
        }),
        told: Box::new(move |told| {
            let mut heard = hearing.lock().unwrap();
            match told {
                Told::Started(source) => heard.0 = Some(source.clone()),
                Told::End(telling) => heard.1 = Some(telling.clone()),
                Told::Window(_) => {}
            }
        }),
    };
    let profile = Profile::start(plan).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    assert!(profile.finish(Duration::from_secs(60)));
    stop.store(true, Ordering::Relaxed);
    wake.send(()).unwrap();
    assert!(spinner.join().unwrap() > 0);
    waiter.join().unwrap();
    let heard = told.lock().unwrap();
    assert!(matches!(heard.0, Some(Source::Pdb(_))), "{:?}", heard.0);
    let telling = heard.1.as_ref().unwrap();
    let spun = telling
        .reports
        .iter()
        .find(|report| report.class == 0)
        .unwrap();
    assert!(spun.counts.walked > 100, "{:?}", spun.counts);
    assert!(
        spun.counts.busy() * 10 > spun.counts.walked * 9,
        "{:?}",
        spun.counts
    );
    assert!(
        spun.innermost[0].name.ends_with("spinning_here"),
        "{:?}",
        spun.innermost
    );
    let blocked = telling
        .reports
        .iter()
        .find(|report| report.class == 1)
        .unwrap();
    assert!(
        blocked.counts.waiting * 10 > blocked.counts.walked * 9,
        "{:?}",
        blocked.counts
    );
    let written = telling.written.clone().unwrap().unwrap();
    read_back(&written, spun.counts);
    let _ = std::fs::remove_file(&written);
}

/// Reads the tally at `written` back and checks it against the spinning
/// thread's `counts`: the same counts and classes, the spinning function
/// named from the PDB, and a busy stack of it walked from that function
/// through to the thread's start in the native layer.
fn read_back(written: &std::path::Path, counts: Counts) {
    let read = Tally::read(&std::fs::read_to_string(written).unwrap()).unwrap();
    assert_eq!(read.tally.counts(0), counts);
    assert_eq!(read.header.classes, ["first", "second"]);
    assert!(
        read.functions
            .iter()
            .any(|named| named.known && named.name.ends_with("spinning_here"))
    );
    let whole = read
        .tally
        .stacks()
        .filter(|&(class, state, _, _)| class == 0 && state == State::Busy)
        .map(|(_, _, functions, _)| {
            functions
                .iter()
                .map(|&number| &read.functions[usize::try_from(number).unwrap()])
                .collect::<Vec<&Named>>()
        })
        .find(|stack| stack[0].name.ends_with("spinning_here"))
        .unwrap();
    assert!(whole.len() >= 4, "{whole:?}");
    assert!(
        whole[whole.len() - 1]
            .module
            .eq_ignore_ascii_case("ntdll.dll"),
        "{whole:?}"
    );
}
