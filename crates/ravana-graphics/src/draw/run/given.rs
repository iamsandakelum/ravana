//! The entries of tables read through lists that a program reads through a
//! raw view and byte offset its list gives, `RAVANA_LISTS_BY_ADDRESS`, as
//! its translation names them: the entry's word carries
//! [`LISTED_BY_ADDRESS`] and how many words past it lie three more, the
//! raw view's slot, the byte the entry's buffer starts at in it and the
//! buffer's bytes, past which the program reads zeros. A constant view's
//! memory, its bytes made a whole number of 256 as a constant view's rows
//! are, or for an entry of shader-resource views a placed view's of a
//! buffer read raw or as structures, that the fed heap holds is given in a
//! window of the fed heap: a raw view over up to 512 MiB of its card
//! buffer from each 256 MiB step, made once into the staged region and
//! found there by every list after, so no view is made, staged or readied
//! for the buffer itself, the feed keeping its bytes on the card. A
//! constant view's memory elsewhere is given in a raw view of the copy
//! holding it, made once a list into a scratch slot of the list, its bytes
//! asked up to date as a constant view's are. An entry of shader-resource
//! views given no memory keeps the view a list names for it, from its
//! first byte to its end; one of constant buffers given none reads the null
//! view with no bytes.

use ravana_programs::emit::binding::LISTED_BY_ADDRESS;
use ravana_programs::native::ResourceKind;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_RAW, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;
use windows::core::Interface;

use super::{CardHeaps, MOST_CONSTANT};
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::PcHeap;
use crate::descriptor::staged::Region;
use crate::draw::lists::WHOLE;
use crate::draw::plan::SlotPlan;
use crate::host::Host;
use crate::list::host::OneView;

/// The key the staged region keeps the fed heap's first window under, each
/// window after under the next: no record's key lies below 2^32, as a
/// record's generation is never 0.
const WINDOW_KEYS: u64 = 1;

/// The bytes from one window of the fed heap to the next.
const WINDOW_STEP: u64 = 1 << 28;

/// The most bytes a raw view covers: 2^27 dwords, the most a buffer view
/// takes.
const MOST_BYTES: u64 = 1 << 29;

#[cfg(test)]
thread_local! {
    /// The copy a test on this thread takes as the fed heap's.
    pub(crate) static FED_TESTED: std::cell::RefCell<Option<std::sync::Arc<crate::memory::copy::Copy>>> =
        const { std::cell::RefCell::new(None) };
}

/// The three words a list gives an entry read by address: the raw view's
/// slot, the byte its buffer starts at in it and the buffer's bytes.
pub(super) type Given = [u32; 3];

/// A record's words where it carries the view tag, and the constant view
/// it names, address and bytes, where it is one.
pub(super) type Record = (Option<(u32, u32)>, Option<(u64, u32)>);

/// Gives each descriptor `plan`'s program reads by address among the first
/// `count` of `words`, a table's list, the null slot being `null`: its word
/// made to carry [`LISTED_BY_ADDRESS`] and how far past it lie the three
/// words put after the list for it, those `given` holds for its number,
/// else for an entry of constant buffers the null slot with no bytes, else
/// the slot its word named, from its first byte to its end. None where the
/// words would reach past what a word can name.
pub(super) fn give(
    words: &mut Vec<u32>,
    (plan, count): (&SlotPlan, u32),
    given: &[(u32, Given)],
    null: u32,
) -> Option<()> {
    for &number in plan.given.iter().filter(|&&number| number < count) {
        let place = usize::try_from(number).ok()?;
        let own = *words.get(place)?;
        let three = given.iter().find(|&&(at, _)| at == number).map_or_else(
            || {
                if constants(plan, number) {
                    [null, 0, 0]
                } else {
                    [own, 0, WHOLE]
                }
            },
            |&(_, three)| three,
        );
        let reach = u32::try_from(words.len()).ok()?.checked_sub(number)?;
        if reach & LISTED_BY_ADDRESS != 0 {
            return None;
        }
        words[place] = LISTED_BY_ADDRESS | reach;
        words.extend(three);
    }
    Some(())
}

/// Whether the bindings `plan`'s program reads descriptor `number` by are
/// constant buffers.
fn constants(plan: &SlotPlan, number: u32) -> bool {
    plan.entry(number)
        .is_some_and(|entry| entry.kind == ResourceKind::Cbv)
}

/// Makes in slot `slot` of `pc` on `host` a raw shader-resource view of
/// `resource` from its dword `first`, `dwords` of them, the slot's stride
/// word a raw view's.
fn raw_view(
    host: &Host,
    pc: &PcHeap,
    slot: u32,
    (resource, first, dwords): (&ID3D12Resource, u64, u32),
) {
    let description = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: first,
                NumElements: dwords,
                StructureByteStride: 0,
                Flags: D3D12_BUFFER_SRV_FLAG_RAW,
            },
        },
    };
    unsafe {
        host.device().CreateShaderResourceView(
            Some(resource),
            Some(&raw const description),
            pc.cpu(slot),
        );
    }
    pc.set_stride(slot, 1);
    pc.note_null(slot, 0);
}

impl CardHeaps<'_> {
    /// The three words a list gives descriptor `number` of `plan`, read by
    /// address, whose record `read` names the constant view `constant`
    /// where it is one, made in `pc` of `heap`, staged in `region` where
    /// there is one, at `frame` with the table's answers at `answers`, the
    /// null slot being `null`: a constant view's memory, its bytes made a
    /// whole number of 256 as a constant view's rows are, or for an entry
    /// of shader-resource views a placed view's of a buffer read raw or as
    /// structures, in the fed heap's window holding it
    /// ([`CardHeaps::fed_window`]); else a constant view's in a raw view of
    /// the copy holding it ([`CardHeaps::raw_copy`]); the null slot with no
    /// bytes for an entry of constant buffers given no constants or no copy
    /// of them. None for an entry of shader-resource views whose memory no
    /// window holds, which keeps its own view.
    pub(super) fn given_words(
        &mut self,
        (pc, heap, region): (&PcHeap, &DescriptorHeap, Option<&Region>),
        (plan, number): (&SlotPlan, u32),
        (read, constant): Record,
        (frame, answers, null): (u64, u64, u32),
    ) -> Option<Given> {
        let cbv = constants(plan, number);
        let nothing = cbv.then_some([null, 0, 0]);
        let memory = match constant {
            Some((address, size)) => {
                let rows = size.clamp(1, MOST_CONSTANT).next_multiple_of(256);
                Some((address, u64::from(rows), true))
            }
            None if cbv => None,
            None => read
                .and_then(|(i, g)| crate::descriptor::table::decode(i, g))
                .and_then(|view| view.placed_buffer())
                .map(|(address, bytes)| (address, bytes, false)),
        };
        let Some((address, bytes, constant)) = memory else {
            return nothing;
        };
        let length = u32::try_from(bytes).ok()?;
        if constant {
            self.note_raced(address, length);
        }
        let window = region
            .and_then(|region| self.fed_window((pc, region), (address, bytes), (frame, answers)));
        if let Some((slot, offset)) = window {
            return Some([slot, offset, length]);
        }
        if !constant {
            return None;
        }
        Some(
            self.raw_copy((pc, heap), (address, bytes))
                .map_or([null, 0, 0], |(slot, skew)| [slot, skew, length]),
        )
    }

    /// The slot of the raw view of the fed heap's window holding the
    /// `bytes` of title memory at `address`, and the byte of `address` in
    /// it: the window of each 256 MiB step of the heap's card buffer covers
    /// up to 512 MiB from the 16-byte line the step starts in, so a buffer
    /// of up to 256 MiB lies whole in the window of the step it starts in.
    /// Made once into `region` of `pc` under the window's key, and found
    /// there by every list after, at `frame` with the table's answers at
    /// `answers`, standing for as long as the heap does, which is the run.
    /// None where the fed heap does not hold the bytes, they reach past the
    /// window, or no slot of the region is free. In a test, the fed heap is
    /// the copy the test on the thread sets.
    fn fed_window(
        &mut self,
        (pc, region): (&PcHeap, &Region),
        (address, bytes): (u64, u64),
        (frame, answers): (u64, u64),
    ) -> Option<(u32, u32)> {
        #[cfg(test)]
        let tested = FED_TESTED.with_borrow(Clone::clone);
        #[cfg(test)]
        let fed = tested.as_ref().filter(|copy| {
            let (start, length) = copy.range();
            address >= start && address.saturating_add(bytes.max(1)) <= start + length
        });
        #[cfg(not(test))]
        let fed = crate::memory::feed::copy_holding(address, bytes.max(1));
        let fed = fed?;
        let (start, length) = fed.range();
        let buffer = fed.shader_buffer();
        let inside = address.checked_sub(start)?;
        let window = inside / WINDOW_STEP;
        let from = (buffer.at + window * WINDOW_STEP) / 16 * 16;
        let span = (buffer.at + length).checked_sub(from)?.min(MOST_BYTES) / 4 * 4;
        let offset = (buffer.at + inside).checked_sub(from)?;
        if offset.checked_add(bytes)? > span {
            return None;
        }
        let dwords = u32::try_from(span / 4).ok()?;
        let host = self.host;
        let resource = &buffer.resource;
        let slot = region.take(
            WINDOW_KEYS + window,
            (&mut self.list.live, frame, answers, 0),
            |_, _, _| true,
            |slot| {
                raw_view(host, pc, slot, (resource, from / 4, dwords));
                Some((None, true, (0, 0), None))
            },
        )?;
        Some((slot, u32::try_from(offset).ok()?))
    }

    /// A scratch slot of the list showing a raw view of the copy of title
    /// memory holding the `length` bytes at `address`, those asked up to
    /// date at submission, and the byte of `address` in it: the view from
    /// the 16-byte line `address` lies in to the copy's end, at most 2^27
    /// dwords, made once a list. None where no copy holds them or no
    /// scratch slot can be had.
    fn raw_copy(
        &mut self,
        (pc, heap): (&PcHeap, &DescriptorHeap),
        (address, length): (u64, u64),
    ) -> Option<(u32, u32)> {
        let (resource, offset, rest) = self.list.raw_part(self.host, address, length)?;
        let skew = offset % 16;
        let first = (offset - skew) / 4;
        let dwords = u32::try_from(((skew + rest) / 4).min(MOST_BYTES / 4)).ok()?;
        let skew = u32::try_from(skew).ok()?;
        let view = OneView {
            heap: std::ptr::from_ref(pc).addr(),
            address,
            writes: false,
            resource: resource.as_raw().addr(),
            first,
            elements: dwords,
        };
        if let Some(slot) = self.list.one_view(&view) {
            return Some((slot, skew));
        }
        let slot = self.list.take_from(pc, 1, || heap.made_card_side())?;
        raw_view(self.host, pc, slot, (&resource, first, dwords));
        self.list.keep_one_view(view, slot, Some(resource));
        Some((slot, skew))
    }
}

#[cfg(test)]
mod tests {
    use ravana_programs::emit::binding::LISTED_BY_ADDRESS;
    use ravana_programs::native::ResourceKind;

    use super::give;
    use crate::draw::lists::WHOLE;
    use crate::draw::plan::{Entry, SlotPlan};

    /// A plan reading descriptors 0 to 3 of root slot 2, a constant buffer
    /// at 1 and shader-resource views elsewhere, giving `given` by address.
    fn plan(given: Vec<u32>) -> SlotPlan {
        let kinds = [
            ResourceKind::Srv,
            ResourceKind::Cbv,
            ResourceKind::Srv,
            ResourceKind::Srv,
        ];
        SlotPlan {
            slot: 2,
            cbv: true,
            uav: false,
            highest: 24,
            entries: (0_u32..)
                .zip(kinds)
                .map(|(number, kind)| Entry {
                    offset: number * 8,
                    kind,
                })
                .collect(),
            views: Vec::new(),
            descriptors: (0..4).zip(0..).collect(),
            given,
        }
    }

    /// An entry given memory takes its three words, an entry of constant
    /// buffers given none the null slot with no bytes, an entry of
    /// shader-resource views given none its own slot whole; each word then
    /// names its three words from its own place, and the rest stay.
    #[test]
    fn entries_read_by_address_name_their_three_words() {
        let null = 999;
        let mut words = vec![10, 11, 12, 13];
        let given = [(2, [40, 0x20, 48])];
        give(&mut words, (&plan(vec![0, 1, 2]), 4), &given, null).unwrap();
        assert_eq!(
            words,
            [
                LISTED_BY_ADDRESS | 4,
                LISTED_BY_ADDRESS | 6,
                LISTED_BY_ADDRESS | 8,
                13,
                10,
                0,
                WHOLE,
                null,
                0,
                0,
                40,
                0x20,
                48,
            ]
        );
        let mut plain = vec![10, 11, 12, 13];
        give(&mut plain, (&plan(Vec::new()), 4), &[], null).unwrap();
        assert_eq!(plain, [10, 11, 12, 13]);
    }
}
