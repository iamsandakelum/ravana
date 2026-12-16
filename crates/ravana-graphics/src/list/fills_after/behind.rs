//! Fills a list reads after the card wrote their bytes where title memory
//! does not see it, copied by the card right in front of the list:
//! `RAVANA_FILLS_BEHIND_WRITES`, on unless 0. A fill is the title's bytes
//! the processor takes into the list's scratch as its submission is
//! prepared, before any list of it runs. Where an earlier list of the
//! submission writes those bytes, into the fed heap, into a copy whose
//! writes stay on the card, or anywhere the submission was not cut for it,
//! the fill holds what they held before, and in the fed heap's ranges only
//! the card writes title memory never holds what the card wrote at all;
//! the console's card reads what was written. So each such fill is also
//! copied on the card by a list of its own, put on the queue right in
//! front of the reading list, behind a wait for everything before it: out
//! of the buffer shaders bind of the copy the earlier writes went through,
//! or of the fed heap's for the card's own ranges, into the fill's piece,
//! over the bytes the processor put there. The bytes copied are asked up
//! to date in their copy at submission, so what no shader wrote there is
//! the title's. A fill after a write of its own list before it, one whose
//! bytes were written through two copies or through one not holding all
//! it reads, and one whose piece lies in the upload heap, which the card
//! does not write, are left as they were, and counted.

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

/// A fill the plan copies in front of its list.
#[derive(Debug, Clone)]
pub struct Planned<S> {
    /// The fill.
    pub fill: Fill,
    /// The copy it is copied out of.
    pub source: S,
    /// The bytes copied from its title address: its piece's, cut to what
    /// the copy holds.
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
}

/// Whether one of `ranges`, sorted and apart, meets `[from, to)`.
fn meets_sorted(ranges: &[(u64, u64)], from: u64, to: u64) -> bool {
    let at = ranges.partition_point(|&(_, end)| end <= from);
    from < to && ranges.get(at).is_some_and(|&(start, _)| start < to)
}

/// The fills `fills` a list copies on the card in front of itself, as
/// `against` says, and how many others it should and cannot: a fill whose
/// bytes an earlier list writes is copied out of the copy those writes
/// went through, where they all went through one and it holds every byte
/// the fill reads; else one meeting the fed heap's ranges only the card
/// writes out of the fed heap's copy, where it holds them. A fill after a
/// write of its own list before it, as `after_own` says of its piece, is
/// left, as what is copied in front of the list is what the earlier lists
/// leave, not what its own wrote.
pub fn plan<S: Source>(
    fills: impl IntoIterator<Item = Fill>,
    after_own: impl Fn(usize) -> bool,
    against: &Against<'_, S>,
) -> (Vec<Planned<S>>, u64) {
    let mut planned = Vec::new();
    let mut left = 0;
    for fill in fills {
        let end = fill.from.saturating_add(fill.read);
        let (source, why) = if against.written.meets(fill.from, end) {
            let mut met = against
                .through
                .iter()
                .filter(|(_, spans)| spans.meets(fill.from, end))
                .map(|(source, _)| source);
            let first = met.next();
            let one = first.filter(|first| met.all(|other| other.same(first)));
            (one, Why::Lists)
        } else if meets_sorted(against.card_own, fill.from, end) {
            (against.fed, Why::CardOwn)
        } else {
            continue;
        };
        let held = source.filter(|source| {
            let (start, bytes) = source.span();
            start <= fill.from && end <= start.saturating_add(bytes)
        });
        match held {
            Some(source) if !after_own(fill.into) => {
                let (start, bytes) = source.span();
                let copied = fill
                    .length
                    .min(start.saturating_add(bytes).saturating_sub(fill.from));
                planned.push(Planned {
                    fill,
                    source: source.clone(),
                    copied,
                    why,
                });
            }
            _ => left += 1,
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
/// card, in front of each list of `sides` run in `order`, the fills
/// [`plan`] gives it against the writes of the lists before it and the fed
/// heap's ranges only the card writes: each fill copied noted on its list,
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
    let mut earlier: Vec<(Arc<Copy>, Spans)> = Vec::new();
    let mut written = Spans::default();
    let mut left = 0;
    for &index in order {
        let Some(side) = sides.get_mut(index) else {
            continue;
        };
        let list = &mut side.host;
        if !written.is_empty() || !card_own.is_empty() {
            let own = list.own_fills();
            let against = Against {
                through: earlier.as_slice(),
                written: &written,
                card_own,
                fed,
            };
            let reach =
                |from: u64, to: u64| written.meets(from, to) || meets_sorted(card_own, from, to);
            let (planned, unplanned) = plan(
                list.behind_fills(reach),
                |into| own.after.contains(&into),
                &against,
            );
            left += unplanned;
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

/// The list on `host` copying the fills `planned` of `list` in front of
/// it, closed, none when none was copied, and how many of them could not
/// be: a piece in the upload heap, or in a buffer a fill is copied out of.
/// Each fill copied is noted on `list` and counted, its bytes asked up to
/// date in its copy at submission.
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
    let mut left = 0;
    for planning in planned {
        let target = list
            .fill_holder(planning.fill.into)
            .filter(|(buffer, _)| !read.contains(&buffer.resource.as_raw().addr()));
        match target {
            Some((buffer, offset)) => copies.push((planning, buffer, offset)),
            None => left += 1,
        }
    }
    if copies.is_empty() {
        return (None, left);
    }
    let Some(made) = record(host, &copies) else {
        return (None, left + u64::try_from(copies.len()).unwrap_or(u64::MAX));
    };
    for (planning, _, _) in &copies {
        let fill = planning.fill;
        list.refresh(&planning.source, fill.from, planning.copied);
        list.copy_behind(fill.into);
        let reader = list.own_fills().reader.get(&fill.into).copied();
        super::copied_behind(planning.why, reader.unwrap_or(0));
    }
    (Some(made), left)
}

/// The list on `host` copying each of `copies`, a fill planned with the
/// buffer its piece lies in and the piece's offset there, out of its
/// copy's buffer shaders bind into the piece: behind a wait for everything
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
        let from = planning.fill.from - planning.source.range().0;
        unsafe {
            commands.CopyBufferRegion(
                &into.resource,
                into.at + offset,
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
