//! Spec 05 3.22: slots waiting for their texture's PC copy, with values
//! of their own.

use super::copy_slots::{pattern, release, title_texture};
use super::rounds::heap;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::waits::{self, MOST_WAITING};
use crate::descriptor::write::shader_resource;
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, copy_of};

/// On the card: a shader view of a texture with no copy yet, written into
/// a shader-visible heap with a card side, shows nothing and waits for its
/// texture; once the texture's copy is made, the next release makes the
/// slot again and it shows, while a slot that waited and was written over
/// with a view of another texture is left as it is. A texture with more
/// slots waiting than 64 has its copy made at once, and the release makes
/// every one of them.
#[test]
fn slots_wait_for_their_textures() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() {
        return;
    }
    waits::release();
    let (made, views) = heap(0, 128, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (first_memory, first) = title_texture(&pattern(5));
    let (other_memory, other) = title_texture(&pattern(7));
    let write = |texture, slot: u32| unsafe {
        shader_resource(
            std::ptr::null_mut(),
            texture,
            std::ptr::null(),
            title.handle(slot).unwrap(),
        );
    };
    write(first, 3);
    write(first, 4);
    write(other, 4);
    assert!(!card.shows(3) && !card.shows(4));
    assert_eq!(waits::waiting(first.expose_provenance()), 2);
    assert!(unsafe { copy_of(first.expose_provenance(), Ask::Make) }.is_some());
    waits::release();
    assert!(card.shows(3) && !card.shows(4));
    assert!(unsafe { copy_of(other.expose_provenance(), Ask::Peek) }.is_none());
    assert_eq!(waits::waiting(first.expose_provenance()), 0);
    assert_eq!(waits::waiting(other.expose_provenance()), 1);
    let (second_memory, second) = title_texture(&pattern(6));
    let crowd = u32::try_from(MOST_WAITING).unwrap() + 1;
    for slot in 10..10 + crowd {
        write(second, slot);
    }
    assert!(unsafe { copy_of(second.expose_provenance(), Ask::Peek) }.is_some());
    waits::release();
    assert!((10..10 + crowd).all(|slot| card.shows(slot)));
    let released = [views, first, other, second].map(release);
    assert_eq!(released, [0; 4]);
    drop((first_memory, other_memory, second_memory));
}
