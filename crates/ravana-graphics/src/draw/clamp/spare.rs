//! Buffers the clamps of lists that have run gave back, for the next list
//! that clamps, unless `RAVANA_CLAMP_SHARED=0`. A list that clamps keeps a
//! budget on the card and the read-back buffer its words come back in, a
//! scratch, the places of its passes and the buffers of its quiet passes,
//! each at least 64 KiB, and kept them across recordings, so the hundreds
//! of lists pooled or waiting for their next recording held about 425 MiB
//! of the card's memory through a city drive, where a few dozen clamp in a
//! frame. Now a list gives them back here once the card has run it, its
//! budget's words read first, and a list that clamps takes the smallest
//! that fits before it makes one; what comes back past [`MOST`] is let go.
//! Only the run's host's buffers are kept here, as no other device's lists
//! can use them. A line a second tells the buffers taken from here, those
//! made, those given back and let go, and the bytes kept.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once, PoisonError};

use ravana_core::switches::{Flag, Rule};

use crate::host::Host;
use crate::memory::factory::Buffer;

/// Whether lists give their clamps' buffers back once they have run:
/// `RAVANA_CLAMP_SHARED`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests give clamps' buffers back only where a test has it"
    )
)]
static SHARED: Flag = Flag::new("RAVANA_CLAMP_SHARED", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread has lists give their clamps' buffers
    /// back.
    pub(crate) static SHARED_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The most bytes of buffers kept here: 64 MiB.
pub const MOST: u64 = 64 << 20;

/// What is kept: budgets, each with the read-back buffer its words come
/// back in, and the other buffers, scratches, places and quiet passes'
/// alike, with the bytes of all.
#[derive(Debug)]
struct Kept {
    /// Budgets and their read-back buffers.
    budgets: Vec<(Buffer, Buffer)>,
    /// The other buffers.
    buffers: Vec<Buffer>,
    /// The bytes of all.
    bytes: u64,
}

/// The buffers kept.
static KEPT: Mutex<Kept> = Mutex::new(Kept {
    budgets: Vec::new(),
    buffers: Vec::new(),
    bytes: 0,
});

/// Buffers taken from here, made for want of one, given back and kept, and
/// given back and let go, since the start.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Where [`COUNTS`] counts buffers taken from here.
const TAKEN: usize = 0;

/// Where it counts buffers made for want of one kept.
const MADE: usize = 1;

/// Where it counts buffers given back and kept.
const KEPT_BACK: usize = 2;

/// Where it counts buffers given back and let go.
const LET_GO: usize = 3;

/// Gives the line a second to the meter, once.
static TELLING: Once = Once::new();

/// Whether lists give their clamps' buffers back: as the switch says, on
/// unless 0; in tests only where a test on this thread has it.
pub fn on() -> bool {
    #[cfg(test)]
    {
        SHARED_TESTED.get()
    }
    #[cfg(not(test))]
    {
        SHARED.on()
    }
}

/// Whether the buffers a list's clamps make on `host` go back here once
/// the list has run: lists give them back, and `host` is the run's host.
pub fn takes(host: &Host) -> bool {
    on() && crate::host::made().is_some_and(|made| std::ptr::eq(made, host))
}

/// The bytes of a buffer, as kept here: what it was made of, at least one
/// byte.
fn bytes_of(buffer: &Buffer) -> u64 {
    buffer.size.max(1)
}

/// The place in `sizes` of the smallest of `asked` bytes or more; none
/// when none is that large.
pub fn fitting(sizes: impl IntoIterator<Item = u64>, asked: u64) -> Option<usize> {
    sizes
        .into_iter()
        .enumerate()
        .filter(|&(_, size)| size >= asked)
        .min_by_key(|&(at, size)| (size, at))
        .map(|(at, _)| at)
}

/// Whether `adding` more bytes keeps what is kept, `bytes` now, within
/// [`MOST`].
pub const fn room_for(bytes: u64, adding: u64) -> bool {
    bytes.saturating_add(adding) <= MOST
}

/// A budget and the read-back buffer its words come back in, taken from
/// what lists gave back; none when none is kept, counted as made.
pub fn take_budget() -> Option<(Buffer, Buffer)> {
    let taken = {
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        let taken = kept.budgets.pop();
        if let Some((card, back)) = &taken {
            kept.bytes = kept.bytes.saturating_sub(bytes_of(card) + bytes_of(back));
        }
        taken
    };
    let at = if taken.is_some() { TAKEN } else { MADE };
    COUNTS[at].fetch_add(1, Ordering::Relaxed);
    taken
}

/// The smallest buffer of `asked` bytes or more taken from what lists gave
/// back; none when none is that large, counted as made.
pub fn take(asked: u64) -> Option<Buffer> {
    let taken = {
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        let at = fitting(kept.buffers.iter().map(bytes_of), asked);
        let taken = at.map(|at| kept.buffers.swap_remove(at));
        if let Some(buffer) = &taken {
            kept.bytes = kept.bytes.saturating_sub(bytes_of(buffer));
        }
        taken
    };
    let at = if taken.is_some() { TAKEN } else { MADE };
    COUNTS[at].fetch_add(1, Ordering::Relaxed);
    taken
}

/// Takes back the budget `budget` and the buffers `buffers` of a list's
/// clamps, the card done with them, in the common state: kept while what
/// is kept stays within [`MOST`], the rest let go on the releasing thread.
pub fn give(budget: Option<(Buffer, Buffer)>, buffers: Vec<Buffer>) {
    TELLING.call_once(|| crate::output::meter::add_speaker(speak));
    let mut gone: Vec<Buffer> = Vec::new();
    let mut kept_count = 0_u64;
    {
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((card, back)) = budget {
            let adding = bytes_of(&card) + bytes_of(&back);
            if room_for(kept.bytes, adding) {
                kept.bytes += adding;
                kept.budgets.push((card, back));
                kept_count += 2;
            } else {
                gone.extend([card, back]);
            }
        }
        for buffer in buffers {
            let adding = bytes_of(&buffer);
            if room_for(kept.bytes, adding) {
                kept.bytes += adding;
                kept.buffers.push(buffer);
                kept_count += 1;
            } else {
                gone.push(buffer);
            }
        }
    }
    COUNTS[KEPT_BACK].fetch_add(kept_count, Ordering::Relaxed);
    COUNTS[LET_GO].fetch_add(
        u64::try_from(gone.len()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    if !gone.is_empty() {
        crate::resource::release::elsewhere(gone);
    }
}

/// The bytes kept now.
pub fn kept_bytes() -> u64 {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner).bytes
}

/// Buffers taken from here, made for want of one, given back and kept, and
/// given back and let go, since the start.
pub fn counts() -> [u64; 4] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// Says for the second just measured the buffers lists' clamps took from
/// here and made for want of one, those given back and kept and let go,
/// and the bytes kept, handed to Ravana's panels too while one shows;
/// nothing in a second with none.
fn speak(_frames: u64, _long: bool) {
    static TOLD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    let now = counts();
    let [taken, made, kept, let_go]: [u64; 4] =
        std::array::from_fn(|at| now[at].saturating_sub(TOLD[at].swap(now[at], Ordering::Relaxed)));
    if taken + made + kept + let_go == 0 {
        return;
    }
    let bytes = kept_bytes();
    crate::output::overlay::clamps_kept(bytes);
    tracing::info!(target: "d3d12", taken, made, kept, let_go, kept_mib = bytes >> 20, "clamps' buffers taken from those lists gave back, made, and given back, in the last second");
}

#[cfg(test)]
mod tests;
