//! Descriptor copies: the records' bytes are copied, slot by slot, only
//! where they differ (`RAVANA_SAME_RECORDS`, on unless 0), so copying a
//! record onto itself writes nothing; then the card side of the
//! destination follows. A copy of many ranges pours the source ranges in
//! order into the destination ranges in order, in plain copies split at
//! every range's end; a null range on either side is passed over.

use std::ffi::c_void;

use ravana_core::switches::{Flag, Rule};

use super::{heap, increment};

/// Whether only the slots that differ are written: `RAVANA_SAME_RECORDS`,
/// on unless 0.
static SAME_RECORDS: Flag = Flag::new("RAVANA_SAME_RECORDS", Rule::OnUnlessZero);

/// Copies `count` slots of `step` bytes from `source` to `destination`,
/// writing only those that differ unless the ranges overlap or
/// `RAVANA_SAME_RECORDS=0`.
///
/// # Safety
///
/// Both ranges are `count * step` bytes, the source readable and the
/// destination writable.
unsafe fn put(destination: usize, source: usize, count: usize, step: usize) {
    let length = count.saturating_mul(step);
    let to = std::ptr::with_exposed_provenance_mut::<u8>(destination);
    let from = std::ptr::with_exposed_provenance::<u8>(source);
    let apart = destination.saturating_add(length) <= source
        || source.saturating_add(length) <= destination;
    if !apart || !SAME_RECORDS.on() {
        unsafe { std::ptr::copy(from, to, length) };
        return;
    }
    for slot in 0..count {
        let offset = slot * step;
        let (to, from) = (to.wrapping_add(offset), from.wrapping_add(offset));
        let held = unsafe { std::slice::from_raw_parts(to.cast_const(), step) };
        let given = unsafe { std::slice::from_raw_parts(from, step) };
        if held != given {
            unsafe { std::ptr::copy_nonoverlapping(from, to, step) };
        }
    }
}

/// `CopyDescriptorsSimple(count, destination, source, kind)`, device slot
/// 0xc0: nothing for a kind there are no heaps of; the bytes copied when
/// both handles are given; the destination's card side follows.
///
/// # Safety
///
/// Both handles are 0 or `count` slots of a heap of `kind`.
pub unsafe extern "system" fn simple(
    _device: *mut c_void,
    count: u32,
    destination: usize,
    source: usize,
    kind: u32,
) {
    let step = increment(kind);
    if step == 0 || count == 0 {
        return;
    }
    if destination != 0 && source != 0 {
        let slots = usize::try_from(count).unwrap_or(0);
        let bytes = usize::try_from(step).unwrap_or(0);
        unsafe { put(destination, source, slots, bytes) };
    }
    heap::follow_range(destination, count, step);
}

/// The ranges `count` starts at `starts` give, each `sizes`' count of
/// slots or one when `sizes` is null.
///
/// # Safety
///
/// `starts` is null or `count` handles; `sizes` is null or `count` words.
unsafe fn ranges(count: u32, starts: *const usize, sizes: *const u32) -> Vec<(usize, u32)> {
    if starts.is_null() {
        return Vec::new();
    }
    let length = usize::try_from(count).unwrap_or(0);
    let starts = unsafe { std::slice::from_raw_parts(starts, length) };
    let sizes: &[u32] = if sizes.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(sizes, length) }
    };
    starts
        .iter()
        .enumerate()
        .map(|(index, &start)| (start, sizes.get(index).copied().unwrap_or(1)))
        .collect()
}

/// The plain copies `(destination, source, slots)` that pour `sources`
/// into `destinations` in order, `step` bytes a slot: split at every
/// range's end, null ranges passed over, ending when the destinations
/// run out.
pub fn poured(
    destinations: &[(usize, u32)],
    sources: &[(usize, u32)],
    step: u32,
) -> Vec<(usize, usize, u32)> {
    let advance = |start: usize, slots: u32| {
        start.wrapping_add(usize::try_from(u64::from(slots) * u64::from(step)).unwrap_or(0))
    };
    let mut copies = Vec::new();
    let mut targets = destinations
        .iter()
        .copied()
        .filter(|&(start, slots)| start != 0 && slots > 0);
    let mut target = targets.next();
    for (mut from, mut left) in sources.iter().copied().filter(|&(start, _)| start != 0) {
        while left > 0 {
            let Some((to, room)) = target else {
                return copies;
            };
            let slots = left.min(room);
            copies.push((to, from, slots));
            from = advance(from, slots);
            left -= slots;
            target = if slots == room {
                targets.next()
            } else {
                Some((advance(to, slots), room - slots))
            };
        }
    }
    copies
}

/// `CopyDescriptors(destination count, starts, sizes, source count,
/// starts, sizes, kind)`, device slot 0xb8: the source ranges poured into
/// the destination ranges as plain copies; nothing for null start arrays
/// or a kind there are no heaps of.
///
/// # Safety
///
/// Each array is null or as long as its count says; every range given is
/// slots of a heap of `kind`.
pub unsafe extern "system" fn many(
    device: *mut c_void,
    destination_count: u32,
    destination_starts: *const usize,
    destination_sizes: *const u32,
    source_count: u32,
    source_starts: *const usize,
    source_sizes: *const u32,
    kind: u32,
) {
    let step = increment(kind);
    if step == 0 || destination_starts.is_null() || source_starts.is_null() {
        return;
    }
    let destinations = unsafe { ranges(destination_count, destination_starts, destination_sizes) };
    let sources = unsafe { ranges(source_count, source_starts, source_sizes) };
    for (to, from, slots) in poured(&destinations, &sources, step) {
        unsafe { simple(device, slots, to, from, kind) };
    }
}
