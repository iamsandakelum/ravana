//! Placed views served at the title's events, on the card, with values of
//! their own.

use std::sync::PoisonError;

use super::levels::{release, view_heap};
use crate::descriptor::heap::{DescriptorHeap, heap_of};
use crate::descriptor::write::placed_resource;
use crate::draw::heap_pass::forget_heap;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::object::Object;
use crate::resource::copies::{Ask, copy_of};
use crate::resource::events::drain;
use crate::resource::formats::layout;
use crate::resource::placed::{description_of, placed_texture};

/// The words of a 256 by 256 texture of nine levels in eight-bit RGBA,
/// laid out in the console's 4 KiB standard swizzle.
fn texture_words() -> [u32; 14] {
    let mut words = [0_u32; 14];
    words[0] = 3;
    words[4] = 256;
    words[6] = 256;
    words[7] = 1 | 9 << 16;
    words[8] = 28;
    words[9] = 1;
    words[11] = 0x105;
    words
}

/// On the card: a view the title places of a texture in its memory, from
/// the third level, is an event: the next pass ahead of draws serves it,
/// making the copy from
/// the third level, 64 by 64 with seven levels, the slot showing it and
/// its upload asked, ahead of the lists or in the list's own submission.
#[test]
fn placed_views_are_served_at_their_events() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    crate::resource::events::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let words = texture_words();
    let size = usize::try_from(layout(&description_of(&words)).unwrap().size).unwrap();
    let memory = vec![0_u8; size + (64 << 10)];
    let at = u64::try_from(
        memory
            .as_ptr()
            .expose_provenance()
            .next_multiple_of(64 << 10),
    )
    .unwrap();
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, 2, u32::MAX]);
    view[10] = u32::try_from(at & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(at >> 32).unwrap();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let handle = state.handle(1).unwrap();
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const words,
            &raw const view,
            handle,
        );
    }
    let mut list = HostList::fresh(host).unwrap();
    assert!(drain(host, &mut list, None, false) >= 1);
    let object = placed_texture(at, &words).unwrap();
    let (copy, _) = unsafe { copy_of(object, Ask::Peek) }.unwrap();
    let shape = unsafe { copy.texture().GetDesc() };
    assert_eq!(copy.base(), 2);
    assert_eq!((shape.Width, shape.Height, shape.MipLevels), (64, 64, 7));
    assert!(card.shows(1));
    let asked = list
        .uploads()
        .iter()
        .any(|upload| std::sync::Arc::ptr_eq(&upload.copy, &copy));
    assert!(crate::resource::ahead::on_way(&copy) || asked);
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    drop((copy, card));
    forget_heap(heap);
    release(views);
    drop(memory);
}
