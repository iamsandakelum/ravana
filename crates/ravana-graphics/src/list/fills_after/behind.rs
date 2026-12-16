//! Fills a list reads after the card wrote their bytes where title memory
//! does not see it, copied by the card right in front of the list:
//! `RAVANA_FILLS_BEHIND_WRITES`, on unless 0. A fill is the title's bytes
//! the processor takes into the list's scratch as its submission is
//! prepared, before any list of it runs. Where an earlier list of the
//! submission writes those bytes, into the fed heap, into a copy whose
//! writes stay on the card, or anywhere the submission was not cut for it,
//! the fill holds what they held before, and in the fed heap's ranges only
//! the card writes title memory never holds what the card wrote at all;
//! the console's card reads what was written. A buffer taken as the
//! card's is the card's alone, so a fill of its bytes the bind could not
//! copy, as the buffer holds only part of it, holds the title's bytes too.
//! So each such fill is also copied on the card by a list of its own, put
//! on the queue right in front of the reading list, behind a wait for
//! everything before it, into the fill's piece, over the bytes the
//! processor put there, run by run, each out of the buffer shaders bind of
//! the copy holding it: the part a take holds out of the take's copy; the
//! part in the fed heap's ranges only the card writes out of the heap's;
//! the part an earlier list wrote out of the copy the write went through.
//! Where the copies meet in title memory, each run is cut to what its copy
//! holds newer: the earlier lists' writes and the card's own ranges, the
//! takes whole, put last. Elsewhere a run is all its copy holds of the
//! fill, as the bytes copied are asked up to date in their copy at
//! submission, so what no shader wrote there is the title's. A fill after
//! a write of its own list before it, and one whose piece lies in the
//! upload heap, which the card does not write, are left as they were, and
//! counted.

use std::collections::HashSet;
use std::sync::Arc;

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::Spans;
use crate::host::Host;
use crate::list::handoff::Side;
use crate::list::host::HostList;
use crate::memory::copy::Copy;
use crate::memory::factory::Buffer;
use crate::output::card_times::Program;

/// Whether fills of bytes the card wrote where title memory does not see
/// it are copied on the card in front of their list:
/// `RAVANA_FILLS_BEHIND_WRITES`, on unless 0.
static BEHIND_WRITES: Flag = Flag::new("RAVANA_FILLS_BEHIND_WRITES", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on the switch: none as it
    /// says.
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether fills of bytes the card wrote where title memory does not see
/// it are copied on the card in front of their list:
/// `RAVANA_FILLS_BEHIND_WRITES`, or a test's word.
pub fn on() -> bool {
    #[cfg(test)]
    if let Some(forced) = FORCED.get() {
        return forced;
    }
    BEHIND_WRITES.on()
}

/// Has the calling test's fills copied in front of their list, or not,
/// whatever `RAVANA_FILLS_BEHIND_WRITES` says; none goes back to it.
#[cfg(test)]
pub fn force(on: Option<bool>) {
    FORCED.set(on);
}

/// `D3D12_RESOURCE_STATE_COPY_DEST`.
const COPY_DEST: u32 = 0x400;

/// `D3D12_RESOURCE_STATE_COPY_SOURCE`.
const COPY_SOURCE: u32 = 0x800;

/// The common state, which a buffer is promoted out of on its next use.
const COMMON: u32 = 0;

/// Why a fill is copied in front of its list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// An earlier list of its submission writes its bytes.
    Lists,
    /// Its bytes lie in the fed heap's ranges only the card writes.
    CardOwn,
    /// Its bytes lie in a buffer taken as the card's.
    Takes,
}

/// What a fill may be copied out of, as the plan sees it: a copy of title
/// memory.
pub trait Source: Clone {
    /// Its title range, as its first address and bytes.
    fn span(&self) -> (u64, u64);

    /// Whether it is `other`.
    fn same(&self, other: &Self) -> bool;
}

impl Source for Arc<Copy> {
    /// The copy's range.
    fn span(&self) -> (u64, u64) {
        self.range()
    }

    /// Whether both name the one copy.
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(self, other)
    }
}

/// A fill as the plan takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fill {
    /// Its title address.
    pub from: u64,
    /// The bytes what reads it reads.
    pub read: u64,
    /// The bytes of its piece.
    pub length: u64,
    /// Its piece's processor address.
    pub into: usize,
}

/// A run of a fill's bytes the plan copies in front of its list.
#[derive(Debug, Clone)]
pub struct Planned<S> {
    /// The fill.
    pub fill: Fill,
    /// The copy the run is copied out of.
    pub source: S,
    /// The title address the run starts at, among the fill's bytes.
    pub at: u64,
    /// The run's bytes.
    pub copied: u64,
    /// Why it is copied.
    pub why: Why,
}

/// What a list's fills are planned against.
#[derive(Debug)]
pub struct Against<'a, S> {
    /// The writes of the lists before it in its submission, by the copy
    /// each went through.
    pub through: &'a [(S, Spans)],
    /// The same writes, joined.
    pub written: &'a Spans,
    /// The fed heap's ranges only the card writes, sorted and apart.
    pub card_own: &'a [(u64, u64)],
    /// The fed heap's copy.
    pub fed: Option<&'a S>,
    /// The copies of the buffers taken as the card's that its fills meet.
    pub takes: &'a [S],
}

/// Whether one of `ranges`, sorted and apart, meets `[from, to)`.
fn meets_sorted(ranges: &[(u64, u64)], from: u64, to: u64) -> bool {
    let at = ranges.partition_point(|&(_, end)| end <= from);
    from < to && ranges.get(at).is_some_and(|&(start, _)| start < to)
}

/// The ranges of `ranges`, sorted and apart, that meet `[from, to)`, cut
/// to it.
fn within_sorted(ranges: &[(u64, u64)], from: u64, to: u64) -> impl Iterator<Item = (u64, u64)> {
    let at = ranges.partition_point(|&(_, end)| end <= from);
    ranges
        .get(at..)
        .unwrap_or_default()
        .iter()
        .take_while(move |&&(start, _)| start < to)
        .map(move |&(start, end)| (start.max(from), end.min(to)))
}

/// `[from, to)` cut to the title range `source` holds; none where they do
/// not meet.
fn cut_to<S: Source>(source: &S, from: u64, to: u64) -> Option<(u64, u64)> {
    let (start, bytes) = source.span();
    let (from, to) = (from.max(start), to.min(start.saturating_add(bytes)));
    (from < to).then_some((from, to))
}

/// A copy a fill's bytes are copied out of, as [`runs`] gathers them: the
/// copy, whether the fill meets the fed heap's ranges only the card writes
/// in it, the writes the earlier lists made through it, and why it is
/// copied.
type Meeting<'a, S> = (&'a S, bool, Option<&'a Spans>, Why);

/// The runs of the bytes of `fill` up to `end` the plan copies in front of
/// its list, apart from each other, so their order on the card is free:
/// the part each take holds, out of its copy, first, as the take is the
/// card's alone; then, the later list's writes before the earlier's, the
/// part each copy the earlier lists wrote through holds and the part the
/// fed heap's copy holds where the fill meets the card's own ranges, each
/// cut to the bytes no run before it took. Where those copies meet in
/// title memory among the fill's bytes, each gives only what it holds
/// newer: the writes made through it and the card's own ranges.
fn runs<S: Source>(fill: Fill, end: u64, against: &Against<'_, S>) -> Vec<Planned<S>> {
    let mut meeting: Vec<Meeting<'_, S>> = Vec::new();
    for (source, spans) in against.through.iter().rev() {
        if spans.meets(fill.from, end) {
            meeting.push((source, false, Some(spans), Why::Lists));
        }
    }
    if let Some(fed) = against.fed
        && meets_sorted(against.card_own, fill.from, end)
    {
        match meeting.iter_mut().find(|(known, ..)| known.same(fed)) {
            Some((_, own, _, _)) => *own = true,
            None => meeting.push((fed, true, None, Why::CardOwn)),
        }
    }
    let held: Vec<Option<(u64, u64)>> = meeting
        .iter()
        .map(|(source, ..)| cut_to(*source, fill.from, end))
        .collect();
    let apart = held.iter().enumerate().all(|(index, one)| {
        held.iter().skip(index + 1).all(|other| match (one, other) {
            (Some((from, to)), Some((other_from, other_to))) => {
                to <= other_from || other_to <= from
            }
            _ => true,
        })
    });
    let mut taken = Spans::default();
    let mut runs = Vec::new();
    let mut run = |source: &S, (from, to): (u64, u64), why: Why| {
        let Some((from, to)) = cut_to(source, from, to) else {
            return;
        };
        for (at, past) in taken.missing(from, to) {
            runs.push(Planned {
                fill,
                source: source.clone(),
                at,
                copied: past - at,
                why,
            });
        }
        taken.add(from, to);
    };
    for take in against.takes {
        run(take, (fill.from, end), Why::Takes);
    }
    for &(source, own, written, why) in &meeting {
        if apart {
            run(source, (fill.from, end), why);
            continue;
        }
        if let Some(spans) = written {
            for range in spans.within(fill.from, end) {
                run(source, range, Why::Lists);
            }
        }
        if own {
            for range in within_sorted(against.card_own, fill.from, end) {
                run(source, range, Why::CardOwn);
            }
        }
    }
    runs
}

/// The runs of the fills `fills` a list copies on the card in front of
/// itself, as `runs` gives them against `against`, and how many others
/// it should and cannot: a fill after a write of its own list before it,
/// as `after_own` says of its piece, as what is copied in front of the
/// list is what the earlier lists leave, not what its own wrote.
pub fn plan<S: Source>(
    fills: impl IntoIterator<Item = Fill>,
    after_own: impl Fn(usize) -> bool,
    against: &Against<'_, S>,
) -> (Vec<Planned<S>>, u64) {
    let mut planned = Vec::new();
    let mut left = 0;
    for fill in fills {
        let runs = runs(fill, fill.from.saturating_add(fill.read), against);
        if runs.is_empty() {
            continue;
        }
        if after_own(fill.into) {
            left += 1;
        } else {
            planned.extend(runs);
        }
    }
    (planned, left)
}

/// Adds the writes `through` of a list, by the copy each went through, to
/// `earlier`, joined by copy.
pub fn join<S: Source>(earlier: &mut Vec<(S, Spans)>, through: &[(S, Spans)]) {
    for (source, spans) in through {
        match earlier.iter_mut().find(|(known, _)| known.same(source)) {
            Some((_, joined)) => joined.join(spans),
            None => earlier.push((source.clone(), spans.clone())),
        }
    }
}

/// The lists copying fills on the card in front of the lists reading
/// them, each with the side it goes in front of; those not put on the
/// queue are recycled when it goes.
#[derive(Debug, Default)]
pub struct InFront {
    /// Each list, with the index of the side it goes in front of.
    lists: Vec<(usize, HostList)>,
}

impl InFront {
    /// The list to put on the queue in front of side `index`, taken.
    pub fn front_of(&mut self, index: usize) -> Option<HostList> {
        let at = self.lists.iter().position(|(side, _)| *side == index)?;
        Some(self.lists.swap_remove(at).1)
    }
}

impl Drop for InFront {
    /// Recycles the lists not put on the queue: their sides were left out
    /// of it, so nothing reads what they would copy.
    fn drop(&mut self) {
        for (_, list) in self.lists.drain(..) {
            list.recycle();
        }
    }
}

/// With `RAVANA_FILLS_BEHIND_WRITES`, the lists on `host` copying on the
/// card, in front of each list of `sides` run in `order`, the runs of the
/// fills [`plan`] gives it against the writes of the lists before it, the
/// fed heap's ranges only the card writes and, with
/// `RAVANA_FILLS_OVER_TAKES`, the buffers taken as the card's its fills
/// meet: each fill copied noted on its list,
/// so the steps on the card leave it and its count no longer takes it as
/// taken before those writes, its bytes asked up to date in their copy at
/// submission, and counted with those that could not be copied. Nothing
/// where the switch is off or a list is named twice in the order, as its
/// places could not go apart.
pub fn take(host: &Host, sides: &mut [Side], order: &[usize]) -> InFront {
    let mut behind = InFront::default();
    let mut named = HashSet::with_capacity(order.len());
    if !on() || !order.iter().all(|&index| named.insert(index)) {
        return behind;
    }
    let card_owned = crate::memory::feed::card_owned();
    let card_own = card_owned.as_deref().map_or(&[][..], Vec::as_slice);
    let fed = crate::memory::feed::heap_copy();
    let takes_on = super::takes::on();
    let mut earlier: Vec<(Arc<Copy>, Spans)> = Vec::new();
    let mut written = Spans::default();
    let mut left = 0;
    for &index in order {
        let Some(side) = sides.get_mut(index) else {
            continue;
        };
        let list = &mut side.host;
        let reach = |from: u64, to: u64| {
            written.meets(from, to)
                || meets_sorted(card_own, from, to)
                || (takes_on && crate::memory::taken::meets(from, to.saturating_sub(from)))
        };
        let fills: Vec<Fill> = list.behind_fills(reach).collect();
        if !fills.is_empty() {
            let takes = if takes_on {
                takes_meeting(&fills)
            } else {
                Vec::new()
            };
            let own = list.own_fills();
            let against = Against {
                through: earlier.as_slice(),
                written: &written,
                card_own,
                fed,
                takes: &takes,
            };
            let (planned, unplanned) = plan(fills, |into| own.after.contains(&into), &against);
            left += unplanned;
            super::left_own(unplanned);
            if !planned.is_empty() {
                let (made, unmade) = copy_in_front(host, list, &planned);
                left += unmade;
                if let Some(made) = made {
                    behind.lists.push((index, made));
                }
            }
        }
        join(&mut earlier, &list.own_fills().through);
        written.join(&list.own_fills().written);
    }
    super::left_behind(left);
    behind
}

/// The copies of the buffers taken as the card's that `fills` meet, each
/// once, those whose copies are made: a take without one holds nothing the
/// card wrote.
fn takes_meeting(fills: &[Fill]) -> Vec<Arc<Copy>> {
    let mut takes: Vec<Arc<Copy>> = Vec::new();
    for fill in fills {
        for (_, _, copy) in crate::memory::taken::copies_meeting(fill.from, fill.read) {
            if !takes.iter().any(|known| Arc::ptr_eq(known, &copy)) {
                takes.push(copy);
            }
        }
    }
    takes
}

/// The list on `host` copying the runs `planned` of the fills of `list` in
/// front of it, closed, none when none was copied, and how many fills
/// could not be: a piece in the upload heap, or in a buffer a run is
/// copied out of. Each fill copied is noted on `list` and counted once, by
/// the reason of its runs that says the most of its bytes' age, an
/// earlier list's write before the card's own ranges before a take; each
/// run's bytes asked up to date in its copy at submission.
fn copy_in_front(
    host: &Host,
    list: &mut HostList,
    planned: &[Planned<Arc<Copy>>],
) -> (Option<HostList>, u64) {
    let read: Vec<usize> = planned
        .iter()
        .map(|planning| planning.source.shader_buffer().resource.as_raw().addr())
        .collect();
    let mut copies: Vec<(&Planned<Arc<Copy>>, Buffer, u64)> = Vec::with_capacity(planned.len());
    let mut refused: HashSet<usize> = HashSet::new();
    for planning in planned {
        let target = list
            .fill_holder(planning.fill.into)
            .filter(|(buffer, _)| !read.contains(&buffer.resource.as_raw().addr()));
        match target {
            Some((buffer, offset)) => copies.push((planning, buffer, offset)),
            None => {
                refused.insert(planning.fill.into);
            }
        }
    }
    copies.retain(|(planning, _, _)| !refused.contains(&planning.fill.into));
    let refused = u64::try_from(refused.len()).unwrap_or(u64::MAX);
    if copies.is_empty() {
        return (None, refused);
    }
    let Some(made) = record(host, &copies) else {
        let fills: HashSet<usize> = copies
            .iter()
            .map(|(planning, _, _)| planning.fill.into)
            .collect();
        return (
            None,
            refused + u64::try_from(fills.len()).unwrap_or(u64::MAX),
        );
    };
    let mut counted: Vec<(usize, Why)> = Vec::new();
    for (planning, _, _) in &copies {
        list.refresh(&planning.source, planning.at, planning.copied);
        let into = planning.fill.into;
        list.copy_behind(into);
        match counted.iter_mut().find(|(known, _)| *known == into) {
            Some((_, why)) => *why = told(*why, planning.why),
            None => counted.push((into, planning.why)),
        }
    }
    for (into, why) in counted {
        let reader = list.own_fills().reader.get(&into).copied();
        super::copied_behind(why, reader.unwrap_or(0));
    }
    (Some(made), refused)
}

/// Of the reasons `one` and `other` two runs of a fill were copied for,
/// the one it is counted by: an earlier list's write, else the card's own
/// ranges, else a take.
const fn told(one: Why, other: Why) -> Why {
    match (one, other) {
        (Why::Lists, _) | (_, Why::Lists) => Why::Lists,
        (Why::CardOwn, _) | (_, Why::CardOwn) => Why::CardOwn,
        _ => Why::Takes,
    }
}

/// The list on `host` copying each of `copies`, a run of a fill planned
/// with the buffer the fill's piece lies in and the piece's offset there,
/// out of its copy's buffer shaders bind into its place in the piece:
/// behind a wait for everything
/// recorded before it, each buffer it copies into or out of moved back to
/// the common state behind the copies, which waits for them before what
/// reads the pieces or writes those buffers after it, as the steps on the
/// card leave theirs; the copies its fills are copied out of kept while it
/// may run. Closed; none when no list could be had or it was refused.
fn record(host: &Host, copies: &[(&Planned<Arc<Copy>>, Buffer, u64)]) -> Option<HostList> {
    let mut made = HostList::fresh(host).ok()?;
    made.time_work(host, Program::Own("fills behind writes"));
    let commands = made.list().clone();
    crate::list::barrier::everything(host.device(), &commands);
    let mut moved: Vec<(ID3D12Resource, u32)> = Vec::new();
    for (planning, into, offset) in copies {
        let source = planning.source.shader_buffer();
        let from = planning.at - planning.source.range().0;
        let to = offset + (planning.at - planning.fill.from);
        unsafe {
            commands.CopyBufferRegion(
                &into.resource,
                into.at + to,
                &source.resource,
                source.at + from,
                planning.copied,
            );
        }
        note_moved(&mut moved, &into.resource, COPY_DEST);
        note_moved(&mut moved, &source.resource, COPY_SOURCE);
    }
    let back: Vec<(&ID3D12Resource, u32, u32)> = moved
        .iter()
        .map(|(resource, state)| (resource, *state, COMMON))
        .collect();
    crate::resource::copies::transitions(&commands, &back);
    for (planning, _, _) in copies {
        let kept: Arc<Copy> = Arc::clone(&planning.source);
        made.keep_alive(kept);
    }
    if made.close().is_err() {
        made.recycle();
        return None;
    }
    Some(made)
}

/// Notes `resource` among `moved` in `state`, the first state a list puts
/// it in, unless it is there already.
fn note_moved(moved: &mut Vec<(ID3D12Resource, u32)>, resource: &ID3D12Resource, state: u32) {
    if !moved
        .iter()
        .any(|(known, _)| known.as_raw() == resource.as_raw())
    {
        moved.push((resource.clone(), state));
    }
}

#[cfg(test)]
mod tests;
