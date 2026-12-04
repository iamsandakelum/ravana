//! Spec 05 3.24 on the card: rounds asked of the round thread are run and
//! waited for, kept off or not.

use super::rounds::{heap, point_sampler, release};
use crate::descriptor::aside::{ask, hold_off};
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::write::sampler;
use crate::object::{Object, S_OK};

/// A sampler record the title copies as bytes into a placed heap shows
/// once a round asked of the round thread after the copy has been waited
/// for, unasked rounds kept off or not; cleared, it shows nothing once
/// another asked round has been waited for.
#[test]
fn asked_rounds_run_aside() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (made, scratch) = heap(1, 4, 0, (0, 0));
    assert_eq!(made, S_OK);
    let source = unsafe { Object::<DescriptorHeap>::state(scratch) }.start();
    let words = point_sampler();
    unsafe { sampler(std::ptr::null_mut(), &raw const words, source) };
    let mut memory = vec![0_u64; 16 * 2];
    let at = memory.as_mut_ptr().expose_provenance();
    let (made, placed) = heap(1, 16, 1, (at as u64, 16 * 16));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(placed) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a placed sampler heap");
    };
    let slot = at + 7 * 16;
    let calm = hold_off();
    unsafe {
        std::ptr::copy_nonoverlapping(
            std::ptr::with_exposed_provenance::<u8>(source),
            std::ptr::with_exposed_provenance_mut::<u8>(slot),
            16,
        );
    }
    assert!(!card.shows(7));
    drop(calm);
    ask(host).wait();
    assert!(card.shows(7));
    let calm = hold_off();
    unsafe { std::ptr::write_bytes(std::ptr::with_exposed_provenance_mut::<u8>(slot), 0, 16) };
    ask(host).wait();
    drop(calm);
    assert!(!card.shows(7));
    assert_eq!((release(scratch), release(placed)), (0, 0));
    drop(memory);
}
