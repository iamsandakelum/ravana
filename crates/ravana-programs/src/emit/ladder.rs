//! Emission with retries, the ladder. A program the first emission refuses
//! for want of every lane of a console wave, or that comes out needing
//! waves of 64 lanes on a host whose waves have 32, is emitted again on
//! other forms in the order they pay off: without early-outs and without
//! skips; in local waves where the allocation idiom is proven; without
//! skips with scalars followed; with the branches around the blocks that
//! needed every lane taken by the whole console wave; where only forms that
//! may give a lane otherwise than the console are left, the program as
//! built so widened, taken where that is exact; in local waves where the
//! idiom is not proven; and with every mask read per host wave last.
//! Every emission also tries the program with its loops' branches taken by
//! each host wave, which wins where it lowers. A compute program refused
//! for a lane mask read as data is widened around the blocks that needed
//! every lane. A program every form refuses climbs the ladder again in the
//! last resort's forms, each named inexact where it is used, then once more
//! with them and its regions bounded where their lanes join, and is taken
//! from the first climb that lowers it. Unless lane pairs are switched
//! off, a program ruled to run two console lanes a host thread does so
//! before any other form of a climb, and a program ruled to take local
//! waves first takes them before its first emission, where the
//! allocation idiom holds. Unless lane pairs first are switched off,
//! every other stuck compute program runs two console lanes a host thread
//! where that lowers exact once its exact forms are refused, before it is
//! widened and before the approximate local forms, and one refused for a
//! lane mask read as data before it is widened for it; a program widened
//! first is still widened before any other form.

use std::borrow::Cow;
use std::collections::BTreeSet;

use super::console_signature::ConsoleSignatures;
use super::switches::{LoopsWave, WaveLocal, WaveWide};
use super::translate::{HostProgram, NO_WAVE32, Options, emit};
use crate::front::FrontError;
use crate::front::forms::{
    threaded, without_early_outs, without_early_outs_marked, without_skips, without_skips_marked,
};
use crate::front::ir::{Exit, Program};
use crate::lanes::regions::{Regions, Variant, lane_branches, loop_branches};
use crate::lanes::threading::constant_edges;
use crate::lower::Refusal;
use crate::lower::local::{Rules, check_local_idiom};
use crate::lower::options::{HostFacts, LowerModes};
use crate::native::{self, Stage, StageIo};
use crate::prepare::{Prepared, prepare_form};
use crate::replace::built_in_for;
use ruled::{
    Ruled, fetch_widened, lane_paired, lds_counter, marked, more_paired, own_barriers, ruled,
    water_first,
};

mod ruled;

/// Why widening a program whose group holds several console waves, where
/// the ladder does not allow groups, is refused.
const GROUPS: &str = "wave-wide branches in a thread group of several console waves";

/// What local waves without the allocation idiom proven may give a lane
/// otherwise than the console.
pub const LOCAL_APPROXIMATE: &str =
    "a console wave of 64 lowered as two waves of 32 without the allocation idiom proven";

/// What local waves taking every mask and lane read per host wave may give
/// a lane otherwise than the console.
pub const ANY_MASK: &str =
    "a console wave of 64 lowered as two waves of 32, every mask and lane read per half";

/// The lanes of a console wave run as two host waves.
const WIDE: u32 = 64;

/// The lanes of the host waves that run it.
const NARROW: u32 = 32;

/// The digests of the scene kernels in groups of 64 threads the ladder
/// widens when its switch says `scenes`.
const SCENE_KERNELS: [[u8; 16]; 10] = [
    digest(b"581dab2cd8bcf22e5c964b98e90348d1"),
    digest(b"2431bbe7dc154ad759d20bc954829c1c"),
    digest(b"24126c14dc7619b082ef571296038890"),
    digest(b"7099a57fded142613b44f410463d6be6"),
    digest(b"f1f161e47eefa364691839fd7206ccf6"),
    digest(b"4fa58320d761bf558120f92c19d384aa"),
    digest(b"277f659e06f02ba2685aff1d0df03f5e"),
    digest(b"b30a8c4ee58b40888561d52b15a80ae2"),
    digest(b"e491942bdcb501473a9a4a00a0bd5933"),
    digest(b"370e87ce062b9a4ded2aa790f9ea6bfd"),
];

/// The digests of the compute programs whose console wave is their unit of
/// work: a block of clusters, a sprite's texels, a range of bins, a probe
/// or a tile, whose 64 lanes test, add or reduce together; and of the
/// other programs of the light, shadow, tile and decal passes the local
/// waves would take inexactly. Two host waves that never exchange would
/// each give half of every result, which shows as blocks aligned to the
/// screen; so the ladder widens each as it was built, its skips kept,
/// before any other rung, whatever its switch says but `never`.
pub(crate) const WHOLE_WAVE: [[u8; 16]; 53] = [
    digest(b"dd607f0436e0f39e27c6adf6fe0cbf34"),
    digest(b"919fa8da66a6eee03bbca04385f0fc36"),
    digest(b"92328756091f4dd762494dc07e8d80ac"),
    digest(b"f2dd09fc9ee819e177e843fd9816cd0e"),
    digest(b"87f6d16d1b30f8319d5fa7cc136b96fc"),
    digest(b"20cbd0dbb1fd85fad8d8372edde82c03"),
    digest(b"40b353b4a749119569f7ad67d67f2932"),
    digest(b"489fa6032f235d7fa7a24ae56321ed52"),
    digest(b"0fc5f6c655904e0863975f9e388090d7"),
    digest(b"ee48bcb1aac85b7a51a61c237a4e104b"),
    digest(b"aaae5257e0f784e51f3fb8c73439f192"),
    digest(b"cba79ed7e1b4e5273fa4895a502cef0a"),
    digest(b"89a7c0c9801f34103ade39dfec004736"),
    digest(b"1b09e725510ea697d0b52aff4bdfaf72"),
    digest(b"dc5a0dfd197a4c50f3c75b8a48244246"),
    digest(b"8d4befccef0989da2a9313b1d8f56de7"),
    digest(b"b15447e459a98d5cef0e93994dfb847d"),
    digest(b"ee4b3370e5d2bc1956a1eeb15421ebbf"),
    digest(b"81935bbfe65300d1395a73fce03df9a4"),
    digest(b"292842d26875689656ba41ee7903a4d4"),
    digest(b"edeb7ce8a35123150ee5bf4e174b46d6"),
    digest(b"9b08183fa70b44662c9e66b0df42c5fe"),
    digest(b"f7244804c29444471d994100b8dba760"),
    digest(b"1f8aa4fa99b9f5a46bcfa92c05470f38"),
    digest(b"53546733874ad53c8196506fa649c0e3"),
    digest(b"f26d9e88200b6acf606b041f7438e076"),
    digest(b"932bce408feed6b93bd0eee5b51ab19f"),
    digest(b"8fa0bcb64efb82f1cce475868770749c"),
    digest(b"253337388fcda0d976d4bcb56d59a0af"),
    digest(b"eb1c062cf6b491b7f4afa65bd81f0e48"),
    digest(b"bb07e51de3b97565cf969766d22023ef"),
    digest(b"419462ab36356be3c70bf74368352b04"),
    digest(b"1e3505a4e7df61959f14cb86f110c973"),
    digest(b"754099447d21e824394d18b0872aee98"),
    digest(b"3b78b49629866cbd3f648be8c6bc104e"),
    digest(b"690da83a51ef58677c3aee10260fcbcc"),
    digest(b"b470f8491ce73de2193c05b575022458"),
    digest(b"fdb7312e9cb7ae10ea5a9eff989b3485"),
    digest(b"72620bc81caddeb38df9319cddcbd29d"),
    digest(b"846fb6fb5fa1e2c9d3093c70d1b87b38"),
    digest(b"35c625366c3797cadaf38fcb34a64f96"),
    digest(b"11f20e64179a01ca2572c6054cbd1f05"),
    digest(b"ff9aae55aa673097eb8c23a0dc145fe8"),
    digest(b"f9e72896d5ec699728dec21d782399d2"),
    digest(b"4e1ca4457018186fc6dda67b19f3f318"),
    digest(b"8ba8969c970f9788d566bb034f44198f"),
    digest(b"0d9811418ea66c88af8729d1041504f8"),
    digest(b"1226dd445b5f52ddc2ad8769278c3184"),
    digest(b"6086e1067597ff986789dcc0d2b73a0c"),
    digest(b"7c35397190cf3944017a34f3343f0ebc"),
    digest(b"9be8c531e73518b1a0aa8072c9e58edd"),
    digest(b"4787aca4bc3c4a6b68190f5834df1249"),
    digest(b"be2ed5267ea5afa03cf2a134aa07e3c9"),
];

/// The digest of the scene kernel in groups of 128 threads the ladder
/// widens when its switch says `scenes`.
const SCENE_KERNEL_128: [u8; 16] = digest(b"50cf28328b58053da89a8da01aa123c6");

/// The 16 bytes the 32 hexadecimal digits `hex` spell.
const fn digest(hex: &[u8; 32]) -> [u8; 16] {
    let mut bytes = [0; 16];
    let mut at = 0;
    while at < 16 {
        bytes[at] = nibble(hex[2 * at]) << 4 | nibble(hex[2 * at + 1]);
        at += 1;
    }
    bytes
}

/// The value of the hexadecimal digit `digit`, 0 for another character.
const fn nibble(digit: u8) -> u8 {
    match digit {
        b'0'..=b'9' => digit - b'0',
        b'a'..=b'f' => digit - b'a' + 10,
        _ => 0,
    }
}

/// The rung of the ladder a program was translated on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rung {
    /// The program as built.
    Plain,
    /// Its loops' branches taken by each host wave.
    LoopWide,
    /// Two console lanes a host thread.
    LanePairs,
    /// Without early-outs.
    EarlyOuts,
    /// Without skips.
    Skips,
    /// In local waves, the allocation idiom proven.
    LocalExact,
    /// Without skips, scalars followed.
    DeepSkips,
    /// With branches taken by the whole console wave.
    Widened,
    /// In local waves, the allocation idiom not proven.
    LocalApproximate,
    /// In local waves with every mask read per host wave.
    AnyMask,
    /// Widened for a lane mask read as data.
    MaskWidened,
    /// Widened for a fetch of inactive lanes.
    FetchWidened,
    /// Its joins copied along the edges that fix their branches.
    Threaded,
}

impl Rung {
    /// Its name in reports.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::LoopWide => "loops taken by each host wave",
            Self::LanePairs => "two console lanes a host thread",
            Self::EarlyOuts => "without early-outs",
            Self::Skips => "without skips",
            Self::LocalExact => "local waves, the idiom proven",
            Self::DeepSkips => "without skips, scalars followed",
            Self::Widened => "widened",
            Self::LocalApproximate => "local waves, the idiom not proven",
            Self::AnyMask => "local waves, every mask per host wave",
            Self::MaskWidened => "widened for a lane mask read as data",
            Self::FetchWidened => "widened for a fetch of inactive lanes",
            Self::Threaded => "joins copied along the edges that fix them",
        }
    }
}

/// One emission's outcome: the host program or the refusal, and the blocks
/// where code needed every lane of a console wave and did not have them.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Emitted {
    /// The host program, or why not.
    pub(super) outcome: Result<HostProgram, Refusal>,
    /// The blocks that needed every lane.
    pub(super) needs: BTreeSet<usize>,
    /// Whether the loop-wide retry gave it.
    pub(super) loop_wide: bool,
}

impl Emitted {
    /// Whether it lowered with no form that may give a lane otherwise than
    /// the console.
    fn exact(&self) -> bool {
        self.outcome
            .as_ref()
            .is_ok_and(|program| program.finished.inexact.is_empty())
    }

    /// Whether it is a program a host whose waves have `widest` lanes
    /// runs: not one needing waves of 64 on a host of 32.
    fn usable(&self, widest: u32) -> bool {
        self.outcome
            .as_ref()
            .is_ok_and(|program| !(program.finished.wave_size == Some(WIDE) && widest == NARROW))
    }

    /// Whether it is stuck for want of every lane: a program needing waves
    /// of 64, or refused for code that needed every lane.
    fn stuck(&self) -> bool {
        match &self.outcome {
            Ok(program) => program.finished.wave_size == Some(WIDE),
            Err(refusal) => refusal.needs_every_lane(),
        }
    }
}

/// The short keys `text`, the setting of `RAVANA_WAVE_WIDE_SKIP`, names:
/// sixteen hex digits each, commas between, anything else left out.
pub fn wide_skip_keys(text: Option<&str>) -> Vec<u64> {
    text.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|key| key.len() == 16)
        .filter_map(|key| u64::from_str_radix(key, 16).ok())
        .collect()
}

/// The programs `RAVANA_WAVE_WIDE_SKIP` takes out of widening, read once.
fn taken_out_keys() -> &'static [u64] {
    static KEYS: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| wide_skip_keys(std::env::var("RAVANA_WAVE_WIDE_SKIP").ok().as_deref()))
}

/// The forms of a program the exact rungs made, for the rest of the climb.
struct Forms {
    /// Without its early-outs.
    early: Option<Prepared>,
    /// Without its skips.
    skips: Option<Prepared>,
    /// Without its skips, scalars followed; made only when the earlier
    /// rungs gave nothing.
    deep: Option<Prepared>,
    /// Whether local waves are tried.
    local: bool,
}

impl Forms {
    /// The forms local waves are tried in, `prepared` last.
    fn listed<'a>(&'a self, prepared: &'a Prepared) -> [Option<&'a Prepared>; 3] {
        [self.early.as_ref(), self.skips.as_ref(), Some(prepared)]
    }

    /// The form widening starts from: the deepest stripped one made.
    fn base(&self) -> Option<&Prepared> {
        self.deep
            .as_ref()
            .or(self.skips.as_ref())
            .or(self.early.as_ref())
    }
}

/// The ladder of one container's program.
#[derive(Clone, Copy)]
pub(crate) struct Ladder<'a> {
    /// The native program.
    pub(crate) native: &'a native::Program,
    /// Its console signatures.
    pub(crate) signatures: &'a ConsoleSignatures,
    /// The host and switches.
    pub(crate) options: &'a Options,
    /// The container's digest.
    pub(crate) digest: [u8; 16],
    /// The container's short key, the first eight bytes of its BLAKE3
    /// hash, as logs and replacements name programs.
    pub(crate) key: u64,
    /// Whether the container holds its program in an `ACCC` part only.
    pub(crate) accc_only: bool,
    /// The modes every emission starts from: the default, or the last
    /// resort's.
    pub(crate) modes: LowerModes,
}

impl Ladder<'_> {
    /// Whether the allocation idiom is proven over `prepared`, so local
    /// waves give each lane what the console does but for the order of
    /// slots: with the spec's further rules where its switch says so or the
    /// program is ruled to take its own barriers, and a reservation on a
    /// counter in LDS for the programs ruled to share one.
    fn idiom_holds(&self, prepared: &Prepared) -> bool {
        let further = self.further();
        let rules = Rules {
            further,
            lds_counter: further && lds_counter(self.key),
        };
        check_local_idiom(&prepared.program, &prepared.lanes, rules).is_ok()
    }

    /// Whether the spec's further rules are taken: where their switch says
    /// so, by default for a program ruled to take its own barriers, and
    /// for one ruled to take local waves first, whose first lane is
    /// elected by a lane number counted of a constant mask.
    fn further(&self) -> bool {
        self.options.ladder.forms.idiom
            || own_barriers(self.key).is_some()
            || self.rule() == Some(Ruled::LocalFirst)
    }

    /// The modes of local waves: each host wave of a console wave acting
    /// as one of its own, and, for a program ruled to reserve on a counter
    /// in its group's LDS where the further rules are taken, the group's
    /// own barriers ordering that LDS, short of the dwords the program's
    /// own arrays take where it is ruled so.
    fn local_modes(&self) -> LowerModes {
        let own = (self.further() && lds_counter(self.key))
            .then(|| own_barriers(self.key).unwrap_or(u32::MAX));
        LowerModes {
            local: true,
            own_barriers: own,
            ..self.modes
        }
    }

    /// Whether the program's stripped forms keep the branches they leave
    /// out as marks: every program's while the skips are kept, else with
    /// the switch's marks, the programs ruled so.
    fn marked(&self) -> bool {
        self.options.ladder.skips_kept || (self.options.ladder.forms.marks && marked(self.key))
    }

    /// `program` without its early-outs, marked where the program's
    /// stripped forms are.
    fn stripped_early_outs(&self, program: &Program) -> Option<Program> {
        if self.marked() {
            without_early_outs_marked(program)
        } else {
            without_early_outs(program)
        }
    }

    /// `program` without its skips, scalars followed where `deep`, marked
    /// where the program's stripped forms are.
    fn stripped_skips(&self, program: &Program, deep: bool) -> Option<Program> {
        if self.marked() {
            without_skips_marked(program, deep)
        } else {
            without_skips(program, deep).0
        }
    }

    /// Whether, while the skips are kept and the program's stripped forms
    /// keep marks that do not lower, one of the forms the ladder took
    /// before, without its early-outs or its skips and no mark kept, would
    /// have lowered usable, and exact where `exact`: such a program is
    /// widened as built rather than taken in an approximate form, as before
    /// it was exact.
    fn stripped_was_exact(&self, prepared: &Prepared, exact: bool) -> bool {
        if !self.options.ladder.skips_kept || !self.halves() {
            return false;
        }
        let program = &prepared.program;
        let deep = self
            .options
            .ladder
            .deep_skips
            .then(|| without_skips(program, true).0)
            .flatten();
        [
            without_early_outs(program),
            without_skips(program, false).0,
            deep,
        ]
        .into_iter()
        .flatten()
        .filter_map(|form| self.readied(Some(form)))
        .any(|form| {
            let emitted = self.emit(&form, self.modes);
            emitted.usable(self.options.host.widest_wave) && (!exact || emitted.exact())
        })
    }

    /// The program widening starts from: while the skips are kept, the
    /// program as built, each branch its console wave takes with no lane
    /// left then taken by the whole wave; else the deepest stripped form
    /// `forms` holds, else `prepared`'s program; for a program whose
    /// stripped forms keep marks, the deepest stripped form without them,
    /// as their answers could not be given where a widened group's console
    /// waves meet each on its own.
    fn widening_base<'p>(&self, prepared: &'p Prepared, forms: &'p Forms) -> Cow<'p, Program> {
        if self.options.ladder.skips_kept {
            return Cow::Borrowed(&prepared.program);
        }
        if self.marked() {
            let program = &prepared.program;
            let deep = self
                .options
                .ladder
                .deep_skips
                .then(|| without_skips(program, true).0)
                .flatten();
            let form = deep
                .or_else(|| without_skips(program, false).0)
                .or_else(|| without_early_outs(program));
            return form.map_or(Cow::Borrowed(program), Cow::Owned);
        }
        Cow::Borrowed(forms.base().map_or(&prepared.program, |base| &base.program))
    }

    /// The threads of the program's group.
    fn group(&self) -> u32 {
        match &self.native.io {
            StageIo::Compute(dispatch) => {
                dispatch.threads.iter().map(|&count| count.max(1)).product()
            }
            _ => 1,
        }
    }

    /// Whether the program runs its console waves of 64 lanes as two host
    /// waves of 32.
    fn halves(&self) -> bool {
        self.native.wave64 && self.options.host.widest_wave == NARROW
    }

    /// One lowering of `prepared` in `modes` and its host program.
    fn emit_plain(&self, prepared: &Prepared, modes: LowerModes) -> Emitted {
        emit(
            self.native,
            prepared,
            self.signatures,
            (self.options, modes, self.key),
        )
    }

    /// One emission of `prepared` in `modes`: plainly, then, for a program
    /// that needs a wave size, with its loops' branches taken by each host
    /// wave, which wins where it lowers needing no wider waves.
    fn emit(&self, prepared: &Prepared, modes: LowerModes) -> Emitted {
        let plain = self.emit_plain(prepared, modes);
        let Some(size) = plain
            .outcome
            .as_ref()
            .ok()
            .and_then(|program| program.finished.wave_size)
        else {
            return plain;
        };
        let applies = self.native.stage == Stage::Cs
            && match self.options.ladder.loops {
                LoopsWave::Never => false,
                LoopsWave::Halves => self.halves(),
                LoopsWave::Compute => true,
            }
            && prepared.lanes.host.is_empty();
        if !applies {
            return plain;
        }
        let loops: BTreeSet<usize> = loop_branches(&prepared.program, &prepared.lanes)
            .into_iter()
            .collect();
        if loops.is_empty() {
            return plain;
        }
        let Ok(formed) = prepare_form(
            self.native,
            prepared.program.clone(),
            &prepared.lanes.wide,
            &loops,
        ) else {
            return plain;
        };
        let retried = self.emit_plain(&formed, modes);
        let widest = self.options.host.widest_wave;
        let fits = retried.outcome.as_ref().is_ok_and(|program| {
            program
                .finished
                .wave_size
                .is_some_and(|wave| wave <= size && wave <= widest)
        });
        if fits {
            Emitted {
                loop_wide: true,
                ..retried
            }
        } else {
            plain
        }
    }

    /// `program`, a form of the native program, readied in its plain lane
    /// form; none where the front end does not take it.
    fn readied(&self, program: Option<Program>) -> Option<Prepared> {
        prepare_form(self.native, program?, &BTreeSet::new(), &BTreeSet::new()).ok()
    }

    /// The ladder over `prepared`, the program as built, on its forms in
    /// turn; where every one refuses it, again in the last resort's forms,
    /// then with them and bounded regions, the first program they lower
    /// taken. The result and the rung that gave it; the first climb's
    /// refusal where none lowers it.
    pub(crate) fn run(&self, prepared: &Prepared) -> (Result<HostProgram, Refusal>, Rung) {
        let (result, rung) = self.pass(prepared);
        if result.is_ok() || self.modes.last_resort {
            return (result, rung);
        }
        for bounded in [false, true] {
            let last = Self {
                modes: LowerModes {
                    last_resort: true,
                    bounded,
                    ..self.modes
                },
                ..*self
            };
            if let (Ok(program), last_rung) = last.pass(prepared) {
                return (Ok(program), last_rung);
            }
        }
        (result, rung)
    }

    /// One climb of the ladder over `prepared`, the program as built, in
    /// the modes it starts from: a program ruled to take local waves first
    /// in them where [`Ladder::local_first`] takes it; one paired under
    /// the switch for more lane pairs so where [`Ladder::paired_first`]
    /// takes it; else its first emission, and where that is stuck the
    /// other forms in turn; the result and the rung that gave it.
    fn pass(&self, prepared: &Prepared) -> (Result<HostProgram, Refusal>, Rung) {
        if let Some((local, rung)) = self.local_first(prepared) {
            return (local.outcome, rung);
        }
        if let Some(paired) = self.paired_first(prepared) {
            return self.sized(prepared, paired.outcome, Rung::LanePairs);
        }
        let first = self.emit(prepared, self.modes);
        let rung = if first.loop_wide {
            Rung::LoopWide
        } else {
            Rung::Plain
        };
        let found = self.whole(prepared, &first).or_else(|| {
            if first.stuck() && self.native.stage == Stage::Cs && self.halves() {
                self.climb(prepared, &first)
            } else if self.native.stage == Stage::Cs
                && self.halves()
                && self.options.ladder.exact_first
                && first.usable(self.options.host.widest_wave)
                && !first.exact()
            {
                self.exact_instead(prepared)
            } else {
                None
            }
        });
        let (result, rung) = match found {
            Some((emitted, rung)) => (emitted.outcome, rung),
            None => self.mask_widened(prepared, first.outcome, rung),
        };
        self.sized(prepared, result, rung)
    }

    /// With `RAVANA_WAVE_WIDE=whole`, a compute program in console waves
    /// of 64 on a host of 32 whose first emission `first` is stuck or
    /// inexact, widened as built where that lowers usable: every branch
    /// its console wave takes with no lane left taken by the whole wave.
    /// None otherwise.
    fn whole(&self, prepared: &Prepared, first: &Emitted) -> Option<(Emitted, Rung)> {
        let settled = !first.stuck() && first.exact();
        if self.options.ladder.wide != WaveWide::Whole
            || self.native.stage != Stage::Cs
            || !self.halves()
            || settled
        {
            return None;
        }
        let widened = self.widen(&prepared.program, false, true);
        widened
            .usable(self.options.host.widest_wave)
            .then_some((widened, Rung::Widened))
    }

    /// The pass's `result` from `rung` over `prepared` with its wave size
    /// asked for, or, where that is refused, the program run a thread a
    /// lane.
    fn sized(
        &self,
        prepared: &Prepared,
        result: Result<HostProgram, Refusal>,
        rung: Rung,
    ) -> (Result<HostProgram, Refusal>, Rung) {
        match self.wave_sized(result) {
            Err(refusal) => self.threaded(prepared, refusal, rung),
            made => (made, rung),
        }
    }

    /// For one of the programs paired under the switch for more lane
    /// pairs, a compute program in console waves of 64 on a host of 32: the
    /// program two console lanes a host thread, before any other form and
    /// whatever its first emission, where that lowers. None for another
    /// program or with the switch off.
    fn paired_first(&self, prepared: &Prepared) -> Option<Emitted> {
        if !self.options.ladder.more_pairs
            || !more_paired(self.key)
            || self.native.stage != Stage::Cs
            || !self.halves()
        {
            return None;
        }
        let paired = self.paired(prepared);
        paired
            .usable(self.options.host.widest_wave)
            .then_some(paired)
    }

    /// For a program ruled to take local waves first, not taken out of
    /// widening, a compute program in console waves of 64 on a host of 32
    /// whose wave-wide values the allocation idiom alone makes: the
    /// program in local waves, each host wave counting its own lanes and
    /// reserving its own slots, before any other form, where that lowers
    /// in waves of 32. Its two host waves exchanging the lane masks and the
    /// reservation's base through the group's memory lost tiles on the
    /// host. None for another program, with local waves switched off, or
    /// where the idiom does not hold or the local waves do not lower.
    fn local_first(&self, prepared: &Prepared) -> Option<(Emitted, Rung)> {
        let local_rule = self.rule().filter(|_| !self.taken_out()) == Some(Ruled::LocalFirst);
        if !local_rule
            || self.native.stage != Stage::Cs
            || !self.halves()
            || self.options.ladder.local == WaveLocal::Off
            || !self.idiom_holds(prepared)
        {
            return None;
        }
        let local = self.emit(prepared, self.local_modes());
        local
            .usable(self.options.host.widest_wave)
            .then_some((local, Rung::LocalExact))
    }

    /// `result`, refused where it needs waves of 64 on a host whose waves
    /// have 32.
    fn wave_sized(&self, result: Result<HostProgram, Refusal>) -> Result<HostProgram, Refusal> {
        match result {
            Ok(program)
                if program.finished.wave_size == Some(WIDE)
                    && self.options.host.widest_wave == NARROW =>
            {
                Err(Refusal {
                    offset: 0,
                    reason: NO_WAVE32,
                })
            }
            other => other,
        }
    }

    /// Where the program, refused with `refusal` on `rung`, has joins whose
    /// per-lane branch an edge in fixes, the program with each copied along
    /// its edge, emitted once and refused where it still needs waves of 64;
    /// else the refusal.
    fn threaded(
        &self,
        prepared: &Prepared,
        refusal: Refusal,
        rung: Rung,
    ) -> (Result<HostProgram, Refusal>, Rung) {
        let edges: Vec<(usize, usize, usize)> = constant_edges(&prepared.program, &prepared.lanes)
            .into_iter()
            .map(|edge| (edge.from, edge.join, edge.to))
            .collect();
        let Some(form) = threaded(&prepared.program, &edges) else {
            return (Err(refusal), rung);
        };
        match prepare_form(self.native, form, &BTreeSet::new(), &BTreeSet::new()) {
            Ok(readied) => {
                let emitted = self.emit(&readied, self.modes);
                (self.wave_sized(emitted.outcome), Rung::Threaded)
            }
            Err(error) => (
                Err(Refusal {
                    offset: 0,
                    reason: front_reason(&error),
                }),
                rung,
            ),
        }
    }

    /// In the place of a first emission that lowers only with forms that may
    /// give a lane otherwise than the console, the first of the program's
    /// forms without its early-outs, without its skips and, where the
    /// allocation idiom holds, in local waves that lowers exact: a block the
    /// first emission reads a first lane in where not every lane runs may be
    /// one every lane runs in another form, where the halves exchange; then,
    /// where only a stripped form keeping no mark lowered exact before the
    /// skips were kept, the program widened as built, else that form with
    /// its marks kept as [`Ladder::marks_walked`] gives it. None where none
    /// is exact.
    fn exact_instead(&self, prepared: &Prepared) -> Option<(Emitted, Rung)> {
        let widest = self.options.host.widest_wave;
        let exact = |emitted: Emitted, rung: Rung| {
            (emitted.usable(widest) && emitted.exact()).then_some((emitted, rung))
        };
        let early = self.readied(self.stripped_early_outs(&prepared.program));
        let skips = self.readied(self.stripped_skips(&prepared.program, false));
        for (form, rung) in [(&early, Rung::EarlyOuts), (&skips, Rung::Skips)] {
            if let Some(form) = form
                && let Some(found) = exact(self.emit(form, self.modes), rung)
            {
                return Some(found);
            }
        }
        if self.options.ladder.local != WaveLocal::Off
            && self.idiom_holds(prepared)
            && let Some(found) = exact(self.emit(prepared, self.local_modes()), Rung::LocalExact)
        {
            return Some(found);
        }
        if !self.stripped_was_exact(prepared, true) {
            return None;
        }
        exact(self.widen(&prepared.program, false, true), Rung::Widened)
            .or_else(|| self.marks_walked(prepared, true))
    }

    /// While the skips are kept, the first of the program's stripped forms
    /// keeping marks, without its early-outs, without its skips and without
    /// them, scalars followed, that lowers usable, and exact where `exact`,
    /// with the marks a whole group answers allowed though a console wave
    /// with no lane left walks their loops while another wave has a lane:
    /// for a program with no other exact form, as every wave walked them in
    /// the forms of before. None otherwise.
    fn marks_walked(&self, prepared: &Prepared, exact: bool) -> Option<(Emitted, Rung)> {
        if !self.options.ladder.skips_kept {
            return None;
        }
        let modes = LowerModes {
            skips_kept: false,
            ..self.modes
        };
        let program = &prepared.program;
        let deep = self
            .options
            .ladder
            .deep_skips
            .then(|| self.stripped_skips(program, true))
            .flatten();
        [
            (self.stripped_early_outs(program), Rung::EarlyOuts),
            (self.stripped_skips(program, false), Rung::Skips),
            (deep, Rung::DeepSkips),
        ]
        .into_iter()
        .filter_map(|(form, rung)| self.readied(form).map(|form| (form, rung)))
        .find_map(|(form, rung)| {
            let emitted = self.emit(&form, modes);
            (emitted.usable(self.options.host.widest_wave) && (!exact || emitted.exact()))
                .then_some((emitted, rung))
        })
    }

    /// The rungs of the wave64 part of the ladder over `prepared`, its
    /// first emission `first` stuck: with lane pairs, a program ruled to
    /// run two console lanes a host thread so first, but one a built-in
    /// replacement the host takes is written for; then the first usable
    /// emission and its rung, in the order the switch names, a program lane
    /// pairs first take running two console lanes a host thread once its
    /// exact forms are refused.
    fn climb(&self, prepared: &Prepared, first: &Emitted) -> Option<(Emitted, Rung)> {
        if self.options.ladder.lane_pairs && lane_paired(self.key) && !self.replaced() {
            let paired = self.paired(prepared);
            if paired.usable(self.options.host.widest_wave) {
                return Some((paired, Rung::LanePairs));
            }
        }
        let pairs = self.pairs_first();
        if matches!(self.options.ladder.wide, WaveWide::Ruled | WaveWide::Whole) {
            self.climb_ruled(prepared, first, pairs)
        } else {
            self.climb_earlier(prepared, first, pairs)
        }
    }

    /// Whether lane pairs first take the program: with their switch on, a
    /// compute program in console waves of 64 on a host of 32 that neither
    /// list of lane pairs names, as those keep their own switches, not
    /// taken out of widening, and none a built-in replacement the host
    /// takes is written for, as a replacement runs only in the group of
    /// threads of the translation it stands in for.
    fn pairs_first(&self) -> bool {
        self.options.ladder.pairs_first
            && self.native.stage == Stage::Cs
            && self.halves()
            && !lane_paired(self.key)
            && !more_paired(self.key)
            && !self.taken_out()
            && !self.replaced()
    }

    /// Whether a built-in replacement the host takes is written for the
    /// program: it runs only in the group of threads of the translation it
    /// stands in for, which no form of two console lanes a host thread
    /// gives it.
    fn replaced(&self) -> bool {
        built_in_for(self.options, &format!("{:016x}", self.key))
    }

    /// The program `prepared` readies two console lanes a host thread, with
    /// its rung, where that lowers usable and exact; none otherwise.
    fn exact_pairs(&self, prepared: &Prepared) -> Option<(Emitted, Rung)> {
        let paired = self.paired(prepared);
        (paired.usable(self.options.host.widest_wave) && paired.exact())
            .then_some((paired, Rung::LanePairs))
    }

    /// The program `prepared` readies as the console runs it, two console
    /// lanes to a host thread: every branch each lane takes its own way
    /// with a known meaning for the whole console wave taken by the whole
    /// wave, again over the program so formed until none is left, as lanes
    /// a widened branch lets in can make a branch behind it each lane's;
    /// lowered for waves of 64 lanes and rewritten so that a host wave of
    /// 32 holds a whole console wave, with no meeting and no memory the
    /// group shares but the dword its host waves count themselves in.
    fn paired(&self, prepared: &Prepared) -> Emitted {
        let mut wide = BTreeSet::new();
        let mut more = lane_branches(&prepared.lanes);
        let formed = loop {
            wide.extend(more);
            let formed = match prepare_form(
                self.native,
                prepared.program.clone(),
                &wide,
                &BTreeSet::new(),
            ) {
                Ok(formed) => formed,
                Err(error) => {
                    return Emitted {
                        outcome: Err(Refusal {
                            offset: 0,
                            reason: front_reason(&error),
                        }),
                        needs: BTreeSet::new(),
                        loop_wide: false,
                    };
                }
            };
            more = lane_branches(&formed.lanes);
            more.retain(|block| !wide.contains(block));
            if more.is_empty() {
                break formed;
            }
        };
        let options = Options {
            host: HostFacts {
                widest_wave: WIDE,
                ..self.options.host
            },
            ..*self.options
        };
        let modes = LowerModes {
            lane_pairs: true,
            ..self.modes
        };
        emit(
            self.native,
            &formed,
            self.signatures,
            (&options, modes, self.key),
        )
    }

    /// The default order: a program ruled to be widened first is widened as
    /// built; then the exact forms; with `pairs`, the program two console
    /// lanes a host thread where that lowers exact; a program ruled to be
    /// widened after them is widened as built; then the approximate local
    /// forms; and every program left stuck is widened last of all, as
    /// widening puts group barriers inside branches and loops; a program
    /// ruled to take local waves first took them before its first emission
    /// where it could. A program taken out of widening is never widened
    /// here.
    fn climb_ruled(
        &self,
        prepared: &Prepared,
        first: &Emitted,
        pairs: bool,
    ) -> Option<(Emitted, Rung)> {
        let widest = self.options.host.widest_wave;
        let usable =
            |emitted: Emitted, rung: Rung| emitted.usable(widest).then_some((emitted, rung));
        let rule = self.rule().filter(|_| !self.taken_out());
        let local_modes = self.local_modes();
        if rule == Some(Ruled::WaveFirst)
            && let Some(found) = usable(self.widen(&prepared.program, false, true), Rung::Widened)
        {
            return Some(found);
        }
        let (found, forms) = self.exact_forms(prepared, first);
        if found.is_some() {
            return found;
        }
        if pairs && let Some(found) = self.exact_pairs(prepared) {
            return Some(found);
        }
        if (rule == Some(Ruled::AfterExact) || self.stripped_was_exact(prepared, false))
            && let Some(found) = usable(self.widen(&prepared.program, false, true), Rung::Widened)
                .or_else(|| self.marks_walked(prepared, false))
        {
            return Some(found);
        }
        if forms.local
            && self.options.ladder.local != WaveLocal::Idiom
            && let Some(found) = self.local_inexact(&forms.listed(prepared), local_modes)
        {
            return Some(found);
        }
        if self.taken_out() {
            return None;
        }
        let driver_loop = self.accc_only
            && first
                .outcome
                .as_ref()
                .is_err_and(Refusal::divergent_exchange);
        let base = self.widening_base(prepared, &forms);
        usable(self.widen(&base, driver_loop, true), Rung::Widened)
    }

    /// The earlier order, `RAVANA_WAVE_WIDE` other than unset or `ruled`: a
    /// program whose console wave is its unit of work is widened as built
    /// first, unless the switch says `never`; then the exact forms; with
    /// `pairs`, the program two console lanes a host thread where that
    /// lowers exact; then the scene kernels and, with `scenes`, every
    /// program whose widening is exact; then the approximate local forms.
    fn climb_earlier(
        &self,
        prepared: &Prepared,
        first: &Emitted,
        pairs: bool,
    ) -> Option<(Emitted, Rung)> {
        let widest = self.options.host.widest_wave;
        let usable =
            |emitted: Emitted, rung: Rung| emitted.usable(widest).then_some((emitted, rung));
        if self.whole_wave()
            && let Some(found) = usable(self.widen(&prepared.program, false, true), Rung::Widened)
        {
            return Some(found);
        }
        let (found, forms) = self.exact_forms(prepared, first);
        if found.is_some() {
            return found;
        }
        if pairs && let Some(found) = self.exact_pairs(prepared) {
            return Some(found);
        }
        let ladder = self.options.ladder;
        let taken_out = self.taken_out();
        let wide_on = !taken_out
            && match ladder.wide {
                WaveWide::Scenes | WaveWide::Kernels => self.scene_kernel(),
                WaveWide::Every => true,
                WaveWide::Never | WaveWide::MaskOnly | WaveWide::Ruled | WaveWide::Whole => false,
            };
        let driver_loop = !taken_out
            && matches!(ladder.wide, WaveWide::Scenes | WaveWide::Kernels)
            && self.accc_only
            && first
                .outcome
                .as_ref()
                .is_err_and(Refusal::divergent_exchange);
        if (wide_on || driver_loop)
            && let Some(found) = usable(
                self.widen(&self.widening_base(prepared, &forms), driver_loop, wide_on),
                Rung::Widened,
            )
        {
            return Some(found);
        }
        if !taken_out
            && matches!(ladder.wide, WaveWide::Scenes | WaveWide::Every)
            && !self.whole_wave()
            && let Some(found) = usable(self.widen(&prepared.program, false, true), Rung::Widened)
            && found.0.exact()
        {
            return Some(found);
        }
        if ladder.local == WaveLocal::Idiom || !forms.local {
            return None;
        }
        let local_modes = self.local_modes();
        self.local_inexact(&forms.listed(prepared), local_modes)
    }

    /// The exact forms both orders try: the program without its early-outs
    /// and without its skips; in local waves where the allocation idiom
    /// holds, of those forms and as built; and without its skips with
    /// scalars followed. The first usable with its rung, beside the forms
    /// made for the rest of the climb.
    fn exact_forms(
        &self,
        prepared: &Prepared,
        first: &Emitted,
    ) -> (Option<(Emitted, Rung)>, Forms) {
        let widest = self.options.host.widest_wave;
        let usable =
            |emitted: Emitted, rung: Rung| emitted.usable(widest).then_some((emitted, rung));
        let ladder = self.options.ladder;
        let exact_only = first.outcome.as_ref().is_err_and(Refusal::exact_only);
        let mut forms = Forms {
            early: self.readied(self.stripped_early_outs(&prepared.program)),
            skips: self.readied(self.stripped_skips(&prepared.program, false)),
            deep: None,
            local: ladder.local != WaveLocal::Off && !exact_only,
        };
        let stripped = [
            (forms.early.as_ref(), Rung::EarlyOuts),
            (forms.skips.as_ref(), Rung::Skips),
        ]
        .into_iter()
        .find_map(|(form, rung)| form.and_then(|form| usable(self.emit(form, self.modes), rung)));
        if stripped.is_some() {
            return (stripped, forms);
        }
        if forms.local {
            let local_modes = self.local_modes();
            let local = forms
                .listed(prepared)
                .into_iter()
                .flatten()
                .filter(|form| self.idiom_holds(form))
                .find_map(|form| usable(self.emit(form, local_modes), Rung::LocalExact));
            if local.is_some() {
                return (local, forms);
            }
        }
        forms.deep = ladder
            .deep_skips
            .then(|| self.readied(self.stripped_skips(&prepared.program, true)))
            .flatten();
        if let Some(deep) = &forms.deep
            && let Some(found) = usable(self.emit(deep, self.modes), Rung::DeepSkips)
        {
            return (Some(found), forms);
        }
        (None, forms)
    }

    /// The first of `forms` that lowers in local waves, in `local_modes`,
    /// without the allocation idiom proven, else the first that lowers with
    /// every mask and lane read per half, each named inexact; none where
    /// neither lowers.
    fn local_inexact(
        &self,
        forms: &[Option<&Prepared>],
        local_modes: LowerModes,
    ) -> Option<(Emitted, Rung)> {
        let widest = self.options.host.widest_wave;
        let usable =
            |emitted: Emitted, rung: Rung| emitted.usable(widest).then_some((emitted, rung));
        for form in forms.iter().flatten() {
            if !self.idiom_holds(form)
                && let Some(found) = usable(self.emit(form, local_modes), Rung::LocalApproximate)
            {
                return Some(inexact(found, LOCAL_APPROXIMATE));
            }
        }
        let any = LowerModes {
            local_any: true,
            ..self.local_modes()
        };
        for form in forms.iter().flatten() {
            if let Some(found) = usable(self.emit(form, any), Rung::AnyMask) {
                return Some(inexact(found, ANY_MASK));
            }
        }
        None
    }

    /// Where `result`, the result so far on `rung`, is a compute program's
    /// refusal of a lane mask read as data, or of a fetch of inactive lanes
    /// where not every lane runs while every stuck program is widened or
    /// the program is ruled to be widened for it, the program widened
    /// around the blocks that needed every lane where that lowers, a
    /// program lane pairs first take refused for a lane mask read as data
    /// running two console lanes a host thread instead where that lowers
    /// exact; else `result`.
    fn mask_widened(
        &self,
        prepared: &Prepared,
        result: Result<HostProgram, Refusal>,
        rung: Rung,
    ) -> (Result<HostProgram, Refusal>, Rung) {
        let wide = self.options.ladder.wide;
        let widened_rung = match &result {
            Err(refusal) if refusal.mask_as_data() && wide != WaveWide::Never => Rung::MaskWidened,
            Err(refusal)
                if refusal.outside_branch() && (wide == WaveWide::Every || self.fetch_ruled()) =>
            {
                Rung::FetchWidened
            }
            _ => return (result, rung),
        };
        if self.native.stage != Stage::Cs {
            return (result, rung);
        }
        if widened_rung == Rung::MaskWidened
            && self.pairs_first()
            && let Some((paired, paired_rung)) = self.exact_pairs(prepared)
        {
            return (paired.outcome, paired_rung);
        }
        let widened = self.widen(&prepared.program, false, false);
        if widened.outcome.is_ok() {
            return (widened.outcome, widened_rung);
        }
        (result, rung)
    }

    /// Whether the program's console wave is its unit of work, which the
    /// ladder widens first unless its switch says `never` or the program is
    /// taken out of widening.
    fn whole_wave(&self) -> bool {
        let listed = match self.options.ladder.wide {
            WaveWide::Never => false,
            WaveWide::Ruled | WaveWide::Whole => self.rule() == Some(Ruled::WaveFirst),
            _ => WHOLE_WAVE.contains(&self.digest),
        };
        listed && !self.taken_out()
    }

    /// How the default order takes the program: as its short key is ruled,
    /// and widened as built first for one of the water's volumetrics while
    /// their switch is on.
    fn rule(&self) -> Option<Ruled> {
        ruled(self.key).or_else(|| {
            (self.options.ladder.water_first && water_first(self.key)).then_some(Ruled::WaveFirst)
        })
    }

    /// Whether `RAVANA_WAVE_WIDE_SKIP` names the program's short key: it
    /// is then widened only where it reads a lane mask as data, as before
    /// the whole-wave table and the exact widenings.
    fn taken_out(&self) -> bool {
        taken_out_keys().contains(&self.key)
    }

    /// Whether the default order widens the program where it fetches
    /// inactive lanes in a block not every lane runs: one ruled so, unless
    /// `RAVANA_WAVE_WIDE_SKIP` takes it out.
    fn fetch_ruled(&self) -> bool {
        matches!(self.options.ladder.wide, WaveWide::Ruled | WaveWide::Whole)
            && fetch_widened(self.key)
            && !self.taken_out()
    }

    /// Whether the program is a scene kernel, which the ladder widens when
    /// its switch says `scenes`.
    fn scene_kernel(&self) -> bool {
        match self.group() {
            64 => SCENE_KERNELS.contains(&self.digest),
            128 => self.digest == SCENE_KERNEL_128,
            _ => false,
        }
    }

    /// `form` emitted with the per-lane branches around the blocks that
    /// needed every lane taken by the whole console wave, added until
    /// nothing is stuck or no branch is left to add; only one latch of the
    /// console compiler's wave loop where `latch_only`. A group of several
    /// console waves is taken only where `groups` allows it, its halves
    /// then meeting on their own.
    fn widen(&self, form: &Program, latch_only: bool, groups: bool) -> Emitted {
        let group = self.group();
        let halves = self.halves();
        let allowed = self.native.stage == Stage::Cs
            && (!halves || group == WIDE || (groups && group.is_multiple_of(WIDE)));
        let refused = |reason| Emitted {
            outcome: Err(Refusal { offset: 0, reason }),
            needs: BTreeSet::new(),
            loop_wide: false,
        };
        if !allowed {
            return refused(GROUPS);
        }
        let pairs = halves && group > WIDE;
        let modes = LowerModes {
            pairs,
            ..self.modes
        };
        let mut wide = BTreeSet::new();
        loop {
            let prepared = match prepare_form(self.native, form.clone(), &wide, &BTreeSet::new()) {
                Ok(prepared) => prepared,
                Err(error) => return refused(front_reason(&error)),
            };
            let emitted = self.emit(&prepared, modes);
            let stuck = match &emitted.outcome {
                Err(refusal) => {
                    refusal.needs_every_lane()
                        || (refusal.mask_as_data() && !emitted.needs.is_empty())
                }
                Ok(program) => {
                    program.finished.wave_size == Some(WIDE) && !emitted.needs.is_empty()
                }
            };
            if !stuck {
                return emitted;
            }
            let variant = Variant {
                group: false,
                pairs: pairs || self.options.switches.lane_loops,
                bounded: self.modes.bounded,
            };
            let around: Vec<usize> = Regions::of(&prepared.program, &prepared.lanes, variant)
                .map_or_default(|regions| regions.around(&emitted.needs, &prepared.lanes))
                .into_iter()
                .filter(|block| !wide.contains(block))
                .collect();
            if around.is_empty() {
                return emitted;
            }
            if latch_only && !(wide.is_empty() && around.len() == 1 && wave_latch(form, around[0]))
            {
                return emitted;
            }
            wide.extend(around);
        }
    }
}

/// The reason a front-end error gives a widening that cannot be made.
const fn front_reason(error: &FrontError) -> &'static str {
    match *error {
        FrontError::Isa { reason, .. } => reason,
        FrontError::Refusal { what, .. } => what,
    }
}

/// `found` with `why` named among the forms some lane of its program may
/// see differ from the console's.
fn inexact((mut emitted, rung): (Emitted, Rung), why: &'static str) -> (Emitted, Rung) {
    if let Ok(program) = &mut emitted.outcome
        && !program.finished.inexact.contains(&why)
    {
        program.finished.inexact.push(why);
        program.finished.inexact.sort_unstable();
    }
    (emitted, rung)
}

/// Whether `block` of `program` closes the console compiler's wave loop:
/// it ends in `s_andn2_wrexec_b64` and `s_cbranch_scc1`, back to a block at
/// or before it and on to one after.
fn wave_latch(program: &Program, block: usize) -> bool {
    let Some(body) = program.blocks.get(block) else {
        return false;
    };
    let names: Vec<&str> = body
        .ops
        .iter()
        .rev()
        .take(2)
        .map(|op| op.machine.name())
        .collect();
    let Exit::Branch { taken, not_taken } = body.exit else {
        return false;
    };
    names == ["s_cbranch_scc1", "s_andn2_wrexec_b64"] && taken <= block && not_taken > block
}

#[cfg(test)]
mod card_tests;
#[cfg(test)]
mod tests;
