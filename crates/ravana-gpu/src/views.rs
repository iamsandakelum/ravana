//! The shader-visible heap of resource views that translated programs
//! index directly. Slot 0 is a view of nothing, slot 1 the page directory,
//! slots 2 to 10 the groups of views of nothing T#s of nothing name
//! ([`crate::group::NULL_GROUPS`]) and slot 31 the sampled bitmap; the
//! memory windows have a range of their own, and other
//! owners reserve ranges past it and write views of any kind at their
//! indices. Ranges given back are handed out again only once the GPU has
//! passed the work submitted until then, and the next fit after the last
//! range handed out is taken, so a range given back waits as long as it
//! can before a T# the game still holds names other views.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::timeline::Stamp;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAG_RAW, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_GPU_DESCRIPTOR_HANDLE,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_UAV_DIMENSION_BUFFER, D3D12_UNORDERED_ACCESS_VIEW_DESC,
    D3D12_UNORDERED_ACCESS_VIEW_DESC_0, ID3D12DescriptorHeap, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

/// The view of nothing, which reads zero and drops writes; directory
/// entries of unmapped pages name it.
pub(crate) const NULL_VIEW: u32 = 0;

/// The page directory's view, whose index every translated program reads
/// from context dword 32.
pub(crate) const DIRECTORY_VIEW: u32 = 1;

/// The sampled bitmap's view ([`crate::sampled`]), whose index every
/// translated program reads from context dword 33: past the groups of
/// views of nothing, the last slot before the windows.
pub(crate) const SAMPLED_VIEW: u32 = 31;

/// The first memory window's slot.
pub(crate) const FIRST_WINDOW: u32 = 32;

/// How many memory windows there are: 4 TiB of sections at 256 MiB each.
pub(crate) const WINDOWS: u32 = 16_384;

/// The first slot owners reserve.
const FIRST_RESERVED: u32 = FIRST_WINDOW + WINDOWS;

/// The most views the heap holds, when the device allows as many.
pub(crate) const MOST_VIEWS: u32 = 1_000_000;

/// The next slot [`reserve`] hands out when no range given back fits.
static NEXT: AtomicU32 = AtomicU32::new(FIRST_RESERVED);

/// Ranges given back: those still cooling, with the stamp each waits for,
/// those free to hand out again, and where the next search starts.
#[derive(Debug)]
struct Returned {
    /// Ranges given back and the stamp the GPU passes before they are free.
    cooling: Vec<(Range<u32>, Stamp)>,
    /// Ranges free to hand out again, by first slot, each joined to its
    /// neighbours.
    free: BTreeMap<u32, u32>,
    /// The slot after the last range handed out again.
    cursor: u32,
}

impl Returned {
    /// Takes `count` slots from the first free range at or after the
    /// cursor they fit in, wrapping round, once the ranges whose stamp the
    /// GPU passed are free.
    fn take(&mut self, count: u32) -> Option<Range<u32>> {
        let mut index = 0;
        while index < self.cooling.len() {
            if self.cooling[index].1.passed() {
                let (range, _) = self.cooling.swap_remove(index);
                self.give(range);
            } else {
                index += 1;
            }
        }
        let fits = |(&start, &end): (&u32, &u32)| (end - start >= count).then_some((start, end));
        let (start, end) = self
            .free
            .range(self.cursor..)
            .find_map(fits)
            .or_else(|| self.free.range(..self.cursor).find_map(fits))?;
        self.free.remove(&start);
        if end - start > count {
            self.free.insert(start + count, end);
        }
        self.cursor = start + count;
        Some(start..start + count)
    }

    /// Puts `range` among the free ones, joining it to its neighbours.
    fn give(&mut self, range: Range<u32>) {
        let mut start = range.start;
        let mut end = range.end;
        if let Some((&before, &before_end)) = self.free.range(..start).next_back()
            && before_end == start
        {
            self.free.remove(&before);
            start = before;
        }
        if let Some(after_end) = self.free.remove(&end) {
            end = after_end;
        }
        self.free.insert(start, end);
    }
}

/// The ranges given back.
static RETURNED: Mutex<Returned> = Mutex::new(Returned {
    cooling: Vec::new(),
    free: BTreeMap::new(),
    cursor: 0,
});

/// Reserves `count` consecutive slots for an owner, past the memory
/// windows: a range given back the GPU is done with when one fits, else
/// fresh slots. `None` when the heap has no room left.
pub(crate) fn reserve(count: u32) -> Option<Range<u32>> {
    let reused = RETURNED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take(count);
    if reused.is_some() {
        return reused;
    }
    let first = NEXT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
            next.checked_add(count).filter(|&end| end <= MOST_VIEWS)
        })
        .ok()?;
    Some(first..first + count)
}

/// Slots left: never reserved, or given back.
pub(crate) fn left() -> u64 {
    let returned = RETURNED.lock().unwrap_or_else(PoisonError::into_inner);
    let waiting: u64 = returned
        .cooling
        .iter()
        .map(|(range, _)| u64::from(range.end - range.start))
        .chain(
            returned
                .free
                .iter()
                .map(|(&start, &end)| u64::from(end - start)),
        )
        .sum();
    drop(returned);
    u64::from(MOST_VIEWS.saturating_sub(NEXT.load(Ordering::Relaxed))) + waiting
}

/// Gives `range` back, to be handed out again once the GPU has passed
/// the work submitted so far. Its owner has written views of nothing over
/// it first.
pub(crate) fn release(range: Range<u32>) {
    if range.is_empty() {
        return;
    }
    RETURNED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .cooling
        .push((range, Stamp::now()));
}

/// The shader-visible heap of resource views.
#[derive(Debug)]
pub(crate) struct Views {
    /// The device views are written with.
    device: ID3D12Device,
    /// The heap.
    heap: ID3D12DescriptorHeap,
    /// Where its first view is written.
    cpu: D3D12_CPU_DESCRIPTOR_HANDLE,
    /// Where programs and tables find its first view.
    gpu: D3D12_GPU_DESCRIPTOR_HANDLE,
    /// Bytes between views.
    stride: usize,
    /// How many views it holds.
    count: u32,
}

impl Views {
    /// A heap of `count` views on `device`, with the view of nothing in
    /// slot 0 and in every memory window's slot.
    ///
    /// # Errors
    ///
    /// Returns the device's error when it refuses the heap.
    pub(crate) fn new(device: &ID3D12Device, count: u32) -> windows::core::Result<Self> {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: count,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&raw const desc) }?;
        let stride = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };
        let views = Self {
            device: device.clone(),
            cpu: unsafe { heap.GetCPUDescriptorHandleForHeapStart() },
            gpu: unsafe { heap.GetGPUDescriptorHandleForHeapStart() },
            heap,
            stride: usize::try_from(stride).unwrap_or(0),
            count,
        };
        views.raw(NULL_VIEW, None, 0, 0);
        for (index, (words, writable)) in
            (crate::group::NULL_GROUPS..).zip(crate::group::NULL_VIEWS)
        {
            if writable {
                views.unordered(index, None, &crate::group::unordered_access_desc(words));
            } else {
                views.shader_resource(index, None, &crate::group::shader_resource_desc(words));
            }
        }
        for index in FIRST_WINDOW..(FIRST_WINDOW + WINDOWS).min(count) {
            views.raw(index, None, 0, 0);
        }
        Ok(views)
    }

    /// How many views the heap holds.
    pub(crate) fn count(&self) -> u32 {
        self.count
    }

    /// Bytes of the heap.
    pub(crate) fn bytes(&self) -> u64 {
        u64::from(self.count) * self.stride as u64
    }

    /// The heap, to bind before programs that index it.
    pub(crate) fn heap(&self) -> &ID3D12DescriptorHeap {
        &self.heap
    }

    /// Where the view at `index` is written, if the heap holds it.
    pub(crate) fn handle(&self, index: u32) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
        (index < self.count).then(|| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.cpu.ptr + usize::try_from(index).unwrap_or(0) * self.stride,
        })
    }

    /// Where tables find the view at `index`, if the heap holds it.
    pub(crate) fn gpu_handle(&self, index: u32) -> Option<D3D12_GPU_DESCRIPTOR_HANDLE> {
        (index < self.count).then(|| D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: self.gpu.ptr + u64::from(index) * self.stride as u64,
        })
    }

    /// Writes at `index` a raw view of `elements` dwords of `buffer` from
    /// dword `first`, or the view of nothing when `buffer` is `None`.
    /// Returns false when the heap does not hold `index`.
    pub(crate) fn raw(
        &self,
        index: u32,
        buffer: Option<&ID3D12Resource>,
        first: u64,
        elements: u32,
    ) -> bool {
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV {
                    FirstElement: first,
                    NumElements: elements,
                    StructureByteStride: 0,
                    CounterOffsetInBytes: 0,
                    Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                },
            },
        };
        self.unordered(index, buffer, &desc)
    }

    /// Writes at `index` the unordered-access view `desc` of `resource`, or
    /// of nothing. Returns false when the heap does not hold `index`.
    pub(crate) fn unordered(
        &self,
        index: u32,
        resource: Option<&ID3D12Resource>,
        desc: &D3D12_UNORDERED_ACCESS_VIEW_DESC,
    ) -> bool {
        let Some(handle) = self.handle(index) else {
            return false;
        };
        unsafe {
            self.device.CreateUnorderedAccessView(
                resource,
                None,
                Some(std::ptr::from_ref(desc)),
                handle,
            );
        }
        true
    }

    /// Writes at `index` the shader-resource view `desc` of `resource`, or
    /// of nothing. Returns false when the heap does not hold `index`.
    pub(crate) fn shader_resource(
        &self,
        index: u32,
        resource: Option<&ID3D12Resource>,
        desc: &D3D12_SHADER_RESOURCE_VIEW_DESC,
    ) -> bool {
        let Some(handle) = self.handle(index) else {
            return false;
        };
        unsafe {
            self.device
                .CreateShaderResourceView(resource, Some(std::ptr::from_ref(desc)), handle);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{
        DIRECTORY_VIEW, FIRST_RESERVED, FIRST_WINDOW, MOST_VIEWS, NULL_VIEW, Returned,
        SAMPLED_VIEW, reserve,
    };
    use crate::group::{NULL_GROUPS, NULL_VIEWS};
    use crate::timeline::Stamp;

    /// The fixed slots before the windows never share a slot: a view
    /// written over another's slot is read by programs as the wrong kind of
    /// view, which the card faults on.
    #[test]
    fn fixed_slots_lie_apart() {
        let nothing = NULL_GROUPS..NULL_GROUPS + u32::try_from(NULL_VIEWS.len()).unwrap();
        for slot in [NULL_VIEW, DIRECTORY_VIEW, SAMPLED_VIEW] {
            assert!(!nothing.contains(&slot), "slot {slot}");
            assert!(slot < FIRST_WINDOW, "slot {slot}");
        }
        assert!(nothing.end <= FIRST_WINDOW);
        assert_ne!(NULL_VIEW, DIRECTORY_VIEW);
        assert_ne!(DIRECTORY_VIEW, SAMPLED_VIEW);
    }

    /// `ranges` given back, free at once.
    fn returned(ranges: &[std::ops::Range<u32>]) -> Returned {
        Returned {
            cooling: ranges
                .iter()
                .map(|range| (range.clone(), Stamp::default()))
                .collect(),
            free: BTreeMap::new(),
            cursor: 0,
        }
    }

    /// Reserved ranges lie past the windows, never overlap, and stop at the
    /// heap's end.
    #[test]
    fn reserves_ranges_past_the_windows() {
        let first = reserve(8).unwrap();
        let second = reserve(4).unwrap();
        assert!(first.start >= FIRST_RESERVED && second.start >= FIRST_RESERVED);
        assert!(second.start >= first.end || second.end <= first.start);
        assert_eq!(second.len(), 4);
        assert!(reserve(MOST_VIEWS).is_none());
    }

    /// A range whose stamp has passed comes out again, a longer one split.
    #[test]
    fn slots_return_after_their_stamp() {
        let mut cooled = returned(&[100..104, 104..108]);
        assert_eq!(cooled.take(4), Some(100..104));
        assert_eq!(cooled.take(4), Some(104..108));
        assert_eq!(cooled.take(1), None);
    }

    /// Ranges given back join their neighbours, and each search starts
    /// after the last range handed out, wrapping round, so a range given
    /// back is handed out again as late as it can be.
    #[test]
    fn next_fit_reuses_oldest_last() {
        let mut free = returned(&[200..202, 300..301, 202..203]);
        assert_eq!(free.take(1), Some(200..201));
        assert_eq!(free.take(1), Some(201..202));
        assert_eq!(free.take(1), Some(202..203));
        assert_eq!(free.take(1), Some(300..301));
        free.cooling.push((200..203, Stamp::default()));
        assert_eq!(free.take(2), Some(200..202));
        assert_eq!(free.take(2), None);
        assert_eq!(free.take(1), Some(202..203));
    }
}
