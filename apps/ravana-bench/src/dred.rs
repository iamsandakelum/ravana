//! Times what the device's removal records cost the threads that record
//! lists (`ravana-bench dred`). The bench runs itself twice, its records
//! lean as by default and with `RAVANA_DRED_LEAN=0`, each run making its
//! own device after the records are turned on. Each round, eight threads
//! at once record a list of noted dispatches, each noted as the game's
//! indirect executions and dispatches are and followed by two barriers,
//! about one busy frame's share of a thread. The bench prints each way's
//! median nanoseconds a noted dispatch, its barriers with it, and what the
//! difference comes to a frame.

use std::mem::ManuallyDrop;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use ravana_graphics::draw::trail::{self, Note, What};
use ravana_graphics::host::Host;
use ravana_graphics::list::host::HostList;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_RESOURCE_UAV_BARRIER,
};

/// The threads recording at once, as many as apply the game's list calls.
const THREADS: usize = 8;

/// The noted dispatches one thread records a round.
const NOTED: u32 = 1_000;

/// The barriers recorded after each noted dispatch.
const BARRIERS: usize = 2;

/// The rounds timed each way. The median is printed.
const ROUNDS: usize = 11;

/// The indirect executions and dispatches a busy frame notes, over all
/// threads.
const NOTED_A_FRAME: f64 = 7_300.0;

/// The argument the bench gives the runs it makes of itself.
const CHILD: &str = "child";

/// Runs the benchmark: in a run the bench made of itself, `args` naming
/// [`CHILD`], one way's measurement; otherwise both ways, each in a run of
/// its own.
pub(crate) fn run(args: &[String]) -> Result<()> {
    if args.first().map(String::as_str) == Some(CHILD) {
        return measure();
    }
    let exe = std::env::current_exe().context("the bench's own path")?;
    let lean = child(&exe, None)?;
    let full = child(&exe, Some("0"))?;
    let frame_ms = (full - lean) * NOTED_A_FRAME / 1e6;
    println!(
        "removal records, {THREADS} threads each recording {NOTED} noted dispatches with {BARRIERS} barriers after each: lean {lean:.0} ns a noted dispatch, with RAVANA_DRED_LEAN=0 {full:.0} ns; {frame_ms:.2} ms a frame summed over the threads at {NOTED_A_FRAME:.0} noted a frame",
    );
    Ok(())
}

/// The median nanoseconds a noted dispatch took in a run of the bench at
/// `exe`, with `RAVANA_DRED_LEAN` set to `lean` or unset.
fn child(exe: &std::path::Path, lean: Option<&str>) -> Result<f64> {
    let mut command = Command::new(exe);
    command.args(["dred", CHILD]);
    match lean {
        Some(value) => command.env("RAVANA_DRED_LEAN", value),
        None => command.env_remove("RAVANA_DRED_LEAN"),
    };
    let output = command.output().context("a run of the bench")?;
    let said = String::from_utf8_lossy(&output.stdout);
    ensure!(
        output.status.success(),
        "a run of the bench failed: {said}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    said.trim()
        .parse::<f64>()
        .with_context(|| format!("a run of the bench said {said}"))
}

/// Prints the median nanoseconds a noted dispatch took over [`ROUNDS`]
/// rounds on this run's device, the records turned on as its switches say.
fn measure() -> Result<()> {
    let host = ravana_graphics::host::host().context("no graphics device")?;
    round(host)?;
    let mut rounds = (0..ROUNDS)
        .map(|_| round(host))
        .collect::<Result<Vec<Duration>>>()?;
    rounds.sort_unstable();
    let noted = f64::from(NOTED);
    println!("{:.1}", rounds[ROUNDS / 2].as_secs_f64() * 1e9 / noted);
    Ok(())
}

/// The longest time a thread of [`THREADS`] took to record its share at
/// once with the others on `host`.
fn round(host: &Host) -> Result<Duration> {
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS).map(|_| scope.spawn(|| record(host))).collect();
        threads
            .into_iter()
            .map(|thread| {
                thread
                    .join()
                    .map_err(|_| anyhow::anyhow!("a recording thread panicked"))?
            })
            .try_fold(Duration::ZERO, |longest, spent| {
                spent.map(|spent| longest.max(spent))
            })
    })
}

/// The time a fresh list on `host` took to record [`NOTED`] noted
/// dispatches, each followed by [`BARRIERS`] barriers; the list closed and
/// given back after.
fn record(host: &Host) -> Result<Duration> {
    let mut list = HostList::fresh(host).context("no list")?;
    let barrier = [D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: ManuallyDrop::new(None),
            }),
        },
    }];
    let began = Instant::now();
    for groups in 1..=NOTED {
        trail::note(
            &list,
            Note {
                what: What::Dispatch {
                    groups: [groups, 1, 1],
                },
                pipeline: None,
                record: None,
            },
        );
        for _ in 0..BARRIERS {
            unsafe { list.marker_list().ResourceBarrier(&barrier) };
        }
    }
    let spent = began.elapsed();
    list.close().context("closing the list")?;
    list.recycle();
    Ok(spent)
}
