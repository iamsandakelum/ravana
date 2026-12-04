use std::cell::Cell;
use std::time::Duration;

use zlib_rs::{DeflateConfig, compress_bound, compress_slice};

use super::execute;
use super::request::{MEMORY_SOURCE, PAGE_DESTINATION, Request, ZLIB};
use super::tables;
use crate::com::S_OK;
use crate::testing::serial;
use crate::xmem::PAGE;
use crate::xmem::tests::{allocate, free, map_at, peek, placeholder, release};

/// `pattern(i)` for `count` bytes, never 0.
fn pattern(count: usize) -> Vec<u8> {
    (0..count)
        .map(|at| u8::try_from(at % 251).unwrap() + 1)
        .collect()
}

/// The bytes the pages of `numbers` hold, read through a view of them.
fn pages_hold(numbers: &[u64]) -> Vec<u8> {
    let at = placeholder(numbers.len());
    assert!(map_at(at, numbers));
    let bytes = (0..numbers.len() * PAGE)
        .map(|place| peek(at + place))
        .collect();
    release(at, numbers.len());
    bytes
}

/// A memory-source request of `source` into the page list `list` from
/// `offset` in its first page.
fn to_pages(source: &[u8], list: &[u64], offset: usize) -> Request {
    Request {
        options: MEMORY_SOURCE | PAGE_DESTINATION,
        destination: list.as_ptr().cast_mut().cast(),
        page_offset: u64::try_from(offset).unwrap(),
        destination_size: u32::try_from(source.len()).unwrap(),
        source: source.as_ptr().cast(),
        offset: 0,
        source_size: u32::try_from(source.len()).unwrap(),
        intermediate_size: 0,
        tag: 0,
        name: std::ptr::null(),
    }
}

/// Case 8.10.5: requests start only once submitted, so a page list the
/// game fills in before its submit is the one they write: 100 requests
/// whose list named a stale page until 50 ms after they were enqueued
/// write the right page only.
#[test]
fn lists_are_read_after_submit() {
    let _serial = serial();
    let pages = allocate(2);
    let (right, stale) = (pages[0], pages[1]);
    let mut list = [stale];
    let source = pattern(64);
    let game = super::tests::Game::new();
    let array = game.statuses(1);
    let queue = game.queue(128, 0);
    for index in 0..100 {
        super::tests::enqueue(queue, &to_pages(&source, &list, 64 * index));
    }
    std::thread::sleep(Duration::from_millis(50));
    unsafe { list.as_mut_ptr().write_volatile(right) };
    super::tests::enqueue_status(queue, array, 0);
    super::tests::submit(queue);
    assert_eq!(super::tests::wait(array, 0), S_OK);
    assert!(pages_hold(&[stale]).iter().all(|&byte| byte == 0));
    let held = pages_hold(&[right]);
    for slot in 0..100 {
        assert_eq!(&held[slot * 64..slot * 64 + 64], &source[..]);
    }
    super::tests::close(queue);
    super::tests::release(queue);
    super::tests::release(array);
    free(&pages);
}

/// Case 8.10.7: a list changed while its pages are written is written
/// again: a fill that writes 0xA5 and then names pages 3 and 2 runs twice,
/// in place for two pages of a run and through a buffer for pages out of
/// order.
#[test]
fn a_list_changed_under_a_write_is_written_again() {
    let _serial = serial();
    for first in [[0, 1], [1, 0]] {
        let pages = allocate(4);
        let mut list = [pages[first[0]], pages[first[1]]];
        let len = PAGE + 100;
        let request = Request {
            options: PAGE_DESTINATION,
            destination: list.as_mut_ptr().cast(),
            page_offset: 0,
            destination_size: u32::try_from(len).unwrap(),
            source: std::ptr::without_provenance(1),
            offset: 0,
            source_size: 0,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        let calls = Cell::new(0);
        let target = list.as_mut_ptr();
        let replacement = [pages[3], pages[2]];
        let mut fill = |out: &mut [u8]| -> Result<usize, i32> {
            out.fill(0xA5);
            if calls.replace(calls.get() + 1) == 0 {
                unsafe { target.write_volatile(replacement[0]) };
                unsafe { target.wrapping_add(1).write_volatile(replacement[1]) };
            }
            Ok(out.len())
        };
        assert_eq!(execute::write_list(&request, len, &mut fill), Ok(()));
        assert_eq!(calls.get(), 2);
        let held = pages_hold(&[pages[3], pages[2]]);
        assert!(held[..PAGE].iter().all(|&byte| byte == 0xA5));
        assert!(held[PAGE..PAGE + 100].iter().all(|&byte| byte == 0xA5));
        assert!(held[PAGE + 100..].iter().all(|&byte| byte == 0));
        free(&pages);
    }
}

/// Case 8.10.8: a read into a buffer whose middle page is read-only until
/// another thread makes it writable 20 ms later succeeds by retrying.
#[test]
fn a_read_into_a_page_made_writable_later_retries() {
    let _serial = serial();
    let data = pattern(3 * 4096);
    let (_folder, path) = super::tests::file_of(&data);
    let game = super::tests::Game::new();
    let file = game.open(&path);
    let buffer = ravana_sys::vm::allocate(
        None,
        3 * 4096,
        0x3000,
        0x04,
        ravana_sys::vm::Placement::ANYWHERE,
    )
    .unwrap();
    unsafe { ravana_sys::vm::protect(buffer + 4096, 4096, 0x02) }.unwrap();
    let opener = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        unsafe { ravana_sys::vm::protect(buffer + 4096, 4096, 0x04) }.unwrap();
    });
    let request = Request {
        options: 0,
        destination: std::ptr::with_exposed_provenance_mut(buffer),
        page_offset: 0,
        destination_size: 3 * 4096,
        source: file,
        offset: 0,
        source_size: 3 * 4096,
        intermediate_size: 0,
        tag: 0,
        name: std::ptr::null(),
    };
    assert_eq!(execute::execute(&request, tables::tables), Ok(()));
    opener.join().unwrap();
    for (place, &expected) in data.iter().enumerate() {
        assert_eq!(peek(buffer + place), expected);
    }
    unsafe { ravana_sys::vm::free(buffer, 0, 0x8000) }.unwrap();
    super::tests::release(file);
}

/// Cases 8.10.16 and 8.10.17: bytes for pages land across a page boundary
/// where the pages are mapped; a zlib stream of 2 pages and 100 bytes at
/// page offset 50 lands the same in place, in one run, and through a
/// buffer, in pages of two sections.
#[test]
fn pages_are_written_across_boundaries() {
    let _serial = serial();
    let pages = allocate(2);
    let at = placeholder(2);
    assert!(map_at(at, &pages));
    let source = pattern(100);
    let request = to_pages(&source, &pages, PAGE - 40);
    assert_eq!(execute::execute(&request, tables::tables), Ok(()));
    for (place, &expected) in source.iter().enumerate() {
        assert_eq!(peek(at + PAGE - 40 + place), expected);
    }
    release(at, 2);
    free(&pages);
    let data = pattern(2 * PAGE + 100);
    let mut packed = vec![0_u8; compress_bound(data.len())];
    let (stream, code) = compress_slice(&mut packed, &data, DeflateConfig::default());
    assert_eq!(code, zlib_rs::ReturnCode::Ok);
    let stream = stream.to_vec();
    let a = allocate(3);
    let b = allocate(1);
    let c = allocate(2);
    for list in [a.clone(), vec![c[0], c[1], b[0]]] {
        let request = Request {
            options: MEMORY_SOURCE | PAGE_DESTINATION | ZLIB,
            destination_size: u32::try_from(data.len()).unwrap(),
            source_size: u32::try_from(stream.len()).unwrap(),
            ..to_pages(&stream, &list, 50)
        };
        assert_eq!(execute::execute(&request, tables::tables), Ok(()));
        let held = pages_hold(&list);
        assert!(held[..50].iter().all(|&byte| byte == 0));
        assert_eq!(&held[50..50 + data.len()], &data[..]);
    }
    free(&a);
    free(&b);
    free(&c);
}
