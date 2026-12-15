//! The doctor's self-test of an AMD card, on the card the game runs on
//! unless `RAVANA_AMD_SELF_TEST=0`: the lanes its driver gives each stage's
//! waves, whether programs asking for waves of 64 and of 32 get them, and
//! the self-test's checks, console programs translated for the card as a
//! run's translator translates the game's and run once, each storing what
//! the console's code would or not. Nothing is written but the card's own
//! memory.

use ravana_core::panel::{Mark, Piece, Tone};
use ravana_core::sheet::Row;
use ravana_core::switches::{Flag, Rule};
use ravana_d3d::Gpu;
use ravana_d3d::probe::device_capabilities;
use ravana_d3d::waves::{self, Makers, PROBES, Probe, Seen};
use ravana_programs::probes::{self, Check};

/// Whether the doctor tests an AMD card: on unless `0`.
static SELF_TEST: Flag = Flag::new("RAVANA_AMD_SELF_TEST", Rule::OnUnlessZero);

/// Ravana's own writer of the wave probe's programs.
const MAKERS: Makers = Makers {
    compute: probes::compute,
    vertex: probes::vertex,
    pixel: probes::pixel,
    mesh: probes::mesh,
    quiet_pixel: probes::quiet_pixel,
    space: probes::WORDS_SPACE,
};

/// The mesh shader tier value of tier 1.
const MESH_TIER_1: i32 = 10;

/// What the self-test found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tested {
    /// What each of the wave probes found, or why none ran.
    pub(crate) waves: Result<[Seen; PROBES.len()], String>,
    /// How each check came out, in the order of [`Check::ALL`].
    pub(crate) checks: Vec<(Check, Outcome)>,
}

/// How a check came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Every word was the console's.
    Held,
    /// The parts whose words were not the console's.
    Differs(Vec<&'static str>),
    /// It was not translated or not run, and why.
    Unrun(String),
}

/// The self-test of the card whose locally unique id is `luid`; none with
/// `RAVANA_AMD_SELF_TEST=0`.
pub(crate) fn run(luid: u64) -> Option<Tested> {
    SELF_TEST.on().then(|| match Gpu::on_card(luid) {
        Ok(mut gpu) => tested(&mut gpu),
        Err(error) => Tested {
            waves: Err(error.to_string()),
            checks: Check::ALL
                .iter()
                .map(|&check| (check, Outcome::Unrun(error.to_string())))
                .collect(),
        },
    })
}

/// The self-test on `gpu`'s card: the wave probes, then each check
/// translated as a run's translator would for that card and run once.
pub(crate) fn tested(gpu: &mut Gpu) -> Tested {
    let capabilities = device_capabilities(gpu.device());
    let lanes = (capabilities.wave_lanes_min, capabilities.wave_lanes_max);
    let meshes = capabilities.mesh_shader_tier >= MESH_TIER_1;
    let waves =
        waves::measure(gpu.device(), lanes, meshes, &MAKERS).map_err(|error| error.to_string());
    let options = crate::translation::options(Some(gpu));
    let checks = Check::ALL
        .iter()
        .map(|&check| {
            let outcome = match check.translated(&options) {
                Err(error) => Outcome::Unrun(error.to_string()),
                Ok(made) => match waves::run_words(
                    gpu,
                    &made.finished.container,
                    (&check.constants(), 1),
                    Check::view(),
                    check.stored_words(),
                ) {
                    Err(error) => Outcome::Unrun(error.to_string()),
                    Ok(got) => {
                        let differing = check.differing(&got);
                        if differing.is_empty() {
                            Outcome::Held
                        } else {
                            Outcome::Differs(differing)
                        }
                    }
                },
            };
            (check, outcome)
        })
        .collect();
    Tested { waves, checks }
}

/// `text`, plain.
fn plain(text: impl Into<String>) -> Piece {
    (Tone::Plain, text.into())
}

/// The quiet dot between facts on one line.
fn dot() -> Piece {
    (Tone::Quiet, String::from(" · "))
}

/// What the probe `probe` found, of `seen`.
fn found(seen: &[Seen; PROBES.len()], probe: Probe) -> Seen {
    PROBES
        .iter()
        .position(|&each| each == probe)
        .and_then(|at| seen.get(at))
        .copied()
        .unwrap_or(Seen::Skipped)
}

/// The rows of the self-test `tested`: the sizes the driver gives each
/// stage's waves, whether sizes asked for hold, and each check.
pub(crate) fn rows(tested: &Tested) -> Vec<Row> {
    let mut rows = match &tested.waves {
        Ok(seen) => vec![sizes_row(seen), asked_row(seen)],
        Err(why) => vec![Row::status(
            Mark::Warning,
            "wave sizes",
            vec![plain(format!("not measured: {why}"))],
        )],
    };
    rows.extend(
        tested
            .checks
            .iter()
            .map(|(check, outcome)| check_row(*check, outcome)),
    );
    rows
}

/// The row of the sizes the driver gives each stage's waves where a
/// program asks for none.
fn sizes_row(seen: &[Seen; PROBES.len()]) -> Row {
    let stages = [
        (
            "compute ",
            Probe::Compute {
                threads: 64,
                asked: None,
            },
        ),
        (
            "of 32 threads ",
            Probe::Compute {
                threads: 32,
                asked: None,
            },
        ),
        ("vertex ", Probe::Vertex),
        ("pixel ", Probe::Pixel),
        ("mesh ", Probe::Mesh),
    ];
    let mut text = Vec::new();
    for (name, probe) in stages {
        if !text.is_empty() {
            text.push(dot());
        }
        text.push((Tone::Quiet, String::from(name)));
        text.push(plain(found(seen, probe).to_string()));
    }
    Row::status(Mark::Info, "wave sizes", text)
}

/// The row of the sizes compute programs ask for: held where each probe
/// asking for 64 and for 32 lanes found that size alone, as programs
/// written for the console's 64 lanes need, else what the driver gave.
fn asked_row(seen: &[Seen; PROBES.len()]) -> Row {
    let asked = [64, 32].map(|lanes| {
        let probe = Probe::Compute {
            threads: 64,
            asked: Some(lanes),
        };
        (lanes, found(seen, probe))
    });
    if asked
        .iter()
        .all(|&(lanes, seen)| seen == Seen::Lanes(lanes))
    {
        return Row::status(
            Mark::Done,
            "asked size",
            vec![
                plain("waves of 64 and of 32 held"),
                dot(),
                plain("programs written for 64 lanes run whole"),
            ],
        );
    }
    let told: Vec<String> = asked
        .iter()
        .map(|(lanes, seen)| format!("{lanes} asked, {seen} given"))
        .collect();
    Row::status(
        Mark::Warning,
        "asked size",
        vec![plain(format!(
            "{}: programs written for 64 lanes may read wrong lanes",
            told.join(" · ")
        ))],
    )
}

/// The row of `check`, which came out as `outcome`.
fn check_row(check: Check, outcome: &Outcome) -> Row {
    let (name, what) = match check {
        Check::Lanes => (
            "lane reads",
            "first lanes, lanes by number, back-permutes and ballots of 64 lanes",
        ),
        Check::Floats => ("floats", "zeros' order, fractions and medians"),
    };
    match outcome {
        Outcome::Held => Row::status(
            Mark::Done,
            name,
            vec![plain(format!("{what} as the console's"))],
        ),
        Outcome::Differs(parts) => Row::status(
            Mark::Warning,
            name,
            vec![plain(format!(
                "{} not as the console's: send this report",
                parts.join(", ")
            ))],
        ),
        Outcome::Unrun(why) => {
            Row::status(Mark::Warning, name, vec![plain(format!("not run: {why}"))])
        }
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::panel::Mark;
    use ravana_d3d::Gpu;
    use ravana_d3d::waves::Seen;
    use ravana_programs::probes::Check;

    use super::{Outcome, Tested, rows, tested};

    /// The marks and words of `tested`'s rows.
    fn words(tested: &Tested) -> Vec<(Option<Mark>, String)> {
        rows(tested)
            .iter()
            .map(|row| (row.mark(), row.lines().join(" ")))
            .collect()
    }

    /// An AMD card of 64-lane waves whose sizes hold and whose checks hold:
    /// the sizes by stage told, the asked sizes and each check done.
    #[test]
    fn tells_a_card_that_holds() {
        let held = Tested {
            waves: Ok([
                Seen::Lanes(64),
                Seen::Lanes(32),
                Seen::Lanes(64),
                Seen::Lanes(32),
                Seen::Lanes(64),
                Seen::Lanes(64),
                Seen::Lanes(64),
            ]),
            checks: vec![
                (Check::Lanes, Outcome::Held),
                (Check::Floats, Outcome::Held),
            ],
        };
        let told = words(&held);
        assert_eq!(told.len(), 4);
        assert_eq!(told[0].0, Some(Mark::Info));
        assert!(
            told[0]
                .1
                .ends_with("compute 64 · of 32 threads 32 · vertex 64 · pixel 64 · mesh 64"),
            "{}",
            told[0].1
        );
        assert_eq!(told[1].0, Some(Mark::Done));
        assert!(told[1].1.contains("waves of 64 and of 32 held"));
        assert_eq!(told[2].0, Some(Mark::Done));
        assert!(told[2].1.contains("lane reads"));
        assert!(told[2].1.ends_with("of 64 lanes as the console's"));
        assert_eq!(told[3].0, Some(Mark::Done));
        assert!(
            told[3]
                .1
                .ends_with("zeros' order, fractions and medians as the console's")
        );
    }

    /// A driver that gives waves of 32 to a program asking for 64, a check
    /// whose parts differ and one not run are warnings naming what went
    /// wrong; waves not measured say why.
    #[test]
    fn tells_what_does_not_hold() {
        let differs = Tested {
            waves: Ok([
                Seen::Lanes(64),
                Seen::Lanes(32),
                Seen::Lanes(32),
                Seen::Lanes(32),
                Seen::Lanes(64),
                Seen::Lanes(64),
                Seen::Refused,
            ]),
            checks: vec![
                (
                    Check::Lanes,
                    Outcome::Differs(vec!["first lane", "ballots"]),
                ),
                (Check::Floats, Outcome::Unrun(String::from("refused"))),
            ],
        };
        let told = words(&differs);
        assert!(told[0].1.ends_with("mesh refused"), "{}", told[0].1);
        assert_eq!(told[1].0, Some(Mark::Warning));
        assert!(
            told[1]
                .1
                .contains("64 asked, 32 given · 32 asked, 32 given: programs written for 64 lanes may read wrong lanes"),
            "{}",
            told[1].1
        );
        assert_eq!(told[2].0, Some(Mark::Warning));
        assert!(
            told[2]
                .1
                .ends_with("first lane, ballots not as the console's: send this report")
        );
        assert_eq!(told[3].0, Some(Mark::Warning));
        assert!(told[3].1.ends_with("not run: refused"));
        let unmeasured = Tested {
            waves: Err(String::from("no device")),
            checks: Vec::new(),
        };
        let told = words(&unmeasured);
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].0, Some(Mark::Warning));
        assert!(told[0].1.ends_with("not measured: no device"));
    }

    /// On this machine's card the self-test runs whole: its probes find
    /// waves, and each check, translated as a run would for the card,
    /// holds, the card's own forms whatever its maker.
    #[test]
    fn the_self_test_runs_on_the_card() {
        if let Ok(mut gpu) = Gpu::new() {
            let found = tested(&mut gpu);
            assert!(found.waves.is_ok(), "{:?}", found.waves);
            for (check, outcome) in found.checks {
                assert_eq!(outcome, Outcome::Held, "{check:?}");
            }
        }
    }
}
