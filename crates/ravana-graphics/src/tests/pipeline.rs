//! Spec 09 3.1 to 3.3 for the pipeline objects made early: each creation
//! form hands out a pipeline holding its root signature and the shaders
//! of its stages, shaders shared by their bytes, with values of its own.

use std::ffi::c_void;
use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::{ID3D12Object, ID3D12PipelineState};
use windows::core::{GUID, Interface};

use super::{ask, method};
use crate::object::{E_INVALIDARG, E_NOINTERFACE, Object, S_OK};
use crate::pipeline::{
    Bytecode, ComputeHead, GraphicsHead, Pipeline, StreamHead, create_compute, create_compute_x,
    create_graphics, create_stream, intern,
};

/// A method taking only the object and giving a count.
type Count = unsafe extern "system" fn(*mut c_void) -> u32;

/// Releases the object at `this` once: the references left.
fn release(this: *mut c_void) -> u32 {
    let call: Count = unsafe { method(this, 0x10) };
    unsafe { call(this) }
}

/// The container `bytes` as the title describes it.
fn code(bytes: &[u8]) -> Bytecode {
    Bytecode {
        at: bytes.as_ptr(),
        length: bytes.len(),
    }
}

/// No container.
const NONE: Bytecode = Bytecode {
    at: std::ptr::null(),
    length: 0,
};

/// The stages of the pipeline at `this`: each stage and short hash.
fn stages(this: *mut c_void) -> Vec<(&'static str, String)> {
    let pipeline = unsafe { Object::<Pipeline>::state(this) };
    pipeline
        .stages()
        .iter()
        .map(|shader| (shader.stage, shader.short.clone()))
        .collect()
}

/// The compute forms, plain and with the console's extensions, intern
/// their container; the same bytes give the same shader; no description
/// is invalid.
#[test]
fn compute_pipelines() {
    let container = [0x5D_u8; 48];
    let head = ComputeHead {
        root: 0x7071,
        stage: code(&container),
    };
    let id = ID3D12PipelineState::IID;
    let null = std::ptr::null_mut();
    let mut first = null;
    let made = unsafe { create_compute(null, &raw const head, &raw const id, &raw mut first) };
    assert_eq!(made, S_OK);
    let mut second = null;
    let extensions = [0_u32; 4];
    let made = unsafe {
        create_compute_x(
            null,
            &raw const head,
            1,
            extensions.as_ptr().cast(),
            &raw const id,
            &raw mut second,
        )
    };
    assert_eq!(made, S_OK);
    let short = blake3::hash(&container).to_hex()[..16].to_string();
    assert_eq!(stages(first), [("compute", short.clone())]);
    assert_eq!(stages(second), [("compute", short)]);
    let one = unsafe { Object::<Pipeline>::state(first) };
    let two = unsafe { Object::<Pipeline>::state(second) };
    assert!(Arc::ptr_eq(&one.stages()[0], &two.stages()[0]));
    assert_eq!(one.root(), 0x7071);
    assert!(one.first_bind());
    assert!(!one.first_bind());
    let refused = unsafe { create_compute(null, std::ptr::null(), &raw const id, &raw mut first) };
    assert_eq!(refused, E_INVALIDARG);
    assert_eq!(release(first), 0);
    assert_eq!(release(second), 0);
}

/// The plain graphics form interns its five containers in stage order,
/// leaving out the missing ones; the object answers its interfaces and
/// refuses others.
#[test]
fn graphics_pipelines() {
    let vertex = [1_u8, 2, 3, 4];
    let pixel = [9_u8; 20];
    let head = GraphicsHead {
        root: 0x7072,
        stages: [code(&vertex), code(&pixel), NONE, NONE, NONE],
    };
    let id = ID3D12PipelineState::IID;
    let null = std::ptr::null_mut();
    let mut made_out = null;
    let made = unsafe { create_graphics(null, &raw const head, &raw const id, &raw mut made_out) };
    assert_eq!(made, S_OK);
    let names: Vec<&str> = stages(made_out).iter().map(|&(stage, _)| stage).collect();
    assert_eq!(names, ["vertex", "pixel"]);
    assert_eq!(ask(made_out, 0, &ID3D12Object::IID), (S_OK, made_out));
    let other = GUID::from_u128(0x0bad_f00d_0000_0000_0000_0000_0000_0001);
    assert_eq!(ask(made_out, 0, &other).0, E_NOINTERFACE);
    assert_eq!((release(made_out), release(made_out)), (1, 0));
}

/// The stream form walks its parts: the root signature, the shader parts
/// and parts it only passes over; a part of a type not known ends the
/// walk with what came before; no stream is invalid.
#[test]
fn stream_pipelines() {
    let mesh = [0x6E_u8; 32];
    let pixel = [0x70_u8; 24];
    let late = [0x11_u8; 8];
    let mut stream = Vec::<u8>::new();
    let mut part = |kind: u32, body: &[u8], size: usize| {
        let mut bytes = vec![0_u8; size];
        bytes[..4].copy_from_slice(&kind.to_le_bytes());
        bytes[8..8 + body.len()].copy_from_slice(body);
        stream.extend_from_slice(&bytes);
    };
    let pair = |bytes: &[u8]| {
        let mut body = Vec::new();
        body.extend_from_slice(&(bytes.as_ptr().expose_provenance() as u64).to_le_bytes());
        body.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        body
    };
    part(0, &0x7073_u64.to_le_bytes(), 16);
    part(24, &pair(&mesh), 24);
    part(10, &[0; 8], 48);
    part(2, &pair(&pixel), 24);
    part(31, &[], 16);
    part(1, &pair(&late), 24);
    let head = StreamHead {
        size: stream.len(),
        at: stream.as_ptr(),
    };
    let id = ID3D12PipelineState::IID;
    let null = std::ptr::null_mut();
    let mut out = null;
    let made = unsafe { create_stream(null, &raw const head, &raw const id, &raw mut out) };
    assert_eq!(made, S_OK);
    let names: Vec<&str> = stages(out).iter().map(|&(stage, _)| stage).collect();
    assert_eq!(names, ["mesh", "pixel"]);
    assert_eq!(unsafe { Object::<Pipeline>::state(out) }.root(), 0x7073);
    assert_eq!(release(out), 0);
    let empty = StreamHead {
        size: 64,
        at: std::ptr::null(),
    };
    let refused = unsafe { create_stream(null, &raw const empty, &raw const id, &raw mut out) };
    assert_eq!(refused, E_INVALIDARG);
    assert_eq!(intern("pixel", &pixel).short, stages_short(&pixel));
}

/// The short hash of `bytes`.
fn stages_short(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex()[..16].to_string()
}

/// `(word, word, blob out)`, pipeline slot 11.
type WaveScratch = unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32;

/// A blob's `GetBufferPointer` or `GetBufferSize`, by its slot.
type BlobRead<T> = unsafe extern "system" fn(*mut c_void) -> T;

/// Pipeline slot 11 (0x58), as a caller sizing a scratch ring by it calls
/// it after naming the pipeline: a blob of 64 bytes answering to the
/// blob's id, whose first dword tells no scratch for a wave, the rest
/// zeros, freed at its one release; no room is `E_POINTER`.
#[test]
fn pipelines_tell_no_wave_scratch() {
    let container = [0x3C_u8; 40];
    let head = ComputeHead {
        root: 0x7072,
        stage: code(&container),
    };
    let id = ID3D12PipelineState::IID;
    let null = std::ptr::null_mut();
    let mut pipeline = null;
    let made = unsafe { create_compute(null, &raw const head, &raw const id, &raw mut pipeline) };
    assert_eq!(made, S_OK);
    let scratch: WaveScratch = unsafe { method(pipeline, 0x58) };
    let mut blob = null;
    assert_eq!(unsafe { scratch(pipeline, 0, 0, &raw mut blob) }, S_OK);
    assert!(!blob.is_null());
    let blob_id = windows::Win32::Graphics::Direct3D::ID3DBlob::IID;
    assert_eq!(ask(blob, 0, &blob_id), (S_OK, blob));
    assert_eq!(release(blob), 1);
    let pointer: BlobRead<*const u32> = unsafe { method(blob, 0x18) };
    let size: BlobRead<usize> = unsafe { method(blob, 0x20) };
    let first = unsafe { pointer(blob) };
    let words = unsafe { std::slice::from_raw_parts(first, 16) };
    assert_eq!(words, [0; 16]);
    assert_eq!(unsafe { size(blob) }, 64);
    assert_eq!(release(blob), 0);
    assert_eq!(
        unsafe { scratch(pipeline, 0, 0, std::ptr::null_mut()) },
        crate::object::E_POINTER
    );
    assert_eq!(release(pipeline), 0);
}
