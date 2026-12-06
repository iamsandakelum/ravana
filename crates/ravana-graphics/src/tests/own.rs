//! Spec 01 3.8 step 13 as the spec sends, with values of its own: what a
//! send takes to card sides lies in memory of its own, in pieces of at
//! most 32 MiB nothing lies across, runs at 32-byte steps and short ones
//! as pairs after each side's runs, taken in tasks of at most 128 KiB, and
//! the card sides get the bytes of the send's moment.

use std::sync::{Arc, PoisonError};

use crate::memory::own::{Part, Placed, cut, fit, lay_out, short};
use crate::memory::table::{register, unregister};

/// Runs of 256 bytes or less on the dword lines go as pairs, others are
/// copied.
#[test]
fn short_runs_are_dword_runs_of_256_bytes_or_less() {
    assert!(short(0, 4));
    assert!(short(4096, 256));
    assert!(!short(4096, 260));
    assert!(!short(2, 4));
    assert!(!short(4, 6));
}

/// Each side's copied runs lie at 32-byte steps, its pairs after them at a
/// 16-byte step, each side after the last; without pairs every run is
/// copied.
#[test]
fn runs_and_pairs_are_laid_out_side_after_side() {
    let first = [(0, 300), (512, 516), (600, 856), (1000, 1003)];
    let second = [(64, 68)];
    let (placed, size) = lay_out([first.as_slice(), second.as_slice()], true);
    assert_eq!(
        placed,
        vec![
            Placed {
                runs: vec![(0, 0, 300), (1000, 320, 3)],
                pairs: vec![(352, 65)],
            },
            Placed {
                runs: Vec::new(),
                pairs: vec![(880, 1)],
            },
        ]
    );
    assert_eq!(size, 896);
    let (copied, size) = lay_out([second.as_slice()], false);
    assert_eq!(
        copied,
        vec![Placed {
            runs: vec![(64, 0, 4)],
            pairs: Vec::new(),
        }]
    );
    assert_eq!(size, 32);
}

/// Nothing lies across two pieces of a send's memory: what would reach
/// into the next piece begins it, a run longer than a piece is cut at the
/// pieces, and short runs past a task's 4,096 begin a block of pairs of
/// their own.
#[test]
fn nothing_lies_across_pieces() {
    let piece = 32_u64 << 20;
    assert_eq!(fit(0, piece), 0);
    assert_eq!(fit(piece - 64, 64), piece - 64);
    assert_eq!(fit(piece - 64, 65), piece);
    assert_eq!(fit(piece + 16, 8), piece + 16);
    let long = [
        (0, piece + (8 << 20)),
        (100 << 20, (100 << 20) + (30 << 20)),
        (200 << 20, (200 << 20) + 4),
    ];
    let (placed, size) = lay_out([long.as_slice()], true);
    assert_eq!(
        placed,
        vec![Placed {
            runs: vec![
                (0, 0, piece),
                (piece, piece, 8 << 20),
                (100 << 20, 2 * piece, 30 << 20),
            ],
            pairs: vec![(94 << 20, 1)],
        }]
    );
    assert_eq!(size, (94 << 20) + 16);
    let edge = [(0, piece - 32), (4096, 4116)];
    let (placed, size) = lay_out([edge.as_slice()], true);
    assert_eq!(placed[0].pairs, vec![(piece, 5)]);
    assert_eq!(size, piece + 48);
    let words: Vec<(u64, u64)> = (0..5000).map(|word| (word * 8, word * 8 + 4)).collect();
    let (placed, size) = lay_out([words.as_slice()], true);
    assert_eq!(placed[0].pairs, vec![(0, 4096), (32_768, 904)]);
    assert_eq!(size, 40_000);
}

/// Runs over 128 KiB are cut into tasks of 128 KiB each and what is left,
/// shorter runs share tasks of at most 128 KiB, in order.
#[test]
fn runs_are_cut_into_tasks() {
    let task = 128 << 10;
    let part = |side, from, to, bytes| Part {
        side,
        from,
        to,
        bytes,
    };
    let runs = [
        part(0, 0x1000, 0x2000, 4096),
        part(0, 0x3000, 0x4000, 8192),
        part(1, 0x10_0000, 0x20_0000, 2 * task + 5000),
        part(1, 0x90_0000, 0xA0_0000, 1024),
    ];
    let (parts, tasks) = cut(&runs);
    assert_eq!(
        parts,
        vec![
            part(0, 0x1000, 0x2000, 4096),
            part(0, 0x3000, 0x4000, 8192),
            part(1, 0x10_0000, 0x20_0000, task),
            part(1, 0x10_0000 + task, 0x20_0000 + task, task),
            part(1, 0x10_0000 + 2 * task, 0x20_0000 + 2 * task, 5000),
            part(1, 0x90_0000, 0xA0_0000, 1024),
        ]
    );
    assert_eq!(tasks, vec![0..2, 2..3, 3..4, 4..6]);
    let (parts, tasks) = cut(&[part(2, 0, 0, task), part(2, task, task, 1)]);
    assert_eq!(parts.len(), 2);
    assert_eq!(tasks, vec![0..1, 1..2]);
}

/// On the card: a copy's card side sent whole, then a run longer than 256
/// bytes, a run of three bytes, 5,000 one-word runs and a run of 256 bytes
/// of new bytes, the PC side written over before the card runs the send:
/// the card side holds the new bytes in every run, taken through the
/// copies and the pairs, and what it held before everywhere else.
#[test]
fn a_send_takes_runs_and_pairs_of_its_moment() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 128 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1C_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0091_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card() {
        let pc = copy.buffer().cpu;
        let fill = |bytes: &[u8]| assert!(ravana_sys::safe::write(pc, bytes));
        let sent = |runs: &[(u64, u64)], after: &[u8]| {
            for &(from, to) in runs {
                card.changed(from, to);
            }
            crate::memory::card::touch(Arc::downgrade(&copy));
            let (taken, list) = crate::memory::card::send(host);
            fill(after);
            assert!(host.run_now(&[]).is_ok());
            if let Some(list) = list {
                list.recycle();
            }
            taken.len()
        };
        fill(&vec![0x11; size]);
        assert_eq!(sent(&[(0, length)], &vec![0x11; size]), 1);
        let new: Vec<u8> = (0..size)
            .map(|at| u8::try_from((at * 7 + 3) % 251).unwrap())
            .collect();
        fill(&new);
        let mut runs = vec![(4096, 7096), (9001, 9004), (65536, 65792)];
        runs.extend((0..5000).map(|word| (16384 + word * 8, 16388 + word * 8)));
        assert_eq!(sent(&runs, &vec![0x22; size]), 1);
        let held = super::memory::read_from_card(host, card, 0, size);
        let wanted: Vec<u8> = (0..size)
            .map(|at| {
                let at_run = runs
                    .iter()
                    .any(|&(from, to)| (from..to).contains(&(at as u64)));
                if at_run { new[at] } else { 0x11 }
            })
            .collect();
        let wrong = held
            .iter()
            .zip(&wanted)
            .position(|(read, want)| read != want);
        assert_eq!(wrong, None);
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card: a copy of 40 MiB, more than a piece of send memory, its
/// card side sent whole, then sent again with new bytes in a short run, a
/// run of 33 MiB and the last 300 bytes, the PC side written over before
/// the card runs the send: the card side holds the new bytes in every run,
/// taken through every piece, and what it held before everywhere else.
#[test]
fn a_send_larger_than_a_piece_takes_every_piece() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 40 << 20;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1C_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0093_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card() {
        let pc = copy.buffer().cpu;
        let fill = |bytes: &[u8]| assert!(ravana_sys::safe::write(pc, bytes));
        let sent = |runs: &[(u64, u64)], after: &[u8]| {
            for &(from, to) in runs {
                card.changed(from, to);
            }
            crate::memory::card::touch(Arc::downgrade(&copy));
            let (taken, list) = crate::memory::card::send(host);
            fill(after);
            assert!(host.run_now(&[]).is_ok());
            if let Some(list) = list {
                list.recycle();
            }
            taken.len()
        };
        fill(&vec![0x11; size]);
        assert_eq!(sent(&[(0, length)], &vec![0x11; size]), 1);
        let new: Vec<u8> = (0..size)
            .map(|at| u8::try_from((at * 7 + 3) % 251).unwrap())
            .collect();
        fill(&new);
        let runs = [
            (1000, 1004),
            (4096, 4096 + (33 << 20)),
            (length - 300, length),
        ];
        assert_eq!(sent(&runs, &vec![0x22; size]), 1);
        let held = super::memory::read_from_card(host, card, 0, size);
        let wrong = held.iter().enumerate().position(|(at, &read)| {
            let at_run = runs
                .iter()
                .any(|&(from, to)| (from..to).contains(&(at as u64)));
            read != if at_run { new[at] } else { 0x11 }
        });
        assert_eq!(wrong, None);
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}
