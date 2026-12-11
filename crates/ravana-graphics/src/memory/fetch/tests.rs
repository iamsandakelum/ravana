//! The landing's copy queue: a fetch runs there and comes back once the
//! card has run it, the card found well, its waiter's own work done once
//! meanwhile.

use crate::memory::factory::{Kind, make};

/// On the card: bytes a fetch copies on the landing's copy queue are there
/// once it comes back, as it waited for the queue and asked after the
/// card; what its waiter does meanwhile runs once, before the wait; with
/// no copy queue of its own nothing runs. Nothing the test lets go is
/// still read by the card.
#[test]
fn fetches_come_back_once_their_copies_ran() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let upload = make(host, Kind::Upload, 256).unwrap();
    let into = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { into.write_bytes(0x5C, 256) };
    let back = make(host, Kind::ReadBack, 256).unwrap();
    let mut meanwhile = 0;
    let ran = super::run(
        host,
        |list| unsafe {
            list.CopyBufferRegion(&back.resource, 0, &upload.resource, 0, 256);
        },
        &mut |_copying| meanwhile += 1,
    );
    if !super::own_queue(host) {
        assert!(!ran);
        assert_eq!(meanwhile, 0);
        return;
    }
    assert!(ran);
    assert_eq!(meanwhile, 1);
    let read = unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), 256)
    };
    assert!(read.iter().all(|&byte| byte == 0x5C), "{read:?}");
}
