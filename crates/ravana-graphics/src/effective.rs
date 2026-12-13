//! What runs of the ray tracing, upscaling and frame generation asked for,
//! spec 15 3.1.6: read once from the variables the launcher gives the
//! game, the one answer every reader takes. A value that cannot run as
//! asked runs as the build can, with the reason, and the start lines under
//! target `d3d12` say so once.

use std::fmt;
use std::str::FromStr;
use std::sync::OnceLock;

use ravana_core::graphics::{FrameGeneration, FrameKind, RayTracing, Upscaling};
use ravana_core::switches::Text;

/// The ray tracing asked for.
static RAY_TRACING: Text = Text::new("RAVANA_RAY_TRACING");

/// The upscaling asked for.
static UPSCALING: Text = Text::new("RAVANA_UPSCALING");

/// The frame generation asked for.
static FRAME_GENERATION: Text = Text::new("RAVANA_FRAME_GENERATION");

/// What runs, once read.
static EFFECTIVE: OnceLock<Effective> = OnceLock::new();

/// A setting as asked for and as it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome<T> {
    /// What the settings asked for.
    pub asked: T,
    /// What runs.
    pub runs: T,
    /// Why what runs is not what was asked for; none when it is.
    pub why: Option<&'static str>,
}

impl<T: Copy> Outcome<T> {
    /// `asked`, running as asked.
    const fn as_asked(asked: T) -> Self {
        Self {
            asked,
            runs: asked,
            why: None,
        }
    }

    /// `asked`, `runs` running in its place for `why`.
    const fn instead(asked: T, runs: T, why: &'static str) -> Self {
        Self {
            asked,
            runs,
            why: Some(why),
        }
    }
}

/// What runs of the three settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Effective {
    /// How the game's rays are traced.
    pub ray_tracing: Outcome<RayTracing>,
    /// What brings the picture to the output's size.
    pub upscaling: Outcome<Upscaling>,
    /// The frames made between the game's own.
    pub frame_generation: Outcome<FrameGeneration>,
}

impl Effective {
    /// What this build runs of `ray_tracing`, `upscaling` and
    /// `frame_generation` asked for, one arm a setting, DLSS or FSR running
    /// when `started` says the one asked started, and the frame generation
    /// asked, DLSS's or FSR's, when `generation` does.
    pub const fn of(
        ray_tracing: RayTracing,
        upscaling: Upscaling,
        frame_generation: FrameGeneration,
        started: Result<(), &'static str>,
        generation: Result<(), &'static str>,
    ) -> Self {
        Self {
            ray_tracing: rays(ray_tracing),
            upscaling: upscaler(upscaling, started),
            frame_generation: frames(frame_generation, generation),
        }
    }

    /// `self` with the game's own upscaling, where it was asked, answered
    /// by `answer`, AMD FSR or DLSS at the console's own sizes in place of
    /// the console's network, when one does.
    #[must_use]
    pub const fn answered(mut self, answer: Option<Upscaling>) -> Self {
        if let (Upscaling::Game, Some(runs)) = (self.upscaling.asked, answer) {
            self.upscaling.runs = runs;
        }
        self
    }
}

/// Ray tracing's arm: as asked. Off tells the game through its own
/// settings to leave its traced shadows off; software runs its tracing on
/// the shader cores; hardware builds host structures in place of its own
/// and lifts its listed walks to ray queries on the card's ray-tracing
/// hardware, where the card answers DXR 1.1 once the device is made.
const fn rays(asked: RayTracing) -> Outcome<RayTracing> {
    Outcome::as_asked(asked)
}

/// Upscaling's arm: the game's own as asked, DLSS or FSR when `started`
/// says the one asked started, else the game's own with the reason it did
/// not.
const fn upscaler(asked: Upscaling, started: Result<(), &'static str>) -> Outcome<Upscaling> {
    match asked {
        Upscaling::Game => Outcome::as_asked(asked),
        Upscaling::Dlss(_) | Upscaling::Fsr(_) => match started {
            Ok(()) => Outcome::as_asked(asked),
            Err(why) => Outcome::instead(asked, Upscaling::Game, why),
        },
    }
}

/// Why DLSS's own choice of how many frames to show runs as two.
pub const DYNAMIC_NOT_BUILT: &str =
    "DLSS choosing the frames is not in this build yet, so two are shown";

/// Frame generation's arm: DLSS's as asked once `generation` says it
/// started, the frames shown capped at the first present by what the card
/// answers, its own choice of them as two; FSR's as asked once it says
/// AMD's libraries are loaded beside an upscaler that notes its inputs;
/// else off with the reason.
const fn frames(
    asked: FrameGeneration,
    generation: Result<(), &'static str>,
) -> Outcome<FrameGeneration> {
    match (asked, generation) {
        (FrameGeneration::Off, _)
        | (
            FrameGeneration::Dlss2x
            | FrameGeneration::Dlss3x
            | FrameGeneration::Dlss4x
            | FrameGeneration::Dlss5x
            | FrameGeneration::Dlss6x
            | FrameGeneration::Fsr2x,
            Ok(()),
        ) => Outcome::as_asked(asked),
        (FrameGeneration::DlssDynamic, Ok(())) => {
            Outcome::instead(asked, FrameGeneration::Dlss2x, DYNAMIC_NOT_BUILT)
        }
        (_, Err(why)) => Outcome::instead(asked, FrameGeneration::Off, why),
    }
}

/// The three settings as asked for, read once.
static ASKED: OnceLock<(RayTracing, Upscaling, FrameGeneration)> = OnceLock::new();

/// The ray tracing, upscaling and frame generation the game's environment
/// asks for, read the first time asked, so nothing reads the variables a
/// second time.
pub fn asked() -> (RayTracing, Upscaling, FrameGeneration) {
    *ASKED.get_or_init(|| {
        (
            rays_asked(RAY_TRACING.get()),
            read(UPSCALING.name(), UPSCALING.get()),
            read(FRAME_GENERATION.name(), FRAME_GENERATION.get()),
        )
    })
}

/// What runs of what was asked for, worked out the first time it is asked
/// for, after DLSS's start.
pub fn effective() -> &'static Effective {
    EFFECTIVE.get_or_init(|| {
        let (ray_tracing, upscaling, frame_generation) = asked();
        Effective::of(
            ray_tracing,
            upscaling,
            frame_generation,
            crate::upscale::started(),
            crate::upscale::generating(),
        )
        .answered(crate::upscale::answered())
    })
}

/// The ray tracing the variable holding `text` asks for: off when it is
/// unset or does not read, which is said, as only the launcher, which always
/// sets it, picks the card's ray-tracing hardware by default.
fn rays_asked(text: Option<&str>) -> RayTracing {
    let Some(text) = text else {
        return RayTracing::Off;
    };
    text.parse().unwrap_or_else(|why| {
        let name = RAY_TRACING.name();
        tracing::warn!(target: "d3d12", "{name} does not read, so off is asked for: {why}");
        RayTracing::Off
    })
}

/// The setting the variable `name` holding `text` asks for: its default
/// when unset, and when the text does not read, which is said.
fn read<T>(name: &str, text: Option<&str>) -> T
where
    T: FromStr<Err = String> + Default + fmt::Display,
{
    let Some(text) = text else {
        return T::default();
    };
    text.parse().unwrap_or_else(|why| {
        let taken = T::default();
        tracing::warn!(target: "d3d12", "{name} does not read, so {taken} is asked for: {why}");
        taken
    })
}

/// A start line.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    /// Whether it warns: what runs is not what was asked for.
    warns: bool,
    /// The message.
    message: String,
    /// Whose upscaler or frame generation was asked for, `DLSS` or `AMD FSR`,
    /// for the run's panel; none when the line names neither.
    kind: Option<&'static str>,
    /// Why what runs is not what was asked for, for the run's panel.
    reason: Option<&'static str>,
}

impl Line {
    /// A line that tells what runs as asked.
    fn tells(message: impl Into<String>) -> Self {
        Self {
            warns: false,
            message: message.into(),
            kind: None,
            reason: None,
        }
    }

    /// A line that warns with `message` that `kind`'s way runs other than
    /// as asked for `reason`.
    fn warns(message: String, kind: Option<&'static str>, reason: &'static str) -> Self {
        Self {
            warns: true,
            message,
            kind,
            reason: Some(reason),
        }
    }
}

/// Whose upscaler `upscaling` is: none for the game's own.
const fn upscaler_kind(upscaling: Upscaling) -> Option<&'static str> {
    match upscaling {
        Upscaling::Game => None,
        Upscaling::Dlss(_) => Some("DLSS"),
        Upscaling::Fsr(_) => Some("AMD FSR"),
    }
}

/// Whose frame generation `frames` is: none when off.
const fn frames_kind(frames: FrameGeneration) -> Option<&'static str> {
    match frames.kind() {
        None => None,
        Some(FrameKind::Dlss) => Some("DLSS"),
        Some(FrameKind::Fsr) => Some("AMD FSR"),
    }
}

/// The lines `effective` gives at start, spec 15 3.1.6: ray tracing's when
/// it runs off, upscaling's always, and frame generation's when frames were
/// asked for.
fn lines(effective: &Effective) -> Vec<Line> {
    let upscaling = effective.upscaling;
    let mut lines = vec![match (upscaling.why, upscaling.asked, upscaling.runs) {
        (None, Upscaling::Game, Upscaling::Dlss(_)) => Line::tells(
            "upscaling: the game's own, its FidelityFX upscaling answered by DLSS at the Series S's own sizes, through NVIDIA Streamline",
        ),
        (None, Upscaling::Game, Upscaling::Fsr(_)) => Line::tells(
            "upscaling: the game's own, its FidelityFX upscaling answered by AMD FSR at the Series S's own sizes, through AMD's FidelityFX, as DLSS does not run here",
        ),
        (None, _, Upscaling::Dlss(mode)) => Line::tells(format!(
            "upscaling: DLSS {}, through NVIDIA Streamline",
            mode.name()
        )),
        (None, _, Upscaling::Fsr(mode)) => Line::tells(format!(
            "upscaling: AMD FSR {}, through AMD's FidelityFX",
            mode.name()
        )),
        (None, _, _) => Line::tells("upscaling: the game's own upscaler, as the console"),
        (Some(why), _, _) => Line::warns(
            format!("upscaling: refused; asked {}: {why}", upscaling.asked.key()),
            upscaler_kind(upscaling.asked),
            why,
        ),
    }];
    match effective.ray_tracing.runs {
        RayTracing::Off => lines.insert(
            0,
            Line::tells(
                "ray tracing: off, the game's own lighting with its traced shadows off in its settings",
            ),
        ),
        RayTracing::Hardware => lines.insert(
            0,
            Line::tells(
                "ray tracing: on the card's ray-tracing hardware, host structures and the game's listed walks as ray queries",
            ),
        ),
        RayTracing::Software => {}
    }
    let frames = effective.frame_generation;
    if let Some(why) = frames.why {
        lines.push(Line::warns(
            format!(
                "frame generation: runs off; asked {}: {why}",
                frames.asked.key()
            ),
            frames_kind(frames.asked),
            why,
        ));
    }
    lines
}

/// Reads what runs and gives its start lines under target `d3d12`, once:
/// the bootstrap's call, before the title's imports are bound.
pub fn start() {
    for line in lines(effective()) {
        let kind = line.kind.unwrap_or_default();
        let reason = line.reason.unwrap_or_default();
        if line.warns {
            tracing::warn!(target: "d3d12", kind, reason, "{}", line.message);
        } else {
            tracing::info!(target: "d3d12", "{}", line.message);
        }
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::graphics::{DlssMode, FrameGeneration, FsrMode, RayTracing, Upscaling};

    use super::{DYNAMIC_NOT_BUILT, Effective, Line, Outcome, lines, rays_asked, read};

    /// Why DLSS did not start in these tests.
    const NOT_FETCHED: &str = "its files are not fetched (ravana get dlss)";

    /// Case 78 of spec 15: hardware runs as asked, told first without a
    /// warning; DLSS Quality where DLSS did not start runs the game's own,
    /// refused with the reason; DLSS 2x runs off with the same reason; each
    /// such line warns and names whose way was asked for; ray tracing off
    /// runs as asked, told first without a warning, and FSR's upscaling and
    /// frame generation as asked once they started, no line warning; FSR's
    /// frame generation without an upscaler runs off, warning.
    #[test]
    fn unbuilt_ways_run_as_the_build_does() {
        let effective = Effective::of(
            RayTracing::Hardware,
            Upscaling::Dlss(DlssMode::Quality),
            FrameGeneration::Dlss2x,
            Err(NOT_FETCHED),
            Err(NOT_FETCHED),
        );
        assert_eq!(
            effective.ray_tracing,
            Outcome {
                asked: RayTracing::Hardware,
                runs: RayTracing::Hardware,
                why: None,
            }
        );
        assert_eq!(effective.upscaling.runs, Upscaling::Game);
        assert_eq!(effective.frame_generation.runs, FrameGeneration::Off);
        assert_eq!(
            lines(&effective)[1..],
            [
                Line {
                    warns: true,
                    message: String::from(
                        "upscaling: refused; asked dlss-quality: its files are not fetched (ravana get dlss)"
                    ),
                    kind: Some("DLSS"),
                    reason: Some(NOT_FETCHED),
                },
                Line {
                    warns: true,
                    message: String::from(
                        "frame generation: runs off; asked dlss-2x: its files are not fetched (ravana get dlss)"
                    ),
                    kind: Some("DLSS"),
                    reason: Some(NOT_FETCHED),
                },
            ]
        );
        let off = Effective::of(
            RayTracing::Off,
            Upscaling::Fsr(FsrMode::Balanced),
            FrameGeneration::Fsr2x,
            Ok(()),
            Ok(()),
        );
        assert_eq!(off.ray_tracing.runs, RayTracing::Off);
        assert_eq!(off.ray_tracing.why, None);
        assert_eq!(off.frame_generation.runs, FrameGeneration::Fsr2x);
        let told = lines(&off);
        assert_eq!(told.len(), 2);
        assert!(!told[0].warns && told[0].message.starts_with("ray tracing: off"));
        assert!(!told[1].warns && told[1].message.starts_with("upscaling: AMD FSR"));
        let alone = Effective::of(
            RayTracing::Off,
            Upscaling::Game,
            FrameGeneration::Fsr2x,
            Err(crate::upscale::NOT_ASKED),
            Err(crate::upscale::NEEDS_UPSCALER),
        );
        assert_eq!(alone.frame_generation.runs, FrameGeneration::Off);
        let told = lines(&alone);
        assert!(told[2].warns && told[2].kind == Some("AMD FSR"));
        assert_eq!(told[2].reason, Some(crate::upscale::NEEDS_UPSCALER));
    }

    /// The defaults run as asked for: ray tracing off where nothing asks
    /// for it, then the game's own upscaler, each told without a warning.
    #[test]
    fn defaults_run_as_asked() {
        let effective = Effective::of(
            rays_asked(None),
            Upscaling::default(),
            FrameGeneration::default(),
            Err(NOT_FETCHED),
            Err(NOT_FETCHED),
        );
        assert_eq!(effective.ray_tracing.runs, RayTracing::Off);
        assert_eq!(effective.ray_tracing.why, None);
        assert_eq!(effective.upscaling.why, None);
        assert_eq!(effective.frame_generation.why, None);
        let told = lines(&effective);
        assert_eq!(told.len(), 2);
        assert!(!told[0].warns && told[0].message.starts_with("ray tracing: off"));
        assert_eq!(
            told[1],
            Line {
                warns: false,
                message: String::from("upscaling: the game's own upscaler, as the console"),
                kind: None,
                reason: None,
            }
        );
    }

    /// DLSS runs as asked once it started, told in one line without a
    /// warning; FSR runs as asked once AMD's libraries started, said too,
    /// and the game's own with the reason when they did not.
    #[test]
    fn dlss_runs_once_started() {
        let effective = Effective::of(
            RayTracing::Software,
            Upscaling::Dlss(DlssMode::Balanced),
            FrameGeneration::Off,
            Ok(()),
            Err(NOT_FETCHED),
        );
        assert_eq!(
            effective.upscaling.runs,
            Upscaling::Dlss(DlssMode::Balanced)
        );
        assert_eq!(effective.upscaling.why, None);
        assert_eq!(
            lines(&effective),
            [Line {
                warns: false,
                message: String::from("upscaling: DLSS Balanced, through NVIDIA Streamline"),
                kind: None,
                reason: None,
            }]
        );
        let fsr = Effective::of(
            RayTracing::Software,
            Upscaling::Fsr(FsrMode::Quality),
            FrameGeneration::Off,
            Ok(()),
            Err(NOT_FETCHED),
        );
        assert_eq!(fsr.upscaling.runs, Upscaling::Fsr(FsrMode::Quality));
        assert_eq!(fsr.upscaling.why, None);
        assert_eq!(
            lines(&fsr)[0].message,
            "upscaling: AMD FSR Quality, through AMD's FidelityFX"
        );
        let unfetched = Effective::of(
            RayTracing::Software,
            Upscaling::Fsr(FsrMode::Balanced),
            FrameGeneration::Off,
            Err(crate::upscale::ffx::NOT_FETCHED),
            Err(NOT_FETCHED),
        );
        assert_eq!(unfetched.upscaling.runs, Upscaling::Game);
        assert_eq!(
            unfetched.upscaling.why,
            Some(crate::upscale::ffx::NOT_FETCHED)
        );
    }

    /// DLSS's frame generation runs as asked once it started, two to six
    /// frames shown; DLSS choosing them runs two, said; FSR's runs beside
    /// DLSS's upscaling as asked once AMD's libraries started.
    #[test]
    fn dlss_frames_run_once_started() {
        for asked in [
            FrameGeneration::Dlss2x,
            FrameGeneration::Dlss3x,
            FrameGeneration::Dlss4x,
            FrameGeneration::Dlss5x,
            FrameGeneration::Dlss6x,
        ] {
            let effective = Effective::of(
                RayTracing::Software,
                Upscaling::Dlss(DlssMode::Balanced),
                asked,
                Ok(()),
                Ok(()),
            );
            assert_eq!(effective.frame_generation.runs, asked);
            assert_eq!(effective.frame_generation.why, None);
        }
        let dynamic = Effective::of(
            RayTracing::Software,
            Upscaling::Dlss(DlssMode::Balanced),
            FrameGeneration::DlssDynamic,
            Ok(()),
            Ok(()),
        );
        assert_eq!(dynamic.frame_generation.runs, FrameGeneration::Dlss2x);
        assert_eq!(dynamic.frame_generation.why, Some(DYNAMIC_NOT_BUILT));
        let fsr = Effective::of(
            RayTracing::Software,
            Upscaling::Dlss(DlssMode::Balanced),
            FrameGeneration::Fsr2x,
            Ok(()),
            Ok(()),
        );
        assert_eq!(fsr.frame_generation.runs, FrameGeneration::Fsr2x);
        assert_eq!(fsr.frame_generation.why, None);
    }

    /// The game's own upscaling answered on a Series S runs AMD FSR or
    /// DLSS with no reason, its line saying what answers it at the
    /// console's own sizes without a warning; with nothing answering it
    /// runs as the console's, and an answer leaves a mode asked as it is.
    #[test]
    fn the_game_s_own_runs_its_answer() {
        let game = |answer: Option<Upscaling>| {
            Effective::of(
                RayTracing::Software,
                Upscaling::Game,
                FrameGeneration::Off,
                Ok(()),
                Err(crate::upscale::NOT_ASKED_FRAMES),
            )
            .answered(answer)
        };
        let fsr = game(Some(Upscaling::Fsr(FsrMode::Quality)));
        assert_eq!(
            fsr.upscaling,
            Outcome {
                asked: Upscaling::Game,
                runs: Upscaling::Fsr(FsrMode::Quality),
                why: None,
            }
        );
        assert_eq!(
            lines(&fsr),
            [Line::tells(
                "upscaling: the game's own, its FidelityFX upscaling answered by AMD FSR at the Series S's own sizes, through AMD's FidelityFX, as DLSS does not run here"
            )]
        );
        let dlss = game(Some(Upscaling::Dlss(DlssMode::Quality)));
        assert_eq!(dlss.upscaling.runs, Upscaling::Dlss(DlssMode::Quality));
        assert_eq!(
            lines(&dlss)[0].message,
            "upscaling: the game's own, its FidelityFX upscaling answered by DLSS at the Series S's own sizes, through NVIDIA Streamline"
        );
        let own = game(None);
        assert_eq!(own.upscaling.runs, Upscaling::Game);
        assert_eq!(
            lines(&own),
            [Line::tells(
                "upscaling: the game's own upscaler, as the console"
            )]
        );
        let asked = Effective::of(
            RayTracing::Software,
            Upscaling::Dlss(DlssMode::Balanced),
            FrameGeneration::Off,
            Ok(()),
            Err(crate::upscale::NOT_ASKED_FRAMES),
        )
        .answered(Some(Upscaling::Fsr(FsrMode::Quality)));
        assert_eq!(asked.upscaling.runs, Upscaling::Dlss(DlssMode::Balanced));
    }

    /// A variable reads as its setting's key; unset or unreadable, it asks
    /// for the default.
    #[test]
    fn variables_read() {
        assert_eq!(
            read::<Upscaling>("RAVANA_UPSCALING", Some("dlss-performance")),
            Upscaling::Dlss(DlssMode::Performance)
        );
        assert_eq!(
            read::<FrameGeneration>("RAVANA_FRAME_GENERATION", Some("3")),
            FrameGeneration::Dlss3x
        );
        assert_eq!(rays_asked(None), RayTracing::Off);
        assert_eq!(rays_asked(Some("hardware")), RayTracing::Hardware);
        assert_eq!(rays_asked(Some("on")), RayTracing::Off);
        assert_eq!(
            read::<Upscaling>("RAVANA_UPSCALING", Some("sharper")),
            Upscaling::Game
        );
    }
}
