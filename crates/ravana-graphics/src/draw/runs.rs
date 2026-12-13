//! Runs of the title's indirect executions, on unless
//! `RAVANA_CLAMP_RUNS=0`. An
//! execution of one record with no count that the list's pass of clamps
//! takes, by the same host pipeline and of the same kind as the execution
//! before it in the list, with nothing recorded between them, joins it in
//! one `ExecuteIndirect` whose command signature sets each record's root
//! constants and root constant views, in the order of their root
//! parameters as the device takes them, before its draw or dispatch. The
//! pass writes each record of a run whole, the words of those root
//! arguments, which the processor leaves in the pass's table, then the
//! clamped arguments, and in front of the run's first record how many of
//! its records run. The first execution of a run records its execution at
//! once, reading that count, so a later one joins by adding its record and
//! nothing is held back. An execution joins only where everything else it
//! binds is what the run's first bound, the title made no call between
//! them that records, nothing was recorded into the list since, and the
//! pass holding the run takes its record. A line a second tells the
//! executions that began runs, those that joined one and why the others
//! did not.

use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_SIGNATURE_DESC, D3D12_INDEX_BUFFER_VIEW, D3D12_INDIRECT_ARGUMENT_DESC,
    D3D12_INDIRECT_ARGUMENT_DESC_0, D3D12_INDIRECT_ARGUMENT_DESC_0_1,
    D3D12_INDIRECT_ARGUMENT_DESC_0_2, D3D12_INDIRECT_ARGUMENT_TYPE,
    D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT, D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT_BUFFER_VIEW,
    D3D12_VERTEX_BUFFER_VIEW, ID3D12CommandSignature, ID3D12DescriptorHeap, ID3D12Device,
    ID3D12PipelineState, ID3D12RootSignature,
};
use windows::core::Interface;

use super::binder::{Bind, Recorder};
use super::indirect;
use crate::pipeline::host_build::HostPipeline;
use crate::pipeline::root::{StageRoots, ViewKind};

/// Whether executions run together: `RAVANA_CLAMP_RUNS`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests run executions together only as each test says"
    )
)]
static RUNS: Flag = Flag::new("RAVANA_CLAMP_RUNS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static RUNS_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether executions run together: `RAVANA_CLAMP_RUNS`, on unless 0; in
/// tests only as the test on the thread says.
pub fn on() -> bool {
    #[cfg(test)]
    {
        RUNS_TESTED.get()
    }
    #[cfg(not(test))]
    {
        RUNS.on()
    }
}

/// The run of executions a list holds open: what its first bound, the pass
/// holding its records, and the list's counts after its last execution,
/// which tell whether anything came between it and the next.
#[derive(Debug)]
pub struct OpenRun {
    /// The host pipeline, by its address.
    pub pipeline: usize,
    /// The kind of its executions, as D3D12 numbers the argument.
    pub kind: u32,
    /// What its first execution bound.
    pub bound: Captured,
    /// The pass of many holding its records, by its number in the list.
    pub pass: u64,
    /// The list's title calls after its last execution.
    pub calls: u64,
    /// The list's recordings after its last execution.
    pub recorded: u64,
}

/// The most words of root arguments a record carries ahead of its own:
/// all a root signature holds.
pub const MOST_PREFIX: u32 = 64;

/// The bytes in front of a run's first record holding its count.
pub const RUN_HEADER_BYTES: u32 = 8;

/// Whether a refused signature was said.
static REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// A root argument a run's records carry ahead of their draw or dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carried {
    /// A root constant view at this parameter: its card address, two words,
    /// low word first.
    View(u32),
    /// Root constants at this parameter, of so many words.
    Constants(u32, u32),
}

impl Carried {
    /// Its root parameter.
    pub const fn parameter(self) -> u32 {
        match self {
            Self::View(parameter) | Self::Constants(parameter, _) => parameter,
        }
    }

    /// The words it takes in a record.
    pub const fn words(self) -> u32 {
        match self {
            Self::View(_) => 2,
            Self::Constants(_, words) => words,
        }
    }
}

/// Where a pipeline's records of one kind carry their root arguments: its
/// root constants and root constant views in the order of their root
/// parameters, as the device takes a command signature's arguments only in
/// that order, then the draw or dispatch, each record `stride` bytes from
/// the next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The root arguments carried, their parameters increasing.
    pub carried: Vec<Carried>,
    /// The words of root arguments ahead of the draw or dispatch.
    pub prefix: u32,
    /// The bytes from one record to the next, on 8 bytes, so every
    /// record's root arguments lie as the first's do.
    pub stride: u32,
    /// The kind of the draw or dispatch, as D3D12 numbers the argument.
    pub kind: u32,
}

impl Layout {
    /// The layout of `made`'s records of `kind`, as [`Layout::of_roots`]
    /// says of its stages' roots.
    pub fn of(made: &HostPipeline, kind: u32) -> Option<Self> {
        Self::of_roots(made.stages.iter().map(|stage| &stage.roots), kind)
    }

    /// The layout of records of `kind` by stages whose bindings went where
    /// `roots` says: their constants and their constant views bound as root
    /// views, the title's and those of their tables' constant buffers, by
    /// increasing root parameter; none for a kind not run, a parameter
    /// named twice, or more words than a record may carry.
    pub fn of_roots<'a>(
        roots: impl Iterator<Item = &'a StageRoots> + Clone,
        kind: u32,
    ) -> Option<Self> {
        let arguments = indirect::least_stride(kind)?;
        let title = roots
            .clone()
            .flat_map(|roots| roots.cbvs.iter())
            .filter(|view| !view.tabled)
            .map(|view| view.parameter);
        let tables = roots
            .clone()
            .flat_map(|roots| roots.table_cbvs.iter())
            .filter(|view| view.tabled.is_none())
            .map(|view| view.parameter);
        let views = title.chain(tables).map(Carried::View);
        let constants = roots
            .filter_map(|roots| roots.user)
            .filter(|&(_, words)| words > 0)
            .map(|(parameter, words)| Carried::Constants(parameter, words));
        let mut carried: Vec<Carried> = views.chain(constants).collect();
        carried.sort_unstable_by_key(|argument| argument.parameter());
        if carried
            .windows(2)
            .any(|pair| pair[0].parameter() == pair[1].parameter())
        {
            return None;
        }
        let prefix = carried
            .iter()
            .try_fold(0_u32, |words, argument| words.checked_add(argument.words()))?;
        if prefix > MOST_PREFIX {
            return None;
        }
        let stride = (prefix * 4 + arguments).next_multiple_of(8);
        Some(Self {
            carried,
            prefix,
            stride,
            kind,
        })
    }
}

/// A run's command signature for a pipeline's records of one kind, with
/// their layout.
#[derive(Debug)]
pub struct RunSignature {
    /// The signature.
    pub signature: ID3D12CommandSignature,
    /// Where its records carry their root arguments.
    pub layout: Layout,
}

/// The place of `kind` among a pipeline's kept run signatures.
const fn kind_place(kind: u32) -> Option<usize> {
    match kind {
        indirect::DRAW => Some(0),
        indirect::INDEXED => Some(1),
        indirect::DISPATCH => Some(2),
        indirect::MESH => Some(3),
        _ => None,
    }
}

/// The run signature of `made`'s records of `kind` on `device`: made at
/// its first use and kept with the pipeline; none for a kind not run, a
/// layout of too many words, or a signature the device refused, said once.
pub fn signature<'a>(
    device: &ID3D12Device,
    made: &'a HostPipeline,
    kind: u32,
) -> Option<&'a RunSignature> {
    let place = kind_place(kind)?;
    made.runs
        .get(place)?
        .get_or_init(|| {
            let layout = Layout::of(made, kind)?;
            let signature = make(device, &made.root, &layout)?;
            Some(RunSignature { signature, layout })
        })
        .as_ref()
}

/// A new command signature of `layout` over `root` on `device`: a constant
/// view or constants argument for each root argument carried, in the
/// layout's order of increasing parameters, then the draw or dispatch;
/// none, said once, when refused.
fn make(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    layout: &Layout,
) -> Option<ID3D12CommandSignature> {
    let carried = layout.carried.iter().map(|&argument| match argument {
        Carried::View(parameter) => D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT_BUFFER_VIEW,
            Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                ConstantBufferView: D3D12_INDIRECT_ARGUMENT_DESC_0_2 {
                    RootParameterIndex: parameter,
                },
            },
        },
        Carried::Constants(parameter, words) => D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
            Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 {
                    RootParameterIndex: parameter,
                    DestOffsetIn32BitValues: 0,
                    Num32BitValuesToSet: words,
                },
            },
        },
    });
    let call = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE(layout.kind.cast_signed()),
        ..Default::default()
    };
    let arguments: Vec<D3D12_INDIRECT_ARGUMENT_DESC> = carried.chain([call]).collect();
    let description = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: layout.stride,
        NumArgumentDescs: u32::try_from(arguments.len()).ok()?,
        pArgumentDescs: arguments.as_ptr(),
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    let made =
        unsafe { device.CreateCommandSignature(&raw const description, root, &raw mut signature) };
    match (made, signature) {
        (Ok(()), Some(signature)) => Some(signature),
        (made, _) => {
            if !REFUSED_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", kind = layout.kind, words = layout.prefix, error = ?made.err(), "a run's command signature is refused: its pipeline's executions run one by one");
            }
            None
        }
    }
}

/// One thing a bind records, kept to be compared and recorded later.
#[derive(Debug, Clone)]
enum Step {
    /// The descriptor heaps, views then samplers.
    Heaps([ID3D12DescriptorHeap; 2]),
    /// A root signature, of compute when true.
    RootSignature(bool, ID3D12RootSignature),
    /// The pipeline state.
    Pipeline(ID3D12PipelineState),
    /// A root argument, of compute when true.
    Bind(bool, Bind),
    /// The vertex buffers from slot 0.
    VertexBuffers(Vec<D3D12_VERTEX_BUFFER_VIEW>),
    /// The index buffer.
    IndexBuffer(D3D12_INDEX_BUFFER_VIEW),
}

impl Step {
    /// Whether `self` and `other` set the same, or the same root argument
    /// a run's records carry, whatever its value: constants of one length
    /// at one parameter, or a constant view at one parameter.
    fn alike(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Heaps(ours), Self::Heaps(theirs)) => ours
                .iter()
                .zip(theirs)
                .all(|(ours, theirs)| ours.as_raw() == theirs.as_raw()),
            (Self::RootSignature(compute, ours), Self::RootSignature(other, theirs)) => {
                compute == other && ours.as_raw() == theirs.as_raw()
            }
            (Self::Pipeline(ours), Self::Pipeline(theirs)) => ours.as_raw() == theirs.as_raw(),
            (Self::Bind(compute, ours), Self::Bind(other, theirs)) => {
                compute == other && carried_alike(ours, theirs)
            }
            (Self::VertexBuffers(ours), Self::VertexBuffers(theirs)) => ours == theirs,
            (Self::IndexBuffer(ours), Self::IndexBuffer(theirs)) => ours == theirs,
            _ => false,
        }
    }
}

/// Whether two root arguments are the same, or the same one a run's
/// records carry with another value.
fn carried_alike(ours: &Bind, theirs: &Bind) -> bool {
    match (ours, theirs) {
        (
            Bind::Constants { parameter, words },
            Bind::Constants {
                parameter: other,
                words: others,
            },
        ) => parameter == other && words.len() == others.len(),
        (
            Bind::View {
                parameter,
                kind: ViewKind::Cbv,
                ..
            },
            Bind::View {
                parameter: other,
                kind: ViewKind::Cbv,
                ..
            },
        ) => parameter == other,
        _ => ours == theirs,
    }
}

/// What a bind recorded, kept in order to be compared with another's and
/// recorded on a list later.
#[derive(Debug, Clone, Default)]
pub struct Captured {
    /// The steps, in the order the bind took them.
    steps: Vec<Step>,
}

impl Captured {
    /// Records the steps on `recorder`, in their order.
    pub fn replay(&self, recorder: &mut dyn Recorder) {
        for step in &self.steps {
            match step {
                Step::Heaps(heaps) => recorder.heaps([&heaps[0], &heaps[1]]),
                Step::RootSignature(compute, root) => recorder.root_signature(*compute, root),
                Step::Pipeline(pipeline) => recorder.pipeline(pipeline),
                Step::Bind(compute, bind) => recorder.bind(*compute, bind.clone()),
                Step::VertexBuffers(views) => recorder.vertex_buffers(views),
                Step::IndexBuffer(view) => recorder.index_buffer(view),
            }
        }
    }

    /// Whether `other` set the same as these steps, in the same order, but
    /// for the values of the root arguments a run's records carry.
    pub fn alike(&self, other: &Self) -> bool {
        self.steps.len() == other.steps.len()
            && self
                .steps
                .iter()
                .zip(&other.steps)
                .all(|(ours, theirs)| ours.alike(theirs))
    }

    /// The words of root arguments `layout` puts ahead of a record, in its
    /// order, from the last value each of its parameters was set to: a
    /// constant view's address, low word first, or the constants; none
    /// when one was never set or set to another length.
    pub fn prefix(&self, layout: &Layout) -> Option<Vec<u32>> {
        let mut words = Vec::with_capacity(usize::try_from(layout.prefix).ok()?);
        for &argument in &layout.carried {
            match argument {
                Carried::View(parameter) => {
                    let gpu = self.view_at(parameter)?;
                    words.extend(
                        [gpu & u64::from(u32::MAX), gpu >> 32]
                            .map(|half| u32::try_from(half).unwrap_or(0)),
                    );
                }
                Carried::Constants(parameter, count) => {
                    let set = self.constants_at(parameter)?;
                    if u32::try_from(set.len()).ok()? != count {
                        return None;
                    }
                    words.extend_from_slice(set);
                }
            }
        }
        Some(words)
    }

    /// The card address the constant view at `parameter` was last set to.
    fn view_at(&self, parameter: u32) -> Option<u64> {
        self.steps.iter().rev().find_map(|step| match step {
            Step::Bind(
                _,
                Bind::View {
                    parameter: set,
                    kind: ViewKind::Cbv,
                    gpu,
                },
            ) if *set == parameter => Some(*gpu),
            _ => None,
        })
    }

    /// The words the constants at `parameter` were last set to.
    fn constants_at(&self, parameter: u32) -> Option<&[u32]> {
        self.steps.iter().rev().find_map(|step| match step {
            Step::Bind(
                _,
                Bind::Constants {
                    parameter: set,
                    words,
                },
            ) if *set == parameter => Some(words.as_slice()),
            _ => None,
        })
    }
}

impl Recorder for Captured {
    fn heaps(&mut self, heaps: [&ID3D12DescriptorHeap; 2]) {
        self.steps
            .push(Step::Heaps([heaps[0].clone(), heaps[1].clone()]));
    }

    fn root_signature(&mut self, compute: bool, root: &ID3D12RootSignature) {
        self.steps.push(Step::RootSignature(compute, root.clone()));
    }

    fn pipeline(&mut self, pipeline: &ID3D12PipelineState) {
        self.steps.push(Step::Pipeline(pipeline.clone()));
    }

    fn bind(&mut self, compute: bool, bind: Bind) {
        self.steps.push(Step::Bind(compute, bind));
    }

    fn vertex_buffers(&mut self, views: &[D3D12_VERTEX_BUFFER_VIEW]) {
        self.steps.push(Step::VertexBuffers(views.to_vec()));
    }

    fn index_buffer(&mut self, view: &D3D12_INDEX_BUFFER_VIEW) {
        self.steps.push(Step::IndexBuffer(*view));
    }
}

/// Why an execution a run could take did not join the list's open run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Apart {
    /// No run was open: the list's first, or the run closed.
    Unopened,
    /// The title made a call that records between them.
    Called,
    /// Something was recorded into the list since the run's last
    /// execution.
    Recorded,
    /// Another pipeline or kind.
    Other,
    /// Something it binds besides the root arguments a record carries
    /// differs.
    Bound,
    /// The pass holding the run closed or cannot take its record.
    Pass,
}

/// How one execution a run could take went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// It began a run.
    Head,
    /// It joined the open run.
    Joined,
    /// It ran alone: its pipeline's records cannot be run together.
    Alone,
    /// It did not join the open run, for this.
    Apart(Apart),
}

impl Way {
    /// Its place among the counts.
    const fn index(self) -> usize {
        match self {
            Self::Head => 0,
            Self::Joined => 1,
            Self::Alone => 2,
            Self::Apart(Apart::Unopened) => 3,
            Self::Apart(Apart::Called) => 4,
            Self::Apart(Apart::Recorded) => 5,
            Self::Apart(Apart::Other) => 6,
            Self::Apart(Apart::Bound) => 7,
            Self::Apart(Apart::Pass) => 8,
        }
    }
}

/// The ways counted.
const WAYS: usize = 9;

/// The executions counted each way since the last line.
static COUNTS: [AtomicU64; WAYS] = [const { AtomicU64::new(0) }; WAYS];

/// Counts an execution that went `way`, the line's speaker added at the
/// first.
pub fn count(way: Way) {
    static SPEAKER: Once = Once::new();
    SPEAKER.call_once(|| crate::output::meter::add_speaker(speak));
    COUNTS[way.index()].fetch_add(1, Ordering::Relaxed);
}

/// Says after the frame line, for a second of `frames` frames, how many
/// executions a frame began runs and joined them, ran alone, and why the
/// others did not join the run open before them; nothing without frames
/// or executions.
#[expect(
    clippy::cast_precision_loss,
    reason = "executions and frames in a second are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; WAYS] = std::array::from_fn(|index| COUNTS[index].swap(0, Ordering::Relaxed));
    if frames == 0 || counts.iter().all(|&count| count == 0) {
        return;
    }
    let [
        head,
        joined,
        alone,
        unopened,
        called,
        recorded,
        other,
        bound,
        pass,
    ] = counts.map(|count| count as f64 / frames as f64);
    tracing::info!(
        target: "d3d12",
        runs = format_args!("{head:.1}"),
        joined = format_args!("{joined:.1}"),
        alone = format_args!("{alone:.1}"),
        no_run_open = format_args!("{unopened:.1}"),
        a_call_between = format_args!("{called:.1}"),
        recorded_between = format_args!("{recorded:.1}"),
        another_pipeline = format_args!("{other:.1}"),
        bound_apart = format_args!("{bound:.1}"),
        pass_apart = format_args!("{pass:.1}"),
        "indirect executions run together, a frame"
    );
}

#[cfg(test)]
mod tests;
