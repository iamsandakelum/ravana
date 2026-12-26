//! The PC's graphics device the title's work runs on, made once, when the
//! title makes its own device: on the chosen card at feature level `12_0`,
//! or on the default adapter when that fails. A card without shader model
//! 6.6 and root signatures over directly indexed heaps cannot run the
//! translated programs: the run says so plainly and ends with exit code 3,
//! where it once let every pipeline fail and the title die seconds later
//! with nothing said. Without a device the run goes on and nothing the
//! title records runs. Making it also probes the view limit and works out
//! what the translator is told of the card.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule, Text};
use ravana_d3d::probe::{Capabilities, Chip, Vendor};
use ravana_programs::emit::switches::{host_float, host_wave, rdna_float};
use ravana_programs::lower::options::HostFacts;
use ravana_sys::scheduling::{Scheduling, Switch};
use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_1, D3D_SHADER_MODEL_6_6,
    D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_BACKGROUND_WORK, D3D12_COMMAND_LIST_TYPE_DIRECT,
    D3D12_COMMAND_QUEUE_DESC, D3D12_FEATURE_D3D12_OPTIONS1, D3D12_FEATURE_D3D12_OPTIONS2,
    D3D12_FEATURE_D3D12_OPTIONS16, D3D12_FEATURE_DATA_D3D12_OPTIONS1,
    D3D12_FEATURE_DATA_D3D12_OPTIONS2, D3D12_FEATURE_DATA_D3D12_OPTIONS16,
    D3D12_FEATURE_DATA_SHADER_MODEL, D3D12_FEATURE_SHADER_MODEL, D3D12_FENCE_FLAG_NONE,
    D3D12_MEASUREMENTS_ACTION_KEEP_ALL, D3D12_ROOT_SIGNATURE_DESC1,
    D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
    D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED, D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0, D3D12CreateDevice, D3D12SerializeVersionedRootSignature,
    ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Device6, ID3D12Fence,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_REMOTE, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIAdapter3, IDXGIFactory4,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, INFINITE, TerminateProcess, WaitForSingleObject,
};
use windows::core::{IUnknown, Interface};

use crate::adapter::{self, wide};
use crate::error::{GraphicsError, check};
use crate::output::card_times::between;
use crate::residency::{Event, MappedWait};
use crate::views::{self, ViewLimit};
use crate::{failure, video};

/// The highest value of the submit fence whose signal is on the queue.
static SIGNALLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The highest value of the submit fence whose signal is on the queue:
/// every submission up to it has been put there.
pub fn signalled() -> u64 {
    SIGNALLED.load(std::sync::atomic::Ordering::Acquire)
}

/// The highest value of the submit fence handed out: to a submission
/// published to be sent apart or a signal collected, whose signal may not
/// be on the queue yet, or to one signalled at once.
static NUMBERED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The highest value of the submit fence handed out so far, its signal on
/// the queue or not yet: once the card has finished it, it has run every
/// submission given a value before now, those published and not yet sent
/// among them.
pub fn numbered() -> u64 {
    NUMBERED.load(std::sync::atomic::Ordering::Acquire)
}

/// Notes `value` handed out, as a host the tests make beside the shared one
/// hands out values of its own fence, raising [`numbered`] to it.
#[cfg(test)]
pub(crate) fn numbered_elsewhere(value: u64) {
    NUMBERED.fetch_max(value, std::sync::atomic::Ordering::AcqRel);
}

/// The numbers `open` holds as a line tells them: none, one, or the first
/// and last with how many.
fn open_told(open: &VecDeque<u64>) -> String {
    match (open.front(), open.back()) {
        (Some(first), Some(last)) if first == last => first.to_string(),
        (Some(first), Some(last)) => format!("{first} to {last} ({})", open.len()),
        _ => String::from("none"),
    }
}

/// The next value of the submit fence after `submitted`, the submission
/// lock's count, taken and noted handed out.
fn number(submitted: &mut u64) -> u64 {
    *submitted += 1;
    NUMBERED.fetch_max(*submitted, std::sync::atomic::Ordering::AcqRel);
    *submitted
}

/// A queue of the host's: the main one, which runs Ravana's own work and
/// the game's graphics queues', and the second, beside it, for the game's
/// compute queues' work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HostQueue {
    /// The main queue.
    #[default]
    Main,
    /// The second queue.
    Second,
}

impl HostQueue {
    /// Its place among the two.
    const fn index(self) -> usize {
        match self {
            Self::Main => 0,
            Self::Second => 1,
        }
    }

    /// The other queue.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Main => Self::Second,
            Self::Second => Self::Main,
        }
    }

    /// Its name, as a line tells it.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Second => "second",
        }
    }
}

/// The host's second queue and the fence its submissions signal, at the
/// numbers of the one count of submissions the submit fence's take too.
#[derive(Debug)]
struct Second {
    /// The queue.
    queue: ID3D12CommandQueue,
    /// Its fence.
    fence: ID3D12Fence,
}

/// The numbers of submissions by queue, with two queues: those each queue
/// was given that the card was not yet seen past, in order, the last each
/// was given, and the number of the other queue's each waits behind.
#[derive(Debug, Default)]
struct Numbers {
    /// By queue, the numbers given not yet seen run, in order.
    open: [VecDeque<u64>; 2],
    /// By queue, the last number given.
    last: [u64; 2],
    /// By queue, the other queue's number it was told to wait for last.
    waited: [u64; 2],
}

/// The exit code of a run whose card cannot run the translated programs.
const UNFIT: u32 = 3;

/// Whether the run keeps its pipelines in the pipeline library: on unless
/// `RAVANA_PIPELINE_LIBRARY=0`, which leaves them to the driver's own
/// cache, for a measured run to see what the library costs in memory.
static PIPELINE_LIBRARY: Flag = Flag::new("RAVANA_PIPELINE_LIBRARY", Rule::OnUnlessZero);

/// Microsoft's PCI vendor id: a software adapter.
const MICROSOFT: u32 = 0x1414;

/// AMD's PCI vendor id.
const AMD: u32 = 0x1002;

/// NVIDIA's PCI vendor id.
const NVIDIA: u32 = 0x10DE;

/// The waves RDNA cards run: 32 lanes at the least, 64 at the most.
const RDNA_WAVES: (u32, u32) = (32, 64);

/// A host submission the card takes longer with is warned of.
const SLOW_SUBMISSION: Duration = Duration::from_millis(250);

/// The mesh shader tier of tier 1.
const MESH_TIER_1: i32 = 10;

/// Whether a wait of the host's for the card is cut into one-second waits,
/// each followed by a look at whether the device was lost, said once it
/// passes [`WAIT_TOLD`] and ending the run past [`WAIT_HANG`]:
/// `RAVANA_CARD_WAIT_LIMIT`, on unless 0.
static CARD_WAIT_LIMIT: Flag = Flag::new("RAVANA_CARD_WAIT_LIMIT", Rule::OnUnlessZero);

/// How long one wait of a bounded card wait lasts, in milliseconds.
const WAIT_STEP_MS: u32 = 1_000;

/// A card wait longer than this is said, with what it waits for.
const WAIT_TOLD: Duration = Duration::from_secs(5);

/// A card wait longer than this is taken as the card hung.
const WAIT_HANG: Duration = Duration::from_secs(60);

/// How a bounded wait for the card ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waited {
    /// The card got there.
    Done,
    /// The device was lost meanwhile, with its reason.
    Removed(i32),
    /// The card did not get there within the time given.
    Hung,
}

/// How long the launcher's relay is given to take the last lines.
const RELAY_DEADLINE: Duration = Duration::from_secs(1);

/// The float forms an NVIDIA card takes.
static HOST_FLOAT: Text = Text::new("RAVANA_HOST_FLOAT");

/// The float forms an RDNA card takes.
static RDNA_FLOAT: Text = Text::new("RAVANA_RDNA_FLOAT");

/// Whether the driver may compile programs in the background.
static BACKGROUND: Text = Text::new("RAVANA_D3D12_BACKGROUND");

/// The widest wave programs are lowered for, where the card has more than
/// one.
static HOST_WAVE: Text = Text::new("RAVANA_HOST_WAVE");

/// The host device, once a making was tried: `None` when none could be
/// made.
static HOST: OnceLock<Option<Host>> = OnceLock::new();

/// The PC's graphics device and what was found of its card.
#[derive(Debug)]
pub struct Host {
    /// The device.
    device: ID3D12Device,
    /// The queue the runtime's work runs on.
    queue: ID3D12CommandQueue,
    /// The adapter the device is on, found by its locally unique id.
    adapter: Option<IDXGIAdapter3>,
    /// Whether the device is not on a card with memory of its own.
    software: bool,
    /// The card's vendor, by its PCI id.
    vendor: u32,
    /// The card's maker, an NVIDIA card a translation layer reports under
    /// AMD's id taken as NVIDIA's.
    maker: Vendor,
    /// The least and most lanes its waves have.
    waves: (u32, u32),
    /// The widest wave programs are lowered for, as `RAVANA_HOST_WAVE`
    /// picks among its waves.
    widest: u32,
    /// The RDNA generation of an AMD card's chip; 0 for another card or a
    /// chip the table lacks.
    rdna: u8,
    /// Whether it tests depth bounds.
    depth_bounds: bool,
    /// Whether it makes buffers in the card's own memory that the processor
    /// maps, GPU upload heaps.
    card_mapped: bool,
    /// The view limit.
    views: ViewLimit,
    /// What waits for the card's mappings.
    mapped: MappedWait,
    /// The fence the runtime's submissions signal.
    submit_fence: ID3D12Fence,
    /// The second queue, when the host has one.
    second: Option<Second>,
    /// The numbers of submissions by queue, kept with a second queue.
    numbers: Mutex<Numbers>,
    /// The submission lock, holding the last value signalled on the fence.
    submitted: Mutex<u64>,
    /// Set when the fence reaches a value waited for; only the holder of
    /// the submission lock waits on it.
    submit_event: Event,
}

impl Host {
    /// The device.
    pub fn device(&self) -> &ID3D12Device {
        &self.device
    }

    /// The queue the runtime's work runs on.
    pub fn queue(&self) -> &ID3D12CommandQueue {
        &self.queue
    }

    /// Whether the host has a second queue.
    pub const fn has_second(&self) -> bool {
        self.second.is_some()
    }

    /// The value the card set the fence of `which` to, for the tests.
    #[cfg(test)]
    pub(crate) fn completed_on(&self, which: HostQueue) -> u64 {
        unsafe { self.fence_of(which).GetCompletedValue() }
    }

    /// The queue `which` names: the main queue for the second where the
    /// host has none.
    pub fn queue_on(&self, which: HostQueue) -> &ID3D12CommandQueue {
        match (which, &self.second) {
            (HostQueue::Second, Some(second)) => &second.queue,
            _ => &self.queue,
        }
    }

    /// The fence the submissions to `which` signal.
    fn fence_of(&self, which: HostQueue) -> &ID3D12Fence {
        match (which, &self.second) {
            (HostQueue::Second, Some(second)) => &second.fence,
            _ => &self.submit_fence,
        }
    }

    /// The next number of the one count of submissions after `submitted`,
    /// the submission lock's count, given to a submission to `which` and
    /// kept by queue with a second queue.
    fn number_on(&self, submitted: &mut u64, which: HostQueue) -> u64 {
        let value = number(submitted);
        if self.second.is_some() {
            let mut numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
            let at = which.index();
            numbers.open[at].push_back(value);
            numbers.last[at] = value;
        }
        value
    }

    /// The last number given to a submission to `which`, 0 for none or
    /// with no second queue.
    pub fn last_on(&self, which: HostQueue) -> u64 {
        self.numbers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last[which.index()]
    }

    /// Puts a wait on `which`, on the card, for the other queue to run its
    /// submissions numbered up to `after`, under the submission lock, so
    /// what goes there after it runs behind it, as `order_locked` puts it.
    /// Whether a wait was put.
    pub fn order(&self, which: HostQueue, after: u64) -> bool {
        let _turn = self.turn();
        self.order_locked(which, after)
    }

    /// Puts a wait on `which`, on the card, for the other queue to run its
    /// submissions numbered up to `after`: for the other queue's fence at
    /// the highest of its numbers not above `after` the card has not run
    /// yet, left out where `which` waits behind it already or the host has
    /// no second queue. Whether a wait was put. Called under the
    /// submission lock, as lists go to `which`, so they run behind it.
    fn order_locked(&self, which: HostQueue, after: u64) -> bool {
        if self.second.is_none() {
            return false;
        }
        let other = which.other();
        let fence = self.fence_of(other);
        let mut numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(&target) = numbers.open[other.index()]
            .iter()
            .rev()
            .find(|&&value| value <= after)
        else {
            return false;
        };
        if target <= numbers.waited[which.index()] || unsafe { fence.GetCompletedValue() } >= target
        {
            return false;
        }
        if let Err(error) = unsafe { self.queue_on(which).Wait(fence, target) } {
            failure::fail(&format!(
                "a host queue could not be told to wait for the other: {error}"
            ));
        }
        numbers.waited[which.index()] = target;
        true
    }

    /// The adapter the device is on, when DXGI finds it.
    pub fn adapter(&self) -> Option<&IDXGIAdapter3> {
        self.adapter.as_ref()
    }

    /// Whether the device is not on a card with memory of its own.
    pub fn software(&self) -> bool {
        self.software
    }

    /// The view limit.
    pub fn views(&self) -> ViewLimit {
        self.views
    }

    /// What waits for the card's mappings.
    pub fn mapped(&self) -> &MappedWait {
        &self.mapped
    }

    /// Whether the card tests depth bounds.
    pub fn depth_bounds(&self) -> bool {
        self.depth_bounds
    }

    /// Whether the card makes buffers in its own memory that the processor
    /// maps, GPU upload heaps.
    pub fn card_mapped(&self) -> bool {
        self.card_mapped
    }

    /// Whether the card is an AMD card.
    pub fn amd(&self) -> bool {
        self.maker == Vendor::Amd
    }

    /// Whether the card is an NVIDIA card.
    pub fn nvidia(&self) -> bool {
        self.maker == Vendor::Nvidia
    }

    /// The RDNA generation of an AMD card's chip; 0 for another card or a
    /// chip the table lacks.
    pub const fn rdna(&self) -> u8 {
        self.rdna
    }

    /// What the translator is told of the card: its widest wave as
    /// `RAVANA_HOST_WAVE` picks it, the float forms its vendor's own
    /// operations stand for as the switches set them, the null slot, the
    /// slots its view heaps show of a title heap too large for it, the
    /// first title slot whose reads programs report with
    /// `RAVANA_PAST_READS=1`, the raw twins' base, whether tables are read
    /// through lists, `RAVANA_TABLE_LISTS`, and their constant buffers as
    /// root constant views, `RAVANA_LISTS_BY_ADDRESS`, with no raw twins,
    /// whether it is an AMD card or an NVIDIA card, an AMD card's RDNA
    /// generation, whether it runs under
    /// the compatibility layer that runs Windows programs on Linux, whether
    /// programs report their events, `RAVANA_SHADER_EVENTS=1`, and whether
    /// they hold raw accesses' bytes below 2 GiB, under the compatibility
    /// layer on an NVIDIA card unless `RAVANA_LAYER_BOUNDED_OFFSETS` is 0;
    /// whether buffers are read through their records,
    /// `RAVANA_BUFFER_RECORDS` with what it stands on, through the fed heap
    /// first, a split page's sub-page from the address map's first split
    /// value, and those whose records do not read by address through the
    /// buffer handles they name, `RAVANA_BUFFER_HANDLES` with buffers read
    /// through their records; and whether textures are read through their
    /// records, `RAVANA_IMAGE_RECORDS` with what it stands on
    /// (`crate::draw::images::facts`); the handles of both in the region its
    /// view heaps lay out, neither read so where they lay out none.
    pub fn facts(&self) -> HostFacts {
        let records = crate::draw::records::on();
        let (image_records, _, _) = crate::draw::images::facts(self);
        let laid = crate::descriptor::handles::layout_for(self.views);
        let handled = records && crate::descriptor::buffer_handles::on() && laid.is_some();
        let region = laid.filter(|_| image_records || handled);
        HostFacts {
            null_slot: self.views.null_slot(),
            title_slots: crate::descriptor::pc::title_slots(self.views),
            report_from: crate::descriptor::pc::report_from(self.views),
            float_forms: float_forms(self.vendor, self.waves),
            raw_twins: self.views.twin_base(),
            widest_wave: self.widest,
            table_lists: crate::descriptor::staged::lists_on(),
            lists_by_address: crate::descriptor::staged::lists_on()
                && crate::draw::lists::by_address()
                && self.views.twin_base() == 0,
            amd: self.amd(),
            nvidia: self.nvidia(),
            rdna: self.rdna,
            layered: ravana_sys::layer::layered(),
            events: crate::draw::shader_events::on(),
            bounded_offsets: crate::layer::bounded_offsets(self),
            buffer_records: records,
            buffer_handles: handled,
            split_first: if records {
                crate::memory::address::split_first()
            } else {
                0
            },
            copies_run: if records {
                crate::memory::address::run_slots()
            } else {
                0
            },
            fed_path: records && crate::memory::feed::wanted(),
            image_records,
            handle_base: region.map_or(0, |layout| layout.base),
            handles: region.map_or(0, |layout| layout.handles),
        }
    }

    /// Puts `lists` on the queue without waiting for them, under the
    /// submission lock, so what is run on the queue after them, a
    /// submission waited for among it, runs behind them and the card's
    /// implicit states of their resources decay between the two; they run
    /// behind every send of bytes up on the copy queue so far.
    /// Ravana's own work goes on the main queue behind every submission
    /// to the second queue numbered before it.
    pub fn queue_lists(&self, lists: &[Option<ID3D12CommandList>]) {
        self.queue_lists_on(HostQueue::Main, None, lists);
    }

    /// As [`Host::queue_lists`], on the queue `which` names, behind a wait
    /// for the other queue's submissions numbered up to `after`, or for
    /// `None`, Ravana's own work, every second-queue submission numbered so
    /// far, as `order_locked` puts it; collected in their place on a thread
    /// that collects a submission to be sent apart.
    pub fn queue_lists_on(
        &self,
        which: HostQueue,
        after: Option<u64>,
        lists: &[Option<ID3D12CommandList>],
    ) {
        self.queue_lists_needing((which, after), lists, None);
    }

    /// As [`Host::queue_lists_on`] on the queue `which` names, behind the
    /// wait `after` gives, the lists waiting on the card for the pass of
    /// the fed heap's lane of the copy queue of `need`, the one promised to
    /// their submission, where one is given, rather than for every pass of
    /// that lane so far (`RAVANA_FEED_PROMISED`). While the refresh
    /// trigger's `serial` holds, the card is waited for once they are on
    /// the queue (`crate::output::refresh`).
    pub fn queue_lists_needing(
        &self,
        (which, after): (HostQueue, Option<u64>),
        lists: &[Option<ID3D12CommandList>],
        need: Option<u64>,
    ) {
        if crate::list::send::collect(which, after, lists) {
            return;
        }
        let _turn = self.turn();
        let ordered = self.order_locked(which, after.unwrap_or_else(numbered));
        if ordered {
            between::waited(which, between::WAIT_OTHER);
        }
        if ordered && after.is_none() {
            crate::list::beside::waited(crate::list::beside::Why::Own);
        }
        let queue = self.queue_on(which);
        if crate::memory::copy_queue::behind_for(&self.device, queue, need) {
            between::waited(which, between::WAIT_COPY);
        }
        between::sending(queue, which, lists);
        let began = Instant::now();
        unsafe { queue.ExecuteCommandLists(lists) };
        if crate::output::refresh::serial() {
            crate::output::refresh::finish(&self.device, queue);
        }
        crate::queue::jobs::note_execute(began.elapsed());
        crate::queue::jobs::card_fed();
        self.sent(lists, "a submission");
    }

    /// After `lists` went on the queue as `what`: noted for the report of
    /// a loss, what the debug layer kept moved into the log, and a device
    /// found lost now reported with the lists named, as the runtime
    /// removes a device at once over a list it refuses.
    fn sent(&self, lists: &[Option<ID3D12CommandList>], what: &str) {
        failure::note_sent(lists.len());
        crate::queue::jobs::note_queue_call();
        let _ = crate::removal::layer_messages(&self.device);
        if self.removed().is_some() {
            failure::fail(&format!(
                "{what} of {} lists: {}",
                lists.len(),
                crate::removal::names_of(lists)
            ));
        }
    }

    /// The submission lock, once every submission published to be sent
    /// apart has been sent, spec 03 3.11: the look is made under the lock,
    /// so nothing of another thread's goes to the queue between a
    /// submission's publishing and its sending, and what is put there now
    /// gets a higher value of the submit fence than any published. The
    /// sender itself never waits.
    fn turn(&self) -> std::sync::MutexGuard<'_, u64> {
        loop {
            let turn = self
                .submitted
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !crate::list::send::must_wait() {
                return turn;
            }
            drop(turn);
            crate::list::send::wait_sent();
        }
    }

    /// Publishes a submission prepared to be sent apart, spec 03 3.11: the
    /// next value of the submit fence is taken for it under the submission
    /// lock, and what `sending` makes of that value goes to the sender
    /// before the lock is let go, so every other submission to the queue
    /// comes after it. The value, which the sender signals behind the
    /// submission's lists.
    pub fn publish(&self, sending: impl FnOnce(u64) -> crate::list::send::Sending) -> u64 {
        self.publish_on(HostQueue::Main, sending)
    }

    /// As [`Host::publish`], for a submission to the queue `which` names.
    pub fn publish_on(
        &self,
        which: HostQueue,
        sending: impl FnOnce(u64) -> crate::list::send::Sending,
    ) -> u64 {
        let mut submitted = self
            .submitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let value = self.number_on(&mut submitted, which);
        crate::list::send::push(sending(value));
        value
    }

    /// The value of the submit fence the next submission will be given,
    /// noted handed out ahead of it, kept as the main queue's with a second
    /// queue, as a published submission's is before its signal goes on the
    /// queue, for the tests.
    #[cfg(test)]
    pub(crate) fn number_ahead(&self) -> u64 {
        let submitted = self
            .submitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let value = *submitted + 1;
        NUMBERED.fetch_max(value, std::sync::atomic::Ordering::AcqRel);
        if self.second.is_some() {
            self.numbers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .open[HostQueue::Main.index()]
            .push_back(value);
        }
        value
    }

    /// Signals the submit fence to `value`, a published submission's, behind
    /// what is on the queue, under the submission lock.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the queue refuses the signal.
    pub fn signal_value(&self, value: u64) -> Result<(), GraphicsError> {
        self.signal_value_on(HostQueue::Main, value)
    }

    /// As [`Host::signal_value`], on the queue `which` names and its fence.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the queue refuses the signal.
    pub fn signal_value_on(&self, which: HostQueue, value: u64) -> Result<(), GraphicsError> {
        let _turn = self.turn();
        check("Signal", unsafe {
            self.queue_on(which).Signal(self.fence_of(which), value)
        })?;
        SIGNALLED.fetch_max(value, std::sync::atomic::Ordering::AcqRel);
        Ok(())
    }

    /// Signals the submit fence with the next value behind what is on the
    /// queue, under the submission lock, and does not wait: the value. On a
    /// thread collecting a submission to be sent apart the value is taken
    /// and its signal collected, to go out behind what was collected before
    /// it.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the queue refuses the signal.
    pub fn signal_next(&self) -> Result<u64, GraphicsError> {
        self.signal_next_on(HostQueue::Main)
    }

    /// As [`Host::signal_next`], on the queue `which` names and its fence.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the queue refuses the signal.
    pub fn signal_next_on(&self, which: HostQueue) -> Result<u64, GraphicsError> {
        if crate::list::send::collecting() {
            let mut submitted = self
                .submitted
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let value = self.number_on(&mut submitted, which);
            crate::list::send::collect_signal(value, which);
            return Ok(value);
        }
        let mut submitted = self.turn();
        let value = self.number_on(&mut submitted, which);
        check("Signal", unsafe {
            self.queue_on(which).Signal(self.fence_of(which), value)
        })?;
        SIGNALLED.fetch_max(value, std::sync::atomic::Ordering::AcqRel);
        Ok(value)
    }

    /// Waits on `event` until the card has finished every submission up
    /// to the one numbered `value`, on whichever queue each went: for each
    /// queue's fence at the highest of its numbers not above `value`, a
    /// pass of the fed heap's lane owed and not begun made first, as lists
    /// may wait on the card for it, [`crate::memory::feed::settle`];
    /// whether it could wait.
    pub(crate) fn wait_for(&self, value: u64, event: &Event) -> bool {
        if self.finished() >= value {
            return true;
        }
        crate::memory::feed::settle(self);
        let targets: Vec<(HostQueue, u64)> = if self.second.is_some() {
            let numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
            [HostQueue::Main, HostQueue::Second]
                .into_iter()
                .filter_map(|which| {
                    numbers.open[which.index()]
                        .iter()
                        .rev()
                        .find(|&&open| open <= value)
                        .map(|&open| (which, open))
                })
                .collect()
        } else {
            vec![(HostQueue::Main, value)]
        };
        for (which, target) in targets {
            let fence = self.fence_of(which);
            if unsafe { fence.GetCompletedValue() } >= target {
                continue;
            }
            if unsafe { fence.SetEventOnCompletion(target, event.0) }.is_err() {
                return false;
            }
            let _standing = crate::card_waits::stand(which, target);
            self.wait_card(event.0, "a submission waited for", WAIT_HANG);
        }
        true
    }

    /// Waits for `event`, set by the card as it finishes `what`: at once
    /// with `RAVANA_CARD_WAIT_LIMIT=0`; else a second at a time, the device
    /// looked at between, the wait said once it passes [`WAIT_TOLD`], and the
    /// run ended, saying so, when the device was lost or the card has not
    /// got there within `hang`.
    fn wait_card(&self, event: HANDLE, what: &str, hang: Duration) {
        match self.bounded_wait(event, what, hang) {
            Waited::Done => {}
            Waited::Removed(reason) => failure::fail(&format!(
                "the device was lost ({reason:#x}) while Ravana waited for the card to finish {what}"
            )),
            Waited::Hung => failure::fail(&format!(
                "the card did not finish {what} in {} s: it hangs, or nothing will ever signal the value waited for",
                hang.as_secs()
            )),
        }
    }

    /// Waits for `event` as [`Host::wait_card`] says, `what` naming what it
    /// waits for in the line said past [`WAIT_TOLD`]: how the wait ended.
    pub(crate) fn bounded_wait(&self, event: HANDLE, what: &str, hang: Duration) -> Waited {
        if !CARD_WAIT_LIMIT.on() {
            let _ = unsafe { WaitForSingleObject(event, INFINITE) };
            return Waited::Done;
        }
        let started = Instant::now();
        let mut told = false;
        loop {
            if unsafe { WaitForSingleObject(event, WAIT_STEP_MS) } != WAIT_TIMEOUT {
                return Waited::Done;
            }
            if let Some(reason) = self.removed() {
                return Waited::Removed(reason);
            }
            let waited = started.elapsed();
            if waited >= hang {
                return Waited::Hung;
            }
            if waited >= WAIT_TOLD && !std::mem::replace(&mut told, true) {
                tracing::warn!(target: "d3d12", what, seconds = waited.as_secs(), "a wait of Ravana's for the card stands: the game is held until the card finishes (RAVANA_CARD_WAIT_LIMIT)");
                crate::card_waits::tell(self, what);
            }
        }
    }

    /// The highest number of the one count of submissions below which the
    /// card has finished every submission, on whichever queue each went: the
    /// submit fence's value with no second queue.
    pub fn finished(&self) -> u64 {
        let main = unsafe { self.submit_fence.GetCompletedValue() };
        let Some(second) = &self.second else {
            return main;
        };
        let done = [main, unsafe { second.fence.GetCompletedValue() }];
        let mut numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
        for (open, done) in numbers.open.iter_mut().zip(done) {
            while open.front().is_some_and(|&value| value <= done) {
                open.pop_front();
            }
        }
        numbers
            .open
            .iter()
            .filter_map(|open| open.front().copied())
            .min()
            .map_or_else(numbered, |first| first - 1)
    }

    /// The submit fences as a wait for the card that stands long tells
    /// them: the value the card set each queue's fence to, the highest
    /// value signalled and handed out, with a second queue the numbers each
    /// queue has open, and the submission lock with the last value taken
    /// under it; no lock waited for.
    pub(crate) fn fences_told(&self) -> String {
        let main = unsafe { self.submit_fence.GetCompletedValue() };
        let second = self.second.as_ref().map_or_else(String::new, |second| {
            let done = unsafe { second.fence.GetCompletedValue() };
            let open = crate::card_waits::unless_busy(
                &self.numbers,
                |numbers| {
                    format!(
                        ", open on main {} and second {}",
                        open_told(&numbers.open[HostQueue::Main.index()]),
                        open_told(&numbers.open[HostQueue::Second.index()])
                    )
                },
                String::from(", numbers held"),
            );
            format!(", second {done}{open}")
        });
        let lock = crate::card_waits::unless_busy(
            &self.submitted,
            |submitted| format!("free at {submitted}"),
            String::from("held"),
        );
        format!(
            "main {main}{second}, signalled {}, numbered {}, submission lock {lock}",
            signalled(),
            numbered()
        )
    }

    /// Runs `lists` on the main queue and waits for the card to finish them,
    /// and with a second queue every submission numbered before them on
    /// either queue, under the submission lock, behind every send of bytes
    /// up on the copy queue so far: a submission with nothing in flight. A
    /// pass of the fed heap's lane owed and not begun is made before the
    /// wait, as lists before them may wait on the card for it. One the card
    /// took over 250 ms with is warned of, and a device lost meanwhile ends
    /// the run.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the fence or its event refuses.
    pub fn run_now(&self, lists: &[Option<ID3D12CommandList>]) -> Result<(), GraphicsError> {
        let mut submitted = self.turn();
        let started = Instant::now();
        let value = self.number_on(&mut submitted, HostQueue::Main);
        if self.order_locked(HostQueue::Main, value - 1) {
            between::waited(HostQueue::Main, between::WAIT_OTHER);
            crate::list::beside::waited(crate::list::beside::Why::Own);
        }
        if crate::memory::copy_queue::behind(&self.device, &self.queue) {
            between::waited(HostQueue::Main, between::WAIT_COPY);
        }
        between::sending(&self.queue, HostQueue::Main, lists);
        unsafe { self.queue.ExecuteCommandLists(lists) };
        crate::queue::jobs::card_fed();
        self.sent(lists, "a host submission");
        check("Signal", unsafe {
            self.queue.Signal(&self.submit_fence, value)
        })?;
        SIGNALLED.fetch_max(value, std::sync::atomic::Ordering::AcqRel);
        crate::memory::feed::settle(self);
        if self.second.is_some() {
            if !self.wait_for(value, &self.submit_event) {
                return Err(GraphicsError::Call {
                    call: "SetEventOnCompletion",
                    source: windows::core::Error::empty(),
                });
            }
        } else if unsafe { self.submit_fence.GetCompletedValue() } < value {
            check("SetEventOnCompletion", unsafe {
                self.submit_fence
                    .SetEventOnCompletion(value, self.submit_event.0)
            })?;
            let _standing = crate::card_waits::stand(HostQueue::Main, value);
            self.wait_card(self.submit_event.0, "a host submission", WAIT_HANG);
        }
        drop(submitted);
        let took = started.elapsed();
        if took > SLOW_SUBMISSION {
            tracing::warn!(target: "d3d12", lists = lists.len(), ms = took.as_millis(), "a host submission took the card long");
        }
        if self.removed().is_some() {
            failure::fail(&format!(
                "a host submission of {} lists, waited for: {}",
                lists.len(),
                crate::removal::names_of(lists)
            ));
        }
        Ok(())
    }

    /// The device's removal code, when it was removed.
    pub fn removed(&self) -> Option<i32> {
        unsafe { self.device.GetDeviceRemovedReason() }
            .err()
            .map(|error| error.code().0)
    }

    /// Makes the device on `adapter`, or on the default adapter when there
    /// is none or it makes no device, asking it for NVIDIA Aftermath's
    /// features before anything is made on it when the card driver's dumps
    /// are on.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Unfit`] for a card that cannot run the translated
    /// programs, and [`GraphicsError::Call`] when no device or queue can be
    /// made.
    pub fn on(adapter: Option<&IDXGIAdapter1>) -> Result<Self, GraphicsError> {
        Self::with_queues(adapter, false)
    }

    /// As [`Host::on`], with a second queue beside the main one, of the
    /// same type, and its fence, when `second`.
    ///
    /// # Errors
    ///
    /// As [`Host::on`], and [`GraphicsError::Call`] when the second queue
    /// or its fence cannot be made.
    pub fn with_queues(
        adapter: Option<&IDXGIAdapter1>,
        second: bool,
    ) -> Result<Self, GraphicsError> {
        wait_for_warp(adapter);
        failure::note_timeout_policy();
        let kept = crate::removal::turn_on();
        let debug_layer = crate::removal::turn_on_layer();
        tracing::info!(target: "d3d12", kept, debug_layer, "the device's removal records");
        let chosen = adapter.and_then(|adapter| match device_on(Some(adapter)) {
            Ok(device) => Some(device),
            Err(error) => {
                tracing::warn!(target: "d3d12", %error, "the chosen card made no device; the default adapter is tried");
                None
            }
        });
        let device = match chosen {
            Some(device) => device,
            None => device_on(None)?,
        };
        crate::aftermath::initialize(&device);
        crate::removal::tell_kept(&device);
        let rays = crate::effective::asked().0 == ravana_core::graphics::RayTracing::Hardware;
        crate::layer::tell(&device, rays);
        let adapter = adapter_of(&device);
        let description = adapter
            .as_ref()
            .and_then(|adapter| unsafe { adapter.GetDesc1() }.ok());
        let software = !description.as_ref().is_some_and(on_a_card);
        if let Some(description) = description.as_ref().filter(|_| !software) {
            tracing::info!(target: "d3d12", card = wide(&description.Description), own_mib = description.DedicatedVideoMemory >> 20, "the title's work runs on this card");
            tell_scheduling(description);
        }
        fit(&device)?;
        crate::pipeline::samplers::prime(&device);
        background(&device);
        let waves = waves(&device);
        let depth_bounds = depth_bounds(&device);
        let card_mapped = card_mapped(&device);
        let vendor = description
            .as_ref()
            .map_or(0, |description| description.VendorId);
        let maker = description
            .as_ref()
            .map_or(Vendor::Other(0), |description| {
                Vendor::of_adapter(description.VendorId, &wide(&description.Description))
            });
        let amd = maker == Vendor::Amd;
        let rdna = rdna_of(description.as_ref().filter(|_| amd));
        let widest = host_wave(waves, HOST_WAVE.get());
        tracing::info!(target: "d3d12", least = waves.0, most = waves.1, widest, vendor = format_args!("{vendor:#06x}"), amd, "the card's wave lanes");
        let capabilities = ravana_d3d::probe::device_capabilities(&device);
        tell_capabilities(&capabilities);
        if let Some(description) = description.as_ref().filter(|_| amd) {
            let meshes = capabilities.mesh_shader_tier >= MESH_TIER_1;
            crate::radeon::tell(&device, (description, adapter.as_ref()), waves, meshes);
        }
        let views = views::probe(&device, amd);
        let queue = if let Some(queue) = crate::upscale::device_made(&device) {
            queue
        } else {
            let direct = D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            };
            check("CreateCommandQueue", unsafe {
                device.CreateCommandQueue(&raw const direct)
            })?
        };
        crate::removal::name(&queue, || String::from("the host queue"));
        let submit_fence = check("CreateFence", unsafe {
            device.CreateFence(0, D3D12_FENCE_FLAG_NONE)
        })?;
        let submit_event = Event::new()?;
        let second = if second {
            Some(second_queue(&device)?)
        } else {
            None
        };
        if let Some(adapter) = &adapter {
            let _ = video::video_memory(adapter);
        }
        tracing::info!(target: "d3d12", software, "the card's device is ready");
        Ok(Self {
            device,
            queue,
            adapter,
            software,
            vendor,
            maker,
            waves,
            widest,
            rdna,
            depth_bounds,
            card_mapped,
            views,
            mapped: MappedWait::default(),
            submit_fence,
            second,
            numbers: Mutex::new(Numbers::default()),
            submitted: Mutex::new(0),
            submit_event,
        })
    }
}

/// The RDNA generation of the AMD card `description` describes, as its
/// chip says; 0 for no card or a chip the table lacks.
fn rdna_of(description: Option<&DXGI_ADAPTER_DESC1>) -> u8 {
    description
        .and_then(|description| Chip::of(description.DeviceId, &wide(&description.Description)))
        .map_or(0, |chip| chip.rdna)
}

/// A second direct queue on `device`, beside the main one, named, with a
/// fence of its own: a direct queue takes the host's lists as they are
/// made, every one a direct list, and every state Ravana moves textures to.
///
/// # Errors
///
/// [`GraphicsError::Call`] when the queue or the fence cannot be made.
fn second_queue(device: &ID3D12Device) -> Result<Second, GraphicsError> {
    let direct = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        ..Default::default()
    };
    let queue: ID3D12CommandQueue = check("CreateCommandQueue", unsafe {
        device.CreateCommandQueue(&raw const direct)
    })?;
    crate::removal::name(&queue, || String::from("the host's second queue"));
    let fence = check("CreateFence", unsafe {
        device.CreateFence(0, D3D12_FENCE_FLAG_NONE)
    })?;
    Ok(Second { queue, fence })
}

/// A device at feature level `12_0` on `adapter`, or on the default
/// adapter for `None`.
///
/// # Errors
///
/// [`GraphicsError::Call`] when none is made.
fn device_on(adapter: Option<&IDXGIAdapter1>) -> Result<ID3D12Device, GraphicsError> {
    let mut device: Option<ID3D12Device> = None;
    let unknown = adapter.map(Interface::cast::<IUnknown>).transpose();
    let unknown = check("an adapter's base interface", unknown)?;
    check("D3D12CreateDevice", unsafe {
        D3D12CreateDevice(unknown.as_ref(), D3D_FEATURE_LEVEL_12_0, &raw mut device)
    })?;
    device.ok_or(GraphicsError::Call {
        call: "D3D12CreateDevice",
        source: windows::core::Error::empty(),
    })
}

/// The adapter `device` is on, found by its locally unique id.
fn adapter_of(device: &ID3D12Device) -> Option<IDXGIAdapter3> {
    let factory: IDXGIFactory4 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok()?;
    let luid = unsafe { device.GetAdapterLuid() };
    unsafe { factory.EnumAdapterByLuid(luid) }.ok()
}

/// Waits for WARP's turn for the test on this thread when `adapter` is
/// software, [`crate::tests::hold_warp`].
#[cfg(test)]
fn wait_for_warp(adapter: Option<&IDXGIAdapter1>) {
    let software = adapter
        .and_then(|adapter| unsafe { adapter.GetDesc1() }.ok())
        .is_some_and(|description| !on_a_card(&description));
    if software {
        crate::tests::hold_warp();
    }
}

/// Nothing outside the tests: only they make hosts on WARP beside one
/// another.
#[cfg(not(test))]
const fn wait_for_warp(_: Option<&IDXGIAdapter1>) {}

/// Whether the adapter `description` names is a card: neither software
/// nor remote, not Microsoft's, with memory of its own.
fn on_a_card(description: &DXGI_ADAPTER_DESC1) -> bool {
    let flags =
        u32::try_from(DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0).unwrap_or(0);
    description.Flags & flags == 0
        && description.VendorId != MICROSOFT
        && description.DedicatedVideoMemory > 0
}

/// Logs hardware-accelerated GPU scheduling on the card `description`
/// tells of, which DLSS's frame generation needs: as the card's kernel
/// driver reports it, and Windows' switch for it.
fn tell_scheduling(description: &DXGI_ADAPTER_DESC1) {
    let id = description.AdapterLuid;
    let luid = (u64::from(id.HighPart.cast_unsigned()) << 32) | u64::from(id.LowPart);
    let state = Scheduling::read(luid);
    tracing::info!(target: "d3d12", state = state.words(), switch = Switch::read().words(), "hardware-accelerated GPU scheduling on this card");
}

/// The highest shader model `device` takes up to 6.6, `major.minor`, or
/// `None` when its runtime does not know 6.6.
fn shader_model(device: &ID3D12Device) -> Option<(i32, i32)> {
    let mut data = D3D12_FEATURE_DATA_SHADER_MODEL {
        HighestShaderModel: D3D_SHADER_MODEL_6_6,
    };
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_SHADER_MODEL>()).ok()?;
    let pointer = (&raw mut data).cast::<c_void>();
    unsafe { device.CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL, pointer, size) }.ok()?;
    let model = data.HighestShaderModel.0;
    Some((model >> 4, model & 0xF))
}

/// Whether `device` makes a root signature over directly indexed view and
/// sampler heaps.
fn heaps_indexed(device: &ID3D12Device) -> bool {
    let description = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
                    | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED,
                ..Default::default()
            },
        },
    };
    let mut blob: Option<ID3DBlob> = None;
    if unsafe { D3D12SerializeVersionedRootSignature(&raw const description, &raw mut blob, None) }
        .is_err()
    {
        return false;
    }
    let Some(blob) = blob else {
        return false;
    };
    let start = unsafe { blob.GetBufferPointer() }.cast::<u8>();
    let length = unsafe { blob.GetBufferSize() };
    let bytes = unsafe { std::slice::from_raw_parts(start, length) };
    unsafe { device.CreateRootSignature::<ID3D12RootSignature>(0, bytes) }.is_ok()
}

/// Whether `device` runs the translated programs: shader model 6.6 and
/// root signatures over directly indexed heaps.
///
/// # Errors
///
/// [`GraphicsError::Unfit`] naming the highest model and whether the root
/// signature was made, when either falls short.
fn fit(device: &ID3D12Device) -> Result<(), GraphicsError> {
    let model = shader_model(device);
    let indexed = heaps_indexed(device);
    if model.is_some_and(|model| model >= (6, 6)) && indexed {
        return Ok(());
    }
    Err(GraphicsError::Unfit {
        model: model.map_or_else(
            || String::from("unknown"),
            |(major, minor)| format!("{major}.{minor}"),
        ),
        indexed: if indexed { "was made" } else { "was refused" },
    })
}

/// Turns the driver's background compiling off when
/// `RAVANA_D3D12_BACKGROUND` is 0 and the device takes it.
fn background(device: &ID3D12Device) {
    if BACKGROUND.get() != Some("0") {
        return;
    }
    let Ok(device) = device.cast::<ID3D12Device6>() else {
        return;
    };
    let set = unsafe {
        device.SetBackgroundProcessingMode(
            D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_BACKGROUND_WORK,
            D3D12_MEASUREMENTS_ACTION_KEEP_ALL,
            None,
            None,
        )
    };
    tracing::info!(target: "d3d12", taken = set.is_ok(), "the driver's background compiling turned off");
}

/// The least and most lanes `device`'s waves have; zeros when it does not
/// say.
fn waves(device: &ID3D12Device) -> (u32, u32) {
    let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS1>()).unwrap_or(0);
    let pointer = (&raw mut data).cast::<c_void>();
    match unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS1, pointer, size) } {
        Ok(()) => (data.WaveLaneCountMin, data.WaveLaneCountMax),
        Err(_) => (0, 0),
    }
}

/// Whether `device` makes buffers in the card's own memory that the
/// processor maps, GPU upload heaps; not when it does not say.
fn card_mapped(device: &ID3D12Device) -> bool {
    let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS16>()).unwrap_or(0);
    let pointer = (&raw mut data).cast::<c_void>();
    unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS16, pointer, size) }
        .is_ok_and(|()| data.GPUUploadHeapSupported.as_bool())
}

/// Whether `device` tests depth bounds; not when it does not say.
fn depth_bounds(device: &ID3D12Device) -> bool {
    let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS2::default();
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS2>()).unwrap_or(0);
    let pointer = (&raw mut data).cast::<c_void>();
    unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS2, pointer, size) }
        .is_ok_and(|()| data.DepthBoundsTestSupported.as_bool())
}

/// The float forms a card of `vendor` with `waves` takes: an RDNA card's
/// as `RAVANA_RDNA_FLOAT` sets them, an NVIDIA card's as
/// `RAVANA_HOST_FLOAT` sets them, none on others.
pub fn float_forms(vendor: u32, waves: (u32, u32)) -> u32 {
    match vendor {
        AMD if waves == RDNA_WAVES => rdna_float(RDNA_FLOAT.get()),
        NVIDIA => host_float(HOST_FLOAT.get()),
        _ => 0,
    }
}

/// Tells the log what the card's device supports, as `capabilities` says:
/// its shader model and waves' lanes, its tiers of mesh programs, ray
/// tracing, binding and tiled resources, the most views and samplers its
/// heaps hold, and each feature the translated programs and Ravana lean on.
fn tell_capabilities(capabilities: &Capabilities) {
    let (major, minor) = capabilities.shader_model;
    tracing::info!(target: "d3d12", model = format_args!("{major}.{minor}"), lanes = format_args!("{}-{}", capabilities.wave_lanes_min, capabilities.wave_lanes_max), mesh = capabilities.mesh_shader_tier, rays = capabilities.raytracing_tier, binding = capabilities.resource_binding_tier, tiled = capabilities.tiled_resources_tier, views = capabilities.max_view_heap, samplers = capabilities.max_sampler_heap, enhanced_barriers = capabilities.enhanced_barriers, upload_heaps = capabilities.gpu_upload_heap, typed_loads = capabilities.typed_uav_loads, int64 = capabilities.int64_ops, int64_typed_atomics = capabilities.atomic_int64_typed, int64_heap_atomics = capabilities.atomic_int64_heap, barycentrics = capabilities.barycentrics, half = capabilities.native_16_bit, relaxed_casts = capabilities.relaxed_format_casting, aniso_point_mips = capabilities.aniso_point_mip, "what the card's device supports");
}

/// Ends the run because the card cannot run the translated programs:
/// `error` and what to do, logged and printed, then exit code 3.
fn unfit(error: &GraphicsError) -> ! {
    let text = format!(
        "Ravana cannot run on this graphics card: {error}. The translated programs need shader model 6.6 and directly indexed heaps, which Windows 11's Direct3D 12 and a current driver give."
    );
    tracing::error!(target: "d3d12", "{text}");
    let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{text}\n").as_bytes());
    ravana_core::relay::flush(RELAY_DEADLINE);
    let process = unsafe { GetCurrentProcess() };
    let _ = unsafe { TerminateProcess(process, UNFIT) };
    std::process::exit(3)
}

/// The host device, made the first time on the chosen card; `None` when
/// none could be made, warned of once. A card that cannot run the
/// translated programs ends the run. The program a send stores its short
/// runs with is made ahead once the host is.
pub fn host() -> Option<&'static Host> {
    let made = HOST.get_or_init(|| {
        let card = adapter::chosen();
        let second = crate::list::beside::wanted();
        match Host::with_queues(card.as_ref().map(|card| &card.adapter), second) {
            Ok(host) => {
                ravana_core::vitals::card_from(card_memory);
                if !PIPELINE_LIBRARY.on() {
                    crate::pipeline::library::turn_off();
                }
                Some(host)
            }
            Err(error @ GraphicsError::Unfit { .. }) => unfit(&error),
            Err(error) => {
                tracing::warn!(target: "d3d12", %error, "no host graphics device: nothing the title records will run");
                None
            }
        }
    })
    .as_ref();
    if let Some(host) = made {
        crate::memory::own::prepare(host);
    }
    made
}

/// The card's memory in use and its budget, in bytes, for the run's
/// panel; `None` before the host device is made or when Windows does not
/// tell them.
fn card_memory() -> Option<(u64, u64)> {
    let memory = made()?.adapter().and_then(video::video_memory)?;
    Some((memory.used, memory.budget))
}

/// The host device when it was made already; never makes it.
pub fn made() -> Option<&'static Host> {
    HOST.get().and_then(Option::as_ref)
}

/// Whether the run's card is an AMD card: the host's, once it is made;
/// before then the card the host will be made on, as its adapter's
/// description says, found once. Never makes the host.
pub fn amd_card() -> bool {
    static CHOSEN: OnceLock<bool> = OnceLock::new();
    if let Some(host) = made() {
        return host.amd();
    }
    *CHOSEN.get_or_init(|| {
        adapter::chosen()
            .and_then(|card| unsafe { card.adapter.GetDesc1() }.ok())
            .is_some_and(|description| {
                Vendor::of_adapter(description.VendorId, &wide(&description.Description))
                    == Vendor::Amd
            })
    })
}

/// `RAVANA_LAYER_NO_AMD_WORKAROUNDS`: `0` applies the workarounds for
/// AMD's own Windows driver under the compatibility layer too.
static LAYER_NO_AMD_WORKAROUNDS: Flag =
    Flag::new("RAVANA_LAYER_NO_AMD_WORKAROUNDS", Rule::OnUnlessZero);

/// Whether the workarounds for AMD's own Windows driver apply, where the
/// process runs under the compatibility layer as `layered` says and the
/// switch that leaves them out there is as `switch` says: everywhere but
/// under the layer, where the D3D12-to-Vulkan layer and a Vulkan driver
/// build the pipelines, unless the switch is off.
pub(crate) const fn own_driver_workarounds(layered: bool, switch: bool) -> bool {
    !(layered && switch)
}

/// Whether the workarounds for AMD's own Windows driver apply to this
/// run: everywhere but under the compatibility layer, unless
/// `RAVANA_LAYER_NO_AMD_WORKAROUNDS=0`.
pub fn amd_workarounds() -> bool {
    own_driver_workarounds(ravana_sys::layer::layered(), LAYER_NO_AMD_WORKAROUNDS.on())
}

/// Whether the run's card is an AMD card run by AMD's own Windows driver,
/// whose workarounds apply: [`amd_card`] where [`amd_workarounds`].
pub fn amd_own_driver() -> bool {
    amd_workarounds() && amd_card()
}

/// The RDNA generation of the run's AMD card, as its chip says: the
/// host's, once it is made; before then the card the host will be made on,
/// found once; 0 for another card or a chip the table lacks. Never makes
/// the host.
pub fn amd_rdna() -> u8 {
    static CHOSEN: OnceLock<u8> = OnceLock::new();
    if let Some(host) = made() {
        return host.rdna();
    }
    *CHOSEN.get_or_init(|| {
        adapter::chosen()
            .and_then(|card| unsafe { card.adapter.GetDesc1() }.ok())
            .filter(|description| {
                Vendor::of_adapter(description.VendorId, &wide(&description.Description))
                    == Vendor::Amd
            })
            .and_then(|description| Chip::of(description.DeviceId, &wide(&description.Description)))
            .map_or(0, |chip| chip.rdna)
    })
}

/// Whether the run's card is an NVIDIA card: the host's, once it is made;
/// before then the card the host will be made on, as its adapter's
/// description says, found once. Never makes the host.
pub fn nvidia_card() -> bool {
    static CHOSEN: OnceLock<bool> = OnceLock::new();
    if let Some(host) = made() {
        return host.nvidia();
    }
    *CHOSEN.get_or_init(|| {
        adapter::chosen()
            .and_then(|card| unsafe { card.adapter.GetDesc1() }.ok())
            .is_some_and(|description| {
                Vendor::of_adapter(description.VendorId, &wide(&description.Description))
                    == Vendor::Nvidia
            })
    })
}

/// The host device's removal code, when it was made and then removed.
pub fn removed_reason() -> Option<i32> {
    made().and_then(Host::removed)
}
