//! Root signatures. On the PC every graphics pipeline shares one root
//! signature and every compute pipeline another: one root constant buffer
//! at `b0` per stage, which holds that stage's 256-byte context, with
//! resources and samplers taken from the heaps by index. Pixel programs
//! also have a table of the view heap at `u0` of each ordered space, which
//! the views their primitive-ordered sections write are taken through. The
//! game's own root signatures only say how its root arguments are laid
//! out.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_1, D3D12_ROOT_DESCRIPTOR_FLAG_NONE, D3D12_ROOT_DESCRIPTOR_TABLE1,
    D3D12_ROOT_DESCRIPTOR1, D3D12_ROOT_PARAMETER_TYPE_CBV,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER1, D3D12_ROOT_PARAMETER1_0,
    D3D12_ROOT_SIGNATURE_DESC1, D3D12_ROOT_SIGNATURE_FLAGS, D3D12_SHADER_VISIBILITY,
    D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_MESH, D3D12_SHADER_VISIBILITY_PIXEL,
    D3D12_SHADER_VISIBILITY_VERTEX, D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0, D3D12SerializeVersionedRootSignature, ID3D12Device,
    ID3D12RootSignature,
};

use ravana_shader::translate::{ORDERED_SPACE, ORDERED_SPACES};

use crate::signature::MAGIC;

/// The root parameter of a vertex program's context.
pub(crate) const VERTEX: u32 = 0;

/// The root parameter of a pixel program's context.
pub(crate) const PIXEL: u32 = 1;

/// The root parameter of a mesh program's context.
pub(crate) const MESH: u32 = 2;

/// The root parameter of a compute program's context.
pub(crate) const COMPUTE: u32 = 0;

/// The graphics root parameter of the table of ordered views.
pub(crate) const ORDERED: u32 = 3;

/// The graphics root signature's flags: input layouts allowed, hull,
/// domain, geometry and amplification programs denied root access, and
/// both heaps indexed directly.
pub(crate) const GRAPHICS_FLAGS: i32 = 0xD1D;

/// The compute root signature's flags: both heaps indexed directly.
pub(crate) const COMPUTE_FLAGS: i32 = 0xC00;

/// The PC's two root signatures.
#[derive(Debug)]
pub(crate) struct Roots {
    /// Every graphics pipeline's.
    pub(crate) graphics: ID3D12RootSignature,
    /// Every compute pipeline's.
    pub(crate) compute: ID3D12RootSignature,
}

impl Roots {
    /// Both root signatures on `device`.
    ///
    /// # Errors
    ///
    /// Returns the runtime's error when one is refused.
    pub(crate) fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        Ok(Self {
            graphics: make(
                device,
                &[
                    D3D12_SHADER_VISIBILITY_VERTEX,
                    D3D12_SHADER_VISIBILITY_PIXEL,
                    D3D12_SHADER_VISIBILITY_MESH,
                ],
                true,
                GRAPHICS_FLAGS,
            )?,
            compute: make(device, &[D3D12_SHADER_VISIBILITY_ALL], false, COMPUTE_FLAGS)?,
        })
    }
}

/// A root signature of one root constant buffer at `b0` per visibility in
/// `stages`, then, when `ordered`, the pixel programs' table of ordered
/// views, with `flags`.
///
/// # Errors
///
/// Returns the runtime's error when it is refused.
fn make(
    device: &ID3D12Device,
    stages: &[D3D12_SHADER_VISIBILITY],
    ordered: bool,
    flags: i32,
) -> windows::core::Result<ID3D12RootSignature> {
    let ranges = ravana_d3d::heap_views(ORDERED_SPACE, ORDERED_SPACES);
    let mut parameters: Vec<D3D12_ROOT_PARAMETER1> = stages
        .iter()
        .map(|&visibility| D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                    Flags: D3D12_ROOT_DESCRIPTOR_FLAG_NONE,
                },
            },
            ShaderVisibility: visibility,
        })
        .collect();
    if ordered {
        parameters.push(D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                    NumDescriptorRanges: u32::try_from(ranges.len()).unwrap_or(0),
                    pDescriptorRanges: ranges.as_ptr(),
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        });
    }
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: u32::try_from(parameters.len()).unwrap_or(0),
                pParameters: parameters.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: D3D12_ROOT_SIGNATURE_FLAGS(flags),
            },
        },
    };
    let mut blob: Option<ID3DBlob> = None;
    unsafe { D3D12SerializeVersionedRootSignature(&raw const desc, &raw mut blob, None) }?;
    let blob =
        blob.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
    let start = unsafe { blob.GetBufferPointer() }.cast::<u8>();
    let size = unsafe { blob.GetBufferSize() };
    let bytes = unsafe { std::slice::from_raw_parts(start, size) };
    unsafe { device.CreateRootSignature(0, bytes) }
}

/// The PC's root signatures, made the first time on its device; `None`
/// without one.
pub(crate) fn roots() -> Option<&'static Roots> {
    static ROOTS: OnceLock<Option<Roots>> = OnceLock::new();
    ROOTS
        .get_or_init(|| {
            let host = crate::host::host()?;
            Roots::new(host.device())
                .inspect_err(|error| {
                    tracing::error!(target: "pipelines", %error, "the PC refuses Ravana's root signatures");
                })
                .ok()
        })
        .as_ref()
}

/// How a console root parameter carries its arguments.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Param {
    /// 0 a descriptor table, 1 constants, 2 a constant buffer view, 3 a
    /// shader resource view, 4 an unordered access view.
    pub(crate) kind: u8,
    /// How many 32-bit constants it holds.
    pub(crate) constants: u8,
    /// Where its constants start in a list's pool of root constants.
    pub(crate) constant_base: u8,
}

/// The most root parameters a root signature holds.
const MOST_PARAMETERS: usize = 64;

/// A console root signature: how a list's root arguments are laid out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConsoleRoot {
    /// Its parameters.
    params: [Param; MOST_PARAMETERS],
    /// How many there are.
    count: u8,
}

impl ConsoleRoot {
    /// The layout of the root signature serialized as `blob`, Ravana's
    /// record of its description; `None` for anything else.
    pub(crate) fn parse(blob: &[u8]) -> Option<Self> {
        let word = |index: usize| crate::pipeline::state::word(blob, index * 4);
        if word(0)? != MAGIC {
            return None;
        }
        let count = usize::try_from(word(3)?).ok()?;
        if count > MOST_PARAMETERS {
            return None;
        }
        let mut params = [Param::default(); MOST_PARAMETERS];
        let mut at = 5;
        let mut base = 0_u32;
        for param in params.iter_mut().take(count) {
            let kind = word(at)?;
            let mut constants = 0;
            if kind == 0 {
                at += 6 * usize::try_from(word(at + 2)?).ok()?;
            } else if kind == 1 {
                constants = word(at + 4)?;
            }
            *param = Param {
                kind: u8::try_from(kind).ok()?,
                constants: u8::try_from(constants).ok()?,
                constant_base: u8::try_from(base).ok()?,
            };
            base = base.checked_add(constants)?;
            at += 5;
        }
        (base <= 64).then_some(Self {
            params,
            count: u8::try_from(count).ok()?,
        })
    }

    /// Parameter `slot`, if it has one.
    pub(crate) fn param(&self, slot: u8) -> Option<Param> {
        (slot < self.count).then(|| self.params[usize::from(slot)])
    }

    /// How many parameters it has.
    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        usize::from(self.count)
    }
}

#[cfg(test)]
mod tests {
    use super::{COMPUTE, ConsoleRoot, PIXEL, Param, Roots, VERTEX};
    use crate::signature::MAGIC;

    /// A record of a table of two ranges, four constants, a root constant
    /// buffer view and two more constants.
    fn record() -> Vec<u8> {
        let words: Vec<u32> = [
            vec![MAGIC, 2, 0, 4, 0],
            vec![0, 0, 2, 0, 0],
            vec![0; 12],
            vec![1, 5, 0, 0, 4],
            vec![2, 0, 1, 0, 0],
            vec![1, 1, 2, 0, 2],
        ]
        .concat();
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    /// Constants find their place in the pool after earlier constants;
    /// other records are refused.
    #[test]
    fn reads_console_roots() {
        let root = ConsoleRoot::parse(&record()).unwrap();
        assert_eq!(root.count(), 4);
        assert_eq!(root.param(0).map(|param| param.kind), Some(0));
        assert_eq!(
            root.param(1),
            Some(Param {
                kind: 1,
                constants: 4,
                constant_base: 0
            })
        );
        assert_eq!(root.param(2).map(|param| param.kind), Some(2));
        assert_eq!(root.param(3).map(|param| param.constant_base), Some(4));
        assert_eq!(root.param(4), None);
        assert!(ConsoleRoot::parse(&record()[..40]).is_none());
        assert!(ConsoleRoot::parse(b"DXBC").is_none());
    }

    /// The PC makes both root signatures.
    #[test]
    fn makes_host_roots() {
        let Some(host) = crate::host::card() else {
            return;
        };
        assert!(Roots::new(host.device()).is_ok());
        assert_eq!((VERTEX, PIXEL, COMPUTE), (0, 1, 0));
    }
}
