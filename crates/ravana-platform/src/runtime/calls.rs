//! Async calls (`XAsync`). The game begins a call on an async block with a
//! provider; the provider schedules its work on the block's queue and
//! completes the call, and the block's completion routine then runs on the
//! queue's completion port. Calls are filed by block address until their
//! result is taken, or until they are published when they fail or have
//! none; a block's status and result size also live in its system words,
//! so they can be read after that. The first completion claims a call; a
//! failure or an empty result is published once the provider's cleanup is
//! over, a result with bytes at once, and waiting for a call ends when it
//! is published. Ravana's own asynchronous functions complete calls with
//! their result's bytes the same way.

use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};

use super::Object;
use super::tasks::{self, COMPLETION, E_ABORT, Queue, Task, WORK, lock};
use crate::com::{E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER, E_PENDING, S_OK};

/// `E_ILLEGAL_METHOD_CALL`: the result was taken already.
const E_ILLEGAL_METHOD_CALL: i32 = 0x8000_000E_u32.cast_signed();

/// The provider operation that starts a call.
const BEGIN: u32 = 0;

/// The operation that does a call's work on the work port.
const DO_WORK: u32 = 1;

/// The operation that writes a call's result.
const GET_RESULT: u32 = 2;

/// The operation that asks a call to stop.
const CANCEL: u32 = 3;

/// The operation that frees a call's context.
const CLEANUP: u32 = 4;

/// The system word holding a block's status.
const STATUS_WORD: usize = 1;

/// The system word holding a block's result size.
const SIZE_WORD: usize = 2;

/// The identity of `XAsyncRun` calls.
static RUN: u8 = 0;

/// `XAsyncBlock`: what the game fills in, then four system words: unused,
/// the status, the result size, unused.
#[repr(C)]
#[derive(Debug)]
pub struct AsyncBlock {
    /// The queue, or null for the process queue.
    queue: *const c_void,
    /// The game's context.
    context: *mut c_void,
    /// The completion routine.
    callback: Option<CompletionRoutine>,
    /// The system words.
    internal: [u64; 4],
}

/// A completion routine: `(block)`.
type CompletionRoutine = unsafe extern "system" fn(*mut AsyncBlock);

/// A provider: `(operation, data)`.
type ProviderRoutine = unsafe extern "system" fn(u32, *const ProviderData) -> i32;

/// `XAsyncRun`'s work: `(block)`, returning the call's result.
type Work = unsafe extern "system" fn(*mut AsyncBlock) -> i32;

/// `XAsyncProviderData`: what a provider operation is given.
#[repr(C)]
#[derive(Debug)]
pub(super) struct ProviderData {
    /// The block.
    block: *mut AsyncBlock,
    /// The result buffer's size, for `GetResult`.
    buffer_size: usize,
    /// The result buffer, for `GetResult`.
    buffer: *mut c_void,
    /// The provider's context.
    context: *mut c_void,
}

/// Context memory a call owns, from `XAsyncBeginAlloc`: zeroed, sixteen
/// byte aligned, and freed with the call.
struct Memory(*mut [u128]);

unsafe impl Send for Memory {}

unsafe impl Sync for Memory {}

impl Memory {
    /// Zeroed memory for `bytes`.
    fn new(bytes: usize) -> Self {
        Self(Box::into_raw(
            vec![0_u128; bytes.div_ceil(16)].into_boxed_slice(),
        ))
    }

    /// Its first byte.
    fn start(&self) -> *mut u8 {
        self.0.cast()
    }
}

impl Drop for Memory {
    /// Frees it.
    fn drop(&mut self) {
        drop(unsafe { Box::from_raw(self.0) });
    }
}

/// A game provider's context.
enum Context {
    /// The game's, as an address.
    Game(usize),
    /// The call's own memory.
    Owned(Memory),
}

impl Context {
    /// The context as the provider sees it.
    fn pointer(&self) -> *mut c_void {
        match self {
            Self::Game(address) => std::ptr::with_exposed_provenance_mut(*address),
            Self::Owned(memory) => memory.start().cast(),
        }
    }
}

/// Who answers a call's operations.
enum Provider {
    /// The game's provider, and its context.
    Game(ProviderRoutine, Context),
    /// `XAsyncRun`'s work.
    Run(Work),
    /// Ravana's own call: its result's bytes, until taken.
    Own(Mutex<Payload>),
}

/// The bytes of a result of Ravana's own.
pub type Payload = Box<[MaybeUninit<u8>]>;

/// Where a call's cleanup is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Cleanup {
    /// Not asked for: the call may still run operations.
    #[default]
    Kept,
    /// Asked for, and waiting for the operations under way to return.
    Asked,
    /// Under way.
    Running,
    /// Over.
    Done,
}

/// A failure or an empty result a completion claimed, published once the
/// provider's cleanup is over.
#[derive(Debug, Clone, Copy)]
struct Held {
    /// The status.
    status: i32,
    /// The block's completion routine, read when the call was claimed.
    routine: Option<CompletionRoutine>,
}

/// Where a call is.
#[derive(Debug, Default)]
struct State {
    /// Whether a completion claimed the call: the first one wins.
    claimed: bool,
    /// The published result, once the call is over.
    status: Option<i32>,
    /// The result's size in bytes.
    size: usize,
    /// Provider operations under way.
    busy: usize,
    /// Where cleanup is.
    cleanup: Cleanup,
    /// Whether the result was taken.
    taken: bool,
    /// A claimed failure or empty result waiting for the cleanup.
    held: Option<Held>,
}

impl State {
    /// Whether cleanup is due now, claiming it if so.
    fn claim(&mut self) -> bool {
        let due = self.cleanup == Cleanup::Asked && self.busy == 0;
        if due {
            self.cleanup = Cleanup::Running;
        }
        due
    }
}

/// One call, from its begin until its result is taken, or until it is
/// published when it fails or has none.
struct Call {
    /// The block's address.
    block: usize,
    /// Who began it, as `XAsyncGetResult` checks.
    identity: usize,
    /// Who answers its operations.
    provider: Provider,
    /// The queue its work and routine run on.
    queue: Arc<Queue>,
    /// Where it is.
    state: Mutex<State>,
    /// Woken when its result is published.
    finished: Condvar,
}

/// Calls by block address.
static CALLS: LazyLock<Mutex<HashMap<usize, Arc<Call>>>> = LazyLock::new(Mutex::default);

impl Call {
    /// The block.
    fn block(&self) -> *mut AsyncBlock {
        std::ptr::with_exposed_provenance_mut(self.block)
    }

    /// Whether the call is over: its result published.
    fn over(&self) -> bool {
        lock(&self.state).status.is_some()
    }

    /// Whether a completion claimed the call.
    fn claimed(&self) -> bool {
        lock(&self.state).claimed
    }

    /// The status, `E_PENDING` until complete, and the result's size.
    fn status(&self) -> (i32, usize) {
        let state = lock(&self.state);
        (state.status.unwrap_or(E_PENDING), state.size)
    }

    /// Has the provider do `op`.
    fn invoke(&self, op: u32, buffer_size: usize, buffer: *mut c_void) -> i32 {
        match &self.provider {
            Provider::Game(routine, context) => {
                let data = ProviderData {
                    block: self.block(),
                    buffer_size,
                    buffer,
                    context: context.pointer(),
                };
                unsafe { routine(op, &raw const data) }
            }
            Provider::Run(work) if op == DO_WORK => unsafe { work(self.block()) },
            Provider::Run(_) => S_OK,
            Provider::Own(payload) => {
                let mut payload = lock(payload);
                if op == GET_RESULT && !buffer.is_null() {
                    let length = payload.len().min(buffer_size);
                    let target = buffer.cast::<MaybeUninit<u8>>();
                    unsafe { std::ptr::copy_nonoverlapping(payload.as_ptr(), target, length) };
                } else if op == CLEANUP {
                    *payload = Payload::default();
                }
                S_OK
            }
        }
    }

    /// Runs provider operation `op`, unless cleanup was asked for (`None`).
    /// Cleanup asked for meanwhile waits until the operation returns: a
    /// cancel or a completion on another thread may come while `DoWork`
    /// runs, and the provider frees its context in cleanup.
    fn operate(self: &Arc<Self>, op: u32, buffer_size: usize, buffer: *mut c_void) -> Option<i32> {
        {
            let mut state = lock(&self.state);
            if state.cleanup != Cleanup::Kept {
                return None;
            }
            state.busy += 1;
        }
        let result = self.invoke(op, buffer_size, buffer);
        let clean = {
            let mut state = lock(&self.state);
            state.busy -= 1;
            state.claim()
        };
        if clean {
            self.clean();
        }
        Some(result)
    }

    /// Asks for cleanup: now, or once the operations under way return.
    fn release(self: &Arc<Self>) {
        let clean = {
            let mut state = lock(&self.state);
            if state.cleanup == Cleanup::Kept {
                state.cleanup = Cleanup::Asked;
            }
            state.claim()
        };
        if clean {
            self.clean();
        }
    }

    /// The provider's cleanup, once; then a held failure or empty result
    /// is recorded in the block, the call unfiled, and the result
    /// published.
    fn clean(self: &Arc<Self>) {
        self.invoke(CLEANUP, 0, std::ptr::null_mut());
        let held = {
            let mut state = lock(&self.state);
            state.cleanup = Cleanup::Done;
            state.held.take()
        };
        let Some(held) = held else {
            return;
        };
        {
            let mut calls = lock(&CALLS);
            unsafe { record(self.block(), held.status, 0) };
            self.unfile(&mut calls);
        }
        self.publish(held.status, 0, held.routine);
    }

    /// Takes the call out of `calls`, when it is the one filed for its
    /// block.
    fn unfile(self: &Arc<Self>, calls: &mut HashMap<usize, Arc<Self>>) {
        if calls
            .get(&self.block)
            .is_some_and(|filed| Arc::ptr_eq(filed, self))
        {
            calls.remove(&self.block);
        }
    }

    /// Completes the call, unless a completion claimed it already: the
    /// first one wins. The block's routine is read as it is claimed; a
    /// failure or an empty result waits for the provider's cleanup, which
    /// then records it in the block and publishes it; a result with bytes
    /// is recorded and published at once, and the call stays filed until
    /// its result is taken. The block is not touched after it is
    /// published, as the game may free it from then on.
    fn complete(self: &Arc<Self>, result: i32, size: usize) {
        if result == E_PENDING {
            return;
        }
        let size = if result < 0 { 0 } else { size };
        {
            let mut state = lock(&self.state);
            if state.claimed {
                return;
            }
            state.claimed = true;
        }
        let routine = unsafe { (*self.block()).callback };
        if size == 0 {
            lock(&self.state).held = Some(Held {
                status: result,
                routine,
            });
            self.release();
            return;
        }
        unsafe { record(self.block(), result, size) };
        self.publish(result, size, routine);
    }

    /// Publishes the result and wakes the call's waiters; then the routine
    /// runs on the completion port, or here when the queue refuses it.
    fn publish(self: &Arc<Self>, status: i32, size: usize, routine: Option<CompletionRoutine>) {
        {
            let mut state = lock(&self.state);
            state.status = Some(status);
            state.size = size;
        }
        self.finished.notify_all();
        let Some(routine) = routine else {
            return;
        };
        let context = Box::into_raw(Box::new((Arc::clone(self), routine)));
        let task = Task::new(context.cast(), run_routine);
        if self.queue.submit(COMPLETION, 0, task.clone()) != S_OK {
            task.run(true);
        }
    }

    /// Queues the provider's `DoWork` on the work port after `delay_ms`.
    fn schedule(self: &Arc<Self>, delay_ms: u32) -> i32 {
        let context = Box::into_raw(Box::new(Arc::clone(self)));
        let result = self
            .queue
            .submit(WORK, delay_ms, Task::new(context.cast(), run_work));
        if result < 0 {
            drop(unsafe { Box::from_raw(context) });
        }
        result
    }
}

/// Runs a call's `DoWork` from its queue and completes the call with what
/// it returns; canceled, the call fails with `E_ABORT`. The work belongs
/// to the call that scheduled it, which may be over by now.
///
/// # Safety
///
/// `context` is a call boxed by [`Call::schedule`]; a task runs once.
unsafe extern "system" fn run_work(context: *mut c_void, canceled: bool) {
    let call = *unsafe { Box::from_raw(context.cast::<Arc<Call>>()) };
    if call.claimed() {
        return;
    }
    if canceled {
        call.complete(E_ABORT, 0);
        return;
    }
    if let Some(result) = call.operate(DO_WORK, 0, std::ptr::null_mut()) {
        call.complete(result, 0);
    }
}

/// Runs a call's completion routine from its queue, canceled or not: a
/// routine always runs.
///
/// # Safety
///
/// `context` is a call and routine boxed by [`Call::publish`]; a task
/// runs once.
unsafe extern "system" fn run_routine(context: *mut c_void, _canceled: bool) {
    let (call, routine) =
        *unsafe { Box::from_raw(context.cast::<(Arc<Call>, CompletionRoutine)>()) };
    unsafe { routine(call.block()) };
}

/// The call filed under `block`.
fn filed(block: *mut AsyncBlock) -> Option<Arc<Call>> {
    lock(&CALLS).get(&block.addr()).cloned()
}

/// System word `index` of `block`.
///
/// # Safety
///
/// `block` is a live async block.
unsafe fn word<'a>(block: *mut AsyncBlock, index: usize) -> &'a AtomicU64 {
    let internal = unsafe { &raw mut (*block).internal };
    unsafe { AtomicU64::from_ptr(internal.cast::<u64>().wrapping_add(index)) }
}

/// The status and result size `block` records.
///
/// # Safety
///
/// `block` is a live async block.
unsafe fn recorded(block: *mut AsyncBlock) -> (i32, usize) {
    let status = unsafe { word(block, STATUS_WORD) }.load(Ordering::Acquire);
    let size = unsafe { word(block, SIZE_WORD) }.load(Ordering::Acquire);
    (
        u32::try_from(status).map_or(S_OK, u32::cast_signed),
        usize::try_from(size).unwrap_or(usize::MAX),
    )
}

/// Records `status` and `size` in `block`.
///
/// # Safety
///
/// `block` is a live async block.
unsafe fn record(block: *mut AsyncBlock, status: i32, size: usize) {
    let size = u64::try_from(size).unwrap_or(u64::MAX);
    unsafe { word(block, SIZE_WORD) }.store(size, Ordering::Release);
    unsafe { word(block, STATUS_WORD) }.store(u64::from(status.cast_unsigned()), Ordering::Release);
}

/// Whether `block`'s system words are all zero, as in a new block.
///
/// # Safety
///
/// `block` is a live async block.
unsafe fn zeroed(block: *mut AsyncBlock) -> bool {
    (0..4).all(|index| unsafe { word(block, index) }.load(Ordering::Acquire) == 0)
}

/// The status and result size of `block`: its call's while one is filed,
/// else what the block records.
///
/// # Safety
///
/// `block` is a live async block.
unsafe fn status_of(block: *mut AsyncBlock, call: Option<&Arc<Call>>) -> (i32, usize) {
    match call {
        Some(call) => call.status(),
        None => unsafe { recorded(block) },
    }
}

/// Files a new call on `block`, recorded as pending. A block whose call is
/// filed refuses, unless that call is over and the game zeroed the block
/// for a new call: the result left behind is then dropped, its provider's
/// cleanup run.
fn open(block: *mut AsyncBlock, identity: usize, provider: Provider) -> Result<Arc<Call>, i32> {
    if block.is_null() {
        return Err(E_INVALIDARG);
    }
    let handle = unsafe { (*block).queue };
    let queue = tasks::queue(handle).ok_or(E_INVALIDARG)?;
    let call = Arc::new(Call {
        block: block.expose_provenance(),
        identity,
        provider,
        queue,
        state: Mutex::default(),
        finished: Condvar::new(),
    });
    let left = {
        let mut calls = lock(&CALLS);
        if let Some(left) = calls.get(&block.addr())
            && !(left.over() && unsafe { zeroed(block) })
        {
            return Err(E_INVALIDARG);
        }
        unsafe { record(block, E_PENDING, 0) };
        calls.insert(block.addr(), Arc::clone(&call))
    };
    if let Some(left) = left {
        left.release();
    }
    Ok(call)
}

/// Begins a call of the game's on `block` and runs its provider's `Begin`;
/// a failed begin fails the call, so the routine still runs.
fn start(block: *mut AsyncBlock, identity: usize, provider: Provider) -> i32 {
    let call = match open(block, identity, provider) {
        Ok(call) => call,
        Err(failure) => return failure,
    };
    if let Some(result) = call.operate(BEGIN, 0, std::ptr::null_mut())
        && result < 0
    {
        call.complete(result, 0);
    }
    S_OK
}

/// `XAsyncGetStatus(block, wait)`: `E_PENDING` until the call is
/// published. Waiting on a pending call returns once it is, which for a
/// failure or an empty result is after the provider's cleanup.
///
/// # Safety
///
/// `block` is null or an async block.
pub(super) unsafe extern "system" fn status(
    _this: *const Object,
    block: *mut AsyncBlock,
    wait: u8,
) -> i32 {
    if block.is_null() {
        return E_INVALIDARG;
    }
    let Some(call) = filed(block) else {
        return unsafe { recorded(block) }.0;
    };
    let state = lock(&call.state);
    if state.status.is_some() || wait == 0 {
        return state.status.unwrap_or(E_PENDING);
    }
    call.finished
        .wait_while(state, |state| state.status.is_none())
        .unwrap_or_else(PoisonError::into_inner)
        .status
        .unwrap_or(E_PENDING)
}

/// `XAsyncGetResultSize(block, size out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a size.
pub(super) unsafe extern "system" fn result_size(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut usize,
) -> i32 {
    if block.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    let (status, size) = unsafe { status_of(block, filed(block).as_ref()) };
    if status >= 0 {
        unsafe { out.write_unaligned(size) };
    }
    status
}

/// `XAsyncCancel(block)`: the provider of a call no completion claimed yet
/// is asked to cancel, and the call fails with `E_ABORT` unless it
/// completed meanwhile; a completed call is left alone.
///
/// # Safety
///
/// `block` is null or an async block.
pub(super) unsafe extern "system" fn cancel(_this: *const Object, block: *mut AsyncBlock) {
    if block.is_null() {
        return;
    }
    let Some(call) = filed(block).filter(|call| !call.claimed()) else {
        return;
    };
    let _ = call.operate(CANCEL, 0, std::ptr::null_mut());
    call.complete(E_ABORT, 0);
}

/// `XAsyncRun(block, work)`: `work` runs on the block's work port as a call
/// of its own, whose result is what it returns.
///
/// # Safety
///
/// `block` is null or an async block.
pub(super) unsafe extern "system" fn run(
    _this: *const Object,
    block: *mut AsyncBlock,
    work: Option<Work>,
) -> i32 {
    let Some(work) = work else {
        return E_INVALIDARG;
    };
    let call = match open(block, (&raw const RUN).addr(), Provider::Run(work)) {
        Ok(call) => call,
        Err(failure) => return failure,
    };
    let result = call.schedule(0);
    if result < 0 {
        call.complete(result, 0);
    }
    S_OK
}

/// `XAsyncBegin(block, context, identity, name, provider)`.
///
/// # Safety
///
/// `block` is null or an async block.
pub(super) unsafe extern "system" fn begin(
    _this: *const Object,
    block: *mut AsyncBlock,
    context: *mut c_void,
    identity: *const c_void,
    _name: *const c_char,
    provider: Option<ProviderRoutine>,
) -> i32 {
    let Some(routine) = provider else {
        return E_INVALIDARG;
    };
    let context = Context::Game(context.expose_provenance());
    start(block, identity.addr(), Provider::Game(routine, context))
}

/// `XAsyncBeginAlloc(block, identity, name, provider, context size,
/// parameter size, parameters)`: the provider's context is zeroed memory
/// of the call's own, starting with a copy of the parameters.
///
/// # Safety
///
/// `block` is null or an async block; `parameters` is null or
/// `parameters_size` bytes.
pub(super) unsafe extern "system" fn begin_alloc(
    _this: *const Object,
    block: *mut AsyncBlock,
    identity: *const c_void,
    _name: *const c_char,
    provider: Option<ProviderRoutine>,
    context_size: usize,
    parameters_size: usize,
    parameters: *const c_void,
) -> i32 {
    let Some(routine) = provider else {
        return E_INVALIDARG;
    };
    if context_size == 0
        || parameters_size > context_size
        || (parameters_size > 0 && parameters.is_null())
    {
        return E_INVALIDARG;
    }
    let memory = Memory::new(context_size);
    if parameters_size > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(parameters.cast::<u8>(), memory.start(), parameters_size);
        }
    }
    start(
        block,
        identity.addr(),
        Provider::Game(routine, Context::Owned(memory)),
    )
}

/// `XAsyncSchedule(block, delay)`: the provider's `DoWork` on the block's
/// work port.
///
/// # Safety
///
/// `block` is null or an async block.
pub(super) unsafe extern "system" fn schedule(
    _this: *const Object,
    block: *mut AsyncBlock,
    delay_ms: u32,
) -> i32 {
    if block.is_null() {
        return E_INVALIDARG;
    }
    match filed(block) {
        Some(call) if !call.claimed() => call.schedule(delay_ms),
        _ => E_INVALIDARG,
    }
}

/// `XAsyncComplete(block, result, size)`.
///
/// # Safety
///
/// `block` is null or an async block.
pub(super) unsafe extern "system" fn complete(
    _this: *const Object,
    block: *mut AsyncBlock,
    result: i32,
    size: usize,
) {
    if block.is_null() {
        return;
    }
    if let Some(call) = filed(block) {
        call.complete(result, size);
    }
}

/// `XAsyncGetResult(block, identity, buffer size, buffer, used out)`: the
/// provider writes the result into `buffer`, which ends the call.
///
/// # Safety
///
/// `block` is null or an async block; `buffer` is null or `buffer_size`
/// bytes; `used` is null or room for a size.
pub(super) unsafe extern "system" fn result(
    _this: *const Object,
    block: *mut AsyncBlock,
    identity: *const c_void,
    buffer_size: usize,
    buffer: *mut c_void,
    used: *mut usize,
) -> i32 {
    if block.is_null() {
        return E_INVALIDARG;
    }
    let call = filed(block);
    let (status, size) = unsafe { status_of(block, call.as_ref()) };
    if status < 0 {
        return status;
    }
    if size == 0 {
        if !used.is_null() {
            unsafe { used.write_unaligned(0) };
        }
        return status;
    }
    let Some(call) = call else {
        return E_ILLEGAL_METHOD_CALL;
    };
    if call.identity != identity.addr() {
        return E_INVALIDARG;
    }
    if buffer_size < size || buffer.is_null() {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    {
        let mut state = lock(&call.state);
        if state.taken {
            return E_ILLEGAL_METHOD_CALL;
        }
        state.taken = true;
    }
    let Some(outcome) = call.operate(GET_RESULT, buffer_size, buffer) else {
        return E_ILLEGAL_METHOD_CALL;
    };
    if !used.is_null() {
        unsafe { used.write_unaligned(size) };
    }
    call.unfile(&mut lock(&CALLS));
    call.release();
    outcome
}

/// The bytes of `value`, as a result of Ravana's own.
pub fn payload<T: Copy>(value: &T) -> Payload {
    let mut bytes = Box::new_uninit_slice(size_of::<T>());
    let source = std::ptr::from_ref(value).cast::<MaybeUninit<u8>>();
    unsafe { std::ptr::copy_nonoverlapping(source, bytes.as_mut_ptr(), size_of::<T>()) };
    bytes
}

/// Ends a call of Ravana's own on `block` at once: its routine runs as
/// usual, and [`take`] for `identity` hands out `result`'s bytes.
pub fn finish(block: *mut AsyncBlock, identity: usize, result: Result<Payload, i32>) -> i32 {
    let (status, payload) = match result {
        Ok(payload) => (S_OK, payload),
        Err(failure) => (failure, Payload::default()),
    };
    let size = payload.len();
    match open(block, identity, Provider::Own(Mutex::new(payload))) {
        Ok(call) => {
            call.complete(status, size);
            S_OK
        }
        Err(failure) => failure,
    }
}

/// `bytes` as a result of Ravana's own.
pub fn bytes(bytes: &[u8]) -> Payload {
    bytes.iter().copied().map(MaybeUninit::new).collect()
}

/// A call of Ravana's own on `block`, pending until `work`, run on the
/// thread pool, returns its result: the game's thread never waits on it.
pub fn defer(
    block: *mut AsyncBlock,
    identity: usize,
    work: impl FnOnce() -> Result<Payload, i32> + Send + 'static,
) -> i32 {
    let call = match open(block, identity, Provider::Own(Mutex::default())) {
        Ok(call) => call,
        Err(failure) => return failure,
    };
    tasks::spawn(move || {
        let (status, size) = match work() {
            Ok(payload) => {
                let size = payload.len();
                if let Provider::Own(slot) = &call.provider {
                    *lock(slot) = payload;
                }
                (S_OK, size)
            }
            Err(failure) => (failure, 0),
        };
        call.complete(status, size);
    });
    S_OK
}

/// The result of a call of Ravana's own begun for `identity`, written to
/// `out`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a `T`.
pub unsafe fn take<T>(block: *mut AsyncBlock, identity: usize, out: *mut T) -> i32 {
    let identity = std::ptr::without_provenance(identity);
    let none = std::ptr::null_mut();
    unsafe {
        result(
            std::ptr::null(),
            block,
            identity,
            size_of::<T>(),
            out.cast(),
            none,
        )
    }
}

#[cfg(test)]
impl AsyncBlock {
    /// A zeroed block on the process queue, without a routine.
    pub const fn blank() -> Self {
        Self {
            queue: std::ptr::null(),
            context: std::ptr::null_mut(),
            callback: None,
            internal: [0; 4],
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use super::super::tasks::{self, E_ABORT, WORK};
    use super::{
        AsyncBlock, BEGIN, CANCEL, CLEANUP, DO_WORK, E_ILLEGAL_METHOD_CALL, GET_RESULT,
        ProviderData, begin, begin_alloc, cancel, complete, result, result_size, run, schedule,
        status,
    };
    use crate::com::{E_FAIL, E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER, E_PENDING, S_OK};

    /// What the test providers hand out.
    const VALUE: u32 = 0x1234_5678;

    /// The identity test calls begin with.
    const IDENTITY: *const c_void = std::ptr::without_provenance(0x1d);

    /// What a test call saw.
    #[derive(Debug, Default)]
    struct Seen {
        /// Cleanups.
        cleanups: AtomicU32,
        /// Completion routines run.
        routines: AtomicU32,
        /// Cancels.
        cancels: AtomicU32,
    }

    impl Seen {
        /// As a context.
        fn context(&self) -> *mut c_void {
            std::ptr::from_ref(self).cast_mut().cast()
        }

        /// A count.
        fn of(counter: &AtomicU32) -> u32 {
            counter.load(Ordering::SeqCst)
        }
    }

    /// The `Seen` a provider's context is.
    ///
    /// # Safety
    ///
    /// `data` is provider data whose context is a `Seen`.
    unsafe fn seen<'a>(data: *const ProviderData) -> &'a Seen {
        let context = unsafe { (*data).context };
        unsafe { &*context.cast::<Seen>() }
    }

    /// Counts a completion routine into the block's `Seen`.
    unsafe extern "system" fn routine(block: *mut AsyncBlock) {
        let context = unsafe { (*block).context };
        let seen = unsafe { &*context.cast::<Seen>() };
        seen.routines.fetch_add(1, Ordering::SeqCst);
    }

    /// Schedules its work, completes there with a four-byte result, and
    /// counts cancels and cleanups.
    unsafe extern "system" fn provider(op: u32, data: *const ProviderData) -> i32 {
        let block = unsafe { (*data).block };
        let seen = unsafe { seen(data) };
        match op {
            BEGIN => unsafe { schedule(std::ptr::null(), block, 0) },
            DO_WORK => {
                unsafe { complete(std::ptr::null(), block, S_OK, 4) };
                S_OK
            }
            GET_RESULT => {
                let buffer = unsafe { (*data).buffer };
                unsafe { buffer.cast::<u32>().write_unaligned(VALUE) };
                S_OK
            }
            CANCEL => {
                seen.cancels.fetch_add(1, Ordering::SeqCst);
                S_OK
            }
            CLEANUP => {
                seen.cleanups.fetch_add(1, Ordering::SeqCst);
                S_OK
            }
            _ => E_INVALIDARG,
        }
    }

    /// Fails its begin; counts cleanups.
    unsafe extern "system" fn refuses(op: u32, data: *const ProviderData) -> i32 {
        match op {
            BEGIN => E_FAIL,
            CLEANUP => {
                unsafe { seen(data) }
                    .cleanups
                    .fetch_add(1, Ordering::SeqCst);
                S_OK
            }
            _ => S_OK,
        }
    }

    /// Completes at begin with a four-byte result it never writes; counts
    /// cleanups.
    unsafe extern "system" fn keeps(op: u32, data: *const ProviderData) -> i32 {
        match op {
            BEGIN => {
                let block = unsafe { (*data).block };
                unsafe { complete(std::ptr::null(), block, S_OK, 4) };
            }
            CLEANUP => {
                unsafe { seen(data) }
                    .cleanups
                    .fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        }
        S_OK
    }

    /// Completes at begin with eight bytes, its context's first eight.
    unsafe extern "system" fn echoes(op: u32, data: *const ProviderData) -> i32 {
        match op {
            BEGIN => {
                let block = unsafe { (*data).block };
                unsafe { complete(std::ptr::null(), block, S_OK, 8) };
            }
            GET_RESULT => {
                let context = unsafe { (*data).context };
                let buffer = unsafe { (*data).buffer };
                unsafe {
                    std::ptr::copy_nonoverlapping(context.cast::<u8>(), buffer.cast::<u8>(), 8);
                };
            }
            _ => {}
        }
        S_OK
    }

    /// `XAsyncRun` work that succeeds with `S_FALSE`.
    unsafe extern "system" fn work(_block: *mut AsyncBlock) -> i32 {
        1
    }

    /// A new queue of these modes.
    fn queue(work: u32, completion: u32) -> *const c_void {
        let mut handle = std::ptr::null();
        assert_eq!(
            unsafe { tasks::create(std::ptr::null(), work, completion, &raw mut handle) },
            0
        );
        handle
    }

    /// A block on `queue` whose routine counts into `seen`.
    fn new_block(queue: *const c_void, seen: &Seen) -> AsyncBlock {
        AsyncBlock {
            queue,
            context: seen.context(),
            callback: Some(routine),
            internal: [0; 4],
        }
    }

    /// Waits up to five seconds for `done`.
    fn until(done: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    /// A call schedules its work, completes with a result, runs its
    /// routine and hands the result out once, checked, then cleans up.
    #[test]
    fn a_call_hands_out_its_result_once() {
        let this = std::ptr::null();
        let seen = Seen::default();
        let queue = queue(3, 3);
        let mut block = new_block(queue, &seen);
        let block = &raw mut block;
        assert_eq!(
            unsafe {
                begin(
                    this,
                    block,
                    seen.context(),
                    IDENTITY,
                    std::ptr::null(),
                    Some(provider),
                )
            },
            S_OK
        );
        assert_eq!(unsafe { status(this, block, 1) }, S_OK);
        assert_eq!(Seen::of(&seen.routines), 1);
        let mut size = 0;
        assert_eq!(unsafe { result_size(this, block, &raw mut size) }, S_OK);
        assert_eq!(size, 4);
        let mut value = 0_u32;
        let mut used = 0;
        let buffer = (&raw mut value).cast();
        assert_eq!(
            unsafe { result(this, block, IDENTITY, 2, buffer, &raw mut used) },
            E_NOT_SUFFICIENT_BUFFER
        );
        assert_eq!(
            unsafe { result(this, block, std::ptr::null(), 4, buffer, &raw mut used) },
            E_INVALIDARG
        );
        assert_eq!(Seen::of(&seen.cleanups), 0);
        assert_eq!(
            unsafe { result(this, block, IDENTITY, 4, buffer, &raw mut used) },
            S_OK
        );
        assert_eq!((value, used), (VALUE, 4));
        assert_eq!(Seen::of(&seen.cleanups), 1);
        assert_eq!(
            unsafe { result(this, block, IDENTITY, 4, buffer, &raw mut used) },
            E_ILLEGAL_METHOD_CALL
        );
        tasks::close(this, queue);
    }

    /// A failed begin fails the call; its routine still runs.
    #[test]
    fn a_failed_begin_fails_the_call() {
        let this = std::ptr::null();
        let seen = Seen::default();
        let queue = queue(3, 3);
        let mut block = new_block(queue, &seen);
        let block = &raw mut block;
        assert_eq!(
            unsafe {
                begin(
                    this,
                    block,
                    seen.context(),
                    IDENTITY,
                    std::ptr::null(),
                    Some(refuses),
                )
            },
            S_OK
        );
        assert_eq!(unsafe { status(this, block, 0) }, E_FAIL);
        assert_eq!((Seen::of(&seen.routines), Seen::of(&seen.cleanups)), (1, 1));
        let mut size = 0;
        assert_eq!(unsafe { result_size(this, block, &raw mut size) }, E_FAIL);
        tasks::close(this, queue);
    }

    /// A canceled call fails with `E_ABORT`; its work, dispatched later,
    /// does nothing.
    #[test]
    fn a_canceled_call_ends_once() {
        let this = std::ptr::null();
        let seen = Seen::default();
        let queue = queue(0, 3);
        let mut block = new_block(queue, &seen);
        let block = &raw mut block;
        assert_eq!(
            unsafe {
                begin(
                    this,
                    block,
                    seen.context(),
                    IDENTITY,
                    std::ptr::null(),
                    Some(provider),
                )
            },
            S_OK
        );
        assert_eq!(unsafe { status(this, block, 0) }, E_PENDING);
        unsafe { cancel(this, block) };
        assert_eq!(unsafe { status(this, block, 0) }, E_ABORT);
        assert!(tasks::dispatch(this, queue, WORK, 0));
        assert_eq!(unsafe { status(this, block, 0) }, E_ABORT);
        assert_eq!(
            (
                Seen::of(&seen.cancels),
                Seen::of(&seen.cleanups),
                Seen::of(&seen.routines)
            ),
            (1, 1, 1)
        );
        tasks::close(this, queue);
    }

    /// Waiting on a pending call returns once it is published; its
    /// routine, on an immediate completion port, has run by the time the
    /// dispatch that completed it returns.
    #[test]
    fn waiting_ends_when_published() {
        let this = std::ptr::null();
        let seen = Seen::default();
        let queue = queue(0, 3);
        let mut block = new_block(queue, &seen);
        let block = &raw mut block;
        assert_eq!(
            unsafe {
                begin(
                    this,
                    block,
                    seen.context(),
                    IDENTITY,
                    std::ptr::null(),
                    Some(provider),
                )
            },
            S_OK
        );
        let address = block.expose_provenance();
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| {
                let block = std::ptr::with_exposed_provenance_mut::<AsyncBlock>(address);
                unsafe { status(std::ptr::null(), block, 1) }
            });
            std::thread::sleep(Duration::from_millis(50));
            assert!(tasks::dispatch(this, queue, WORK, 0));
            assert_eq!(Seen::of(&seen.routines), 1);
            assert_eq!(waiter.join().ok(), Some(S_OK));
        });
        tasks::close(this, queue);
    }

    /// `XAsyncRun` completes with what its work returns.
    #[test]
    fn run_completes_with_the_work() {
        let this = std::ptr::null();
        let seen = Seen::default();
        let queue = queue(3, 3);
        let mut block = new_block(queue, &seen);
        let block = &raw mut block;
        assert_eq!(unsafe { run(this, block, Some(work)) }, S_OK);
        assert_eq!(unsafe { status(this, block, 0) }, 1);
        assert_eq!(Seen::of(&seen.routines), 1);
        tasks::close(this, queue);
    }

    /// A block whose result was not taken is in use, unless zeroed for a
    /// new call, which drops the old result.
    #[test]
    fn a_zeroed_block_begins_anew() {
        let this = std::ptr::null();
        let seen = Seen::default();
        let queue = queue(3, 3);
        let mut block = new_block(queue, &seen);
        let block = &raw mut block;
        let context = seen.context();
        let begin_keeping = move || unsafe {
            begin(
                this,
                block,
                context,
                IDENTITY,
                std::ptr::null(),
                Some(keeps),
            )
        };
        assert_eq!(begin_keeping(), S_OK);
        assert_eq!(begin_keeping(), E_INVALIDARG);
        unsafe { (*block).internal = [0; 4] };
        assert_eq!(begin_keeping(), S_OK);
        assert_eq!(Seen::of(&seen.cleanups), 1);
        let mut value = 0_u32;
        assert_eq!(
            unsafe {
                result(
                    this,
                    block,
                    IDENTITY,
                    4,
                    (&raw mut value).cast(),
                    std::ptr::null_mut(),
                )
            },
            S_OK
        );
        assert_eq!(Seen::of(&seen.cleanups), 2);
        tasks::close(this, queue);
    }

    /// `XAsyncBeginAlloc` gives the provider its own copy of the
    /// parameters.
    #[test]
    fn begin_alloc_copies_the_parameters() {
        let this = std::ptr::null();
        let seen = Seen::default();
        let queue = queue(3, 3);
        let mut block = new_block(queue, &seen);
        let block = &raw mut block;
        let parameters = 0x0102_0304_0506_0708_u64;
        let source = (&raw const parameters).cast();
        assert_eq!(
            unsafe {
                begin_alloc(
                    this,
                    block,
                    IDENTITY,
                    std::ptr::null(),
                    Some(echoes),
                    0,
                    0,
                    source,
                )
            },
            E_INVALIDARG
        );
        assert_eq!(
            unsafe {
                begin_alloc(
                    this,
                    block,
                    IDENTITY,
                    std::ptr::null(),
                    Some(echoes),
                    16,
                    8,
                    source,
                )
            },
            S_OK
        );
        let mut copy = 0_u64;
        assert_eq!(
            unsafe {
                result(
                    this,
                    block,
                    IDENTITY,
                    8,
                    (&raw mut copy).cast(),
                    std::ptr::null_mut(),
                )
            },
            S_OK
        );
        assert_eq!(copy, parameters);
        tasks::close(this, queue);
    }

    /// A block without a queue uses the process queue.
    #[test]
    fn the_process_queue_runs_calls() {
        let this = std::ptr::null();
        let seen = Seen::default();
        let mut block = new_block(std::ptr::null(), &seen);
        let block = &raw mut block;
        assert_eq!(
            unsafe {
                begin(
                    this,
                    block,
                    seen.context(),
                    IDENTITY,
                    std::ptr::null(),
                    Some(provider),
                )
            },
            S_OK
        );
        assert!(until(|| Seen::of(&seen.routines) == 1));
        let mut value = 0_u32;
        assert_eq!(
            unsafe {
                result(
                    this,
                    block,
                    IDENTITY,
                    4,
                    (&raw mut value).cast(),
                    std::ptr::null_mut(),
                )
            },
            S_OK
        );
        assert_eq!(value, VALUE);
    }
}

#[cfg(test)]
mod cases;
