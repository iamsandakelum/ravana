//! The shader-visible heap of resource views that translated programs
//! index directly. Slot 0 is a view of nothing and slot 1 the page
//! directory; the memory windows have a range of their own, and other
//! owners reserve ranges past it and write views of any kind at their
//! indices. Ranges given back are handed out again only a few presented
//! frames later, once work that read their views has finished.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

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

/// The first memory window's slot.
pub(crate) const FIRST_WINDOW: u32 = 32;

/// How many memory windows there are: 4 TiB of sections at 256 MiB each.
pub(crate) const WINDOWS: u32 = 16_384;

/// The first slot owners reserve.
const FIRST_RESERVED: u32 = FIRST_WINDOW + WINDOWS;

/// Presented frames a range given back waits before it is handed out
/// again.
const COOLING: u64 = 4;

/// The most views the heap holds, when the device allows as many.
pub(crate) const MOST_VIEWS: u32 = 1_000_000;

/// The next slot [`reserve`] hands out when no range given back fits.
static NEXT: AtomicU32 = AtomicU32::new(FIRST_RESERVED);

/// Ranges given back: those still cooling, with the frame each came back
/// in, and those free to hand out again.
#[derive(Debug)]
struct Returned {
    /// Ranges given back and the frame each came back in.
    cooling: Vec<(Range<u32>, u64)>,
    /// Ranges free to hand out again, by first slot, each joined to its
    /// neighbours.
    free: BTreeMap<u32, u32>,
}

impl Returned {
    /// Takes `count` slots from a range that has cooled by frame `now`: one
    /// of exactly that length when there is one, else the shortest longer.
    fn take(&mut self, count: u32, now: u64) -> Option<Range<u32>> {
        let mut index = 0;
        while index < self.cooling.len() {
            if now >= self.cooling[index].1 + COOLING {
                let (range, _) = self.cooling.swap_remove(index);
                self.give(range);
            } else {
                index += 1;
            }
        }
        let (&start, &end) = self
            .free
            .iter()
            .filter(|&(&start, &end)| end - start >= count)
            .min_by_key(|&(&start, &end)| end - start)?;
        self.free.remove(&start);
        if end - start > count {
            self.free.insert(start + count, end);
        }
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
});

/// Reserves `count` consecutive slots for an owner, past the memory
/// windows: a cooled range given back when one fits, else fresh slots.
/// `None` when the heap has no room left.
pub(crate) fn reserve(count: u32) -> Option<Range<u32>> {
    let now = crate::vram::frames();
    let reused = RETURNED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take(count, now);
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

/// Gives `range` back, to be handed out again after [`COOLING`] presented
/// frames. Its owner has written views of nothing over it first.
pub(crate) fn release(range: Range<u32>) {
    if range.is_empty() {
        return;
    }
    let now = crate::vram::frames();
    RETURNED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .cooling
        .push((range, now));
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

    use super::{FIRST_RESERVED, MOST_VIEWS, Returned, reserve};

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

    /// A range given back comes out again only once it has cooled, and a
    /// longer one is split.
    #[test]
    fn reuses_cooled_ranges() {
        let mut returned = Returned {
            cooling: vec![(100..108, 5)],
            free: BTreeMap::new(),
        };
        assert_eq!(returned.take(4, 8), None);
        assert_eq!(returned.take(4, 9), Some(100..104));
        assert_eq!(returned.take(4, 9), Some(104..108));
        assert_eq!(returned.take(1, 9), None);
    }

    /// Ranges given back join their neighbours, and a request takes the
    /// range that fits it best, so pairs stay whole for pairs.
    #[test]
    fn joins_ranges_and_fits_best() {
        let mut returned = Returned {
            cooling: vec![(200..202, 0), (300..301, 0), (202..203, 0)],
            free: BTreeMap::new(),
        };
        assert_eq!(returned.take(1, 4), Some(300..301));
        assert_eq!(returned.take(3, 4), Some(200..203));
        returned.cooling.push((400..402, 4));
        returned.cooling.push((402..403, 4));
        assert_eq!(returned.take(2, 8), Some(400..402));
        assert_eq!(returned.take(1, 8), Some(402..403));
    }
}
