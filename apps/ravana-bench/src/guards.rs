//! The lane form's guard runs timed: `ravana-bench guards` makes the lane
//! form of three made-up programs in a wave of 64 again and again and
//! prints the median of each. Vector instructions in a row under one
//! `EXEC` share one guard, so eight masks with runs of 64 cost what eight
//! masks with runs of 1 do, plus what an instruction costs where no guard
//! is needed at all.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ravana_programs::front::build;
use ravana_programs::isa::Encoding;
use ravana_programs::lanes::form::LaneForm;

/// How many times each lane form is made.
const ROUNDS: usize = 201;

/// The compares into `EXEC` of the masked programs.
const MASKS: u32 = 8;

/// The instructions after each compare in the long runs.
const RUN: u32 = 64;

/// The instructions of the program with no mask.
const UNMASKED: u32 = 512;

/// The VGPRs the programs are given.
const VGPRS: u16 = 32;

/// Times the three programs and prints what each costs.
pub(crate) fn run() -> Result<()> {
    let unmasked = median(&program(0, UNMASKED)?, 0)?;
    let short = median(&program(MASKS, 1)?, MASKS)?;
    let long = median(&program(MASKS, RUN)?, MASKS)?;
    let each = |time: Duration, count: u32| micros(time) / f64::from(count);
    let line = |label: String, time: Duration, note: String| {
        println!("  {label:<26}{:>8.1} us{note}", micros(time));
    };
    println!("guard runs: lane forms in a wave of 64, median of {ROUNDS}");
    line(
        format!("{UNMASKED} instructions, no mask"),
        unmasked,
        format!("  {:.3} us an instruction", each(unmasked, UNMASKED)),
    );
    line(format!("{MASKS} masks, runs of 1"), short, String::new());
    line(
        format!("{MASKS} masks, runs of {RUN}"),
        long,
        format!(
            "  {:.3} us an instruction past each run's first",
            each(long.saturating_sub(short), MASKS * (RUN - 1))
        ),
    );
    Ok(())
}

/// `time` in microseconds.
fn micros(time: Duration) -> f64 {
    time.as_secs_f64() * 1e6
}

/// The median time the lane form of `code` takes, once it is seen to
/// guard its vector instructions with `masks` different guards.
fn median(code: &[u8], masks: u32) -> Result<Duration> {
    let program = build(code, true, VGPRS).context("program form")?;
    let none = BTreeSet::new();
    let form = LaneForm::of(&program, &none, &none).context("lane form")?;
    let guards: BTreeSet<_> = form.guards.iter().flatten().flatten().collect();
    if guards.len() != usize::try_from(masks)? {
        bail!("{} guards where {masks} were meant", guards.len());
    }
    let mut times: Vec<Duration> = (0..ROUNDS)
        .map(|_| {
            let began = Instant::now();
            let made = LaneForm::of(&program, &none, &none);
            let time = began.elapsed();
            made.map(|_| time)
        })
        .collect::<Result<_, _>>()
        .context("lane form")?;
    times.sort_unstable();
    Ok(times[ROUNDS / 2])
}

/// The code of a program of `masks` compares into `EXEC`, each followed by
/// `run` vector adds, then the end; with no masks, `run` adds alone.
fn program(masks: u32, run: u32) -> Result<Vec<u8>> {
    let compare = opcode(Encoding::Vopc, "v_cmpx_gt_f32")?;
    let add = opcode(Encoding::Vop2, "v_add_f32")?;
    let end = opcode(Encoding::Sopp, "s_endpgm")?;
    let mut words = Vec::new();
    for mask in 0..masks.max(1) {
        if masks > 0 {
            words.push(0x7C00_0000 | (compare << 17) | ((8 + mask) << 9) | (256 + mask));
        }
        for _ in 0..run {
            words.push((add << 25) | (16 << 17) | (17 << 9) | (256 + 16));
        }
    }
    words.push(0xBF80_0000 | (end << 16));
    Ok(words.iter().flat_map(|word| word.to_le_bytes()).collect())
}

/// The opcode of `name` in `encoding`'s table.
fn opcode(encoding: Encoding, name: &str) -> Result<u32> {
    let index = encoding
        .table()
        .iter()
        .position(|op| op.is_some_and(|op| op.name == name))
        .with_context(|| format!("no {name} in {encoding:?}"))?;
    Ok(u32::try_from(index)?)
}
