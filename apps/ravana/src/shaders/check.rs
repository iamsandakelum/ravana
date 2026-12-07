//! The pipeline check of `ravana shaders --check`: every translated
//! program validated and built into a pipeline on this PC's graphics card
//! under a live panel, then a sheet in its place: how many were built and
//! passed the validator, how long the driver took for each kind of
//! program, and why the validator or the card refused programs, the
//! commonest reason first.

use std::collections::BTreeMap;
use std::num::NonZero;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use ravana_core::panel::{self, Mark, Piece, Surface, Tone};
use ravana_core::progress::{self, Progress, Spec, Unit, duration, grouped};
use ravana_core::sheet::{Row, Sheet};
use ravana_d3d::Gpu;
use ravana_programs::dxil::container::Kind;
use ravana_programs::emit::translate::HostProgram;
use ravana_sys::console::Stream;

use super::{LISTED, dot, dotted, give_way, noun, plain, problems, quiet, time, time_up};
use crate::translation;

/// What the check's title says it is.
const WORDS: &str = "pipeline check";

/// What the footer says of building one program again.
const HINT: &str = "--show NAME --check builds one again";

/// The most threads the check uses: compiles of the largest programs take
/// hundreds of megabytes each in the driver.
const WORKERS: usize = 16;

/// The check's one stage.
const PIPELINES: Spec = Spec {
    name: "pipelines",
    unit: Unit::Items,
    did: "built",
    waits: "waiting",
};

/// The kinds of program whose times the sheet gives, each in words.
const KINDS: [(Kind, &str); 4] = [
    (Kind::Vertex, "vertex"),
    (Kind::Pixel, "pixel"),
    (Kind::Mesh, "mesh"),
    (Kind::Compute, "compute"),
];

/// What the check found, gathered from its threads.
#[derive(Debug, Default)]
struct Checked {
    /// How long the runtime and the driver took to create each pipeline
    /// built, by the kind of the program it was built of.
    times: Vec<(Kind, Duration)>,
    /// Geometry programs, which are not built alone.
    skipped: u64,
    /// The programs whose pipelines were refused, by name, and why.
    refused: Vec<(String, String)>,
    /// The programs the validator refused, by name, and why.
    invalid: Vec<(String, String)>,
    /// How many programs the validator passed.
    validated: u64,
    /// How many programs no validator was found to check.
    unchecked: u64,
}

/// How the check ran: the card, how many programs it was given, how long
/// it took and on how many threads.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    /// The card and its driver, in words, when Windows names them.
    card: Option<String>,
    /// The programs given.
    programs: u64,
    /// How long it took.
    taken: Duration,
    /// The threads that built.
    workers: u64,
}

/// Validates and builds a pipeline of every program in `kept` on this PC's
/// graphics card `gpu` under a live panel on `surface`, then prints the
/// check's sheet after it, as lines when `plain` asks for them.
///
/// # Errors
///
/// Returns an error when the sheet cannot be printed.
pub(super) fn check(
    gpu: &Gpu,
    kept: &[(String, HostProgram)],
    surface: Surface,
    plain: bool,
) -> Result<()> {
    let card = ravana_d3d::probe::preferred_adapter()
        .ok()
        .map(|(name, driver)| crate::words::card(&name, driver));
    let header = card.iter().map(|card| ("graphics", dotted(card))).collect();
    let programs = kept.len() as u64;
    let progress = Progress::start(
        WORDS,
        &panel::counted(programs, "program", "programs"),
        header,
        &[PIPELINES],
        0,
        surface,
    );
    let began = Instant::now();
    let (checked, workers) = build_all(gpu, kept, &progress.stage(0));
    let run = Run {
        card,
        programs,
        taken: began.elapsed(),
        workers: workers as u64,
    };
    give_way(progress, plain);
    crate::terminal::print(&sheet(&checked, &run), Stream::Output, plain)?;
    Ok(())
}

/// Validates and builds a pipeline of every program in `kept` on `gpu`, on
/// several threads sharing it, each program alone with the root signature
/// its binding asks for, a pixel program fed by a vertex program writing
/// 0 and a vertex or mesh program finished by a pixel program writing 0,
/// counting them on `stage`; what was found, and on how many threads.
fn build_all(
    gpu: &Gpu,
    kept: &[(String, HostProgram)],
    stage: &progress::Stage,
) -> (Checked, usize) {
    let next = AtomicUsize::new(0);
    let checked = Mutex::new(Checked::default());
    let workers = std::thread::available_parallelism()
        .map_or(4, NonZero::get)
        .div_ceil(2)
        .clamp(1, WORKERS);
    stage.begin(kept.len() as u64);
    let check = || {
        while let Some((name, program)) = kept.get(next.fetch_add(1, Ordering::Relaxed)) {
            stage.show(name);
            let validated = ravana_d3d::validate_dxil(&program.finished.container);
            let built = translation::build(gpu, program);
            {
                let mut checked = checked.lock().unwrap_or_else(PoisonError::into_inner);
                match validated {
                    Some(Ok(())) => checked.validated += 1,
                    Some(Err(messages)) => checked
                        .invalid
                        .push((name.clone(), validator_reason(&messages))),
                    None => checked.unchecked += 1,
                }
                match built {
                    Ok(Some(created_in)) => checked.times.push((program.kind, created_in)),
                    Ok(None) => checked.skipped += 1,
                    Err(error) => checked
                        .refused
                        .push((name.clone(), translation::reason(&error))),
                }
            }
            stage.advance(1);
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(check);
        }
    });
    let checked = checked.into_inner().unwrap_or_else(PoisonError::into_inner);
    stage.reach(checked.times.len() as u64);
    match checked.refused.len() as u64 {
        0 => stage.finish(),
        refused => stage.short(&format!("{} refused", grouped(refused))),
    }
    (checked, workers)
}

/// What the validator said of a program, `messages`, without its
/// boilerplate: each error alone, without the function and the shader it
/// names, its notes and the closing verdict left out, on one line.
fn validator_reason(messages: &str) -> String {
    let mut errors: Vec<String> = Vec::new();
    for line in messages.lines().map(str::trim) {
        if line.is_empty()
            || line.starts_with("note:")
            || line == "Validation failed."
            || line == "error: validation errors"
        {
            continue;
        }
        let mut text = line;
        if let Some(rest) = text.strip_prefix("Function: ") {
            text = rest.split_once(": ").map_or(rest, |(_, after)| after);
        }
        for prefix in ["error: ", "warning: "] {
            text = text.strip_prefix(prefix).unwrap_or(text);
        }
        if let Some(rest) = text.strip_prefix("For shader '") {
            text = rest.split_once("', ").map_or(rest, |(_, after)| after);
        }
        let text = text.trim_end_matches('.').trim().to_owned();
        if !text.is_empty() && !errors.contains(&text) {
            errors.push(text);
        }
    }
    if errors.is_empty() {
        messages.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        errors.join("; ")
    }
}

/// The check's sheet: the card and the time taken in the header; the
/// pipelines built and the validator's verdicts; how long creating them
/// took, in all and by the kind of program; then why the validator and the
/// card refused programs, the commonest reason first.
fn sheet(checked: &Checked, run: &Run) -> Sheet {
    let built = checked.times.len() as u64;
    let mut sheet = Sheet::new(WORDS).context(&panel::counted(run.programs, "program", "programs"));
    if let Some(card) = &run.card {
        sheet = sheet.label("graphics", dotted(card));
    }
    let mut footer = vec![plain(format!("{} built", grouped(built)))];
    for (count, words) in [
        (checked.invalid.len() as u64, "failed validation"),
        (checked.refused.len() as u64, "refused"),
    ] {
        if count > 0 {
            footer.push((Tone::Warning, format!(" · {} {words}", grouped(count))));
        }
    }
    sheet
        .label(
            "time",
            vec![
                plain(duration(run.taken)),
                quiet(" on "),
                plain(grouped(run.workers)),
                quiet(format!(" {}", noun(run.workers, "thread", "threads"))),
            ],
        )
        .block(vec![built_row(checked), validator_row(checked)])
        .block(time_rows(checked))
        .block(reason_rows(
            &checked.invalid,
            "invalid",
            "the validator refused",
        ))
        .block(reason_rows(&checked.refused, "refused", "the card refused"))
        .footer(footer, HINT)
}

/// The row of the pipelines built, a gauge of those built among those
/// tried, with how many the card refused and the geometry programs left
/// out.
fn built_row(checked: &Checked) -> Row {
    let built = checked.times.len() as u64;
    let refused = checked.refused.len() as u64;
    let mut text = vec![
        plain(grouped(built)),
        quiet(format!(" {} · ", noun(built, "pipeline", "pipelines"))),
        plain(super::none_or(refused)),
        quiet(" refused"),
    ];
    if checked.skipped > 0 {
        text.extend([
            dot(),
            plain(grouped(checked.skipped)),
            quiet(format!(
                " geometry {} left out",
                noun(checked.skipped, "program", "programs")
            )),
        ]);
    }
    Row::gauge(
        super::warned(refused),
        "built",
        ratio(built, built + refused),
        text,
    )
}

/// The validator's row: how many programs it passed and failed, that none
/// was found to check them, or that there was nothing to check.
fn validator_row(checked: &Checked) -> Row {
    let invalid = checked.invalid.len() as u64;
    if checked.validated + invalid == 0 {
        let text = if checked.unchecked == 0 {
            vec![plain("nothing to check")]
        } else {
            vec![
                plain("none found"),
                quiet(": the Windows SDK's dxil.dll checks the programs"),
            ]
        };
        return Row::status(Mark::Info, "validator", text);
    }
    Row::status(
        super::warned(invalid),
        "validator",
        vec![
            plain(grouped(checked.validated)),
            quiet(" passed · "),
            plain(super::none_or(invalid)),
            quiet(" failed"),
        ],
    )
}

/// How long creating the pipelines took, in all and for each kind of
/// program built, a row each.
fn time_rows(checked: &Checked) -> Vec<Row> {
    let mut rows: Vec<Row> = spread(checked.times.iter().map(|&(_, took)| took).collect())
        .map(|text| Row::status(Mark::Info, "all", text))
        .into_iter()
        .collect();
    for (kind, name) in KINDS {
        let times = checked
            .times
            .iter()
            .filter(|&&(of, _)| of == kind)
            .map(|&(_, took)| took)
            .collect();
        rows.extend(spread(times).map(|text| Row::status(Mark::Info, name, text)));
    }
    rows
}

/// How many `times` there are, their median, the time nine in ten of them
/// are under, rounded up so that they are, and the slowest; none when
/// there are none.
fn spread(mut times: Vec<Duration>) -> Option<Vec<Piece>> {
    times.sort_unstable();
    let slowest = times.last().copied()?;
    let at = |share: usize| {
        times
            .get(times.len() * share / 100)
            .copied()
            .unwrap_or(slowest)
    };
    Some(vec![
        plain(grouped(times.len() as u64)),
        quiet(" · median "),
        plain(time(at(50))),
        quiet(" · 9 in 10 under "),
        plain(time_up(at(90))),
        quiet(" · slowest "),
        plain(time(slowest)),
    ])
}

/// The block of the programs in `failures` refused by `who`, named `name`:
/// how many, then each reason with how many programs gave it and the
/// first of them by name, the commonest first.
fn reason_rows(failures: &[(String, String)], name: &str, who: &str) -> Vec<Row> {
    if failures.is_empty() {
        return Vec::new();
    }
    let mut reasons: BTreeMap<&str, (u64, &str)> = BTreeMap::new();
    for (program, reason) in failures {
        let entry = reasons
            .entry(reason.as_str())
            .or_insert((0, program.as_str()));
        entry.0 += 1;
        entry.1 = entry.1.min(program.as_str());
    }
    let count = failures.len() as u64;
    let head = Row::status(
        Mark::Warning,
        name,
        vec![
            plain(grouped(count)),
            quiet(format!(
                " {} {who}; the commonest reason first",
                noun(count, "program", "programs")
            )),
        ],
    );
    let counts = reasons
        .into_iter()
        .map(|(reason, (count, first))| (count, reason.to_owned(), first.to_owned()))
        .collect();
    problems(head, counts, LISTED, "more reasons, fewer programs each")
}

/// `part` of `whole`, one when there is no whole.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts are far below 2^52, the bar is coarse"
)]
fn ratio(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        1.0
    } else {
        part as f64 / whole as f64
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Duration;

    use ravana_core::panel::{
        self, COLOURED, Glyphs, Mark, NARROWEST, PLAIN, square_glyph, stray_glyphs, visible_width,
    };
    use ravana_core::sheet::Sheet;
    use ravana_programs::dxil::container::Kind;

    use super::{Checked, Run, sheet, validator_reason};
    use crate::guard::WIDEST;

    /// The check's top, down to the vertex programs' times, as the mockup
    /// draws it: 80 columns wide, without colour, in the square set.
    const HEAD: &str = "\
┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 0.1.0-beta1 · pipeline check                                25,571 programs │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44                 │
│ time      4:41 on 16 threads                                                 │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ built       ══════════════════════ 25,571 pipelines · none refused         │
│ ! validator   25,500 passed · 71 failed                                      │
├──────────────────────────────────────────────────────────────────────────────┤
│ » all         25,571 · median 50 ms · 9 in 10 under 1.9 s · slowest 33 s     │
│ » vertex      2,191 · median 24 ms · 9 in 10 under 119 ms · slowest 4.6 s    │";

    /// The validator's refusals and the footer, as the mockup draws them,
    /// above the frame's bottom.
    const TAIL: &str = "\
├──────────────────────────────────────────────────────────────────────────────┤
│ ! invalid     71 programs the validator refused; the commonest reason first  │
│ !    71  vertex plus primitive output size is greater than 32768             │
│          MSNC_VS_PedTransformSkinFire_6c7ff3fe_Wrapped                       │
├──────────────────────────────────────────────────────────────────────────────┤
│ 25,571 built · 71 failed validation     --show NAME --check builds one again │";

    /// What the validator says of a program whose outputs are too large.
    const TOO_LARGE: &str = "Function: main: error: For shader 'main', vertex plus primitive \
                             output size is greater than 32768.\nValidation failed.\n";

    /// `count` times of `micros` microseconds.
    fn many(count: usize, micros: u64) -> impl Iterator<Item = Duration> {
        std::iter::repeat_n(Duration::from_micros(micros), count)
    }

    /// A check of the game's 25,571 programs on 16 threads in 4:41, with
    /// times giving the mockup's figures, the saved run's 1.89 s and
    /// 4.57 s among them, and 71 programs the validator refused.
    fn reference() -> (Checked, Run) {
        let vertex = many(1_500, 24_000)
            .chain(many(600, 118_600))
            .chain(many(90, 2_000_000))
            .chain(many(1, 4_570_000));
        let others: Vec<Duration> = many(10_000, 30_000)
            .chain(many(10_000, 50_200))
            .chain(many(1_000, 1_890_000))
            .chain(many(2_379, 10_000_000))
            .chain(many(1, 33_160_000))
            .collect();
        let mut times: Vec<(Kind, Duration)> = vertex.map(|took| (Kind::Vertex, took)).collect();
        for (index, took) in others.into_iter().enumerate() {
            let kind = match index {
                0..12_056 => Kind::Pixel,
                12_056..20_804 => Kind::Mesh,
                _ => Kind::Compute,
            };
            times.push((kind, took));
        }
        let invalid = (0..71)
            .map(|index| {
                let name = if index == 0 {
                    String::from("MSNC_VS_PedTransformSkinFire_6c7ff3fe_Wrapped")
                } else {
                    format!("MSNC_VS_Z{index:02}_Wrapped")
                };
                (name, validator_reason(TOO_LARGE))
            })
            .collect();
        let checked = Checked {
            times,
            skipped: 0,
            refused: Vec::new(),
            invalid,
            validated: 25_500,
            unchecked: 0,
        };
        let run = Run {
            card: Some(String::from(
                "NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44",
            )),
            programs: 25_571,
            taken: Duration::from_secs(281),
            workers: 16,
        };
        (checked, run)
    }

    /// The check's sheet is drawn as the mockup has it: the card and the
    /// time in the header, a gauge of the pipelines built and the
    /// validator's verdicts, the times in all and by kind as the median,
    /// the time nine in ten are under and the slowest, then the validator's
    /// reasons without its boilerplate; every line is the frame's width at
    /// every width a frame takes, coloured or not, and nothing is cut,
    /// framed or compact; the card's refusals and geometry programs left
    /// out are told, and the gauge warns of them.
    #[test]
    fn check_sheet() {
        let (checked, run) = reference();
        let drawn = sheet(&checked, &run);
        let square: Vec<String> = drawn
            .framed(81, &PLAIN)
            .iter()
            .map(|line| Glyphs::Square.draw(line))
            .collect();
        let text = square.join("\n");
        let bottom = panel::bottom(80, &PLAIN)
            .iter()
            .map(|line| Glyphs::Square.draw(line))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.starts_with(HEAD), "{text}");
        assert!(text.ends_with(&format!("{TAIL}\n{bottom}")), "{text}");
        for name in ["pixel", "mesh", "compute"] {
            assert!(text.contains(&format!("│ » {name:<11} ")), "{text}");
        }
        for line in &square {
            assert!(line.chars().all(square_glyph), "{line}");
        }
        let mut refused = checked;
        refused.refused = vec![
            (
                String::from("CS_Bigger_Wrapped"),
                String::from("CreateComputePipelineState: E_OUTOFMEMORY"),
            ),
            (
                String::from("CS_Big_Wrapped"),
                String::from("CreateComputePipelineState: E_OUTOFMEMORY"),
            ),
        ];
        refused.skipped = 3;
        let troubled = sheet(&refused, &run);
        for view in [&drawn, &troubled] {
            for width in NARROWEST..=WIDEST {
                for palette in [&COLOURED, &PLAIN] {
                    for line in view.framed(width + 1, palette) {
                        assert_eq!(visible_width(&line), width, "{width}: {line}");
                        assert!(!line.contains('…'), "{width}: {line}");
                    }
                }
            }
            for columns in 40..=64 {
                for line in view.compact(columns, &COLOURED) {
                    assert!(visible_width(&line) < columns, "{columns}: {line}");
                    assert!(!line.contains('…'), "{columns}: {line}");
                }
            }
        }
        assert_eq!(troubled.worst(), Mark::Warning);
        let lines = troubled.lines();
        assert!(lines.contains(&String::from(
            "! built       25,571 pipelines · 2 refused · 3 geometry programs left out"
        )));
        assert!(lines.contains(&String::from(
            "! refused     2 programs the card refused; the commonest reason first"
        )));
        assert!(lines.contains(&String::from(
            "!     2  CreateComputePipelineState: E_OUTOFMEMORY"
        )));
        assert!(lines.contains(&String::from("         CS_Big_Wrapped")));
        let unchecked = Checked {
            unchecked: 4,
            ..Checked::default()
        };
        assert!(sheet(&unchecked, &run).lines().contains(&String::from(
            "» validator   none found: the Windows SDK's dxil.dll checks the programs"
        )));
        assert!(
            sheet(&Checked::default(), &run)
                .lines()
                .contains(&String::from("» validator   nothing to check"))
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some(
                "25,571 built · 71 failed validation · 2 refused  --show NAME --check builds one \
                 again"
            )
        );
        assert_eq!(stray_glyphs(include_str!("check.rs")), Vec::<char>::new());
    }

    /// The validator's boilerplate goes: the function and the shader it
    /// names, its notes and its closing verdict; an error it repeats is
    /// said once, and a refusal without messages stays as it is.
    #[test]
    fn strips_the_validator() {
        assert_eq!(
            validator_reason(TOO_LARGE),
            "vertex plus primitive output size is greater than 32768"
        );
        assert_eq!(
            validator_reason(
                "error: validation errors\nFunction: main: error: Instructions should not read \
                 uninitialized value.\nnote: at '%5 = load' in block '#0' of function 'main'.\n\
                 Function: main: error: Instructions should not read uninitialized value.\n\
                 Validation failed.\n"
            ),
            "Instructions should not read uninitialized value"
        );
        assert_eq!(
            validator_reason("rejected (0x80004005)"),
            "rejected (0x80004005)"
        );
    }

    /// The check of the reference programs, for the guard over every view.
    pub(crate) fn samples() -> Vec<Sheet> {
        let (checked, run) = reference();
        vec![sheet(&checked, &run)]
    }
}
