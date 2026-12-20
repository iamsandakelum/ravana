//! Placed views served at the title's events, on the card, with values of
//! their own: the next pass ahead of draws makes the copy, and the slot the
//! title wrote keeps what it showed, its old picture or nothing, until that
//! copy is filled, showing it from the submission after; a slot a draw's
//! list readies shows its copy at once.

use std::sync::{Arc, PoisonError};

use super::levels::{placed_gone, release, view_heap};
use crate::descriptor::heap::{DescriptorHeap, heap_of};
use crate::descriptor::pc::{readied_by_list, rebuild_slot};
use crate::descriptor::record::{self, VIEW_TAG};
use crate::descriptor::write::placed_resource;
use crate::draw::heap_pass::forget_heap;
use crate::host::Host;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::object::Object;
use crate::resource::copies::{Ask, PcTexture, copy_of};
use crate::resource::events::drain;
use crate::resource::formats::layout;
use crate::resource::placed::{description_of, placed_texture};

/// The words of a texture of `width` by `height` of nine levels in eight-bit
/// RGBA, laid out in the console's 4 KiB standard swizzle.
pub(super) fn texture_words(width: u32, height: u32) -> [u32; 14] {
    let mut words = [0_u32; 14];
    words[0] = 3;
    words[4] = width;
    words[6] = height;
    words[7] = 1 | 9 << 16;
    words[8] = 28;
    words[9] = 1;
    words[11] = 0x105;
    words
}

/// Title memory of its own for a texture of `words`, all zero: the memory,
/// which outlives the texture, and the texture's address in it, on 64 KiB;
/// any object an earlier test left at that address let go. A held slot is
/// made again only by the swap before a submission's lists, so the tests
/// look at it before any list runs, whenever the upload lands.
pub(super) fn in_memory(words: &[u32; 14]) -> (Vec<u8>, u64) {
    let size = usize::try_from(layout(&description_of(words)).unwrap().size).unwrap();
    let memory = vec![0_u8; size + (64 << 10)];
    let at = u64::try_from(
        memory
            .as_ptr()
            .expose_provenance()
            .next_multiple_of(64 << 10),
    )
    .unwrap();
    placed_gone(at, words);
    (memory, at)
}

/// A 2D shader view of the texture at `at`, from level `first`.
pub(super) fn view_of(at: u64, first: u32) -> [u32; 16] {
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, first, u32::MAX]);
    view[10] = u32::try_from(at & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(at >> 32).unwrap();
    view
}

/// Writes the placed view `view` of the texture `words` into the slot at
/// `handle`, as the title does: the key of the record written.
fn write(words: &[u32; 14], view: &[u32; 16], handle: usize) -> u64 {
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            std::ptr::from_ref(words),
            std::ptr::from_ref(view),
            handle,
        );
    }
    unsafe { record::read(handle, VIEW_TAG) }.map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i))
}

/// Closes `list` of `host` and runs it.
fn run(host: &Host, mut list: HostList) {
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
}

/// Serves the texture events waiting on a list of `host` and runs it.
pub(super) fn serve(host: &Host) {
    let mut list = HostList::fresh(host).unwrap();
    assert!(drain(host, &mut list, None, false) >= 1);
    run(host, list);
}

/// The copy of the placed texture `words` at `at`.
pub(super) fn copy_at(at: u64, words: &[u32; 14]) -> Arc<PcTexture> {
    let object = placed_texture(at, words).unwrap();
    unsafe { copy_of(object, Ask::Peek) }.unwrap().0
}

/// Takes `copy` as filled by a submission the card has run, as a lead-in or
/// an upload ahead that landed leaves it, then makes the held slots again,
/// as a submission does before its lists.
pub(super) fn landed(host: &Host, copy: &PcTexture) {
    host.run_now(&[]).unwrap();
    copy.note_uploaded(host.finished());
    crate::descriptor::standin::swap(host);
}

/// On the card: a view the title places of a texture in its memory, from
/// the third level, is an event: the next pass ahead of draws serves it,
/// making the copy from the third level, 64 by 64 with seven levels, and
/// asking its upload, ahead of the lists or in the list's own submission.
/// The slot, which showed nothing, shows nothing through the write and the
/// event while the copy is not filled, and shows the view from the
/// submission after the copy is filled.
#[test]
fn placed_views_are_served_at_their_events() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    crate::resource::events::TESTED.set(true);
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let words = texture_words(256, 256);
    let (memory, at) = in_memory(&words);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let handle = state.handle(1).unwrap();
    let key = write(&words, &view_of(at, 2), handle);
    let mut list = HostList::fresh(host).unwrap();
    assert!(drain(host, &mut list, None, false) >= 1);
    let copy = copy_at(at, &words);
    let shape = unsafe { copy.texture().GetDesc() };
    assert_eq!(copy.base(), 2);
    assert_eq!((shape.Width, shape.Height, shape.MipLevels), (64, 64, 7));
    assert!(!card.shows(1));
    let asked = list
        .uploads()
        .iter()
        .any(|upload| Arc::ptr_eq(&upload.copy, &copy));
    assert!(crate::resource::ahead::on_way(&copy) || asked);
    run(host, list);
    landed(host, &copy);
    assert_eq!(card.built_key(1), key);
    drop((copy, card));
    forget_heap(heap);
    release(views);
    placed_gone(at, &words);
    drop(memory);
}

/// On the card: a slot showing one placed texture that the title rewrites
/// with a view of another, of another shape, keeps showing the first, its
/// record already the second's, as the event is served and its copy made
/// and until that copy is filled, then shows the second from the submission
/// after; such a slot showed nothing in the meantime before.
#[test]
fn another_texture_shows_once_its_copy_is_filled() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    crate::resource::events::TESTED.set(true);
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let first = texture_words(256, 256);
    let second = texture_words(256, 128);
    let (first_memory, first_at) = in_memory(&first);
    let (second_memory, second_at) = in_memory(&second);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let handle = state.handle(1).unwrap();
    let shown = write(&first, &view_of(first_at, 0), handle);
    serve(host);
    landed(host, &copy_at(first_at, &first));
    assert_eq!(card.built_key(1), shown);
    let asked = write(&second, &view_of(second_at, 0), handle);
    assert_ne!(asked, shown);
    assert_eq!(card.built_key(1), shown);
    let mut list = HostList::fresh(host).unwrap();
    assert!(drain(host, &mut list, None, false) >= 1);
    let copy = copy_at(second_at, &second);
    assert_eq!(card.built_key(1), shown);
    run(host, list);
    landed(host, &copy);
    assert_eq!(card.built_key(1), asked);
    drop((copy, card));
    forget_heap(heap);
    release(views);
    placed_gone(first_at, &first);
    placed_gone(second_at, &second);
    drop((first_memory, second_memory));
}

/// On the card: a slot the title wrote with a view of a texture whose copy
/// is not filled shows that copy at once when a draw's list readies it, as
/// that list asks the copy's upload in its own submission.
#[test]
fn a_slot_a_list_readies_shows_its_copy_at_once() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    crate::resource::events::TESTED.set(true);
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let words = texture_words(256, 256);
    let (memory, at) = in_memory(&words);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let handle = state.handle(2).unwrap();
    let key = write(&words, &view_of(at, 0), handle);
    assert_eq!(card.built_key(2), 0);
    readied_by_list(|| rebuild_slot(host, &card, heap, 2, true));
    assert_eq!(card.built_key(2), key);
    drop(card);
    forget_heap(heap);
    release(views);
    placed_gone(at, &words);
    drop(memory);
}
