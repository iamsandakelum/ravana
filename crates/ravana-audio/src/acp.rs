//! The audio coprocessor (`AcpHalCreate`): the game's command queue to the
//! audio hardware and the message queue back. Commands complete as they are
//! submitted: message registrations take effect, flowgraphs complete, XMA
//! voices start, stop and move on, every command with an id is acknowledged,
//! and a notification word is set.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use crate::stats::{self, Kind};
use crate::{E_FAIL, E_INVALIDARG, E_NOTIMPL, S_OK, heap, xma};

/// Load a flowgraph.
const LOAD_FLOWGRAPH: u32 = 1;

/// Register for message kinds.
const REGISTER_MESSAGES: u32 = 2;

/// Unregister message kinds.
const UNREGISTER_MESSAGES: u32 = 3;

/// Message: a flowgraph completed.
const FLOWGRAPH_COMPLETED: u32 = 0x02;

/// Message: a command completed.
const COMMAND_COMPLETED: u32 = 0x10;

/// Message: the queue was disconnected.
const DISCONNECTED: u32 = 0x80;

/// The hardware's audio frames: 128 samples at 48 kHz.
const FRAMES_PER_SECOND: u128 = 375;

/// Methods past the known six, which log and fail.
const SPARE_METHODS: usize = 8;

/// A message to the game.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
struct Message {
    /// What happened.
    kind: u32,
    /// Messages lost to a full queue before this one.
    dropped: u32,
    /// Microseconds since the queue was made.
    microseconds: u32,
    /// The details.
    data: [u8; 16],
}

/// The queue's state.
#[derive(Debug)]
struct State {
    /// Whether the game connected.
    connected: bool,
    /// Message kinds the game registered for.
    registered: u32,
    /// Messages not yet read.
    messages: VecDeque<Message>,
    /// The most messages the queue holds.
    capacity: usize,
    /// Messages lost since the last one queued.
    dropped: u32,
    /// When the queue was made.
    since: Instant,
}

impl State {
    /// The hardware's audio frame counter.
    fn frame(&self) -> u32 {
        let frames = self.since.elapsed().as_micros() * FRAMES_PER_SECOND / 1_000_000;
        u32::try_from(frames & u128::from(u32::MAX)).unwrap_or(0)
    }

    /// Queues a message of a registered kind; a full queue loses it and
    /// counts it in the next one.
    fn post(&mut self, kind: u32, data: &[u8]) {
        if self.registered & kind == 0 {
            return;
        }
        if self.messages.len() >= self.capacity {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        let mut message = Message {
            kind,
            dropped: std::mem::take(&mut self.dropped),
            microseconds: u32::try_from(self.since.elapsed().as_micros() & u128::from(u32::MAX))
                .unwrap_or(0),
            data: [0; 16],
        };
        let length = data.len().min(16);
        message.data[..length].copy_from_slice(&data[..length]);
        self.messages.push_back(message);
    }
}

/// The method table: connect, disconnect, submit, read a message, count
/// messages, release, then spares that log.
#[derive(Debug)]
struct Methods(
    #[expect(dead_code, reason = "read by the game through the object's first word")]
    [*const (); 6 + SPARE_METHODS],
);

unsafe impl Sync for Methods {}

/// The one table.
static METHODS: Methods = Methods([
    connect as *const (),
    disconnect as *const (),
    submit as *const (),
    read_message as *const (),
    message_count as *const (),
    release as *const (),
    spare::<6> as *const (),
    spare::<7> as *const (),
    spare::<8> as *const (),
    spare::<9> as *const (),
    spare::<10> as *const (),
    spare::<11> as *const (),
    spare::<12> as *const (),
    spare::<13> as *const (),
]);

/// The object the game holds: its method table, then the queue.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct Coprocessor {
    /// The method table.
    methods: &'static Methods,
    /// The queue.
    state: Mutex<State>,
}

/// The queue of `this`, locked.
///
/// # Safety
///
/// `this` is a coprocessor made by [`create`] and not yet released.
unsafe fn state<'a>(this: *mut Coprocessor) -> MutexGuard<'a, State> {
    stats::lock(unsafe { &(*this).state })
}

/// A method a newer game might call.
extern "system" fn spare<const SLOT: usize>(_this: *mut Coprocessor) -> i32 {
    tracing::warn!(target: "audio", slot = SLOT, "the game called an audio coprocessor method Ravana does not know");
    E_NOTIMPL
}

/// `Connect(command queue size, message queue size)`.
///
/// # Safety
///
/// `this` is a coprocessor of Ravana's.
unsafe extern "system" fn connect(this: *mut Coprocessor, commands: u32, messages: u32) -> i32 {
    if commands == 0 {
        return E_INVALIDARG;
    }
    let mut state = unsafe { state(this) };
    state.connected = true;
    state.capacity = messages as usize;
    S_OK
}

/// `Disconnect`.
///
/// # Safety
///
/// `this` is a coprocessor of Ravana's.
unsafe extern "system" fn disconnect(this: *mut Coprocessor) -> i32 {
    let mut state = unsafe { state(this) };
    if !state.connected {
        return E_FAIL;
    }
    state.post(DISCONNECTED, &[]);
    state.connected = false;
    S_OK
}

/// `Submit(command, id, frame, data, notification word)`: done at once.
///
/// # Safety
///
/// `this` is a coprocessor of Ravana's; `data` is null or the command's
/// words.
unsafe extern "system" fn submit(
    this: *mut Coprocessor,
    command: u32,
    id: u64,
    _frame: u32,
    data: *const c_void,
    notification: u32,
) -> i32 {
    let _timing = stats::time(Kind::Coprocessor);
    note_kind(command);
    let word = |index: usize| -> Option<u32> {
        (!data.is_null())
            .then(|| unsafe { data.cast::<u32>().wrapping_add(index).read_unaligned() })
    };
    let mut state = unsafe { state(this) };
    match command {
        REGISTER_MESSAGES => state.registered |= word(0).unwrap_or(0),
        UNREGISTER_MESSAGES => state.registered &= !word(0).unwrap_or(0),
        LOAD_FLOWGRAPH => {
            let flowgraph = word(1).unwrap_or(0);
            state.post(FLOWGRAPH_COMPLETED, &flowgraph.to_le_bytes());
        }
        _ => {
            xma::command(command, &word);
        }
    }
    if id != 0 {
        let mut done = [0_u8; 16];
        done[..4].copy_from_slice(&command.to_le_bytes());
        done[4..12].copy_from_slice(&id.to_le_bytes());
        done[12..].copy_from_slice(&state.frame().to_le_bytes());
        state.post(COMMAND_COMPLETED, &done);
    }
    drop(state);
    if notification != 0
        && let Some(target) = heap::host(notification, 4)
    {
        unsafe { target.cast::<[u8; 4]>().write_volatile(1_u32.to_le_bytes()) };
    }
    S_OK
}

/// Logs the first command of each kind.
fn note_kind(command: u32) {
    static SEEN: AtomicU64 = AtomicU64::new(0);
    let bit = 1_u64.checked_shl(command).unwrap_or(0);
    if bit != 0 && SEEN.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        tracing::debug!(target: "audio", command, "first coprocessor command of this kind");
    }
}

/// `ReadMessage(message out)`: the oldest message, if any.
///
/// # Safety
///
/// `this` is a coprocessor of Ravana's; `out` is null or room for a
/// message.
unsafe extern "system" fn read_message(this: *mut Coprocessor, out: *mut Message) -> i32 {
    let Some(message) = unsafe { state(this) }.messages.pop_front() else {
        return 0;
    };
    if !out.is_null() {
        unsafe { out.write_unaligned(message) };
    }
    1
}

/// `MessageCount`.
///
/// # Safety
///
/// `this` is a coprocessor of Ravana's.
unsafe extern "system" fn message_count(this: *mut Coprocessor) -> u32 {
    u32::try_from(unsafe { state(this) }.messages.len()).unwrap_or(u32::MAX)
}

/// `Release`.
///
/// # Safety
///
/// `this` is a coprocessor of Ravana's, released once.
unsafe extern "system" fn release(this: *mut Coprocessor) {
    drop(unsafe { Box::from_raw(this) });
}

/// `AcpHalCreate(coprocessor out)`.
///
/// # Safety
///
/// `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create(out: *mut *mut Coprocessor) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let coprocessor = Box::new(Coprocessor {
        methods: &METHODS,
        state: Mutex::new(State {
            connected: false,
            registered: 0,
            messages: VecDeque::new(),
            capacity: 0,
            dropped: 0,
            since: Instant::now(),
        }),
    });
    unsafe { out.write(Box::into_raw(coprocessor)) };
    S_OK
}

#[cfg(test)]
mod tests {
    use super::{
        COMMAND_COMPLETED, Message, connect, create, message_count, read_message, release, submit,
    };

    /// A command with an id is acknowledged once its kind is registered.
    #[test]
    fn acknowledges() {
        let mut coprocessor = std::ptr::null_mut();
        assert_eq!(unsafe { create(&raw mut coprocessor) }, 0);
        assert_eq!(unsafe { connect(coprocessor, 64, 64) }, 0);
        let mask = COMMAND_COMPLETED;
        let result = unsafe { submit(coprocessor, 2, 0, 0, (&raw const mask).cast(), 0) };
        assert_eq!(result, 0);
        assert_eq!(
            unsafe { submit(coprocessor, 40, 7, 0, std::ptr::null(), 0) },
            0
        );
        assert_eq!(unsafe { message_count(coprocessor) }, 1);
        let mut message = Message {
            kind: 0,
            dropped: 0,
            microseconds: 0,
            data: [0; 16],
        };
        assert_eq!(unsafe { read_message(coprocessor, &raw mut message) }, 1);
        let kind = message.kind;
        assert_eq!(kind, COMMAND_COMPLETED);
        assert_eq!(message.data[4], 7);
        unsafe { release(coprocessor) };
    }
}
