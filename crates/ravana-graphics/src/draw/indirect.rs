//! Indirect executions' layouts and the host's command signatures, spec
//! 06 3.10.2 and 3.10.4. A layout is checked before records are clamped:
//! each kind has a least stride (draws 16 bytes, indexed draws 20,
//! dispatches and mesh dispatches 12), and the stride and the argument and
//! count offsets are whole dwords, the records' bytes within 32 bits. A
//! command signature of one argument is made once per kind and stride and
//! kept for the life of the process, cached per thread so a lookup takes
//! no lock and makes no reference-count traffic.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_SIGNATURE_DESC, D3D12_INDIRECT_ARGUMENT_DESC, D3D12_INDIRECT_ARGUMENT_TYPE,
    ID3D12CommandSignature, ID3D12Device, ID3D12RootSignature,
};

/// A draw's records, as D3D12 numbers the argument.
pub const DRAW: u32 = 0;

/// An indexed draw's records.
pub const INDEXED: u32 = 1;

/// A dispatch's records.
pub const DISPATCH: u32 = 2;

/// A mesh dispatch's records.
pub const MESH: u32 = 10;

/// The least stride of records of `kind`; none for a kind not run.
pub const fn least_stride(kind: u32) -> Option<u32> {
    match kind {
        DRAW => Some(16),
        INDEXED => Some(20),
        DISPATCH | MESH => Some(12),
        _ => None,
    }
}

/// The bytes `records` records of `kind` take at `stride`, read at
/// `offset` with a count at `count_offset` when given; none when the
/// layout is refused.
pub fn layout(
    kind: u32,
    stride: u32,
    records: u32,
    offset: u64,
    count_offset: Option<u64>,
) -> Option<u32> {
    let least = least_stride(kind)?;
    let aligned = stride >= least
        && stride.is_multiple_of(4)
        && offset.is_multiple_of(4)
        && count_offset.is_none_or(|count| count.is_multiple_of(4));
    if !aligned {
        return None;
    }
    stride.checked_mul(records)
}

/// Whether a refused signature was said.
static REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// The signatures made, kept for the life of the process.
static SIGNATURES: Mutex<Vec<((u32, u32), &'static ID3D12CommandSignature)>> =
    Mutex::new(Vec::new());

thread_local! {
    /// The signatures this thread looked up.
    static KNOWN: RefCell<Vec<((u32, u32), &'static ID3D12CommandSignature)>> =
        const { RefCell::new(Vec::new()) };
}

/// The command signature of one argument of `kind` at `stride` on
/// `device`: this thread's, the process's, or one made now and kept; none,
/// said once, when the device refuses it.
pub fn signature(
    device: &ID3D12Device,
    kind: u32,
    stride: u32,
) -> Option<&'static ID3D12CommandSignature> {
    let key = (kind, stride);
    if let Some(known) = KNOWN.with(|known| {
        known
            .borrow()
            .iter()
            .find(|(made, _)| *made == key)
            .map(|&(_, signature)| signature)
    }) {
        return Some(known);
    }
    let made = {
        let mut signatures = SIGNATURES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&(_, signature)) = signatures.iter().find(|(made, _)| *made == key) {
            signature
        } else {
            let signature = make(device, kind, stride)?;
            let kept: &'static ID3D12CommandSignature = Box::leak(Box::new(signature));
            signatures.push((key, kept));
            kept
        }
    };
    KNOWN.with(|known| known.borrow_mut().push((key, made)));
    Some(made)
}

/// A new command signature of one argument of `kind` at `stride` on
/// `device`, with no root signature; none, said once, when refused.
fn make(device: &ID3D12Device, kind: u32, stride: u32) -> Option<ID3D12CommandSignature> {
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE(kind.cast_signed()),
        ..Default::default()
    };
    let description = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: stride,
        NumArgumentDescs: 1,
        pArgumentDescs: &raw const argument,
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    let made = unsafe {
        device.CreateCommandSignature(
            &raw const description,
            None::<&ID3D12RootSignature>,
            &raw mut signature,
        )
    };
    match (made, signature) {
        (Ok(()), Some(signature)) => Some(signature),
        (made, _) => {
            if !REFUSED_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", kind, stride, error = ?made.err(), "a command signature is refused: its indirect executions are dropped");
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::ID3D12CommandSignature;
    use windows::core::{IUnknown_Vtbl, Interface};

    use super::{DISPATCH, DRAW, INDEXED, MESH, layout, signature};

    /// Spec 06 case 27: layouts give their records' bytes; strides below a
    /// kind's least, kinds not run, strides and offsets off whole dwords
    /// and bytes past 32 bits are refused.
    #[test]
    fn layouts() {
        assert_eq!(layout(DRAW, 16, 4, 0, None), Some(64));
        assert_eq!(layout(INDEXED, 20, 4, 64, Some(128)), Some(80));
        assert_eq!(layout(DISPATCH, 12, 0, 0, None), Some(0));
        assert_eq!(layout(MESH, 16, 2, 8, None), Some(32));
        assert_eq!(layout(DRAW, 12, 1, 0, None), None);
        assert_eq!(layout(INDEXED, 16, 1, 0, None), None);
        assert_eq!(layout(DISPATCH, 8, 1, 0, None), None);
        assert_eq!(layout(MESH, 8, 1, 0, None), None);
        assert_eq!(layout(3, 16, 1, 0, None), None);
        assert_eq!(layout(DRAW, 18, 1, 0, None), None);
        assert_eq!(layout(DRAW, 16, 1, 2, None), None);
        assert_eq!(layout(DRAW, 16, 1, 0, Some(6)), None);
        assert_eq!(layout(INDEXED, 20, u32::MAX, 0, None), None);
    }

    /// The reference count `signature` holds: one taken and given back.
    fn references(signature: &ID3D12CommandSignature) -> u32 {
        let raw = signature.as_raw();
        let table = unsafe { raw.cast::<*const IUnknown_Vtbl>().read() };
        let table = unsafe { &*table };
        let added = unsafe { (table.AddRef)(raw) };
        let released = unsafe { (table.Release)(raw) };
        assert_eq!(added, released + 1);
        released
    }

    /// Spec 06 case 25: four threads asking for (draw, 16) and (dispatch,
    /// 12) get the same two signatures, apart and not null; 64 more
    /// lookups leave the reference counts as they were.
    #[test]
    fn shared_signatures() {
        let Some(host) = crate::host::host() else {
            return;
        };
        let device = host.device().clone();
        let asked: Vec<(usize, usize)> = (0..4)
            .map(|_| {
                let device = device.clone();
                std::thread::spawn(move || {
                    let draw = signature(&device, DRAW, 16).map(|made| made.as_raw().addr());
                    let dispatch =
                        signature(&device, DISPATCH, 12).map(|made| made.as_raw().addr());
                    (draw.unwrap_or(0), dispatch.unwrap_or(0))
                })
            })
            .map(|thread| thread.join().unwrap())
            .collect();
        let (draw, dispatch) = asked[0];
        assert!(draw != 0 && dispatch != 0 && draw != dispatch);
        assert!(asked.iter().all(|&pair| pair == (draw, dispatch)));
        let kept = signature(&device, DRAW, 16).unwrap();
        let before = references(kept);
        for _ in 0..64 {
            let _ = signature(&device, DRAW, 16);
        }
        assert_eq!(references(kept), before);
    }
}
