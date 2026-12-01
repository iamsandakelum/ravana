//! `RAVANA_PROBE=memory`: once the game has booted, a compute pass reads
//! random mapped pages through the page directory and its windows, as
//! translated programs find memory, and checksums them against the CPU's
//! bytes of the same sections. Pages the game changes while the probe runs
//! are told apart by checksumming them on the CPU before and after.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use ravana_d3d::{Buffer, ComputeProgram, Gpu, MemoryKind};
use ravana_sys::section::View;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use crate::directory::PAGE_BITS;
use crate::title::{Title, title};
use crate::views::Views;

/// How many pages one pass reads.
const PAGES: usize = 1024;

/// Dwords per 64 KiB page.
const DWORDS: usize = 1 << 14;

/// When the passes run, after the game's memory is on the GPU.
const PASSES: [Duration; 2] = [Duration::from_secs(12), Duration::from_secs(12)];

/// The longest a pass waits for arenas still opening.
const OPENING: Duration = Duration::from_secs(120);

/// The checksum program: one group per page reads the page's directory
/// entry from view 1, then the page through the view it names, and stores
/// a plain and a weighted sum of its dwords. The table spans the whole
/// view heap from slot 0.
const CHECKSUM: &str = r#"
#define RS "DescriptorTable(UAV(u0, numDescriptors = unbounded, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE)), UAV(u0, space = 1), RootConstants(num32BitConstants = 1, b0)"
RWByteAddressBuffer views[] : register(u0, space0);
RWByteAddressBuffer io : register(u0, space1);
cbuffer Probe : register(b0) { uint pages; };
groupshared uint sums[2];
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint lane : SV_GroupIndex)
{
    if (lane == 0) { sums[0] = 0; sums[1] = 0; }
    GroupMemoryBarrierWithGroupSync();
    uint page = io.Load(group.x * 16);
    uint2 entry = views[1].Load2(page * 8);
    uint plain = 0;
    uint weighted = 0;
    for (uint i = lane; i < 16384; i += 64)
    {
        uint word = views[NonUniformResourceIndex(entry.x)].Load(entry.y + i * 4);
        plain += word;
        weighted += word * (2 * i + 1);
    }
    InterlockedAdd(sums[0], plain);
    InterlockedAdd(sums[1], weighted);
    GroupMemoryBarrierWithGroupSync();
    if (lane == 0) { io.Store2(group.x * 16 + 8, uint2(sums[0], sums[1])); }
}
"#;

/// The plain and weighted sums of a page's dwords, as the program makes
/// them.
pub(crate) fn checksum(page: &[u8]) -> (u32, u32) {
    let mut plain = 0_u32;
    let mut weighted = 0_u32;
    for (index, word) in (0_u32..).zip(page.as_chunks::<4>().0) {
        let value = u32::from_le_bytes(*word);
        plain = plain.wrapping_add(value);
        weighted = weighted.wrapping_add(value.wrapping_mul(2 * index + 1));
    }
    (plain, weighted)
}

/// What one pass found.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// Pages read.
    pub(crate) pages: usize,
    /// Pages whose GPU sums equal the CPU's.
    pub(crate) equal: usize,
    /// Pages the game changed during the pass whose GPU sums match one of
    /// the CPU's.
    pub(crate) changing: usize,
    /// Pages the game changed during the pass whose GPU sums match neither.
    pub(crate) busy: usize,
    /// Pages the CPU saw unchanged whose GPU sums differ.
    pub(crate) failed: usize,
    /// Pages whose arena is not open on the GPU.
    pub(crate) unopened: usize,
    /// Pages fixed-function work would find elsewhere than shaders do.
    pub(crate) unresolved: usize,
}

impl Outcome {
    /// Whether every page the GPU read agrees with the CPU, and every page
    /// resolves where shaders find it.
    pub(crate) fn passed(&self) -> bool {
        self.failed == 0 && self.unopened == 0 && self.unresolved == 0 && self.pages > 0
    }
}

/// Whether page `page` resolves, for fixed-function work, to the arena
/// buffer and offset where shaders find it.
fn resolves(memory: &Title, page: usize) -> bool {
    let Some((arena, offset)) = memory.locate(page) else {
        return false;
    };
    let Some(placed) = arena.gpu_side() else {
        return false;
    };
    memory
        .resolve((page as u64) << PAGE_BITS, 1 << PAGE_BITS)
        .is_some_and(|found| {
            found.offset == offset
                && found.gpu == placed.gpu() + offset
                && std::ptr::eq(found.buffer, placed.buffer())
        })
}

/// The CPU's sums of every page in `pages`, through views of their
/// sections kept in `views`; `None` for a page no arena holds.
fn cpu_sums(
    memory: &Title,
    pages: &[usize],
    views: &mut HashMap<u64, Option<View>>,
) -> Vec<Option<(u32, u32)>> {
    pages
        .iter()
        .map(|&page| {
            let (arena, offset) = memory.locate(page)?;
            let view = views
                .entry(arena.id())
                .or_insert_with(|| arena.section().map().ok())
                .as_ref()?;
            let mut bytes = vec![0_u8; DWORDS * 4];
            view.read(usize::try_from(offset).ok()?, &mut bytes)
                .then(|| checksum(&bytes))
        })
        .collect()
}

/// Reads `pages` through `memory`'s directory with the program on `gpu`
/// and compares them with the CPU's bytes.
///
/// # Errors
///
/// Returns a message when the program or its buffers cannot be made.
pub(crate) fn pass(gpu: &mut Gpu, memory: &Title, pages: &[usize]) -> Result<Outcome, String> {
    let views: &Views = memory.views().ok_or("no views yet")?;
    let program = ComputeProgram::compile(gpu, CHECKSUM).map_err(|error| error.to_string())?;
    let io_bytes = (pages.len().max(1) * 16) as u64;
    let io = Buffer::committed(gpu, MemoryKind::System, io_bytes, true)
        .map_err(|error| error.to_string())?;
    let input: Vec<u8> = pages
        .iter()
        .flat_map(|&page| {
            let page = u32::try_from(page).unwrap_or(0);
            [page, 0, 0, 0].into_iter().flat_map(u32::to_le_bytes)
        })
        .collect();
    if !io.write(0, &input) {
        return Err(String::from("the page list does not fit"));
    }
    let mut sections = HashMap::new();
    let before = cpu_sums(memory, pages, &mut sections);
    let count = u32::try_from(pages.len()).map_err(|error| error.to_string())?;
    let table = views.gpu_handle(0).ok_or("no table")?;
    gpu.run(|commands| {
        let heaps = [Some(views.heap().clone())];
        unsafe { commands.list().SetDescriptorHeaps(&heaps) };
        commands.use_program(&program);
        unsafe { commands.list().SetComputeRootDescriptorTable(0, table) };
        commands.root_uav(1, &io);
        commands.root_constants(2, &[count]);
        commands.dispatch(count, 1, 1);
    })
    .map_err(|error| error.to_string())?;
    let after = cpu_sums(memory, pages, &mut sections);
    let mut output = vec![0_u8; input.len()];
    if !io.read(0, &mut output) {
        return Err(String::from("the results cannot be read"));
    }
    let mut outcome = Outcome {
        pages: pages.len(),
        ..Outcome::default()
    };
    let mut failures = Vec::new();
    for (index, (&page, record)) in pages.iter().zip(output.as_chunks::<16>().0).enumerate() {
        let gpu_sums = (
            u32::from_le_bytes([record[8], record[9], record[10], record[11]]),
            u32::from_le_bytes([record[12], record[13], record[14], record[15]]),
        );
        let opened = memory
            .locate(page)
            .is_some_and(|(arena, _)| arena.gpu_side().is_some());
        if opened && !resolves(memory, page) {
            outcome.unresolved += 1;
        }
        match (
            before.get(index).copied().flatten(),
            after.get(index).copied().flatten(),
        ) {
            _ if !opened => outcome.unopened += 1,
            (Some(first), Some(second)) if first == second => {
                if gpu_sums == first {
                    outcome.equal += 1;
                } else {
                    outcome.failed += 1;
                    failures.push((page, first, gpu_sums));
                }
            }
            (Some(first), Some(second)) if gpu_sums == first || gpu_sums == second => {
                outcome.changing += 1;
            }
            _ => outcome.busy += 1,
        }
    }
    for (page, cpu, gpu_sums) in failures.into_iter().take(4) {
        tracing::warn!(
            target: "d3d12",
            address = format_args!("{:#x}", (page as u64) << PAGE_BITS),
            cpu = format_args!("{:08x}/{:08x}", cpu.0, cpu.1),
            gpu = format_args!("{:08x}/{:08x}", gpu_sums.0, gpu_sums.1),
            "the GPU read a page other than the CPU's"
        );
    }
    Ok(outcome)
}

/// Up to `count` of `pages`, picked at random with `seed`.
pub(crate) fn sample(pages: &[usize], count: usize, seed: u64) -> Vec<usize> {
    if pages.len() <= count {
        return pages.to_vec();
    }
    let mut state = seed | 1;
    let mut picked = Vec::with_capacity(count);
    while picked.len() < count {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let at = usize::try_from(state % pages.len() as u64).unwrap_or(0);
        picked.push(pages[at]);
    }
    picked
}

/// Starts the memory probe when `RAVANA_PROBE` asks for it: passes on a
/// thread of their own, each logged.
pub(crate) fn start(device: &ID3D12Device) {
    let asked = std::env::var("RAVANA_PROBE").is_ok_and(|probes| {
        probes
            .split(',')
            .any(|probe| probe.trim().eq_ignore_ascii_case("memory"))
    });
    if !asked {
        return;
    }
    let device = device.clone();
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana memory probe"))
        .spawn(move || run(&device));
    if let Err(error) = spawned {
        tracing::error!(target: "d3d12", %error, "no thread for the memory probe");
    }
}

/// Runs the passes on `device`, making the probe's queue once the first
/// pass is due.
fn run(device: &ID3D12Device) {
    tracing::info!(target: "d3d12", passes = PASSES.len(), "the memory probe waits for the game to boot");
    let memory = title();
    let mut gpu: Option<Gpu> = None;
    for (number, wait) in (1..).zip(PASSES) {
        std::thread::sleep(wait);
        if !memory.wait_open(OPENING) {
            tracing::warn!(target: "d3d12", pass = number, "arenas are still opening; the probe reads what is open");
        }
        if gpu.is_none() {
            match Gpu::with_device(device.clone()) {
                Ok(made) => gpu = Some(made),
                Err(error) => {
                    tracing::error!(target: "d3d12", %error, "the memory probe has no queue");
                    return;
                }
            }
        }
        let Some(gpu) = gpu.as_mut() else {
            return;
        };
        let mapped = memory.directory().mapped_pages();
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let seed = u64::try_from(now & u128::from(u64::MAX)).unwrap_or(0) ^ mapped.len() as u64;
        let pages = sample(&mapped, PAGES, seed);
        tracing::info!(
            target: "d3d12",
            pass = number,
            pages = pages.len(),
            mapped = mapped.len(),
            "the memory probe reads pages through the directory"
        );
        let started = Instant::now();
        match pass(gpu, memory, &pages) {
            Ok(outcome) if outcome.passed() => tracing::info!(
                target: "d3d12",
                pass = number,
                mapped = mapped.len(),
                pages = outcome.pages,
                equal = outcome.equal,
                changing = outcome.changing,
                busy = outcome.busy,
                ms = started.elapsed().as_millis(),
                "memory probe passed"
            ),
            Ok(outcome) => tracing::warn!(
                target: "d3d12",
                pass = number,
                mapped = mapped.len(),
                pages = outcome.pages,
                equal = outcome.equal,
                changing = outcome.changing,
                busy = outcome.busy,
                failed = outcome.failed,
                unopened = outcome.unopened,
                unresolved = outcome.unresolved,
                "memory probe failed"
            ),
            Err(error) => {
                tracing::warn!(target: "d3d12", pass = number, error, "memory probe could not run");
            }
        }
        memory.report(true);
    }
}

#[cfg(test)]
mod tests {
    use super::{checksum, sample};

    /// The sums weight each dword by its odd position, wrapping.
    #[test]
    fn sums() {
        let mut page = vec![0_u8; 16];
        page[..4].copy_from_slice(&2_u32.to_le_bytes());
        page[12..].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            checksum(&page),
            (1, 2_u32.wrapping_add(u32::MAX.wrapping_mul(7)))
        );
    }

    /// Samples come from the pages given, all of them when there are few.
    #[test]
    fn samples_pages() {
        let pages: Vec<usize> = (100..200).collect();
        assert_eq!(sample(&pages[..3], 8, 1), vec![100, 101, 102]);
        let picked = sample(&pages, 10, 42);
        assert_eq!(picked.len(), 10);
        assert!(picked.iter().all(|page| pages.contains(page)));
    }
}
