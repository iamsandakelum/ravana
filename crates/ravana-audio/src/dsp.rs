//! The console's audio DSP (`chad.dll`): streams that convolve blocks of
//! float samples with an impulse response (reverb, and speakers in the
//! world), or run other block transforms. A game connects once, activates
//! streams, and submits one command per block. Activation hands back a
//! status block whose second word is the ticket of the last completed
//! command and whose fourth is its result; the game checks it a block later.
//! Mono convolutions of 1024-frame blocks are worked out ([`convolve`]);
//! other work gives silence.
//!
//! Convolution blocks run on the audio workers ([`crate::workers`]). A block
//! completes when its worker has written the output: the result is stored,
//! then the completed ticket. Blocks that complete more than one block
//! length after submission are counted as late. With
//! `RAVANA_AUDIO_WORKERS=0`, and for silent streams, a block completes as it
//! is submitted.

mod convolve;

use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::stats::{self, Kind};
use crate::{E_FAIL, E_INVALIDARG, E_OUTOFMEMORY, E_POINTER, S_OK, workers};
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

/// The sample rate the DSP's blocks are timed at.
const RATE: u64 = 48_000;

/// How long a deactivation waits for blocks still running.
const DRAIN: Duration = Duration::from_secs(5);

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

/// The status block the stream's owner polls. The workers write it, so its
/// words are atomics; the layout is the console's four 32-bit words.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct Status {
    /// Tickets handed out.
    submitted: AtomicU32,
    /// The last completed ticket.
    completed: AtomicU32,
    /// Unused.
    reserved: AtomicU32,
    /// The last completed command's result.
    result: AtomicI32,
}

impl Status {
    /// Records the block of `ticket` as completed with `result`: the result
    /// first, then the ticket.
    fn complete(&self, ticket: u32, result: i32) {
        self.result.store(result, Ordering::Relaxed);
        self.completed.store(ticket, Ordering::Release);
    }
}

/// An address the workers keep: a status block or the game's output block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place(usize);

impl Place {
    /// The address of `pointer`.
    fn of<T>(pointer: *const T) -> Self {
        Self(pointer.expose_provenance())
    }

    /// The address as a pointer.
    fn pointer<T>(self) -> *mut T {
        std::ptr::with_exposed_provenance_mut(self.0)
    }
}

/// A convolution stream's work, shared with the workers.
#[derive(Debug)]
struct Convolution {
    /// The convolution, used by one block at a time.
    convolver: Mutex<Convolver>,
    /// The stream's status block, which outlives every block of its own.
    status: Place,
    /// Blocks submitted and not yet completed.
    running: AtomicUsize,
}

impl Convolution {
    /// Convolves `input`, ramps it by `gains` and writes it to `output`; an
    /// input of none writes silence, an output of none writes nothing.
    ///
    /// # Safety
    ///
    /// `output` is none or the game's output block of [`BLOCK`] floats.
    unsafe fn work(&self, input: Option<&[f32; BLOCK]>, output: Place, gains: [f32; 2]) {
        let target = output.pointer::<f32>();
        if target.is_null() {
            return;
        }
        let Some(input) = input else {
            unsafe { target.write_bytes(0, BLOCK) };
            return;
        };
        let mut block = [0.0_f32; BLOCK];
        self.convolver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .process(input, &mut block, GAIN);
        ramp(&mut block, gains);
        unsafe {
            std::ptr::copy_nonoverlapping(
                block.as_ptr().cast::<u8>(),
                target.cast::<u8>(),
                size_of_val(&block),
            );
        }
    }

    /// The stream's status block.
    fn status(&self) -> &Status {
        unsafe { &*self.status.pointer::<Status>() }
    }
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
    convolution: Option<Arc<Convolution>>,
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
    let block = Box::new(Status {
        submitted: AtomicU32::new(0),
        completed: AtomicU32::new(0),
        reserved: AtomicU32::new(0),
        result: AtomicI32::new(S_OK),
    });
    let convolution = convolver.map(|convolver| {
        Arc::new(Convolution {
            convolver: Mutex::new(convolver),
            status: Place::of(&raw const *block),
            running: AtomicUsize::new(0),
        })
    });
    let made = Box::new(Stream {
        dsp,
        frames: desc.frames,
        channels: desc.channels,
        status: block,
        convolution,
    });
    unsafe { status.write(&raw const *made.status) };
    unsafe { stream.write(Box::into_raw(made)) };
    S_OK
}

/// `XDspDeactivate(stream)`. Waits up to [`DRAIN`] for blocks still
/// running. If some are still running after that, the stream is kept, so
/// no late write lands in freed memory.
///
/// # Safety
///
/// `stream` is null or a stream, deactivated once.
pub(crate) unsafe extern "system" fn deactivate(stream: *mut Stream) -> i32 {
    if stream.is_null() {
        return E_INVALIDARG;
    }
    let stream = unsafe { Box::from_raw(stream) };
    let started = Instant::now();
    let running = |stream: &Stream| {
        stream
            .convolution
            .as_ref()
            .is_some_and(|convolution| convolution.running.load(Ordering::Acquire) > 0)
    };
    while running(&stream) && started.elapsed() < DRAIN {
        std::thread::sleep(Duration::from_millis(1));
    }
    {
        let connection = unsafe { &*stream.dsp };
        let mut active = connection
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *active = active.saturating_sub(1);
    }
    stats::dsp_stream(false);
    if running(&stream) {
        tracing::warn!(target: "audio", "audio DSP blocks were still running at deactivation; the stream is kept");
        std::mem::forget(stream);
    }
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

/// `XDspSubmitCommand(stream, command, ticket out)`. A convolution block
/// goes to the stream's worker lane and completes when it is written; any
/// other block completes at once.
///
/// # Safety
///
/// `stream` is null or a stream; `command` is null or the game's command
/// whose output holds one block; `ticket` is null or room for a value. The
/// game keeps the output block until the block's ticket completes.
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
    let next = stream
        .status
        .submitted
        .load(Ordering::Relaxed)
        .wrapping_add(1);
    stream.status.submitted.store(next, Ordering::Relaxed);
    if !ticket.is_null() {
        unsafe { ticket.write(next) };
    }
    let input = (!command.input.is_null()).then(|| {
        let mut block = Box::new([0.0_f32; BLOCK]);
        unsafe {
            std::ptr::copy_nonoverlapping(
                command.input.cast::<u8>(),
                block.as_mut_ptr().cast::<u8>(),
                size_of_val(&*block),
            );
        }
        block
    });
    let output = Place::of(command.output);
    let gains = command.gains;
    match stream.convolution.as_ref() {
        Some(convolution) if workers::on() => {
            let convolution = Arc::clone(convolution);
            let length = Duration::from_micros(u64::from(stream.frames) * 1_000_000 / RATE);
            let submitted = Instant::now();
            convolution.running.fetch_add(1, Ordering::AcqRel);
            let key = Arc::as_ptr(&convolution).addr() / 64;
            workers::run(
                key,
                Box::new(move || {
                    let worked = std::panic::catch_unwind(AssertUnwindSafe(|| unsafe {
                        convolution.work(input.as_deref(), output, gains);
                    }));
                    let result = if worked.is_ok() { S_OK } else { E_FAIL };
                    convolution.status().complete(next, result);
                    if submitted.elapsed() > length {
                        workers::late();
                    }
                    convolution.running.fetch_sub(1, Ordering::AcqRel);
                }),
            );
        }
        Some(convolution) => {
            unsafe { convolution.work(input.as_deref(), output, gains) };
            stream.status.complete(next, S_OK);
        }
        None => {
            if !command.output.is_null() {
                let samples = stream.frames as usize * stream.channels as usize;
                unsafe { command.output.write_bytes(0, samples) };
            }
            stream.status.complete(next, S_OK);
        }
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use super::convolve::{BLOCK, layout};
    use super::{
        CONVOLUTION, Command, GAIN, Status, StreamDesc, activate, connect, deactivate, disconnect,
        submit,
    };

    /// Waits up to ten seconds for `status` to show `ticket` completed.
    fn wait_for(status: *const Status, ticket: u32) {
        let started = Instant::now();
        let status = unsafe { &*status };
        while status.completed.load(Ordering::Acquire) != ticket {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "ticket {ticket}"
            );
            std::thread::yield_now();
        }
        assert_eq!(status.result.load(Ordering::Relaxed), 0);
    }

    /// A mono convolution stream works out what the game submits: a
    /// response of one sample, a half, two samples late, then a block
    /// scaled down to nothing across it. Each block completes on its own
    /// ticket.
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
        wait_for(status, ticket);
        for n in 2..BLOCK {
            let want = input[n - 2] * 0.5 * GAIN;
            assert!((output[n] - want).abs() < 1e-4, "sample {n}");
        }
        command.gains = [1.0, 0.0];
        assert_eq!(
            unsafe { submit(stream, &raw const command, &raw mut ticket) },
            0
        );
        wait_for(status, ticket);
        for n in 2..BLOCK {
            let scale = 1.0 - f32::from(u16::try_from(n).unwrap()) / 1024.0;
            let want = input[n - 2] * 0.5 * GAIN * scale;
            assert!((output[n] - want).abs() < 1e-3, "sample {n}");
        }
        assert_eq!(unsafe { deactivate(stream) }, 0);
        assert_eq!(unsafe { disconnect(dsp) }, 0);
    }
}
