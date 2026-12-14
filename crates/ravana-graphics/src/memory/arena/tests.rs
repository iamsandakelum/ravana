//! Upload arenas: pieces on 16 bytes one after another, an arena begun
//! again once what was cut from it was taken by submissions finished, and
//! a buffer of its own for a long piece.

use super::{Arenas, MOST_IN_ARENA, Want};

/// On the card: the first cut wants an arena, and from the one made the
/// pieces follow one another on 16 bytes; a piece longer than 4 MiB wants
/// a buffer of its own of its length, one of its own too short for it is
/// given back, and one long enough is the piece.
#[test]
fn pieces_follow_on_sixteen_bytes() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut arenas = Arenas::new();
    let want = arenas.cut(10, 0).unwrap_err();
    assert_eq!(
        want,
        Want {
            length: 10,
            own: false
        }
    );
    let first = arenas.cut_with(10, want.make(host).unwrap()).unwrap();
    assert_eq!((first.offset, first.arena), (0, Some(0)));
    let second = arenas.cut(100, 0).unwrap();
    assert_eq!((second.offset, second.arena), (16, Some(0)));
    let third = arenas.cut(1, 0).unwrap();
    assert_eq!(third.offset, 128);
    let long = MOST_IN_ARENA + 1;
    let own = arenas.cut(long, 0).unwrap_err();
    assert_eq!(
        own,
        Want {
            length: long,
            own: true
        }
    );
    let short = Want {
        length: 64,
        own: true,
    }
    .make(host)
    .unwrap();
    let back = arenas.cut_with(long, short).unwrap_err();
    let piece = arenas.cut_with(64, back).unwrap();
    assert_eq!((piece.offset, piece.arena), (0, None));
    assert_eq!(arenas.count(), 1);
}

/// On the card: once an arena is full the next cut wants another; the
/// first, all its pieces taken by submission 7, is begun again for a cut
/// once 7 has finished and not before, while an arena holding a piece no
/// submission took is never cut from again.
#[test]
fn arenas_are_cut_again_once_their_submissions_finished() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut arenas = Arenas::new();
    let mut made = Some(
        Want {
            length: MOST_IN_ARENA,
            own: false,
        }
        .make(host)
        .unwrap(),
    );
    for _ in 0..4 {
        let piece = arenas.cut_from(MOST_IN_ARENA, &mut made, 0).unwrap();
        assert_eq!(piece.arena, Some(0));
    }
    let want = arenas.cut(MOST_IN_ARENA, 100).unwrap_err();
    let second = arenas
        .cut_with(MOST_IN_ARENA, want.make(host).unwrap())
        .unwrap();
    assert_eq!((second.offset, second.arena), (0, Some(1)));
    for _ in 0..4 {
        arenas.taken(Some(0), 7);
    }
    for _ in 0..3 {
        assert_eq!(arenas.cut(MOST_IN_ARENA, 6).unwrap().arena, Some(1));
    }
    assert!(arenas.cut(MOST_IN_ARENA, 6).is_err());
    let again = arenas.cut(MOST_IN_ARENA, 7).unwrap();
    assert_eq!((again.offset, again.arena), (0, Some(0)));
    for _ in 0..3 {
        assert_eq!(arenas.cut(MOST_IN_ARENA, 7).unwrap().arena, Some(0));
    }
    assert!(arenas.cut(MOST_IN_ARENA, u64::MAX).is_err());
}

/// On the card: of three arenas, the last ones nothing waits in, their
/// submissions finished and idle long enough, go while more than two stand,
/// never the current one nor one a submission still holds; their places
/// were the last, so no other arena's place moves.
#[test]
fn an_idle_arena_goes() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut arenas = Arenas::new();
    for place in 0..3_usize {
        let want = arenas.cut(MOST_IN_ARENA, 0).unwrap_err();
        let made = want.make(host).unwrap();
        let piece = arenas.cut_with(MOST_IN_ARENA, made).unwrap();
        assert_eq!(piece.arena, Some(place));
        for _ in 0..3 {
            assert_eq!(arenas.cut(MOST_IN_ARENA, 0).unwrap().arena, Some(place));
        }
    }
    assert_eq!(arenas.trim(10, u64::MAX, (10_000, 2)).len(), 0);
    for place in 0..3 {
        for _ in 0..4 {
            arenas.taken(Some(place), 5);
        }
    }
    assert_eq!(arenas.trim(4, u64::MAX, (10_000, 2)).len(), 0);
    assert_eq!(arenas.trim(5, 0, (10_000, 2)).len(), 0);
    assert_eq!(arenas.trim(5, u64::MAX, (10_000, 2)).len(), 0);
    let first = arenas.cut(16, 5).unwrap();
    assert_eq!(first.arena, Some(0));
    assert_eq!(arenas.trim(5, u64::MAX, (10_000, 2)).len(), 1);
    assert_eq!(arenas.count(), 2);
    assert_eq!(arenas.trim(5, u64::MAX, (10_000, 0)).len(), 1);
    assert_eq!(arenas.count(), 1);
}
