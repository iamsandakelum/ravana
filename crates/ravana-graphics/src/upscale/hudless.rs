//! The frame without the game's interface, for frame generation, where the
//! game lays its interface over its frame in the texture it presents
//! rather than giving it as a plane of the present: that composite is one
//! triangle of one instance drawn by a known pair of programs into that
//! texture alone. Just before such a draw into a texture presented lately,
//! while generation runs, the texture as it stands is copied into one of
//! Ravana's frames (`super::kept`), one copy a list, the list carrying the
//! copy's number; once the list is submitted, the next present of that
//! texture tags the copy as the colour without the interface. Copies,
//! presents that tagged one and presents with none are told once a second.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use crate::list::host::HostList;

/// The programs of the game's interface composite, by their vertex and
/// pixel programs' short hashes.
pub const COMPOSITE_PROGRAMS: [&str; 2] = ["0602c2384acbb3b2", "a78d088fa55aa495"];

/// The textures presented lately, by their copies' resources' addresses,
/// as the game presents two in turn.
static PRESENTED: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

/// Where the next texture presented goes among [`PRESENTED`].
static PRESENTED_NEXT: AtomicUsize = AtomicUsize::new(0);

/// Copies made so far, which number them.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A copy of a presented texture taken before the composite.
#[derive(Debug, Clone)]
struct Copied {
    /// Its number.
    number: u64,
    /// The texture copied, by its resource's address.
    from: usize,
    /// The copy.
    frame: ID3D12Resource,
}

/// Copies recorded in lists not submitted yet.
static PENDING: Mutex<Vec<Copied>> = Mutex::new(Vec::new());

/// Copies submitted and not presented yet, in submission order.
static SUBMITTED: Mutex<Vec<Copied>> = Mutex::new(Vec::new());

/// Copies kept for lists not submitted yet, and submitted for presents not
/// made yet, the oldest let go past them.
const KEPT: usize = 8;

/// Copies, presents that tagged one and presents of a lone picture with
/// none, since the last line.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Where [`COUNTS`] counts copies.
const COPIES: usize = 0;

/// Where it counts presents that tagged one.
const TAGGED: usize = 1;

/// Where it counts presents with none.
const MISSING: usize = 2;

/// Whether a pipeline whose stages have the short hashes `shorts` is the
/// game's interface composite.
pub fn composite(shorts: &[&str]) -> bool {
    COMPOSITE_PROGRAMS.iter().all(|hash| shorts.contains(hash))
}

/// Notes the texture whose copy's resource lies at `address` presented,
/// while frame generation runs.
pub(crate) fn presented(address: usize) {
    if PRESENTED
        .iter()
        .any(|seen| seen.load(Ordering::Relaxed) == address)
    {
        return;
    }
    let at = PRESENTED_NEXT.fetch_add(1, Ordering::Relaxed) % PRESENTED.len();
    PRESENTED[at].store(address, Ordering::Relaxed);
}

/// Whether the texture whose copy's resource lies at `address` was
/// presented lately.
fn presented_lately(address: usize) -> bool {
    address != 0
        && PRESENTED
            .iter()
            .any(|seen| seen.load(Ordering::Relaxed) == address)
}

/// Before a draw of `vertices` vertices and `instances` instances into
/// `list`'s targets by a pipeline that is the game's interface composite
/// when `composite`: with frame generation running, the draw's one target,
/// a texture presented lately, copied as it stands into one of Ravana's
/// frames, recorded before the draw, once a list, the list marked with the
/// copy's number.
pub(crate) fn before_draw(list: &mut HostList, composite: bool, (vertices, instances): (u32, u32)) {
    if !composite
        || vertices != 3
        || instances != 1
        || list.hudless().is_some()
        || !super::generation::running()
    {
        return;
    }
    let Some(target) = list.targets.sole_colour() else {
        return;
    };
    let from = target.texture().as_raw().addr();
    if !presented_lately(from) {
        return;
    }
    let drawn = list.state_of(&target).unwrap_or(RENDER_TARGET);
    let Some(frame) = super::kept::copy_frame(list, &target, drawn) else {
        return;
    };
    let number = NEXT.fetch_add(1, Ordering::Relaxed) + 1;
    let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    if pending.len() >= KEPT {
        pending.remove(0);
    }
    pending.push(Copied {
        number,
        from,
        frame,
    });
    drop(pending);
    list.mark_hudless(number);
    COUNTS[COPIES].fetch_add(1, Ordering::Relaxed);
}

/// The render target state.
const RENDER_TARGET: u32 = 0x4;

/// A list that recorded copy `number` was submitted, in submission order,
/// before the present after it.
pub(crate) fn submitted(number: u64) {
    let copied = {
        let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
        let at = pending.iter().position(|copied| copied.number == number);
        at.map(|at| pending.remove(at))
    };
    let Some(copied) = copied else {
        return;
    };
    let mut submitted = SUBMITTED.lock().unwrap_or_else(PoisonError::into_inner);
    if submitted.len() >= KEPT {
        submitted.remove(0);
    }
    submitted.push(copied);
}

/// At a present of the lone picture whose copy's resource lies at
/// `address`: the first copy of it submitted since its last present, the
/// frame without the interface, which rests in [`super::kept::FRAME_REST`];
/// those after it of the same texture let go, and the present counted as
/// tagged or not.
pub(crate) fn for_present(address: usize) -> Option<ID3D12Resource> {
    presented(address);
    let mut submitted = SUBMITTED.lock().unwrap_or_else(PoisonError::into_inner);
    let first = submitted
        .iter()
        .position(|copied| copied.from == address)
        .map(|at| submitted.remove(at));
    submitted.retain(|copied| copied.from != address);
    let counted = if first.is_some() { TAGGED } else { MISSING };
    COUNTS[counted].fetch_add(1, Ordering::Relaxed);
    first.map(|copied| copied.frame)
}

/// Copies made, presents that tagged one and presents of a lone picture
/// with none since the last time asked.
pub(crate) fn counts_since() -> [u64; 3] {
    COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// Lets go of every copy kept: frame generation stopped running.
pub(crate) fn let_go() {
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    SUBMITTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// The copies kept, for the tests: pending, then submitted.
#[cfg(test)]
pub(crate) fn kept_counts() -> (usize, usize) {
    (
        PENDING.lock().unwrap_or_else(PoisonError::into_inner).len(),
        SUBMITTED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len(),
    )
}

/// Notes a copy of the texture at `from` into `frame` as recorded in a
/// list not submitted yet, for the tests; its number.
#[cfg(test)]
pub(crate) fn pend(from: usize, frame: ID3D12Resource) -> u64 {
    let number = NEXT.fetch_add(1, Ordering::Relaxed) + 1;
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Copied {
            number,
            from,
            frame,
        });
    number
}

#[cfg(test)]
mod tests {
    use std::sync::PoisonError;

    use windows::core::Interface;

    use super::{
        COMPOSITE_PROGRAMS, composite, counts_since, for_present, kept_counts, let_go, pend,
        submitted,
    };
    use crate::host::Host;

    /// The game's interface composite is named by both its programs, in
    /// either order and beside others; either alone names nothing.
    #[test]
    fn the_composite_is_named_by_its_programs() {
        let [vertex, pixel] = COMPOSITE_PROGRAMS;
        assert!(composite(&[vertex, pixel]));
        assert!(composite(&[pixel, "1234567890abcdef", vertex]));
        assert!(!composite(&[vertex]));
        assert!(!composite(&[pixel, "1234567890abcdef"]));
        assert!(!composite(&[]));
    }

    /// On WARP and the card, a copy waits for its list's submission, and
    /// the next present of the texture it was taken from tags the first
    /// copy submitted since, the later ones of that texture let go; a
    /// present of another texture finds none, and each is counted.
    #[test]
    fn copies_wait_for_their_list_and_their_texture() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for adapter in crate::upscale::kept::tests::adapters() {
            let host = Host::on(Some(&adapter)).unwrap();
            let frame = || crate::upscale::kept::frame_for_tests(host.device(), (4, 4));
            let_go();
            let _ = counts_since();
            let (shown, other) = (0x1000_usize, 0x2000_usize);
            let first = frame();
            let one = pend(shown, first.clone());
            let two = pend(shown, frame());
            assert_eq!(
                for_present(shown).map(|found| found.as_raw()),
                None,
                "not submitted yet"
            );
            assert_eq!(kept_counts(), (2, 0));
            submitted(one);
            submitted(two);
            assert_eq!(for_present(other).map(|found| found.as_raw()), None);
            assert_eq!(
                for_present(shown).map(|found| found.as_raw()),
                Some(first.as_raw())
            );
            assert_eq!(
                kept_counts(),
                (0, 0),
                "the later copy of the texture let go"
            );
            assert_eq!(counts_since(), [0, 1, 2]);
            let_go();
        }
    }
}
