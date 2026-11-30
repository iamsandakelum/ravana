//! The console's audio DSP (`chad.dll`): streams that convolve blocks of
//! float samples with an impulse response (reverb, and speakers in the
//! world), or run other block transforms. A game connects once, activates
//! streams, and submits one command per block. Activation hands back a
//! status block whose second word is the ticket of the last completed
//! command and whose fourth is its result; the game checks it a block later.
//! Commands complete as they are submitted. Mono convolutions of 1024-frame
//! blocks are worked out ([`convolve`]); other work gives silence.

mod convolve;

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use crate::stats::{self, Kind};
use crate::{E_INVALIDARG, E_OUTOFMEMORY, E_POINTER, S_OK};
use convolve::{BLOCK, Convolver};

/// Kind: convolution.
const CONVOLUTION: u32 = 1;

/// Options that need a stereo stream.
const STEREO_OPTIONS: u32 = 2 | 8;

/// An option a convolution refuses.
const NOT_FOR_CONVOLUTION: u32 = 4;

/// What worked-out convolutions are scaled by besides the inverse
/// transform's 1/2048, which leaves televisions and phone calls quiet next
/// to the rest of the mix; the hardware's own scale is not known.
const GAIN: f32 = 2.0;

/// A connection.
#[derive(Debug)]
pub(crate) struct Dsp {
    /// Streams it may have active.
    max_streams: u32,
    /// Streams active.
    active: Mutex<u32>,
}

/// What activation describes.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct StreamDesc {
    /// The kind of work.
    kind: u32,
    /// Options.
    options: u32,
    /// Frames per block.
    frames: u32,
    /// Channels.
    channels: u32,
    /// Floats of the impulse response.
    response_floats: u32,
    /// The impulse response, in the coprocessor's layout.
    response: *const f32,
}

/// The status block the stream's owner polls.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct Status {
    /// Tickets handed out.
    submitted: u32,
    /// The last completed ticket.
    completed: u32,
    /// Unused.
    reserved: u32,
    /// The last completed command's result.
    result: i32,
}

/// An active stream.
#[derive(Debug)]
pub(crate) struct Stream {
    /// Its connection.
    dsp: *mut Dsp,
    /// Frames per block.
    frames: u32,
    /// Channels.
    channels: u32,
    /// The status block, at a fixed address while the stream lives.
    status: Box<Status>,
    /// The convolution worked out for the stream, when it is one Ravana
    /// works out.
    convolver: Option<Convolver>,
}

/// One block of work.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct Command {
    /// Gains ramped across the block.
    gains: [f32; 2],
    /// The input block.
    input: *const f32,
    /// The output block.
    output: *mut f32,
    /// Unused.
    reserved: u64,
}

/// `XDspConnectWithMaximumStreamLimit(memory, bytes, response seconds,
/// streams, channels, connection out)`.
///
/// # Safety
///
/// `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn connect(
    memory: *mut c_void,
    length: u32,
    response_seconds: u32,
    max_streams: u32,
    max_channels: u32,
    out: *mut *mut Dsp,
) -> i32 {
    if memory.is_null()
        || !(0x1_0000..=0x1F40_0000).contains(&length)
        || response_seconds > 0x80
        || max_streams > 0x100
        || max_channels > 2
    {
        return E_INVALIDARG;
    }
    if out.is_null() {
        return E_POINTER;
    }
    tracing::debug!(target: "audio", length, response_seconds, max_streams, max_channels, "audio DSP connected");
    let dsp = Box::new(Dsp {
        max_streams,
        active: Mutex::new(0),
    });
    unsafe { out.write(Box::into_raw(dsp)) };
    S_OK
}

/// `XDspDisconnect(connection)`.
///
/// # Safety
///
/// `dsp` is null or a connection, disconnected once after its streams.
pub(crate) unsafe extern "system" fn disconnect(dsp: *mut Dsp) -> i32 {
    if dsp.is_null() {
        return E_INVALIDARG;
    }
    drop(unsafe { Box::from_raw(dsp) });
    S_OK
}

/// Whether `desc` describes work the DSP does.
fn valid(desc: &StreamDesc) -> bool {
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    let shape = if kind == CONVOLUTION {
        (1..=2).contains(&channels)
            && matches!(frames, 0x200 | 0x400)
            && options & NOT_FOR_CONVOLUTION == 0
    } else {
        channels == 1 && matches!(frames, 0x200 | 0x400 | 0x800)
    };
    shape && (options & STEREO_OPTIONS == 0 || channels == 2)
}

/// `XDspActivate(connection, description, status out, stream out)`.
///
/// # Safety
///
/// The pointers are null or the game's description and room for pointers.
pub(crate) unsafe extern "system" fn activate(
    dsp: *mut Dsp,
    desc: *const StreamDesc,
    status: *mut *const Status,
    stream: *mut *mut Stream,
) -> i32 {
    if status.is_null() || stream.is_null() {
        return E_POINTER;
    }
    if dsp.is_null() || desc.is_null() {
        return E_INVALIDARG;
    }
    let desc = unsafe { desc.read_unaligned() };
    if !valid(&desc) {
        return E_INVALIDARG;
    }
    {
        let connection = unsafe { &*dsp };
        let mut active = connection
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *active >= connection.max_streams {
            return E_OUTOFMEMORY;
        }
        *active += 1;
    }
    stats::dsp_stream(true);
    let (kind, options, frames, channels, floats) = (
        desc.kind,
        desc.options,
        desc.frames,
        desc.channels,
        desc.response_floats,
    );
    let response = desc.response;
    let convolver =
        (kind == CONVOLUTION && channels == 1 && frames as usize == BLOCK && !response.is_null())
            .then(|| unsafe { std::slice::from_raw_parts(response, floats as usize) })
            .and_then(Convolver::new);
    let worked_out = convolver.is_some();
    tracing::debug!(target: "audio", kind, options, frames, channels, floats, worked_out, "audio DSP stream opened");
    let made = Box::new(Stream {
        dsp,
        frames: desc.frames,
        channels: desc.channels,
        status: Box::new(Status {
            submitted: 0,
            completed: 0,
            reserved: 0,
            result: S_OK,
        }),
        convolver,
    });
    unsafe { status.write(&raw const *made.status) };
    unsafe { stream.write(Box::into_raw(made)) };
    S_OK
}

/// `XDspDeactivate(stream)`.
///
/// # Safety
///
/// `stream` is null or a stream, deactivated once.
pub(crate) unsafe extern "system" fn deactivate(stream: *mut Stream) -> i32 {
    if stream.is_null() {
        return E_INVALIDARG;
    }
    let stream = unsafe { Box::from_raw(stream) };
    let connection = unsafe { &*stream.dsp };
    let mut active = connection
        .active
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *active = active.saturating_sub(1);
    stats::dsp_stream(false);
    S_OK
}

/// `block` scaled from `gains[0]` at its first frame toward `gains[1]`.
#[expect(
    clippy::cast_precision_loss,
    reason = "frame numbers within a block are small"
)]
fn ramp(block: &mut [f32; BLOCK], [first, last]: [f32; 2]) {
    if (first, last) == (1.0, 1.0) {
        return;
    }
    let step = (last - first) / BLOCK as f32;
    for (frame, sample) in block.iter_mut().enumerate() {
        *sample *= first + frame as f32 * step;
    }
}

/// `XDspSubmitCommand(stream, command, ticket out)`: completes at once.
///
/// # Safety
///
/// `stream` is null or a stream; `command` is null or the game's command
/// whose output holds one block; `ticket` is null or room for a value.
pub(crate) unsafe extern "system" fn submit(
    stream: *mut Stream,
    command: *const Command,
    ticket: *mut u32,
) -> i32 {
    if stream.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    let _timing = stats::time(Kind::Dsp);
    let stream = unsafe { &mut *stream };
    let command = unsafe { command.read_unaligned() };
    if !command.output.is_null() {
        let samples = stream.frames as usize * stream.channels as usize;
        match stream.convolver.as_mut() {
            Some(convolver) if !command.input.is_null() => {
                let mut input = [0.0_f32; BLOCK];
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        command.input.cast::<u8>(),
                        input.as_mut_ptr().cast::<u8>(),
                        size_of_val(&input),
                    );
                }
                let mut output = [0.0_f32; BLOCK];
                convolver.process(&input, &mut output, GAIN);
                ramp(&mut output, command.gains);
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        output.as_ptr().cast::<u8>(),
                        command.output.cast::<u8>(),
                        size_of_val(&output),
                    );
                }
            }
            _ => unsafe { command.output.write_bytes(0, samples) },
        }
    }
    let next = stream.status.submitted.wrapping_add(1);
    let submitted = &raw mut stream.status.submitted;
    let result = &raw mut stream.status.result;
    let completed = &raw mut stream.status.completed;
    unsafe { submitted.write_volatile(next) };
    unsafe { result.write_volatile(S_OK) };
    unsafe { completed.write_volatile(next) };
    if !ticket.is_null() {
        unsafe { ticket.write(next) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::convolve::{BLOCK, layout};
    use super::{
        CONVOLUTION, Command, GAIN, Status, StreamDesc, activate, connect, deactivate, disconnect,
        submit,
    };

    /// A mono convolution stream works out what the game submits: a
    /// response of one sample, a half, two samples late, then a block
    /// scaled down to nothing across it.
    #[test]
    fn convolves_blocks() {
        let mut memory = vec![0_u8; 0x10_0000];
        let mut dsp = std::ptr::null_mut();
        let made = unsafe {
            connect(
                memory.as_mut_ptr().cast(),
                0x10_0000,
                24,
                0x80,
                1,
                &raw mut dsp,
            )
        };
        assert_eq!(made, 0);
        let response = layout(&[0.0, 0.0, 0.5]);
        let desc = StreamDesc {
            kind: CONVOLUTION,
            options: 0,
            frames: 0x400,
            channels: 1,
            response_floats: u32::try_from(response.len()).unwrap(),
            response: response.as_ptr(),
        };
        let mut status: *const Status = std::ptr::null();
        let mut stream = std::ptr::null_mut();
        assert_eq!(
            unsafe { activate(dsp, &raw const desc, &raw mut status, &raw mut stream) },
            0
        );
        let input: Vec<f32> = (0..BLOCK)
            .map(|i| f32::from(u8::try_from(i % 7).unwrap()) / 7.0)
            .collect();
        let mut output = vec![0.0_f32; BLOCK];
        let mut command = Command {
            gains: [1.0, 1.0],
            input: input.as_ptr(),
            output: output.as_mut_ptr(),
            reserved: 0,
        };
        let mut ticket = 0;
        assert_eq!(
            unsafe { submit(stream, &raw const command, &raw mut ticket) },
            0
        );
        assert_eq!(unsafe { (*status).completed }, ticket);
        for n in 2..BLOCK {
            let want = input[n - 2] * 0.5 * GAIN;
            assert!((output[n] - want).abs() < 1e-4, "sample {n}");
        }
        command.gains = [1.0, 0.0];
        assert_eq!(
            unsafe { submit(stream, &raw const command, &raw mut ticket) },
            0
        );
        for n in 2..BLOCK {
            let scale = 1.0 - f32::from(u16::try_from(n).unwrap()) / 1024.0;
            let want = input[n - 2] * 0.5 * GAIN * scale;
            assert!((output[n] - want).abs() < 1e-3, "sample {n}");
        }
        assert_eq!(unsafe { deactivate(stream) }, 0);
        assert_eq!(unsafe { disconnect(dsp) }, 0);
    }
}
