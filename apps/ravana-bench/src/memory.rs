//! GPU and CPU bandwidth for each memory kind, and coherence of section
//! memory the GPU uses in place.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use ravana_d3d::{Buffer, ComputeProgram, Gpu, MemoryKind, Timestamps};
use ravana_sys::section::{Section, View};

use crate::rate::gigabytes_per_second;

/// Bytes read per measurement.
const SIZE: usize = 256 << 20;

/// Bytes the CPU reads back from memory that may be slow to read.
const CPU_READ_SIZE: usize = 16 << 20;

/// Timed GPU passes per memory kind, after one warm-up pass.
const RUNS: u32 = 5;

/// Threads per group in every shader here.
const GROUP_THREADS: u32 = 256;

/// Groups in a read pass.
const READ_GROUPS: u32 = 8192;

/// Dwords checked by the coherence test.
const COHERENCE_DWORDS: u32 = 1 << 20;

/// How long the GPU is kept busy before anything is timed.
const WARM_UP: Duration = Duration::from_secs(2);

/// Reads a buffer with 16-byte loads spread over every thread.
const READ_SHADER: &str = r#"
#define ROOT "RootConstants(num32BitConstants=2, b0), SRV(t0), UAV(u0)"
cbuffer Params : register(b0) { uint byte_count; uint thread_count; };
ByteAddressBuffer source : register(t0);
RWByteAddressBuffer sink : register(u0);
[RootSignature(ROOT)]
[numthreads(256, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    uint4 acc = uint4(0, 0, 0, 0);
    for (uint offset = id.x * 16; offset < byte_count; offset += thread_count * 16)
    {
        acc ^= source.Load4(offset);
    }
    uint folded = acc.x ^ acc.y ^ acc.z ^ acc.w;
    if (folded == 0x9E3779B9u)
    {
        sink.Store(0, folded);
    }
}
"#;

/// XORs the first `dword_count` dwords of a buffer into `sink[0]`.
const CHECKSUM_SHADER: &str = r#"
#define ROOT "RootConstants(num32BitConstants=1, b0), SRV(t0), UAV(u0)"
cbuffer Params : register(b0) { uint dword_count; };
ByteAddressBuffer source : register(t0);
RWByteAddressBuffer sink : register(u0);
groupshared uint partial[256];
[RootSignature(ROOT)]
[numthreads(256, 1, 1)]
void main(uint3 id : SV_DispatchThreadID, uint index : SV_GroupIndex)
{
    partial[index] = id.x < dword_count ? source.Load(id.x * 4) : 0;
    GroupMemoryBarrierWithGroupSync();
    for (uint step = 128; step > 0; step >>= 1)
    {
        if (index < step)
        {
            partial[index] ^= partial[index + step];
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (index == 0)
    {
        sink.InterlockedXor(0, partial[0]);
    }
}
"#;

/// Writes `dword_count` dwords of a known sequence into a buffer.
const WRITE_SHADER: &str = r#"
#define ROOT "RootConstants(num32BitConstants=2, b0), UAV(u0)"
cbuffer Params : register(b0) { uint dword_count; uint seed; };
RWByteAddressBuffer target : register(u0);
[RootSignature(ROOT)]
[numthreads(256, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x < dword_count)
    {
        target.Store(id.x * 4, id.x * 2246822519u + seed);
    }
}
"#;

/// The programs and helper buffers every measurement uses.
struct Bench {
    /// The device.
    gpu: Gpu,
    /// The read pass.
    read: ComputeProgram,
    /// Cached system memory the shaders write results into.
    sink: Buffer,
    /// Two timestamps around each pass.
    timestamps: Timestamps,
    /// Random bytes to fill buffers with.
    pattern: Vec<u8>,
}

/// One row of the results table.
struct Row {
    /// What memory was measured.
    name: &'static str,
    /// Median GPU read time over the whole buffer.
    gpu_read: Duration,
    /// CPU time to write the whole buffer, if the CPU can map it.
    cpu_write: Option<Duration>,
    /// CPU time to read [`CPU_READ_SIZE`] bytes, if the CPU can map it.
    cpu_read: Option<Duration>,
}

/// Runs every measurement and prints the table and the coherence result.
///
/// # Errors
///
/// Returns an error when the device, a buffer or a shader cannot be created.
pub(crate) fn run() -> Result<()> {
    let gpu = Gpu::new().context("creating the device")?;
    let mut bench = Bench {
        read: ComputeProgram::compile(&gpu, READ_SHADER)?,
        sink: Buffer::committed(&gpu, MemoryKind::System, 256, true)?,
        timestamps: Timestamps::new(&gpu, 2)?,
        pattern: pattern(SIZE),
        gpu,
    };
    bench.warm_up()?;
    let rows = vec![
        bench.video()?,
        bench.mapped(MemoryKind::VideoMapped, "video, CPU-writable (BAR)")?,
        bench.mapped(MemoryKind::System, "system, cached")?,
        bench.mapped(MemoryKind::Upload, "system, write-combined")?,
        bench.section()?,
    ];
    print_table(&rows);
    println!("\n{}", bench.coherence()?);
    Ok(())
}

impl Bench {
    /// Keeps the GPU reading video memory for [`WARM_UP`] so it runs at full
    /// clocks before anything is timed.
    fn warm_up(&mut self) -> Result<()> {
        let size = u64::try_from(SIZE)?;
        let video = Buffer::committed(&self.gpu, MemoryKind::Video, size, false)?;
        let started = Instant::now();
        while started.elapsed() < WARM_UP {
            self.gpu_read(&video)?;
        }
        Ok(())
    }

    /// Video memory the CPU cannot see, filled through a copy.
    fn video(&mut self) -> Result<Row> {
        let size = u64::try_from(SIZE)?;
        let staging = Buffer::committed(&self.gpu, MemoryKind::Upload, size, false)?;
        ensure!(
            staging.write(0, &self.pattern),
            "staging buffer is not writable"
        );
        let video = Buffer::committed(&self.gpu, MemoryKind::Video, size, false)?;
        self.gpu
            .run(|commands| commands.copy(&video, &staging, size))?;
        Ok(Row {
            name: "video",
            gpu_read: self.gpu_read(&video)?,
            cpu_write: None,
            cpu_read: None,
        })
    }

    /// A committed buffer the CPU maps, written and read by both sides.
    fn mapped(&mut self, kind: MemoryKind, name: &'static str) -> Result<Row> {
        let buffer = Buffer::committed(&self.gpu, kind, u64::try_from(SIZE)?, false)?;
        let started = Instant::now();
        ensure!(buffer.write(0, &self.pattern), "{name} is not writable");
        let cpu_write = started.elapsed();
        let mut scratch = vec![0_u8; CPU_READ_SIZE];
        let started = Instant::now();
        ensure!(buffer.read(0, &mut scratch), "{name} is not readable");
        let cpu_read = started.elapsed();
        Ok(Row {
            name,
            gpu_read: self.gpu_read(&buffer)?,
            cpu_write: Some(cpu_write),
            cpu_read: Some(cpu_read),
        })
    }

    /// A page-file section opened as a heap and used by the GPU in place.
    fn section(&mut self) -> Result<Row> {
        let section = Section::new(SIZE)?;
        let view = section.map()?;
        let started = Instant::now();
        ensure!(view.write(0, &self.pattern), "section view is not writable");
        let cpu_write = started.elapsed();
        let mut scratch = vec![0_u8; CPU_READ_SIZE];
        let started = Instant::now();
        ensure!(view.read(0, &mut scratch), "section view is not readable");
        let cpu_read = started.elapsed();
        let buffer = unsafe {
            Buffer::over_memory(
                &self.gpu,
                view.as_ptr().cast_const().cast(),
                u64::try_from(SIZE)?,
            )
        }
        .context("opening the section as a heap")?;
        Ok(Row {
            name: "system, section in place",
            gpu_read: self.gpu_read(&buffer)?,
            cpu_write: Some(cpu_write),
            cpu_read: Some(cpu_read),
        })
    }

    /// Median time for the GPU to read all of `buffer`, over [`RUNS`] passes.
    fn gpu_read(&mut self, buffer: &Buffer) -> Result<Duration> {
        let constants = [u32::try_from(SIZE)?, GROUP_THREADS * READ_GROUPS];
        let mut times = Vec::new();
        for run in 0..=RUNS {
            let (read, sink, timestamps) = (&self.read, &self.sink, &self.timestamps);
            self.gpu.run(|commands| {
                commands.use_program(read);
                commands.root_constants(0, &constants);
                commands.root_srv(1, buffer);
                commands.root_uav(2, sink);
                commands.timestamp(timestamps, 0);
                commands.dispatch(READ_GROUPS, 1, 1);
                commands.timestamp(timestamps, 1);
                commands.resolve(timestamps);
            })?;
            if run > 0 {
                times.push(
                    self.timestamps
                        .between(0, 1)
                        .context("reading timestamps")?,
                );
            }
        }
        times.sort_unstable();
        times
            .get(times.len() / 2)
            .copied()
            .context("no timed passes")
    }

    /// CPU and GPU writes to section memory used in place, each checked by
    /// the other side.
    fn coherence(&mut self) -> Result<String> {
        let bytes = usize::try_from(COHERENCE_DWORDS)? * 4;
        let section = Section::new(bytes)?;
        let view = section.map()?;
        let buffer = unsafe {
            Buffer::over_memory(
                &self.gpu,
                view.as_ptr().cast_const().cast(),
                u64::try_from(bytes)?,
            )
        }?;
        let cpu_to_gpu = self.cpu_to_gpu(&view, &buffer)?;
        let gpu_to_cpu = self.gpu_to_cpu(&view, &buffer)?;
        Ok(format!(
            "section coherence: CPU writes seen by GPU: {}, GPU writes seen by CPU: {}",
            verdict(cpu_to_gpu),
            verdict(gpu_to_cpu)
        ))
    }

    /// Whether the GPU's checksum of CPU-written section memory is right.
    fn cpu_to_gpu(&mut self, view: &View, buffer: &Buffer) -> Result<bool> {
        let values: Vec<u32> = (0..COHERENCE_DWORDS)
            .map(|i| i.wrapping_mul(2_654_435_761) ^ 0x5A5A_1234)
            .collect();
        let bytes: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        ensure!(view.write(0, &bytes), "section view is not writable");
        let expected = values.iter().fold(0_u32, |acc, value| acc ^ value);
        ensure!(self.sink.write(0, &[0; 4]), "sink is not writable");
        let checksum = ComputeProgram::compile(&self.gpu, CHECKSUM_SHADER)?;
        let groups = COHERENCE_DWORDS.div_ceil(GROUP_THREADS);
        let sink = &self.sink;
        self.gpu.run(|commands| {
            commands.use_program(&checksum);
            commands.root_constants(0, &[COHERENCE_DWORDS]);
            commands.root_srv(1, buffer);
            commands.root_uav(2, sink);
            commands.dispatch(groups, 1, 1);
        })?;
        let mut result = [0_u8; 4];
        ensure!(self.sink.read(0, &mut result), "sink is not readable");
        Ok(u32::from_le_bytes(result) == expected)
    }

    /// Whether the CPU reads back what a GPU pass wrote into section memory.
    fn gpu_to_cpu(&mut self, view: &View, buffer: &Buffer) -> Result<bool> {
        let seed = 0x1357_9BDF_u32;
        let writer = ComputeProgram::compile(&self.gpu, WRITE_SHADER)?;
        let groups = COHERENCE_DWORDS.div_ceil(GROUP_THREADS);
        self.gpu.run(|commands| {
            commands.use_program(&writer);
            commands.root_constants(0, &[COHERENCE_DWORDS, seed]);
            commands.root_uav(1, buffer);
            commands.dispatch(groups, 1, 1);
        })?;
        let mut bytes = vec![0_u8; usize::try_from(COHERENCE_DWORDS)? * 4];
        ensure!(view.read(0, &mut bytes), "section view is not readable");
        let (words, _) = bytes.as_chunks::<4>();
        Ok(words.iter().zip(0_u32..).all(|(word, index)| {
            u32::from_le_bytes(*word) == index.wrapping_mul(2_246_822_519).wrapping_add(seed)
        }))
    }
}

/// `ok` or `MISMATCH`.
fn verdict(ok: bool) -> &'static str {
    if ok { "ok" } else { "MISMATCH" }
}

/// Pseudo-random bytes, so no memory path can benefit from compression.
fn pattern(size: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut bytes = Vec::with_capacity(size);
    while bytes.len() < size {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes.truncate(size);
    bytes
}

/// Prints the results table.
fn print_table(rows: &[Row]) {
    let cell = |time: Option<Duration>, bytes: usize| {
        time.map_or_else(
            || String::from("-"),
            |time| gigabytes_per_second(bytes, time),
        )
    };
    println!(
        "{:<28} {:>12} {:>12} {:>12}",
        "memory", "GPU read", "CPU write", "CPU read"
    );
    for row in rows {
        println!(
            "{:<28} {:>12} {:>12} {:>12}",
            row.name,
            gigabytes_per_second(SIZE, row.gpu_read),
            cell(row.cpu_write, SIZE),
            cell(row.cpu_read, CPU_READ_SIZE)
        );
    }
}
