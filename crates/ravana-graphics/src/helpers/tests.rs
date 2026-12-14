//! Tests of the helper programs the build compiled: on Windows each one's
//! code is what Windows' own compiler gives its text, as the runtime
//! compiled it before; under the compatibility layer the runtime takes the
//! build's code.

use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE, D3D12CreateDevice, ID3D12Device,
    ID3D12PipelineState, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use super::{BUILT, TEXTS, built, code, taken, taken_code};

/// Each program the build compiled is what Windows' own compiler gives its
/// text and entry, the copy-back's without tables over a whole heap, and is
/// found by its text. Not under the compatibility layer, whose compiler is
/// another.
#[test]
fn the_build_compiles_as_windows_does() {
    if ravana_sys::layer::layered() {
        return;
    }
    for (program, text) in BUILT.iter().zip(TEXTS) {
        let windows = if program.unbounded {
            ravana_d3d::compile_hlsl(text, program.entry, program.target).unwrap()
        } else {
            crate::memory::compare::compiled().unwrap()
        };
        assert!(
            windows == program.code,
            "{} for {}",
            program.entry,
            program.target
        );
        assert_eq!(
            built(text, program.entry, program.target),
            Some(program.code)
        );
    }
}

/// Under the compatibility layer the runtime takes the build's code, unless
/// `RAVANA_LAYER_BUILT_PROGRAMS` is `0`; on Windows it takes none and
/// compiles. Asked on a thread that takes the process to run under the
/// layer.
#[test]
fn the_layer_takes_the_build() {
    let (program, text) = (&BUILT[0], TEXTS[0]);
    if !ravana_sys::layer::layered() {
        assert!(!taken());
        assert_eq!(taken_code(text, program.entry, program.target), None);
    }
    std::thread::spawn(move || {
        ravana_sys::layer::pretend(Some(true));
        let switch = std::env::var("RAVANA_LAYER_BUILT_PROGRAMS").as_deref() != Ok("0");
        assert_eq!(taken(), switch);
        if switch {
            let taken = taken_code(text, program.entry, program.target);
            assert_eq!(taken.as_deref(), Some(program.code));
            assert_eq!(
                code(text, program.entry, program.target).unwrap(),
                program.code
            );
        }
        ravana_sys::layer::pretend(None);
    })
    .join()
    .unwrap();
}

/// Whether the shader container `code` holds a part named `four`.
fn has_part(code: &[u8], four: [u8; 4]) -> bool {
    let word = |at: usize| {
        code.get(at..at + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u32::from_le_bytes)
            .and_then(|value| usize::try_from(value).ok())
    };
    let Some(count) = word(28) else {
        return false;
    };
    (0..count).any(|part| {
        word(32 + part * 4)
            .and_then(|offset| code.get(offset..offset + 4))
            .is_some_and(|name| name == four)
    })
}

/// A device for the programs: on WARP on Windows, on the first adapter
/// under the compatibility layer; none where none is made.
fn device() -> Option<ID3D12Device> {
    let factory: IDXGIFactory4 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok()?;
    let adapter: Option<IDXGIAdapter1> = if ravana_sys::layer::layered() {
        None
    } else {
        Some(unsafe { factory.EnumWarpAdapter() }.ok()?)
    };
    let adapter = adapter
        .map(|adapter| windows::core::Interface::cast::<windows::core::IUnknown>(&adapter))
        .transpose()
        .ok()?;
    let mut device: Option<ID3D12Device> = None;
    unsafe { D3D12CreateDevice(adapter.as_ref(), D3D_FEATURE_LEVEL_11_0, &raw mut device) }.ok()?;
    device
}

/// Every program the build compiled that holds a root signature in its
/// code, the part the compatibility layer's compiler leaves out, makes it
/// from that code alone, and each such compute program makes its pipeline
/// under it: on WARP on Windows and on the layer's adapter under the layer,
/// no compiler asked. The others take a sibling's root signature. Where no
/// device is made there is nothing to make.
#[test]
fn every_program_makes_its_pipeline() {
    let Some(device) = device() else {
        assert!(!ravana_sys::layer::layered() || std::env::var_os("RAVANA_LANE").is_none());
        return;
    };
    let mut signed = 0;
    for program in &BUILT {
        if !has_part(program.code, *b"RTS0") {
            continue;
        }
        let compute = program.target.starts_with("cs_");
        signed += 1;
        let made: windows::core::Result<ID3D12RootSignature> =
            unsafe { device.CreateRootSignature(0, program.code) };
        let signature = made
            .unwrap_or_else(|error| panic!("{} for {}: {error}", program.entry, program.target));
        if compute {
            let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: ManuallyDrop::new(Some(signature)),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: program.code.as_ptr().cast(),
                    BytecodeLength: program.code.len(),
                },
                ..Default::default()
            };
            let made: windows::core::Result<ID3D12PipelineState> =
                unsafe { device.CreateComputePipelineState(&raw const description) };
            drop(ManuallyDrop::into_inner(description.pRootSignature));
            if let Err(error) = made {
                panic!("{} for {}: {error}", program.entry, program.target);
            }
        }
    }
    assert!(signed > 0);
}
