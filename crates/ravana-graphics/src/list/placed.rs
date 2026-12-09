//! The title's buffer copies done by the card where its lists have them,
//! spec 04 3.4 (`RAVANA_COPIES_IN_PLACE`, on unless 0; 0 has the processor
//! do every one at submission, as before). Done by the processor, a copy
//! lands before any work of its submission runs and before the copies of
//! title memory are brought up, which is not the list's order: work
//! recorded ahead of the copy already sees its bytes, the last of several
//! copies to the same bytes is all the work behind any of them sees, and a
//! source a dispatch of the same submission writes is copied as it stood
//! before that dispatch. So the list copies between card buffers itself,
//! fenced on both sides by a wait for all earlier work: from the source's
//! copy of title memory when shaders write that, else from list scratch
//! the processor fills with the source's bytes at submission; and the
//! destination's range is declared written, so the write-back brings back
//! what the card made of it. The processor still copies in title memory at
//! submission, where fills, textures and refreshes of the same bytes read
//! it, and gives the same bytes to what the destination's copy is compared
//! with after the lists, so only the card's later work on them counts as
//! the card's. A copy into memory no copy holds yet, which nothing on the
//! card has touched, or of over 8 MiB from memory no shader writes, which
//! streams, stays with the processor.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};

use super::host::HostList;
use crate::memory;
use crate::memory::copy::Copy;
use crate::memory::factory::{self, Kind};
use crate::resource::copies::transition;

/// Whether title buffer copies are done on the card at their place in
/// the lists: `RAVANA_COPIES_IN_PLACE`, on unless 0.
static IN_PLACE: Flag = Flag::new("RAVANA_COPIES_IN_PLACE", Rule::OnUnlessZero);

/// Whether the processor's part of a copy at its place whose source or
/// destination a flight may write leaves title memory to the landing of the
/// copy the card makes, rather than waiting for the flights:
/// `RAVANA_PLACED_NO_WAIT`, on unless 0.
static NO_WAIT: Flag = Flag::new("RAVANA_PLACED_NO_WAIT", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on leaving title memory to
    /// the landing: none as `RAVANA_PLACED_NO_WAIT` says.
    static NO_WAIT_FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the processor's part of a copy at its place whose source or
/// destination a flight may write leaves title memory to the landing,
/// `RAVANA_PLACED_NO_WAIT=1`.
pub fn no_wait() -> bool {
    #[cfg(test)]
    if let Some(forced) = NO_WAIT_FORCED.get() {
        return forced;
    }
    NO_WAIT.on()
}

/// Has the calling test's copies at their place leave title memory to the
/// landing or not, whatever `RAVANA_PLACED_NO_WAIT` says; none goes back to
/// it.
#[cfg(test)]
pub fn force_no_wait(forced: Option<bool>) {
    NO_WAIT_FORCED.set(forced);
}

/// Counts a copy at its place whose processor's part left title memory to
/// the landing of the copy the card makes.
pub fn left_to_landing() {
    count(Count::LeftToLanding, 1);
}

/// The most bytes copied on the card out of memory shaders never wrote.
const MOST_UNWRITTEN: u64 = 8 << 20;

/// The step the buffers between two parts of one copy grow by.
const BETWEEN_STEP: u64 = 64 << 10;

/// The copy-dest state.
const COPY_DEST: u32 = 0x400;

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// The common state, which a buffer is promoted out of on its next use.
const COMMON: u32 = 0;

/// What the title's buffer copies were since the last line.
#[derive(Debug, Clone, Copy)]
enum Count {
    /// Done on the card at their place.
    Placed,
    /// Their bytes.
    Bytes,
    /// Done on the card out of a copy shaders write.
    Written,
    /// Left to the processor at submission.
    Left,
    /// Left to the processor as no copy holds the destination yet.
    Uncopied,
    /// Of those, the ones out of memory shaders write.
    UncopiedWritten,
    /// Done on the card whose processor's part left title memory to their
    /// landing, as flights may write their source or destination.
    LeftToLanding,
}

/// The counts of [`Count`], since the last line.
static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// Whether the line is said each meter second.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Adds `value` to the count of `count`, the line said from the first.
fn count(count: Count, value: u64) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[count as usize].fetch_add(value, Ordering::Relaxed);
}

/// Tells, a frame over the second's `frames`, the title's buffer copies:
/// those done on the card at their place in the lists, their kilobytes,
/// those out of a copy shaders write, those whose title memory was left
/// to their landing, and those left to the processor at submission, with
/// those of them into memory no copy holds yet and, of these, the ones out
/// of memory shaders write; nothing in a second without any.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's copies and bytes are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let [
        placed,
        bytes,
        written,
        left,
        uncopied,
        uncopied_written,
        landing,
    ] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if placed + left == 0 {
        return;
    }
    let frames = frames.max(1) as f64;
    let per = |count: u64| count as f64 / frames;
    tracing::info!(
        target: "d3d12",
        on_the_card = format_args!("{:.1}", per(placed)),
        kib = format_args!("{:.1}", per(bytes) / 1_024.0),
        out_of_shader_writes = format_args!("{:.1}", per(written)),
        left_to_landing = format_args!("{:.1}", per(landing)),
        on_the_processor = format_args!("{:.1}", per(left)),
        into_uncopied = format_args!("{:.1}", per(uncopied)),
        uncopied_out_of_shader_writes = format_args!("{:.1}", per(uncopied_written)),
        "the title's buffer copies, a frame"
    );
}

/// A title copy done on the card at its place in a list, for the
/// processor's part at submission, spec 04 2.4: where to and from, its
/// bytes, the destination's copy of title memory, and the scratch the card
/// copies from, which takes the source's bytes then, when the source is
/// memory shaders never wrote.
#[derive(Debug, Clone)]
pub struct Placed {
    /// Where to.
    pub to: u64,
    /// Where from.
    pub from: u64,
    /// How many bytes.
    pub length: u64,
    /// The destination's copy of title memory.
    pub copy: Arc<Copy>,
    /// Where the processor writes the scratch the card copies from.
    scratch: Option<usize>,
}

impl Placed {
    /// Does the processor's part at submission, in the order of the steps,
    /// spec 04 3.4 at submission, step 3: the scratch, if any, takes the
    /// source's bytes, and where `free`, when no submission in the air may
    /// write the source or the destination, title memory at the
    /// destination takes them too, told to the write log. The bytes, when
    /// title memory then holds exactly them, for what the destination's
    /// copy is compared with after the lists; none where the source could
    /// not be read whole, which title memory is not given.
    pub fn at_submission(&self, free: bool) -> Option<Vec<u8>> {
        if !free && self.scratch.is_none() {
            return None;
        }
        let (Ok(bytes), Ok(from), Ok(to)) = (
            usize::try_from(self.length),
            usize::try_from(self.from),
            usize::try_from(self.to),
        ) else {
            return None;
        };
        let mut read = vec![0_u8; bytes];
        let whole = memory::copy::read_whole(from, &mut read);
        if let Some(scratch) = self.scratch {
            let place = std::ptr::with_exposed_provenance_mut::<u8>(scratch);
            unsafe { std::ptr::copy_nonoverlapping(read.as_ptr(), place, bytes) };
        }
        if !free || !whole {
            return None;
        }
        let written = ravana_sys::safe::write(to, &read);
        ravana_watch::ask::our_writes(to, bytes);
        memory::feed::layer_wrote(to, bytes);
        memory::finals::written(to, bytes, false);
        memory::uploaded::our_write(to, bytes);
        let mut there = vec![0_u8; bytes];
        (written && ravana_sys::safe::read(to, &mut there) && there == read).then_some(read)
    }
}

/// Copies `length` bytes of title memory from `from` to `to` at this
/// place of `list`: on the card where spec 04 3.4 can record it there,
/// else asked of the processor at submission. Nothing for no bytes.
pub fn copy(list: &mut HostList, to: u64, from: u64, length: u64) {
    if length == 0 {
        return;
    }
    memory::uploaded::destination(to, length);
    if !place(list, to, from, length) {
        count(Count::Left, 1);
        list.defer_copy(to, from, length);
    }
}

/// Records the copy on the card at this place of `list`, spec 04 3.4
/// steps 1 to 10: the destination's range brought up to date and a wait
/// for everything before; out of the source's copy where shaders write
/// it, brought up to date too, through a buffer of the list's own when
/// both lie in one buffer, one copy or two pieces of one shelf buffer, the
/// buffer moved from the read the first copy promoted it to to a copy's
/// destination between the two, else out of a piece of the list's
/// scratch; the destination's buffer moved back to the
/// common state, so a shader reading it later in the list or the call
/// finds it promoted again rather than still a copy's destination; a wait
/// for everything before again; the destination's range declared written
/// and the processor's part asked at submission. False, recording
/// nothing, where copies are not done in place, there is no host, no copy
/// holds the destination yet, or the source is memory shaders never wrote
/// and the copy is over 8 MiB or no scratch can be had; one into memory
/// no copy holds is counted, with whether shaders write its source. The
/// card's clock is stamped for the title's copies first, with card times
/// on.
fn place(list: &mut HostList, to: u64, from: u64, length: u64) -> bool {
    if !IN_PLACE.on() {
        return false;
    }
    let Some(host) = crate::host::made() else {
        return false;
    };
    let source = memory::table::existing(from, length).filter(|copy| copy.written());
    let Some(target) = memory::table::existing(to, length) else {
        count(Count::Uncopied, 1);
        if source.is_some() {
            count(Count::UncopiedWritten, 1);
        }
        return false;
    };
    let Some(target_at) = to.checked_sub(target.range().0) else {
        return false;
    };
    let target_at = target.shader_buffer().at + target_at;
    let source_at = source.as_ref().map_or(Some(0), |source| {
        Some(source.shader_buffer().at + from.checked_sub(source.range().0)?)
    });
    let Some(source_at) = source_at else {
        return false;
    };
    let scratch = match &source {
        Some(_) => None,
        None if length <= MOST_UNWRITTEN => match list.scratch.take_in(host, length) {
            Some(scratch) => Some(scratch),
            None => return false,
        },
        None => return false,
    };
    let between = match &source {
        Some(source) if source.shader_buffer().resource == target.shader_buffer().resource => {
            let size = length.next_multiple_of(BETWEEN_STEP);
            match factory::make_for_lists(host, Kind::Unordered, size) {
                Some(between) => Some(between),
                None => return false,
            }
        }
        _ => None,
    };
    let device = host.device();
    list.time_title(crate::output::card_times::TITLE_COPIES);
    list.refresh(&target, to, length);
    super::barrier::everything(device, list.list());
    let written = if let Some(source) = &source {
        list.refresh(source, from, length);
        let (into, out) = (
            &target.shader_buffer().resource,
            &source.shader_buffer().resource,
        );
        let commands = list.list();
        if let Some(between) = between {
            unsafe { commands.CopyBufferRegion(&between.resource, 0, out, source_at, length) };
            transition(commands, &between.resource, COPY_DEST, COPY_SOURCE);
            transition(commands, out, COPY_SOURCE, COPY_DEST);
            super::barrier::everything(device, commands);
            unsafe { commands.CopyBufferRegion(into, target_at, &between.resource, 0, length) };
            list.hold(between);
        } else {
            unsafe { commands.CopyBufferRegion(into, target_at, out, source_at, length) };
        }
        true
    } else {
        false
    };
    let filled = scratch.map(|(piece, buffer, offset)| {
        let into = &target.shader_buffer().resource;
        unsafe {
            list.list()
                .CopyBufferRegion(into, target_at, &buffer.resource, offset, length);
        }
        piece.cpu
    });
    transition(
        list.list(),
        &target.shader_buffer().resource,
        COPY_DEST,
        COMMON,
    );
    super::barrier::everything(device, list.list());
    count(Count::Placed, 1);
    count(Count::Bytes, length);
    if written {
        count(Count::Written, 1);
    }
    list.declare_written(&target, to, length);
    list.place(Placed {
        to,
        from,
        length,
        copy: target,
        scratch: filled,
    });
    true
}
