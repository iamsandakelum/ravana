//! The card's side giving back what nothing waits on as Windows refuses
//! the game a commit.

use std::sync::PoisonError;

use crate::draw::scratch::{self, Scratch};
use crate::list::host::{self, HostList};
use crate::memory::factory;
use crate::memory::way::{self, Cache};

/// On the card: 16 MiB of spare scratch chunks, a pooled upload buffer of
/// 1 MiB and the pooled lists past the floor go at once, with the spare
/// scratch and the pool past its floor left empty, and the spares give way
/// whatever the card's use, no other cache.
#[test]
fn a_refused_commit_lets_spare_memory_go() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut pieces = Scratch::default();
    for _ in 0..4 {
        assert!(pieces.take(host, 4 << 20).is_some());
    }
    pieces.reset();
    let Some(upload) = factory::upload(host, 1 << 20) else {
        return;
    };
    factory::give_back(upload);
    for _ in 0..40 {
        HostList::make(host).unwrap().recycle();
    }
    let (floor, _) = ravana_sys::memory::tiered().list_trim;
    let (pooled, _) = host::pooled();
    way::PRESSED.set(0);
    assert!(!way::gives_way(Cache::Spares, 0, 0));
    let given = super::give();
    assert!(
        given.scratch >= 16 << 20,
        "{} bytes of scratch",
        given.scratch
    );
    assert!(
        given.uploads >= 1 << 20,
        "{} bytes of uploads",
        given.uploads
    );
    assert!(
        given.lists >= u64::try_from(pooled - floor).unwrap(),
        "{} lists of {pooled}",
        given.lists
    );
    assert_eq!(scratch::spare_figures().0, 0);
    assert!(host::pooled().0 <= floor);
    assert!(way::gives_way(Cache::Spares, 0, 0));
    for cache in [Cache::Kept, Cache::Blocks, Cache::Structures] {
        assert!(!way::gives_way(cache, u64::MAX, 1));
    }
    way::PRESSED.set(0);
}
