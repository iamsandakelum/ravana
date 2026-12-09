//! The console's audio decoder (`xapu.dll`): Opus packets in, float samples
//! out, and its sample-rate converter, whose pitch ramps toward a target. A
//! game connects once for one kind of processing, gets memory for its
//! packets and output, queues commands per stream and dequeues one result
//! per command.
//!
//! Commands run on the audio workers ([`crate::workers`]), each stream's in
//! the order the game queued them. Results come out in command order. A
//! result stays pending until its command and every earlier one are done.
//! The result event is set once a signalled command's result can be
//! dequeued. With `RAVANA_AUDIO_WORKERS=0`, each command runs while the game
//! queues it, as before.

use std::alloc::Layout;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use opus_pure::OpusDecoder;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};

use crate::stats::{self, Kind};
use crate::{E_FAIL, E_INVALIDARG, E_NOTIMPL, E_OUTOFMEMORY, S_OK, workers};

/// The stream's command queue is full.
const QUEUE_FULL: i32 = 0x8AC8_1000_u32.cast_signed();

/// No result is ready yet.
const PENDING: i32 = 0x8AC8_1001_u32.cast_signed();

/// The command is unknown.
const INVALID_COMMAND: i32 = 0x8AC8_1002_u32.cast_signed();

/// The stream does not exist or is not active.
const INVALID_STREAM: i32 = 0x8AC8_1003_u32.cast_signed();

/// The stream is active already.
const ALREADY_ACTIVE: i32 = 0x8AC8_1005_u32.cast_signed();

/// The packet did not decode.
const BAD_PACKET: i32 = 0x8AC8_1008_u32.cast_signed();

/// Processing: decode Opus.
const DECODE: u32 = 1;

/// Processing: decode Opus, then convert.
const DECODE_CONVERT: u32 = 2;

/// Processing: convert float samples.
const CONVERT: u32 = 3;

/// Command: activate a stream.
const ACTIVATE: u32 = 1;

/// Command: deactivate a stream.
const DEACTIVATE: u32 = 2;

/// Command: process a packet or a run of samples.
const PROCESS: u32 = 3;

/// Command: only a notification.
const NOTIFY: u32 = 4;

/// Command: reset a stream.
const RESET: u32 = 5;

/// Command option: signal the connection's event when the result is ready.
const SIGNAL: u32 = 1;

/// Command option: give out converted samples without waiting for a whole
/// output.
const FLUSH: u32 = 2;

/// Command option, with a reset: the decoder only.
const RESET_DECODER: u32 = 4;

/// Connect option: stereo input comes as two runs.
const DEINTERLEAVED_INPUT: u32 = 2;

/// Connect option: stereo output goes out as two runs.
const DEINTERLEAVED_OUTPUT: u32 = 4;

/// Connect option: make an event signalled for results.
const RESULT_EVENT: u32 = 8;

/// Result state: output is ready.
const OUTPUT_READY: u32 = 1;

/// Result state: more input is needed.
const NEED_MORE_INPUT: u32 = 2;

/// Result state: more output can be had.
const MORE_OUTPUT: u32 = 4;

/// The longest Opus packet in samples per channel at 48 kHz (120 ms).
const MAX_FRAMES: usize = 5760;

/// The pitches the converter takes: 1/8 to 8.
const PITCHES: (f32, f32) = (0.125, 8.0);

/// How long a disconnect waits for commands still running.
const DRAIN: Duration = Duration::from_secs(5);

/// What a connection is for.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConnectInput {
    /// The processing kind.
    process: u32,
    /// Streams.
    streams: u32,
    /// Commands each stream may have queued.
    commands_per_stream: u32,
    /// Bytes of memory wanted for packets and output.
    memory: u32,
    /// Frames of each converted output.
    frames_per_output: u32,
    /// Connect options.
    options: u32,
}

/// What a connection gives back.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct ConnectOutput {
    /// The memory for packets and output.
    memory: *mut c_void,
    /// The result event, when asked for.
    event: HANDLE,
}

/// What every command starts with and its result repeats.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct CommandId {
    /// The command.
    kind: u32,
    /// The stream.
    stream: u32,
    /// The game's sequence number.
    sequence: u32,
    /// Command options.
    options: u32,
    /// The game's own value.
    context: u64,
}

/// An activate command.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
struct Activate {
    /// The id.
    id: CommandId,
    /// Channels: 1 or 2.
    channels: u32,
    /// Bytes of codec setup.
    setup_length: u32,
    /// Codec setup.
    setup: *const c_void,
    /// The converter's first pitch.
    start_pitch: f32,
    /// Bytes of processing memory.
    processing_length: u32,
    /// Processing memory.
    processing: *mut c_void,
}

/// A process command.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
struct Process {
    /// The id.
    id: CommandId,
    /// How fast the pitch moves, per output frame.
    pitch_ramp: f32,
    /// The pitch to move toward.
    target_pitch: f32,
    /// The first decoded frame to keep.
    first_frame: u32,
    /// The most decoded frames to keep.
    frame_count: u32,
    /// Bytes of input.
    input_length: u32,
    /// The input: a packet or float samples.
    input: *const u8,
    /// Bytes of room for output.
    output_length: u32,
    /// The output.
    output: *mut u8,
}

/// A command's result.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct ApuResult {
    /// The command's id.
    id: CommandId,
    /// What is ready and needed.
    state: u32,
    /// Counts behind the state, as four 16-bit numbers.
    state_data: u64,
    /// Microseconds the command took.
    microseconds: u64,
    /// The outcome.
    error: i32,
    /// Frames written.
    frames: u32,
    /// Bytes written.
    output_length: u32,
    /// The output.
    output: *mut u8,
    /// The pitch reached.
    pitch: f32,
    /// Bytes of the command's input.
    input_length: u32,
    /// The command's input.
    input: *const u8,
}

unsafe impl Send for ApuResult {}

impl ApuResult {
    /// The result of command `id` before it runs.
    const fn of(id: CommandId) -> Self {
        Self {
            id,
            state: 0,
            state_data: 0,
            microseconds: 0,
            error: S_OK,
            frames: 0,
            output_length: 0,
            output: std::ptr::null_mut(),
            pitch: 1.0,
            input_length: 0,
            input: std::ptr::null(),
        }
    }
}

/// A connection: the memory handed to the game and what the game's thread
/// shares with the workers.
#[derive(Debug)]
pub(crate) struct Connection {
    /// The memory handed to the game.
    memory: *mut u8,
    /// Its layout.
    layout: Layout,
    /// The streams, the results and the connection's settings.
    shared: Arc<Shared>,
}

/// A result event, kept as its handle's value so the workers can hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Event(usize);

impl Event {
    /// The handle.
    fn handle(self) -> HANDLE {
        HANDLE(std::ptr::with_exposed_provenance_mut(self.0))
    }

    /// Whether there is an event.
    const fn exists(self) -> bool {
        self.0 != 0
    }

    /// Sets the event, if there is one.
    fn set(self) {
        if self.exists() {
            let _ = unsafe { SetEvent(self.handle()) };
        }
    }
}

/// What the game's thread and the workers share for one connection.
#[derive(Debug)]
struct Shared {
    /// The result event; 0 for none.
    event: Event,
    /// Connect options.
    options: u32,
    /// Commands each stream may have queued.
    per_stream: u32,
    /// The processing kind.
    process: u32,
    /// Frames of each converted output.
    chunk: usize,
    /// Each stream, while active. A stream's commands run one at a time.
    streams: Vec<Mutex<Option<Stream>>>,
    /// The results.
    state: Mutex<State>,
    /// Commands queued and not yet done.
    running: AtomicUsize,
}

/// A connection's results.
#[derive(Debug)]
struct State {
    /// Results not yet dequeued, per stream.
    queued: Vec<u32>,
    /// Results in command order, done or pending.
    results: VecDeque<Slot>,
    /// The ticket of the oldest result.
    front: u64,
    /// The ticket the next command gets.
    next: u64,
    /// Commands queued so far.
    commands: u32,
    /// Results dequeued so far.
    dequeued: u32,
}

/// A result in the queue.
#[derive(Debug)]
struct Slot {
    /// The result, final once `done`.
    result: ApuResult,
    /// Whether the command is done.
    done: bool,
    /// Whether the event is still to be set for it.
    signal: bool,
}

/// A command copied for its run: the command's id and, for an activate or
/// a process command, its fields.
#[derive(Debug, Clone, Copy)]
struct Order {
    /// The command's id.
    id: CommandId,
    /// The activate command's fields.
    activate: Option<Activate>,
    /// The process command's fields.
    process: Option<Process>,
}

unsafe impl Send for Order {}

/// An active stream.
struct Stream {
    /// The Opus decoder, for decoding kinds.
    decoder: Option<OpusDecoder>,
    /// The converter, for converting kinds.
    converter: Option<Converter>,
    /// Channels.
    channels: usize,
}

impl std::fmt::Debug for Stream {
    /// Names the stream's parts.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Stream")
            .field("decoder", &self.decoder.is_some())
            .field("converter", &self.converter)
            .field("channels", &self.channels)
            .finish()
    }
}

/// A stream's sample-rate converter: `pitch` input frames per output
/// frame, read between four neighbouring input frames (cubic), the pitch
/// moving toward each command's target by its ramp per output frame.
#[derive(Debug)]
struct Converter {
    /// Channels.
    channels: usize,
    /// The pitch a reset goes back to.
    start_pitch: f32,
    /// The pitch now.
    pitch: f32,
    /// Input frames not used up yet, interleaved, the frame before the
    /// read position first.
    input: Vec<f32>,
    /// Where the next output frame is read, in input frames.
    position: f64,
    /// Converted frames not given out yet, interleaved.
    output: VecDeque<f32>,
}

/// `pitch` limited to what the converter takes, 1 for nonsense.
fn clamp_pitch(pitch: f32) -> f32 {
    if pitch.is_finite() {
        pitch.clamp(PITCHES.0, PITCHES.1)
    } else {
        1.0
    }
}

impl Converter {
    /// A converter of `channels` starting at `pitch`.
    fn new(channels: usize, pitch: f32) -> Self {
        let pitch = clamp_pitch(pitch);
        Self {
            channels,
            start_pitch: pitch,
            pitch,
            input: Vec::new(),
            position: 0.0,
            output: VecDeque::new(),
        }
    }

    /// Back to as it was made.
    fn reset(&mut self) {
        *self = Self::new(self.channels, self.start_pitch);
    }

    /// Input sample `frame`, `channel`, the nearest frame at either end.
    fn sample(&self, frame: isize, channel: usize) -> f32 {
        let frames = self.input.len() / self.channels;
        let frame = usize::try_from(frame.max(0))
            .unwrap_or(0)
            .min(frames.saturating_sub(1));
        self.input
            .get(frame * self.channels + channel)
            .copied()
            .unwrap_or(0.0)
    }

    /// Converts as far as the input reaches, to its very end when
    /// `flush`; the input frames used up.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "positions are small, non-negative frame counts"
    )]
    #[expect(clippy::cast_sign_loss, reason = "positions are never negative")]
    #[expect(
        clippy::cast_precision_loss,
        reason = "frame counts are far below 2^52"
    )]
    fn run(&mut self, target: f32, ramp: f32, flush: bool) -> usize {
        let frames = self.input.len() / self.channels;
        let target = if target.is_finite() {
            target.clamp(PITCHES.0, PITCHES.1)
        } else {
            self.pitch
        };
        let ramp = ramp.abs();
        let reach = if flush {
            frames
        } else {
            frames.saturating_sub(2)
        };
        while (self.position as usize) < reach {
            let at = self.position as isize;
            let t = (self.position - self.position.floor()) as f32;
            for channel in 0..self.channels {
                let p0 = self.sample(at - 1, channel);
                let p1 = self.sample(at, channel);
                let p2 = self.sample(at + 1, channel);
                let p3 = self.sample(at + 2, channel);
                let value = p1
                    + 0.5
                        * t
                        * (p2 - p0
                            + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3
                                + t * (3.0 * (p1 - p2) + p3 - p0)));
                self.output.push_back(value);
            }
            self.position += f64::from(self.pitch);
            self.pitch = if ramp == 0.0 {
                target
            } else if self.pitch < target {
                (self.pitch + ramp).min(target)
            } else {
                (self.pitch - ramp).max(target)
            };
        }
        let used = (self.position as usize).saturating_sub(1).min(frames);
        self.input.drain(..used * self.channels);
        self.position -= used as f64;
        used
    }
}

impl Stream {
    /// A stream of `channels` for `process`, its converter starting at
    /// `pitch`.
    fn new(process: u32, channels: u32, pitch: f32) -> Option<Self> {
        if !(1..=2).contains(&channels) {
            return None;
        }
        let channels = channels as usize;
        let decoder = if process == CONVERT {
            None
        } else {
            Some(OpusDecoder::new(48_000, channels).ok()?)
        };
        let converter = (process != DECODE).then(|| Converter::new(channels, pitch));
        Some(Self {
            decoder,
            converter,
            channels,
        })
    }

    /// Back to as activated, or only the decoder with `decoder_only`.
    fn reset(&mut self, decoder_only: bool) {
        if let Some(decoder) = &mut self.decoder {
            let _ = decoder.reset_state();
        }
        if !decoder_only && let Some(converter) = &mut self.converter {
            converter.reset();
        }
    }

    /// Decodes `packet`, keeping frames from `first` on, at most `count`:
    /// interleaved float samples, or `None` when it does not decode.
    fn decode(&mut self, packet: &[u8], first: u32, count: u32) -> Option<Vec<f32>> {
        let decoder = self.decoder.as_mut()?;
        let mut pcm = vec![0_f32; MAX_FRAMES * self.channels];
        let produced = decoder.decode(packet, MAX_FRAMES, &mut pcm).ok()?;
        let first = (first as usize).min(produced);
        let kept = (produced - first).min(count as usize);
        pcm.get(first * self.channels..(first + kept) * self.channels)
            .map(<[f32]>::to_vec)
    }
}

/// Writes float `value` at float index `index` of `output`.
///
/// # Safety
///
/// `output` holds at least `index + 1` floats, at any alignment.
unsafe fn put(output: *mut u8, index: usize, value: f32) {
    let at = output.wrapping_add(index * 4).cast::<[u8; 4]>();
    unsafe { at.write_unaligned(value.to_le_bytes()) };
}

/// Writes `frames` interleaved frames of `channels` to `output`, as two runs
/// `stride` floats apart when `split`.
///
/// # Safety
///
/// `output` holds what is written.
unsafe fn write_frames(output: *mut u8, samples: &[f32], channels: usize, split: Option<usize>) {
    for (frame, values) in samples.chunks_exact(channels).enumerate() {
        for (channel, &value) in values.iter().enumerate() {
            let index = match split {
                Some(stride) => channel * stride + frame,
                None => frame * channels + channel,
            };
            unsafe { put(output, index, value) };
        }
    }
}

/// The connection behind `handle`, its results locked.
///
/// # Safety
///
/// `handle` is a connection made by [`connect`] and not yet disconnected.
unsafe fn state<'a>(handle: *mut Connection) -> (&'a Shared, MutexGuard<'a, State>) {
    let shared = unsafe { &*handle }.shared.as_ref();
    (shared, stats::lock(&shared.state))
}

/// `XApuConnect(input, output, connection out)`.
///
/// # Safety
///
/// The pointers are null or the game's structures and room for a pointer.
pub(crate) unsafe extern "system" fn connect(
    input: *const ConnectInput,
    output: *mut ConnectOutput,
    handle: *mut *mut Connection,
) -> i32 {
    if input.is_null() || output.is_null() || handle.is_null() {
        return E_INVALIDARG;
    }
    let input = unsafe { input.read_unaligned() };
    if !(1..=500).contains(&input.streams)
        || !(1..=16).contains(&input.commands_per_stream)
        || input.memory == 0
    {
        return E_INVALIDARG;
    }
    match (input.process, input.frames_per_output) {
        (DECODE, 0) | (DECODE_CONVERT | CONVERT, 256 | 480 | 512 | 960 | 1024) => {}
        (DECODE | DECODE_CONVERT | CONVERT, _) => return E_INVALIDARG,
        (process, _) => {
            tracing::warn!(target: "audio", process, "the game asked the audio decoder for an unknown kind of processing");
            return E_NOTIMPL;
        }
    }
    let Ok(layout) = Layout::from_size_align(input.memory as usize, 64) else {
        return E_INVALIDARG;
    };
    let memory = unsafe { std::alloc::alloc_zeroed(layout) };
    if memory.is_null() {
        return E_OUTOFMEMORY;
    }
    let event = if input.options & RESULT_EVENT == 0 {
        HANDLE::default()
    } else {
        let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
            unsafe { std::alloc::dealloc(memory, layout) };
            return E_OUTOFMEMORY;
        };
        event
    };
    let streams = input.streams as usize;
    tracing::debug!(target: "audio", streams, process = input.process, options = input.options, "audio decoder connected");
    let connection = Box::new(Connection {
        memory,
        layout,
        shared: Arc::new(Shared {
            event: Event(event.0.expose_provenance()),
            options: input.options,
            per_stream: input.commands_per_stream,
            process: input.process,
            chunk: input.frames_per_output as usize,
            streams: (0..streams).map(|_| Mutex::new(None)).collect(),
            state: Mutex::new(State {
                queued: vec![0; streams],
                results: VecDeque::new(),
                front: 0,
                next: 0,
                commands: 0,
                dequeued: 0,
            }),
            running: AtomicUsize::new(0),
        }),
    });
    unsafe {
        output.write(ConnectOutput {
            memory: memory.cast(),
            event,
        });
    }
    unsafe { handle.write(Box::into_raw(connection)) };
    S_OK
}

/// `XApuDisconnect(connection)`. Waits up to [`DRAIN`] for commands still
/// running. If some are still running after that, the memory and the event
/// are kept, so no late write can land in freed memory.
///
/// # Safety
///
/// `handle` is null or a connection, disconnected once.
pub(crate) unsafe extern "system" fn disconnect(handle: *mut Connection) -> i32 {
    if handle.is_null() {
        return E_INVALIDARG;
    }
    let connection = unsafe { Box::from_raw(handle) };
    let started = Instant::now();
    while connection.shared.running.load(Ordering::Acquire) > 0 && started.elapsed() < DRAIN {
        std::thread::sleep(Duration::from_millis(1));
    }
    if connection.shared.running.load(Ordering::Acquire) > 0 {
        tracing::warn!(target: "audio", "audio decoder commands were still running at disconnect; their memory is kept");
        std::mem::forget(connection);
        return S_OK;
    }
    if connection.shared.event.exists() {
        let _ = unsafe { CloseHandle(connection.shared.event.handle()) };
    }
    unsafe { std::alloc::dealloc(connection.memory, connection.layout) };
    S_OK
}

/// `XApuEnqueueCommand(connection, command, commands queued out)`. Queues
/// the command's result as pending, then runs the command on its stream's
/// worker lane, or at once with the workers off.
///
/// # Safety
///
/// `handle` is null or a connection; `command` is null or the game's
/// command; `total` is null or room for a value. The game keeps a
/// command's input and output memory until it dequeues the result.
pub(crate) unsafe extern "system" fn enqueue(
    handle: *mut Connection,
    command: *const CommandId,
    total: *mut u32,
) -> i32 {
    if handle.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    let _timing = stats::time(Kind::Opus);
    let id = unsafe { command.read_unaligned() };
    let shared = &unsafe { &*handle }.shared;
    let stream = id.stream as usize;
    let ticket = {
        let mut state = stats::lock(&shared.state);
        let Some(&queued) = state.queued.get(stream) else {
            return INVALID_STREAM;
        };
        if queued >= shared.per_stream {
            return QUEUE_FULL;
        }
        if !matches!(id.kind, ACTIVATE | DEACTIVATE | RESET | NOTIFY | PROCESS) {
            return INVALID_COMMAND;
        }
        if let Some(count) = state.queued.get_mut(stream) {
            *count += 1;
        }
        state.commands = state.commands.wrapping_add(1);
        let ticket = state.next;
        state.next += 1;
        state.results.push_back(Slot {
            result: ApuResult::of(id),
            done: false,
            signal: id.options & SIGNAL != 0,
        });
        if !total.is_null() {
            unsafe { total.write(state.commands) };
        }
        ticket
    };
    let order = Order {
        id,
        activate: (id.kind == ACTIVATE)
            .then(|| unsafe { command.cast::<Activate>().read_unaligned() }),
        process: (id.kind == PROCESS)
            .then(|| unsafe { command.cast::<Process>().read_unaligned() }),
    };
    shared.running.fetch_add(1, Ordering::AcqRel);
    let key = Arc::as_ptr(shared).addr() / 64 + stream;
    let shared = Arc::clone(shared);
    let job = move || {
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| carry_out(&shared, &order)))
            .unwrap_or_else(|_| ApuResult {
                error: E_FAIL,
                ..ApuResult::of(order.id)
            });
        publish(&shared, ticket, result);
    };
    if workers::on() {
        workers::run(key, Box::new(job));
    } else {
        job();
    }
    S_OK
}

/// Runs `order` on its stream and gives its result.
fn carry_out(shared: &Shared, order: &Order) -> ApuResult {
    let mut result = ApuResult::of(order.id);
    let Some(stream) = shared.streams.get(order.id.stream as usize) else {
        result.error = INVALID_STREAM;
        return result;
    };
    let mut slot = stream.lock().unwrap_or_else(PoisonError::into_inner);
    match (order.id.kind, order.activate, order.process) {
        (ACTIVATE, Some(activate), _) => {
            result.error = if slot.is_some() {
                ALREADY_ACTIVE
            } else if let Some(made) =
                Stream::new(shared.process, activate.channels, activate.start_pitch)
            {
                *slot = Some(made);
                S_OK
            } else {
                E_INVALIDARG
            };
        }
        (DEACTIVATE, ..) => *slot = None,
        (RESET, ..) => {
            if let Some(active) = slot.as_mut() {
                active.reset(order.id.options & RESET_DECODER != 0);
            }
        }
        (PROCESS, _, Some(process)) => match slot.as_mut() {
            Some(active) if active.converter.is_none() => {
                decode(shared, active, &process, &mut result);
            }
            Some(active) => convert(shared, active, &process, &mut result),
            None => result.error = INVALID_STREAM,
        },
        _ => {}
    }
    result
}

/// Records `result` for the command of `ticket`, and sets the event once
/// every result up to a signalled one is done.
fn publish(shared: &Shared, ticket: u64, result: ApuResult) {
    let signal = {
        let mut state = stats::lock(&shared.state);
        let front = state.front;
        let at = ticket
            .checked_sub(front)
            .and_then(|offset| usize::try_from(offset).ok());
        if let Some(slot) = at.and_then(|at| state.results.get_mut(at)) {
            slot.result = result;
            slot.done = true;
        }
        let mut signal = false;
        for slot in state.results.iter_mut().take_while(|slot| slot.done) {
            signal |= std::mem::take(&mut slot.signal);
        }
        signal
    };
    if signal {
        shared.event.set();
    }
    shared.running.fetch_sub(1, Ordering::AcqRel);
}

/// Decodes one packet into the command's output.
fn decode(connection: &Shared, stream: &mut Stream, command: &Process, result: &mut ApuResult) {
    let (input, output) = (command.input, command.output);
    (result.input, result.input_length, result.output) = (input, command.input_length, output);
    if input.is_null() || output.is_null() || command.input_length == 0 {
        result.error = E_INVALIDARG;
        return;
    }
    let packet = unsafe { std::slice::from_raw_parts(input, command.input_length as usize) };
    let Some(samples) = stream.decode(packet, command.first_frame, command.frame_count) else {
        result.error = BAD_PACKET;
        return;
    };
    let channels = stream.channels;
    let room = command.output_length as usize / (4 * channels);
    let frames = (samples.len() / channels).min(room);
    let split = (connection.options & DEINTERLEAVED_OUTPUT != 0 && channels == 2).then_some(frames);
    unsafe { write_frames(output, &samples[..frames * channels], channels, split) };
    result.frames = u32::try_from(frames).unwrap_or(0);
    result.output_length = u32::try_from(frames * channels * 4).unwrap_or(0);
}

/// Feeds one command's frames to the stream's converter and gives out a
/// whole output once there is one (what there is, with a flush).
fn convert(connection: &Shared, stream: &mut Stream, command: &Process, result: &mut ApuResult) {
    let (input, output) = (command.input, command.output);
    (result.input, result.input_length, result.output) = (input, command.input_length, output);
    if input.is_null() || output.is_null() {
        result.error = E_INVALIDARG;
        return;
    }
    let channels = stream.channels;
    let bytes = unsafe { std::slice::from_raw_parts(input, command.input_length as usize) };
    let frames = if stream.decoder.is_some() {
        let Some(decoded) = stream.decode(bytes, command.first_frame, command.frame_count) else {
            result.error = BAD_PACKET;
            return;
        };
        decoded
    } else {
        let samples: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| f32::from_le_bytes(*word))
            .collect();
        let count = samples.len() / channels;
        if connection.options & DEINTERLEAVED_INPUT != 0 && channels == 2 {
            (0..count)
                .flat_map(|frame| [samples[frame], samples[count + frame]])
                .collect()
        } else {
            samples[..count * channels].to_vec()
        }
    };
    let Some(converter) = stream.converter.as_mut() else {
        result.error = INVALID_STREAM;
        return;
    };
    let flush = command.id.options & FLUSH != 0;
    converter.input.extend_from_slice(&frames);
    let used = converter.run(command.target_pitch, command.pitch_ramp, flush);
    let chunk = connection.chunk;
    let split = connection.options & DEINTERLEAVED_OUTPUT != 0 && channels == 2;
    let ready = converter.output.len() / channels;
    let room = command.output_length as usize / 4;
    let limit = if split {
        room.saturating_sub(chunk).min(chunk)
    } else {
        room / channels
    };
    let give = if ready >= chunk {
        chunk
    } else if flush {
        ready
    } else {
        0
    }
    .min(limit);
    let out: Vec<f32> = converter.output.drain(..give * channels).collect();
    unsafe { write_frames(output, &out, channels, split.then_some(chunk)) };
    let left = converter.output.len() / channels;
    let kept = converter.input.len() / channels;
    result.frames = u32::try_from(give).unwrap_or(0);
    result.output_length = match (give, split) {
        (0, _) => 0,
        (_, true) => u32::try_from((chunk + give) * 4).unwrap_or(0),
        (_, false) => u32::try_from(give * channels * 4).unwrap_or(0),
    };
    result.pitch = converter.pitch;
    result.state = (if give > 0 { OUTPUT_READY } else { 0 })
        | if left >= chunk {
            MORE_OUTPUT
        } else {
            NEED_MORE_INPUT
        };
    let field = |value: usize| (value as u64).min(0xFFFF);
    result.state_data = field(left) | field(used) << 16 | field(kept) << 48;
}

/// `XApuDequeueResult(connection, result out)`: the oldest result, or
/// pending while its command is still running.
///
/// # Safety
///
/// `handle` is null or a connection; `out` is null or room for a result.
pub(crate) unsafe extern "system" fn dequeue(handle: *mut Connection, out: *mut ApuResult) -> i32 {
    if handle.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    let (_, mut state) = unsafe { state(handle) };
    if !state.results.front().is_some_and(|slot| slot.done) {
        return PENDING;
    }
    let Some(slot) = state.results.pop_front() else {
        return PENDING;
    };
    state.front += 1;
    if let Some(count) = state.queued.get_mut(slot.result.id.stream as usize) {
        *count = count.saturating_sub(1);
    }
    state.dequeued = state.dequeued.wrapping_add(1);
    unsafe { out.write_unaligned(slot.result) };
    S_OK
}

/// `XApuGetResultCount(connection, results dequeued out)`: the results that
/// can be dequeued now, in order.
///
/// # Safety
///
/// `handle` is null or a connection; `total` is null or room for a value.
pub(crate) unsafe extern "system" fn result_count(handle: *mut Connection, total: *mut u32) -> u32 {
    if handle.is_null() {
        return 0;
    }
    let (_, state) = unsafe { state(handle) };
    if !total.is_null() {
        unsafe { total.write(state.dequeued) };
    }
    let ready = state.results.iter().take_while(|slot| slot.done).count();
    u32::try_from(ready).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::WaitForSingleObject;

    use super::{
        ACTIVATE, Activate, ApuResult, CONVERT, CommandId, ConnectInput, ConnectOutput, Converter,
        FLUSH, PENDING, PROCESS, Process, RESULT_EVENT, SIGNAL, connect, dequeue, disconnect,
        enqueue, result_count,
    };
    use crate::S_OK;

    /// Frames in each converted output in the test.
    const CHUNK: usize = 256;

    /// The id of command `kind` on `stream` with `sequence` and `options`.
    const fn id(kind: u32, stream: u32, sequence: u32, options: u32) -> CommandId {
        CommandId {
            kind,
            stream,
            sequence,
            options,
            context: 0,
        }
    }

    /// With the workers on, a mono converter's results come out in command
    /// order across two streams. The event is set once the signalled last
    /// result can be dequeued. Each output holds its own input, passed
    /// through at pitch 1. Nothing is left after the last result.
    #[test]
    fn results_come_in_command_order() {
        let input = ConnectInput {
            process: CONVERT,
            streams: 2,
            commands_per_stream: 16,
            memory: 4096,
            frames_per_output: u32::try_from(CHUNK).unwrap(),
            options: RESULT_EVENT,
        };
        let mut output = ConnectOutput {
            memory: std::ptr::null_mut(),
            event: windows::Win32::Foundation::HANDLE::default(),
        };
        let mut handle = std::ptr::null_mut();
        assert_eq!(
            unsafe { connect(&raw const input, &raw mut output, &raw mut handle) },
            S_OK
        );
        let mut total = 0;
        for stream in 0..2 {
            let activate = Activate {
                id: id(ACTIVATE, stream, stream, 0),
                channels: 1,
                setup_length: 0,
                setup: std::ptr::null(),
                start_pitch: 1.0,
                processing_length: 0,
                processing: std::ptr::null_mut::<c_void>(),
            };
            let command = (&raw const activate).cast::<CommandId>();
            assert_eq!(unsafe { enqueue(handle, command, &raw mut total) }, S_OK);
        }
        let inputs: Vec<Vec<f32>> = (0_u16..20)
            .map(|block| {
                (0_u16..256)
                    .map(|frame| f32::from(block * 256 + frame))
                    .collect()
            })
            .collect();
        let mut outputs = vec![vec![0.0_f32; CHUNK]; 20];
        for (block, (samples, out)) in inputs.iter().zip(outputs.iter_mut()).enumerate() {
            let block = u32::try_from(block).unwrap();
            let signal = if block == 19 { SIGNAL } else { 0 };
            let process = Process {
                id: id(PROCESS, block % 2, block + 2, FLUSH | signal),
                pitch_ramp: 0.0,
                target_pitch: 1.0,
                first_frame: 0,
                frame_count: 0,
                input_length: u32::try_from(samples.len() * 4).unwrap(),
                input: samples.as_ptr().cast(),
                output_length: u32::try_from(out.len() * 4).unwrap(),
                output: out.as_mut_ptr().cast(),
            };
            let command = (&raw const process).cast::<CommandId>();
            assert_eq!(unsafe { enqueue(handle, command, &raw mut total) }, S_OK);
        }
        assert_eq!(total, 22);
        assert_eq!(
            unsafe { WaitForSingleObject(output.event, 10_000) },
            WAIT_OBJECT_0
        );
        assert_eq!(unsafe { result_count(handle, std::ptr::null_mut()) }, 22);
        for sequence in 0..22_u32 {
            let mut result = ApuResult::of(id(0, 0, 0, 0));
            assert_eq!(unsafe { dequeue(handle, &raw mut result) }, S_OK);
            let (got, error, frames) = (result.id.sequence, result.error, result.frames);
            assert_eq!((got, error), (sequence, S_OK));
            if sequence >= 2 {
                assert_eq!(frames, u32::try_from(CHUNK).unwrap());
            }
        }
        for (samples, out) in inputs.iter().zip(&outputs) {
            assert_eq!(samples, out);
        }
        let mut result = ApuResult::of(id(0, 0, 0, 0));
        assert_eq!(unsafe { dequeue(handle, &raw mut result) }, PENDING);
        assert_eq!(unsafe { disconnect(handle) }, S_OK);
    }

    /// At pitch 1 the converter passes samples through; at pitch 2 it
    /// takes every other one.
    #[test]
    fn converts() {
        let mut same = Converter::new(1, 1.0);
        same.input.extend((0_u8..16).map(f32::from));
        same.run(1.0, 0.0, true);
        let out: Vec<f32> = same.output.iter().copied().collect();
        assert_eq!(&out[..4], &[0.0, 1.0, 2.0, 3.0]);
        let mut double = Converter::new(1, 2.0);
        double.input.extend((0_u8..16).map(f32::from));
        double.run(2.0, 0.0, true);
        let out: Vec<f32> = double.output.iter().copied().collect();
        assert_eq!(&out[..3], &[0.0, 2.0, 4.0]);
    }
}
