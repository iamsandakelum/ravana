//! The runtime's translator as `ravana shaders` and `ravana warm` use it:
//! the host's facts read from this PC's card as the runtime reads them, the
//! translator's switches from the environment, translations kept in the
//! cache the runtime reads under one fingerprint, and a pipeline built of
//! each translated program alone, with the root signature its binding asks
//! for.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use ravana_core::switches::{Flag, Number, Rule};
use ravana_d3d::probe::{Vendor, device_capabilities};
use ravana_d3d::{
    ComputeProgram, DescriptorHeap, Gpu, GraphicsProgram, InputKind, RootParameter as Root,
    RootView, StaticSampler as HostSampler, VertexInput,
};
use ravana_programs::cache::Cache;
use ravana_programs::container::{Container, Tag};
use ravana_programs::dxil::container::Kind;
use ravana_programs::dxil::signature::{Component, Semantic};
use ravana_programs::emit::binding::{
    ROOT_SPACE, handle_region, report_from, split_first, title_slots,
};
use ravana_programs::emit::console_signature;
use ravana_programs::emit::feeder;
use ravana_programs::emit::switches::{
    address_run, buffer_handles, buffer_records, host_float, host_wave, images_need,
    ladder_switches, lower_switches, rdna_float,
};
use ravana_programs::emit::translate::{HostProgram, Options, translate};
use ravana_programs::fingerprint::fingerprint;
use ravana_programs::lower::options::HostFacts;
use ravana_programs::replace;

/// The views of a trial heap that holds a raw twin of every slot.
const TWINNED_VIEWS: u32 = 1 << 22;

/// The views of a trial heap of every slot the title may use.
const WHOLE_VIEWS: u32 = 1 << 21;

/// The views of a heap on hosts that cap it, NVIDIA's among them.
const CAPPED_VIEWS: u32 = 1_000_000;

/// The slot the raw twins start at, on a host whose heap holds them.
const TWIN_BASE: u32 = 1 << 21;

/// The waves an RDNA card runs: 32 lanes at the least, 64 at the most.
const RDNA_WAVES: (u32, u32) = (32, 64);

/// Whether the replacements built into Ravana take translations' place:
/// on unless `0`, as the runtime reads it.
static REPLACE: Flag = Flag::new("RAVANA_REPLACE", Rule::OnUnlessZero);

/// Scratch slots `RAVANA_DYNAMIC_SLOTS` asks the runtime's view heaps for.
static DYNAMIC_SLOTS: Number = Number::new("RAVANA_DYNAMIC_SLOTS");

/// Whether the runtime has translated programs report the views they pick
/// past the title slots its heaps keep, `RAVANA_PAST_READS`, only with 1.
static PAST_READS: Flag = Flag::new("RAVANA_PAST_READS", Rule::OnlyIfOne);

/// Whether translated programs report their events, as the runtime's do
/// with `RAVANA_SHADER_EVENTS`, only with 1.
static SHADER_EVENTS: Flag = Flag::new("RAVANA_SHADER_EVENTS", Rule::OnlyIfOne);

/// Whether an AMD card's view heap is held to the views NVIDIA's take, as
/// the runtime holds it: on unless `0`.
static AMD_CAPPED: Flag = Flag::new("RAVANA_AMD_CAPPED_VIEWS", Rule::OnUnlessZero);

/// Whether, on an NVIDIA GPU, the tile programs read their tables' constant
/// buffers through views, as the runtime translates them with
/// `RAVANA_TILE_VIEWS`: on unless `0`.
static TILE_VIEWS: Flag = Flag::new("RAVANA_TILE_VIEWS", Rule::OnUnlessZero);

/// The translator as the commands run it.
#[derive(Debug)]
pub(crate) struct Translator {
    /// What each translation is told.
    options: Options,
    /// The kept translations; none when the cache cannot be opened.
    cache: Option<Cache>,
}

impl Translator {
    /// The translator for this PC's card `gpu`, or for a host it knows
    /// nothing of without one, keeping its translations under `cache`.
    pub(crate) fn open(cache: &Path, gpu: Option<&Gpu>) -> Self {
        let options = options(gpu);
        let cache = Cache::open(cache, &fingerprint(&options)).ok();
        Self { options, cache }
    }

    /// The folder its translations are kept in, its fingerprint's; none
    /// when they cannot be kept.
    pub(crate) fn folder(&self) -> Option<&Path> {
        self.cache.as_ref().map(Cache::folder)
    }

    /// The translation of the container `data`, or why it is refused, and
    /// whether it was kept before: a program a built-in replacement is
    /// written for reads its tables' constant buffers through views, and on
    /// an NVIDIA GPU the tile programs too, with `RAVANA_TILE_VIEWS`, as the
    /// runtime translates them.
    pub(crate) fn translate(&self, data: &[u8]) -> (Result<HostProgram, String>, bool) {
        let mut options = self.options;
        let short = blake3::hash(data).to_hex()[..16].to_string();
        let tiles = TILE_VIEWS.on();
        if options.host.lists_by_address && replace::through_views(&options, &short, tiles) {
            options.host.lists_by_address = false;
        }
        match &self.cache {
            Some(cache) => cache.translate(data, &options),
            None => (
                translate(data, &options).map_err(|error| error.to_string()),
                false,
            ),
        }
    }
}

/// What each translation is told on this PC's card `gpu`, or for a host
/// the translator knows nothing of without one, as the runtime tells it.
pub(crate) fn options(gpu: Option<&Gpu>) -> Options {
    Options {
        host: gpu.map_or_else(HostFacts::default, host_facts),
        switches: lower_switches(|name| std::env::var(name).ok()),
        ladder: ladder_switches(|name| std::env::var(name).ok()),
    }
}

/// The fingerprint a warm's marks are kept under on this PC's card `gpu`:
/// the one the runtime keeps the translations under, and with the
/// replacements built into Ravana taking translations' place on that card,
/// as unless `RAVANA_REPLACE=0` they do on a card of their view heap,
/// their digest, so pipelines a changed set gives are built again.
pub(crate) fn fingerprint_on(gpu: Option<&Gpu>) -> String {
    let options = options(gpu);
    let translations = fingerprint(&options);
    match REPLACE.on().then(|| replace::digest(&options)).flatten() {
        Some(digest) => format!("{translations}\nreplacements {digest}"),
        None => translations,
    }
}

/// What the translator is told of the card `gpu`: its widest wave, as
/// `RAVANA_HOST_WAVE` picks among its waves; the float forms its vendor's
/// own operations stand for, as the switches set them; whether it is an AMD
/// card or an NVIDIA card, and an AMD card's RDNA generation; the null slot
/// and raw twins of the largest view heap a trial makes: on an AMD card the
/// million views capped cards take unless `RAVANA_AMD_CAPPED_VIEWS` is 0,
/// else 2^22 views with raw twins unless `RAVANA_RAW_VIEWS` is 0, else
/// 2^21, else the million; and the
/// slots such a heap shows of a title heap too large for it, with the
/// scratch slots `RAVANA_DYNAMIC_SLOTS` asks for, as the runtime lays its
/// heaps out; with `RAVANA_PAST_READS=1` the first title slot whose reads
/// programs report; tables read through lists unless `RAVANA_TABLE_LISTS`
/// is 0, as the runtime reads them, and unless `RAVANA_LISTS_BY_ADDRESS` is
/// 0, with no raw twins, their constant buffers as root constant views; and
/// with `RAVANA_SHADER_EVENTS=1` that programs report their events; and
/// under the compatibility layer on an NVIDIA card, unless
/// `RAVANA_LAYER_BOUNDED_OFFSETS` is 0, that programs hold raw accesses'
/// bytes below 2 GiB, as the runtime does; buffers read through their
/// records where `RAVANA_BUFFER_RECORDS` is `1` and what they stand on is
/// on, through the fed heap first, the split values those of the run
/// `RAVANA_ADDRESS_RUN` sizes, as the runtime reads them, those whose
/// records do not read by address through the buffer handles they name
/// where `RAVANA_BUFFER_HANDLES` is `1` too; and textures read through
/// their records where `RAVANA_IMAGE_RECORDS` is `1` and what they stand on
/// is on; the handles of both in the region `RAVANA_HANDLE_SLOTS` asks for,
/// laid out in that heap as the runtime lays it out, neither read so where
/// it holds none.
fn host_facts(gpu: &Gpu) -> HostFacts {
    let capabilities = device_capabilities(gpu.device());
    let vendor = gpu.vendor().ok();
    let lanes = (capabilities.wave_lanes_min, capabilities.wave_lanes_max);
    let switch = |name: &str| std::env::var(name).ok();
    let float_forms = match vendor {
        Some(Vendor::Amd) if lanes == RDNA_WAVES => {
            rdna_float(switch("RAVANA_RDNA_FLOAT").as_deref())
        }
        Some(Vendor::Nvidia) => host_float(switch("RAVANA_HOST_FLOAT").as_deref()),
        _ => 0,
    };
    let amd = vendor == Some(Vendor::Amd);
    let nvidia = vendor == Some(Vendor::Nvidia);
    let twins = switch("RAVANA_RAW_VIEWS").as_deref() != Some("0");
    let (null_slot, raw_twins) = if amd && AMD_CAPPED.on() {
        (CAPPED_VIEWS - 1, 0)
    } else if twins && DescriptorHeap::new(gpu, TWINNED_VIEWS).is_ok() {
        (WHOLE_VIEWS - 1, TWIN_BASE)
    } else if DescriptorHeap::new(gpu, WHOLE_VIEWS).is_ok() {
        (WHOLE_VIEWS - 1, 0)
    } else {
        (CAPPED_VIEWS - 1, 0)
    };
    let asked = DYNAMIC_SLOTS
        .get()
        .and_then(|value| u32::try_from(value).ok());
    let records = buffer_records(switch);
    let (standing, handles_asked) = images_need(switch);
    let laid = handle_region(null_slot, handles_asked);
    let images =
        switch("RAVANA_IMAGE_RECORDS").as_deref() == Some("1") && standing && laid.is_some();
    let handled = buffer_handles(switch) && laid.is_some();
    let region = laid.filter(|_| images || handled);
    HostFacts {
        null_slot,
        title_slots: title_slots(null_slot, asked),
        report_from: if PAST_READS.on() {
            report_from(null_slot, asked)
        } else {
            0
        },
        float_forms,
        raw_twins,
        widest_wave: host_wave(lanes, switch("RAVANA_HOST_WAVE").as_deref()),
        table_lists: switch("RAVANA_TABLE_LISTS").as_deref() != Some("0"),
        lists_by_address: switch("RAVANA_TABLE_LISTS").as_deref() != Some("0")
            && switch("RAVANA_LISTS_BY_ADDRESS").as_deref() != Some("0")
            && raw_twins == 0,
        amd,
        nvidia,
        rdna: if amd {
            gpu.chip().map_or(0, |chip| chip.rdna)
        } else {
            0
        },
        layered: ravana_sys::layer::layered(),
        events: SHADER_EVENTS.on(),
        bounded_offsets: ravana_sys::layer::layered()
            && nvidia
            && switch("RAVANA_LAYER_BOUNDED_OFFSETS").as_deref() != Some("0"),
        buffer_records: records,
        buffer_handles: handled,
        split_first: if records {
            split_first(address_run(switch))
        } else {
            0
        },
        copies_run: if records { address_run(switch) } else { 0 },
        fed_path: records,
        image_records: images,
        handle_base: region.map_or(0, |(base, _)| base),
        handles: region.map_or(0, |(_, handles)| handles),
    }
}

/// The root parameters and static samplers the binding of `program` asks
/// for: its user data as root constants, rows of four; its root views in
/// their space, the translator's own slots among them; the view heap as
/// each of its tables of ordered views; and its immediate samplers.
fn bound(program: &HostProgram) -> (Vec<Root>, Vec<HostSampler>) {
    let finished = &program.finished;
    let mut parameters = Vec::new();
    if finished.user_dwords > 0 {
        parameters.push(Root::Constants {
            register: 0,
            count: finished.user_dwords.next_multiple_of(4),
        });
    }
    for (slots, kind) in [
        (&finished.root_cbvs, RootView::Cbv),
        (&finished.root_srvs, RootView::Srv),
        (&finished.root_uavs, RootView::Uav),
    ] {
        parameters.extend(slots.iter().map(|&register| Root::View {
            kind,
            register,
            space: ROOT_SPACE,
        }));
    }
    parameters.extend(finished.ordered.iter().map(|table| Root::HeapViews {
        first: table.space,
        count: 1,
    }));
    let samplers = (0..)
        .zip(&program.static_samplers)
        .map(|(register, sampler)| {
            let sampler = sampler.for_host(false);
            HostSampler {
                register,
                filter: sampler.filter,
                address: sampler.address,
                mip_lod_bias: sampler.mip_lod_bias,
                max_anisotropy: sampler.max_anisotropy,
                comparison: sampler.comparison,
                border: sampler.border,
                min_lod: sampler.min_lod,
                max_lod: sampler.max_lod,
            }
        })
        .collect();
    (parameters, samplers)
}

/// The values the input assembler gives the vertex program `container`:
/// its input signature's elements that are no system values.
///
/// # Errors
///
/// Returns an error when the container or its input signature does not
/// read.
fn vertex_inputs(container: &[u8]) -> Result<Vec<VertexInput>> {
    let parsed = Container::parse(container)?;
    let elements = console_signature::elements(parsed.part(Tag::ISG1))?;
    Ok(elements
        .into_iter()
        .map(|console| console.element)
        .filter(|element| element.semantic == Semantic::Arbitrary)
        .map(|element| VertexInput {
            kind: match element.component {
                Component::U32 => InputKind::Unsigned,
                Component::I32 => InputKind::Signed,
                Component::F32 => InputKind::Float,
            },
            columns: element.columns,
            name: element.name,
            index: element.index,
        })
        .collect())
}

/// Builds the pipeline of the translated program `program` alone on `gpu`:
/// a compute program's own; a vertex or mesh program with a pixel program
/// writing 0; a pixel program fed by a vertex program writing 0 to what it
/// reads. Gives how long the runtime and the driver took to create the
/// pipeline; none for a geometry program, which is not built.
///
/// # Errors
///
/// Returns why the runtime or driver refuses it.
pub(crate) fn build(gpu: &Gpu, program: &HostProgram) -> Result<Option<Duration>> {
    let (parameters, samplers) = bound(program);
    let container = program.finished.container.as_slice();
    let created_in = match program.kind {
        Kind::Compute => {
            ComputeProgram::from_dxil_sampled(gpu, container, &parameters, &samplers, true)?
                .created_in()
        }
        Kind::Vertex => {
            let pixel = feeder::plain_pixel();
            let inputs = vertex_inputs(container).context("reading the vertex inputs")?;
            GraphicsProgram::vertex_sampled(
                gpu,
                [container, &pixel.container],
                &inputs,
                &parameters,
                &samplers,
                true,
            )?
            .created_in()
        }
        Kind::Mesh => {
            let pixel = feeder::plain_pixel();
            GraphicsProgram::mesh_sampled(
                gpu,
                [container, &pixel.container],
                (&parameters, &samplers),
                true,
            )?
            .created_in()
        }
        Kind::Pixel => {
            let parsed = Container::parse(container)?;
            let inputs = console_signature::elements(parsed.part(Tag::ISG1))?;
            let elements: Vec<_> = inputs.into_iter().map(|console| console.element).collect();
            let vertex = feeder::feeding(&elements);
            GraphicsProgram::vertex_sampled(
                gpu,
                [&vertex.container, container],
                &[],
                &parameters,
                &samplers,
                true,
            )?
            .created_in()
        }
        Kind::Geometry => return Ok(None),
    };
    Ok(Some(created_in))
}

/// Why `error` was raised, its causes after it unless the one before
/// already ends with them, as the runtime's errors name their cause
/// themselves.
pub(crate) fn reason(error: &anyhow::Error) -> String {
    let mut out = String::new();
    for cause in error.chain() {
        let text = cause.to_string();
        if out.ends_with(&text) {
            continue;
        }
        if !out.is_empty() {
            out.push_str(": ");
        }
        out.push_str(&text);
    }
    out
}
