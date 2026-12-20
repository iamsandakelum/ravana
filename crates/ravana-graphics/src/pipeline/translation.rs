//! A container's translation, spec 09 3.12 and 3.13: made once per
//! container by whichever thread first needs it, normally a build worker,
//! others waiting for it. Translations are kept on disk under the cache's
//! `shaders` folder, refusals too, under the fingerprint of the
//! translator's build, its switches and the host it is made for, so each
//! container is translated once until one of them changes. A translation
//! that cannot be kept is still used. Beside the program it gives what
//! draws ask of the container: whether its code can store to buffers and
//! by address, its compute thread-group size and the descriptors its
//! program reads. `RAVANA_SHADER_SAVE` names a folder to write each
//! container and its translation to, as the translation came; a
//! replacement then takes the place of its code (`replace`). A pixel
//! program's forms for its pipelines, made the same way when a pipeline
//! first needs one and kept apart, hand its render targets their colour
//! as the console's driver has them handed over for the targets' formats
//! (`exports`), and its quad-mask form, for the draws the console limits
//! to some pixels of each quad, discards the others besides; a pipeline
//! without a pixel stage takes a stage of Ravana's own for such draws. A
//! mesh program whose outputs pass the PC's 32 KiB, and the pixel program
//! a pipeline pairs it with, have forms without the signature elements
//! that pixel program never reads, made and kept the same way (`unread`). A
//! pixel program whose form for its targets is refused hands them four
//! 32-bit values, as its plain translation does. Unless
//! `RAVANA_TRANSLATIONS_ON_DISK=0`, a translation's PC program bytes leave
//! memory once the build queue drains, at most every ten seconds, where
//! the translations on disk hold them; what draws ask of it stays, and the
//! next build that needs the bytes makes them again from the disk, on its
//! own thread. A program drawing a screen effect the player leaves out is
//! translated with its code changed to draw none of it, said in a line
//! of its own, its translation kept apart from the plain one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::config::{Config, ConfigOverrides};
use ravana_core::switches::{Flag, Rule, Text};
use ravana_programs::cache::Cache;
use ravana_programs::container::{Container, Tag};
use ravana_programs::dxil::container::Kind as ProgramKind;
use ravana_programs::emit::exports::written_in;
use ravana_programs::emit::quad_mask;
use ravana_programs::emit::screen_effects::EffectsLeftOut;
use ravana_programs::emit::switches::{ladder_switches, lower_switches};
use ravana_programs::emit::translate::{HostProgram, Options, translate_lifted};
use ravana_programs::emit::unread::output_bytes;
use ravana_programs::fingerprint::fingerprint;
use ravana_programs::lift::{Lift, Lifted};
use ravana_programs::lower::options::{HostFacts, LeftOut};
use ravana_programs::native::{self, Binding, ColourExports, Stage, StageIo};
use ravana_programs::picked::{Stores, container_stores};

use super::Shader;

/// The folder each container and its translation is written to.
static SAVE: Text = Text::new("RAVANA_SHADER_SAVE");

/// Lifts the listed programs' walks while host structures are built: on
/// unless `0`.
static RAY_LIFT: Flag = Flag::new("RAVANA_RAY_LIFT", Rule::OnUnlessZero);

/// Whether translations' PC program bytes leave memory once the
/// translations on disk hold them: `RAVANA_TRANSLATIONS_ON_DISK`, on
/// unless 0.
static LEAVE: Flag = Flag::new("RAVANA_TRANSLATIONS_ON_DISK", Rule::OnUnlessZero);

/// The shortest time between two lettings go.
const LEAVE_EVERY: Duration = Duration::from_secs(10);

/// Translations whose program bytes were let go and their bytes, and those
/// made again from the disk, since the start.
static LEFT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Why a shader is not translated when there is no host device.
const NO_HOST: &str = "no host graphics device";

/// Why a shader is not translated when its container left memory and
/// could not be read back from the book.
const NOT_READ_BACK: &str = "its container left memory and could not be read back from the book";

/// Why a pixel program whose code a replacement takes has no quad-mask
/// form.
const REPLACED_UNMASKED: &str = "a replaced program has no quad-mask form";

/// Why a program whose code a replacement takes has no form leaving out
/// signature elements.
const REPLACED_LEFT_OUT: &str = "a replaced program has no form leaving out signature elements";

/// The bytes the pixel stage of pipelines without one is known by, before
/// the row of its position: no container.
const MASK_STAGE: &[u8] = b"quad-mask pixel stage, position row ";

/// Containers translated this run, kept ones among them.
static TRANSLATED: AtomicU64 = AtomicU64::new(0);

/// Containers refused this run.
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// Bytes of the PC programs translated this run.
static PROGRAM_BYTES: AtomicU64 = AtomicU64::new(0);

/// A container's translation and what draws ask of it.
#[derive(Debug)]
pub struct Translation {
    /// What the host binds for the PC program, its bytes kept apart in
    /// [`Translation::code`].
    pub program: HostProgram,
    /// What its code, as the console ships it, can store to.
    pub stores: Stores,
    /// The console's thread-group size of its compute program; zeros when
    /// it has none.
    pub group: [u32; 3],
    /// The descriptors its program reads: those of its first vertex,
    /// pixel, mesh or compute program.
    pub resources: Vec<Binding>,
    /// The PC program's bytes while they are in memory.
    code: Mutex<Option<Arc<[u8]>>>,
    /// How it was asked for, so the translations on disk make it again;
    /// none where they do not hold it, as for a stage of Ravana's own.
    again: Option<Asked>,
}

/// How a translation was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// The shader's plain translation.
    Plain,
    /// One of a pixel shader's forms.
    Form(Form),
}

impl Translation {
    /// A translation of `program`, with what draws ask of it, made again
    /// as `again` says where its bytes leave memory: the program's bytes
    /// taken out of it and counted as held.
    fn new(
        mut program: HostProgram,
        (stores, group, resources): (Stores, [u32; 3], Vec<Binding>),
        again: Option<Asked>,
    ) -> Self {
        let code: Arc<[u8]> = Arc::from(std::mem::take(&mut program.finished.container));
        super::translation_kept(code.len());
        Self {
            program,
            stores,
            group,
            resources,
            code: Mutex::new(Some(code)),
            again,
        }
    }

    /// A translation of `program` with what draws ask of it, its bytes
    /// held for good, for tests.
    #[cfg(test)]
    pub(crate) fn held_whole(
        program: HostProgram,
        stores: Stores,
        group: [u32; 3],
        resources: Vec<Binding>,
    ) -> Self {
        Self::new(program, (stores, group, resources), None)
    }

    /// Its program's bytes, locked.
    fn held(&self) -> MutexGuard<'_, Option<Arc<[u8]>>> {
        self.code.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The PC program's bytes: those in memory, else made again from the
    /// translations on disk through `shader`'s container, on this thread,
    /// a pipeline builder's, and kept until the next letting go.
    ///
    /// # Errors
    ///
    /// Returns why they cannot be made again: no host device, or the
    /// container could not be read back.
    pub fn code(&self, shader: &Shader) -> Result<Arc<[u8]>, Arc<str>> {
        self.code_or(|asked| {
            let translator = translator().ok_or_else(|| Arc::<str>::from(NO_HOST))?;
            let container = shader
                .container()
                .ok_or_else(|| Arc::<str>::from(NOT_READ_BACK))?;
            translator
                .program_again(shader.stage, &shader.short, &container, asked)
                .map(|program| Arc::from(program.finished.container))
                .map_err(Arc::from)
        })
    }

    /// The PC program's bytes, those in memory or what `again` makes of how
    /// it was asked for, kept and counted as made again.
    ///
    /// # Errors
    ///
    /// Returns what `again` refuses with, or that nothing makes the bytes
    /// again.
    fn code_or(
        &self,
        again: impl FnOnce(Asked) -> Result<Arc<[u8]>, Arc<str>>,
    ) -> Result<Arc<[u8]>, Arc<str>> {
        let mut held = self.held();
        if let Some(code) = held.as_ref() {
            return Ok(Arc::clone(code));
        }
        let asked = self.again.ok_or_else(|| Arc::<str>::from(NOT_READ_BACK))?;
        let code = again(asked)?;
        super::translation_kept(code.len());
        LEFT[2].fetch_add(1, Ordering::Relaxed);
        *held = Some(Arc::clone(&code));
        Ok(code)
    }

    /// Lets its program's bytes go where the translations on disk make them
    /// again: the bytes let go.
    fn let_go(&self) -> usize {
        if self.again.is_none() {
            return 0;
        }
        let gone = self.held().take();
        gone.map_or(0, |code| {
            super::translation_let_go(code.len());
            code.len()
        })
    }
}

/// A translation, or why the container has none.
pub type Translated = Result<Arc<Translation>, Arc<str>>;

/// A shader's translation, made the first time a thread needs it; other
/// threads wait for that one.
#[derive(Debug, Default)]
pub struct Slot(OnceLock<Translated>);

/// What a shader's form is made for: a pixel shader's for its pipeline's
/// targets and quad masks, and a mesh or pixel shader's for a pipeline
/// leaving out signature elements its pixel shader never reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Form {
    /// The row the stage before writes its position in, where it is the
    /// quad-mask form; none where it draws every pixel.
    pub quad: Option<u32>,
    /// The colour exports its pipeline's render targets take.
    pub exports: ColourExports,
    /// The signature elements its pipeline leaves out.
    pub left_out: LeftOut,
}

/// A shader's forms for its pipelines, made the first time a thread needs
/// one.
#[derive(Debug, Default)]
pub struct Forms(Mutex<Vec<(Form, Arc<Slot>)>>);

impl Forms {
    /// The slot of `form`, made empty the first time.
    fn slot(&self, form: Form) -> Arc<Slot> {
        let mut forms = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, slot)) = forms.iter().find(|(made_for, _)| *made_for == form) {
            return Arc::clone(slot);
        }
        let slot = Arc::new(Slot::default());
        forms.push((form, Arc::clone(&slot)));
        slot
    }
}

/// What every translation of a run is made with.
#[derive(Debug)]
pub struct Translator {
    /// What each translation is told.
    options: Options,
    /// The fingerprint of translations made with those options.
    fingerprint: String,
    /// The translations kept on disk, when there is a cache.
    cache: Option<Cache>,
    /// The folder containers and translations are written to.
    save: Option<PathBuf>,
}

/// What this run's translations count: containers translated, refused,
/// and the bytes of the PC programs made.
pub fn counts() -> (u64, u64, u64) {
    (
        TRANSLATED.load(Ordering::Relaxed),
        REFUSED.load(Ordering::Relaxed),
        PROGRAM_BYTES.load(Ordering::Relaxed),
    )
}

/// The translation of `shader`, made the first time on this thread, or
/// waited for while another thread makes it. A container that has left
/// memory is read back first, from the book, on this thread: a pipeline
/// builder's. Where it cannot be read back, the refusal is given and
/// nothing is kept in the shader, so another pipeline's build tries again.
pub fn of(shader: &Shader) -> &Translated {
    if let Some(made) = shader.translation.0.get() {
        return made;
    }
    let Some(translator) = translator() else {
        return shader.translation.0.get_or_init(|| Err(Arc::from(NO_HOST)));
    };
    let Some(container) = shader.container() else {
        return unread();
    };
    shader
        .translation
        .0
        .get_or_init(|| translator.translate(shader.stage, &shader.short, &container))
}

/// The refusal of a container that left memory and could not be read back.
fn unread() -> &'static Translated {
    static UNREAD: LazyLock<Translated> = LazyLock::new(|| Err(Arc::from(NOT_READ_BACK)));
    &UNREAD
}

/// The quad-mask form of `shader`'s pixel program, for draws the console
/// limits to some pixels of each quad, its position in `row` where its
/// signature has none, as the stage before writes it, its render targets
/// taking `exports`: made the first time on this thread, or waited for
/// while another thread makes it.
///
/// # Errors
///
/// Returns why the form is refused, or that there is no host device.
pub fn masked_of(shader: &Shader, row: u32, exports: ColourExports) -> Translated {
    let form = Form {
        quad: Some(row),
        exports: written_in(shader.facts.target_rows.as_deref(), exports),
        left_out: LeftOut::NONE,
    };
    form_of(shader, form)
}

/// The form of `shader` without the signature elements `left_out` names,
/// as a pipeline whose pixel shader never reads them takes it: a mesh
/// shader's, or a pixel shader's in its quad-mask form for the position
/// row `quad` gives, where it gives one, its render targets taking
/// `exports`; made the first time on this thread, or waited for while
/// another thread makes it.
///
/// # Errors
///
/// Returns why the form is refused, or that there is no host device.
pub fn form_without(
    shader: &Shader,
    quad: Option<u32>,
    exports: ColourExports,
    left_out: LeftOut,
) -> Translated {
    let form = Form {
        quad,
        exports: written_in(shader.facts.target_rows.as_deref(), exports),
        left_out,
    };
    form_of(shader, form)
}

/// The translation of `shader`'s pixel program for a pipeline whose render
/// targets take `exports`: its plain translation where they leave every
/// target it writes four 32-bit values, or where a replacement takes its
/// code; else its form for them, made the first time on this thread or
/// waited for while another thread makes it, and where that is refused,
/// said then, its plain translation.
///
/// # Errors
///
/// Returns why the plain translation is refused, or that there is no host
/// device.
pub fn exported_of(shader: &Shader, exports: ColourExports) -> Translated {
    let exports = written_in(shader.facts.target_rows.as_deref(), exports);
    let replaced = translator().is_some_and(|translator| {
        super::replace::replaced(shader.stage, &shader.short, translator.options())
    });
    if exports.full() || replaced {
        return of(shader).clone();
    }
    form_of(
        shader,
        Form {
            quad: None,
            exports,
            left_out: LeftOut::NONE,
        },
    )
    .or_else(|_| of(shader).clone())
}

/// `shader`'s form `form`, made the first time on this thread, or waited
/// for while another thread makes it, its container read back first where
/// it has left memory, as [`of`] reads it.
///
/// # Errors
///
/// Returns why the form is refused, that there is no host device, or that
/// the container could not be read back.
fn form_of(shader: &Shader, form: Form) -> Translated {
    let slot = shader.forms.slot(form);
    if let Some(made) = slot.0.get() {
        return made.clone();
    }
    let Some(translator) = translator() else {
        return slot.0.get_or_init(|| Err(Arc::from(NO_HOST))).clone();
    };
    let Some(container) = shader.container() else {
        return unread().clone();
    };
    slot.0
        .get_or_init(|| translator.translate_form(shader.stage, &shader.short, &container, form))
        .clone()
}

/// The pixel stage of pipelines without one, for their draws the console
/// limits to some pixels of each quad, reading the position the stage
/// before writes in `row`: a shader of its own, its translation made at
/// once, one for each row. It reads the mask at a row the driver cannot
/// know where the run's pixel programs hide their rows
/// ([`Translator::hides_pixel_rows`]).
pub fn mask_stage(row: u32) -> Arc<Shader> {
    static STAGES: Mutex<Vec<(u32, Arc<Shader>)>> = Mutex::new(Vec::new());
    let mut stages = STAGES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, shader)) = stages.iter().find(|(made_for, _)| *made_for == row) {
        return Arc::clone(shader);
    }
    let hide = translator().is_some_and(Translator::hides_pixel_rows);
    let mut bytes = MASK_STAGE.to_vec();
    bytes.extend(row.to_le_bytes());
    bytes.push(u8::from(hide));
    let program = quad_mask::mask_stage(row, hide);
    let translation = Arc::new(Translation::new(
        program,
        (Stores::default(), [0; 3], Vec::new()),
        None,
    ));
    let short = blake3::hash(&bytes).to_hex()[..16].to_string();
    let shader = Arc::new(Shader {
        translation: Slot(OnceLock::from(Ok(translation))),
        ..Shader::new("pixel", short, &bytes)
    });
    stages.push((row, Arc::clone(&shader)));
    shader
}

/// The run's translator, made the first time: for the host device's card,
/// with the translations kept under Ravana's cache; none without a device.
pub fn translator() -> Option<&'static Translator> {
    static TRANSLATOR: OnceLock<Option<Translator>> = OnceLock::new();
    TRANSLATOR
        .get_or_init(|| {
            let host = crate::host::host()?;
            Some(Translator::new(
                host.facts(),
                cache_root().as_deref(),
                SAVE.get().map(PathBuf::from),
            ))
        })
        .as_ref()
}

/// Ravana's cache folder, made when missing, found once; none when the
/// settings do not read or the folder is refused, said once. This crate's
/// own tests keep a cache of their own under the temporary folder, so they
/// never write the translations, pipeline library, play history or book
/// of the user's home.
pub fn cache_root() -> Option<PathBuf> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    ROOT.get_or_init(|| {
        if cfg!(test) {
            tests_root()
        } else {
            find_cache_root()
        }
    })
    .clone()
}

/// The cache this crate's tests keep under the temporary folder, made when
/// missing.
fn tests_root() -> Option<PathBuf> {
    let root = std::env::temp_dir().join("ravana-graphics-tests");
    std::fs::create_dir_all(&root).ok().map(|()| root)
}

/// Ravana's cache folder, made when missing; none when the settings do
/// not read or the folder is refused, said.
fn find_cache_root() -> Option<PathBuf> {
    let made = Config::load(&ConfigOverrides::default())
        .map_err(|error| error.to_string())
        .and_then(|config| {
            let root = config.cache_dir();
            config
                .create_dir(&root)
                .map(|()| root)
                .map_err(|error| error.to_string())
        });
    made.inspect_err(|error| {
        tracing::warn!(target: "pipelines", %error, "no cache for translations: every shader is translated again each run");
    })
    .ok()
}

/// The options a translation for a host of `facts` is made with, the
/// switches read from the environment.
pub fn options_for(facts: HostFacts) -> Options {
    let read = |name: &str| std::env::var(name).ok();
    Options {
        host: facts,
        switches: lower_switches(read),
        ladder: ladder_switches(read),
    }
}

impl Translator {
    /// The translator for a host of `facts`, keeping translations under
    /// `cache_root` when given, writing containers and translations to
    /// `save` when given.
    pub fn new(facts: HostFacts, cache_root: Option<&Path>, save: Option<PathBuf>) -> Self {
        let options = options_for(facts);
        let fingerprint = fingerprint(&options);
        tracing::info!(target: "pipelines", %fingerprint, null_slot = facts.null_slot, float_forms = facts.float_forms, raw_twins = facts.raw_twins, widest_wave = facts.widest_wave, table_lists = facts.table_lists, amd = facts.amd, rdna = facts.rdna, amd_forms = ?options.switches.amd, layered = facts.layered, nvidia = facts.nvidia, user_zero = facts.nvidia && options.switches.user_zero, early_depth = options.switches.early_depth, "translations are kept under the fingerprint of this build, card and switches");
        let effects = options.switches.effects_out;
        if !effects.is_empty() {
            tracing::info!(target: "pipelines", %effects, "screen effects are left out: the shaders that draw them are translated with their code changed, kept apart from their plain translations");
        }
        if options.switches.shadow_pairs_off {
            tracing::info!(target: "pipelines", "the sun shadow's paired pixels are off: the raster classification's count and sort of its tiles give no tile the paired-pixel class of its pair, the sort's built-in replacement through its variant");
        }
        let cache = cache_root.and_then(|root| {
            Cache::open(root, &fingerprint)
                .inspect_err(|error| {
                    tracing::warn!(target: "pipelines", %error, "the translations kept cannot be opened: every shader is translated again each run");
                })
                .ok()
        });
        Self {
            options,
            fingerprint,
            cache,
            save,
        }
    }

    /// What each translation is told.
    pub const fn options(&self) -> &Options {
        &self.options
    }

    /// What the translation of the program whose short hash is `short` is
    /// told: what every translation is, but that a program a built-in
    /// replacement is written for is translated as the replacements were
    /// written against, and on an NVIDIA GPU the tile programs read their
    /// tables' constant buffers through views, with `RAVANA_TILE_VIEWS`, as
    /// `ravana warm` translates them ([`ravana_programs::replace::options_for`]).
    fn options_of(&self, short: &str) -> Options {
        ravana_programs::replace::options_for(
            &self.options,
            short,
            crate::draw::lists::tile_views(),
        )
    }

    /// The fingerprint of its translations.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Whether its pixel programs read their user words at their rows plus
    /// the host's zero word, so the driver cannot know the rows: on an
    /// NVIDIA card unless `RAVANA_USER_ZERO` is `0`.
    pub const fn hides_pixel_rows(&self) -> bool {
        self.options
            .host
            .hides_rows(&self.options.switches, ProgramKind::Pixel)
    }

    /// The translation of the container `data` of a shader of `stage`
    /// whose short hash is `short`: the kept one or one made now, with what
    /// draws ask of it.
    ///
    /// # Errors
    ///
    /// Returns why the container is refused, kept or found now.
    pub fn translate(&self, stage: &str, short: &str, data: &[u8]) -> Translated {
        let lift = lift_mode();
        let options = self.options_of(short);
        let (made, kept) = self.made_with(data, &options, lift);
        if let Ok(program) = &made {
            tell_lift(short, program.lift.as_ref());
            tell_effects(short, program.effects);
        }
        if let Some(folder) = &self.save {
            save(folder, stage, short, data, made.as_ref().ok());
        }
        let made = made.map(|program| super::replace::apply(stage, short, program, &self.options));
        match made {
            Ok(program) => {
                TRANSLATED.fetch_add(1, Ordering::Relaxed);
                let bytes = program.finished.container.len() as u64;
                PROGRAM_BYTES.fetch_add(bytes, Ordering::Relaxed);
                tracing::info!(target: "pipelines", stage, hash = short, kept, user = program.finished.user_dwords, samplers = program.finished.samplers, "a shader is translated");
                let again = self.cache.as_ref().map(|_| Asked::Plain);
                Ok(translation_of(data, program, again))
            }
            Err(reason) => {
                REFUSED.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(target: "pipelines", stage, hash = short, kept, %reason, "a shader does not translate: its pipelines' draws are dropped");
                Err(Arc::from(reason))
            }
        }
    }

    /// The form `form` of the program in the container `data` of a shader
    /// of `stage` whose short hash is `short`: a pixel program's quad-mask
    /// form, its position in the row the form gives where its signature has
    /// none, or its form drawing every pixel, its render targets taking the
    /// form's colour exports; a mesh or pixel program's without the
    /// signature elements the form leaves out; the kept one or one made
    /// now, with what draws ask of it. A program whose code a replacement
    /// takes has neither a quad-mask form, as the replacement would not
    /// discard, nor one leaving elements out, as the replacement declares
    /// its own.
    ///
    /// # Errors
    ///
    /// Returns why the form is refused, kept or found now, or that the
    /// program's code is replaced.
    pub fn translate_form(&self, stage: &str, short: &str, data: &[u8], form: Form) -> Translated {
        let left_out = !form.left_out.is_none();
        if (form.quad.is_some() || left_out)
            && super::replace::replaced(stage, short, &self.options)
        {
            return Err(Arc::from(if form.quad.is_some() {
                REPLACED_UNMASKED
            } else {
                REPLACED_LEFT_OUT
            }));
        }
        let options = self.form_options(short, form);
        let (made, kept) = self.made_with(data, &options, lift_mode());
        let again = self.cache.as_ref().map(|_| Asked::Form(form));
        if left_out {
            return left_out_made((stage, short, data), (made, kept), form, again);
        }
        let exports = format!("{:08x}", form.exports.word());
        match (made, form.quad) {
            (Ok(program), Some(row)) => {
                tracing::info!(target: "pipelines", stage, hash = short, kept, row, exports, user = program.finished.user_dwords, "a shader's quad-mask form is translated");
                Ok(translation_of(data, program, again))
            }
            (Ok(program), None) => {
                tracing::info!(target: "pipelines", stage, hash = short, kept, exports, user = program.finished.user_dwords, "a pixel shader is translated for its targets' formats");
                Ok(translation_of(data, program, again))
            }
            (Err(reason), Some(row)) => {
                tracing::warn!(target: "pipelines", stage, hash = short, kept, row, exports, %reason, "a shader has no quad-mask form: its draws under a quad sample mask are drawn whole");
                Err(Arc::from(reason))
            }
            (Err(reason), None) => {
                tracing::warn!(target: "pipelines", stage, hash = short, kept, exports, %reason, "a pixel shader does not translate for its targets' formats: it hands them four 32-bit values");
                Err(Arc::from(reason))
            }
        }
    }

    /// What the translation of the program whose short hash is `short` in
    /// the form `form` is told: what [`Translator::options_of`] gives, with
    /// the form's quad-mask row, colour exports and signature elements left
    /// out.
    fn form_options(&self, short: &str, form: Form) -> Options {
        let mut options = self.options_of(short);
        options.switches.quad_mask = form.quad;
        options.switches.colour_exports = form.exports;
        options.switches.left_out = form.left_out;
        options
    }

    /// The PC program of the container `data` of a shader of `stage` whose
    /// short hash is `short`, asked for as `asked`, made again as it was
    /// first made, from the translations on disk where they hold it: the
    /// plain one with its replacement where one takes its code, or a
    /// form.
    ///
    /// # Errors
    ///
    /// Returns why it is refused.
    fn program_again(
        &self,
        stage: &str,
        short: &str,
        data: &[u8],
        asked: Asked,
    ) -> Result<HostProgram, String> {
        let options = match asked {
            Asked::Plain => self.options_of(short),
            Asked::Form(form) => self.form_options(short, form),
        };
        let (made, _) = self.made_with(data, &options, lift_mode());
        made.map(|program| match asked {
            Asked::Plain => super::replace::apply(stage, short, program, &self.options),
            Asked::Form(_) => program,
        })
    }

    /// The translation of the container `data` with `options` and `lift`,
    /// or why not: the kept one or one made now and kept, and whether it
    /// was kept before.
    fn made_with(
        &self,
        data: &[u8],
        options: &Options,
        lift: Lift,
    ) -> (Result<HostProgram, String>, bool) {
        match &self.cache {
            Some(cache) => cache.translate_with(data, options, lift),
            None => (
                translate_lifted(data, options, lift)
                    .0
                    .map_err(|error| error.to_string()),
                false,
            ),
        }
    }
}

/// The translation of the container `data` of a shader of `stage` whose
/// short hash is `short` in the form `form`, without the signature
/// elements it leaves out, as `made` gives it, `kept` whether the
/// translations on disk held it, made again as `again` says where its
/// bytes leave memory; said, with a mesh program's output bytes.
///
/// # Errors
///
/// Returns why the form is refused.
fn left_out_made(
    (stage, short, data): (&str, &str, &[u8]),
    (made, kept): (Result<HostProgram, String>, bool),
    form: Form,
    again: Option<Asked>,
) -> Translated {
    let left = form.left_out.key();
    match made {
        Ok(program) => {
            let bytes = output_bytes(&program.finished.container).unwrap_or(0);
            tracing::info!(target: "pipelines", stage, hash = short, kept, left, bytes, user = program.finished.user_dwords, "a shader is translated without the signature elements its pipeline's pixel shader never reads");
            Ok(translation_of(data, program, again))
        }
        Err(reason) => {
            tracing::warn!(target: "pipelines", stage, hash = short, kept, left, %reason, "a shader does not translate without the signature elements its pipeline's pixel shader never reads: the pipeline keeps them");
            Err(Arc::from(reason))
        }
    }
}

/// The translation of the container `data` as `program`, with what draws
/// ask of it, made again as `again` says where its bytes leave memory.
fn translation_of(data: &[u8], program: HostProgram, again: Option<Asked>) -> Arc<Translation> {
    let (group, resources) = native_facts(data);
    Arc::new(Translation::new(
        program,
        (container_stores(data), group, resources),
        again,
    ))
}

/// Lets go of the program bytes of `shader`'s translation and its forms
/// where the translations on disk make them again: how many and their
/// bytes.
pub(super) fn let_go_of(shader: &Shader) -> (u64, u64) {
    let forms: Vec<Arc<Slot>> = shader
        .forms
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|(_, slot)| Arc::clone(slot))
        .collect();
    std::iter::once(shader.translation.0.get())
        .chain(forms.iter().map(|slot| slot.0.get()))
        .flatten()
        .filter_map(|made| made.as_ref().ok())
        .map(|translation| translation.let_go())
        .filter(|&bytes| bytes > 0)
        .fold((0, 0), |(count, total), bytes| {
            (count + 1, total + u64::try_from(bytes).unwrap_or(0))
        })
}

/// Once the build queue drained, at most every ten seconds, lets go of the
/// program bytes of every shader's translations the translations on disk
/// make again, unless `RAVANA_TRANSLATIONS_ON_DISK=0`; said when any went,
/// with those made again since the start.
pub fn let_go_after_drain() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if !LEAVE.on() || translator().is_none() {
        return;
    }
    {
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_some_and(|last| last.elapsed() < LEAVE_EVERY) {
            return;
        }
        *last = Some(Instant::now());
    }
    let (count, bytes) = super::shaders()
        .iter()
        .map(|shader| let_go_of(shader))
        .fold((0, 0), |(count, total), (more, bytes)| {
            (count + more, total + bytes)
        });
    if count > 0 {
        LEFT[0].fetch_add(count, Ordering::Relaxed);
        LEFT[1].fetch_add(bytes, Ordering::Relaxed);
        let [let_go, let_go_bytes, made_again] =
            LEFT.each_ref().map(|left| left.load(Ordering::Relaxed));
        tracing::info!(target: "pipelines", count, mib = bytes >> 20, let_go, let_go_mib = let_go_bytes >> 20, made_again, "translations' program bytes left memory, the translations on disk holding them");
    }
}

/// Whether translations lift the listed programs' walks: with host
/// structures built, as ray tracing on the card's hardware builds them,
/// unless `RAVANA_RAY_LIFT=0` keeps every walk, the structures still built.
fn lift_mode() -> Lift {
    if crate::structures::on() && RAY_LIFT.on() {
        Lift::On
    } else {
        Lift::Off
    }
}

/// Says what the lift did to the program whose short hash is `short`.
fn tell_lift(short: &str, lift: Option<&Lifted>) {
    match lift {
        Some(Lifted::Walks(walks)) => {
            tracing::info!(target: "pipelines", hash = short, walks, "a shader's walks of the game's structures are host ray queries");
        }
        Some(Lifted::Kept(reason)) => {
            tracing::warn!(target: "pipelines", hash = short, %reason, "a shader listed for the lift keeps its walks of the game's structures");
        }
        None => {}
    }
}

/// Says what leaving screen effects out did to the program whose short
/// hash is `short`.
fn tell_effects(short: &str, effects: Option<EffectsLeftOut>) {
    match effects {
        Some(EffectsLeftOut::Changed(effects)) => {
            tracing::info!(target: "pipelines", hash = short, %effects, "a shader draws screen effects left out: its code is changed to draw none of them");
        }
        Some(EffectsLeftOut::Kept(effects)) => {
            tracing::warn!(target: "pipelines", hash = short, %effects, "a shader listed as drawing screen effects left out holds other words than listed: it is translated as it is and draws them still");
        }
        None => {}
    }
}

/// The compute thread-group size of the first compute program of the
/// container `data` whose sides are all set, and the descriptors its first
/// vertex, pixel, mesh or compute program reads; zeros and none where it
/// has no such program or does not read.
fn native_facts(data: &[u8]) -> ([u32; 3], Vec<Binding>) {
    let programs = Container::parse(data)
        .ok()
        .and_then(|container| {
            container
                .part(Tag::DXIL)
                .or_else(|| container.part(Tag::ACCC))
        })
        .and_then(|part| native::programs(part).ok())
        .unwrap_or_default();
    let group = programs
        .iter()
        .find_map(|program| match &program.io {
            StageIo::Compute(dispatch) if dispatch.threads.iter().all(|&side| side != 0) => {
                Some(dispatch.threads)
            }
            _ => None,
        })
        .unwrap_or_default();
    let resources = programs
        .iter()
        .find(|program| matches!(program.stage, Stage::Vs | Stage::Ps | Stage::Ms | Stage::Cs))
        .map_or_else(Vec::new, |program| program.bindings.clone());
    (group, resources)
}

/// Writes the container `data` of a shader of `stage` whose short hash is
/// `short` to `folder` as `<short>.<stage>.cdxil`, and its PC program when
/// it has one as `<short>.<stage>.dxil`, with what it binds, as a
/// replacement may bind it, as `<short>.<stage>.txt`; a write that fails is
/// said.
fn save(folder: &Path, stage: &str, short: &str, data: &[u8], program: Option<&HostProgram>) {
    let written = std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(folder.join(format!("{short}.{stage}.cdxil")), data))
        .and_then(|()| match program {
            Some(program) => std::fs::write(
                folder.join(format!("{short}.{stage}.dxil")),
                &program.finished.container,
            )
            .and_then(|()| {
                std::fs::write(
                    folder.join(format!("{short}.{stage}.txt")),
                    program.interface() + "\n",
                )
            }),
            None => Ok(()),
        });
    if let Err(error) = written {
        tracing::warn!(target: "pipelines", hash = short, %error, "a shader is not saved");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use std::sync::Arc;

    use ravana_programs::emit::quad_mask;
    use ravana_programs::lower::options::{HostFacts, LeftOut};
    use ravana_programs::native::ColourExports;
    use ravana_programs::picked::Stores;

    use super::{Asked, Form, Translation, Translator, cache_root};

    /// A translation of the mask stage's program, made again as `again`
    /// says.
    fn masked(again: Option<Asked>) -> Translation {
        Translation::new(
            quad_mask::mask_stage(0, false),
            (Stores::default(), [0; 3], Vec::new()),
            again,
        )
    }

    /// A translation's program bytes, held apart from the rest of it, are
    /// let go where the translations on disk make them again, the bytes
    /// told, and made again once by the next ask, then held; one the disk
    /// does not hold keeps its bytes, and one let go with nothing to make
    /// it again is refused.
    #[test]
    fn a_translation_let_go_is_read_back() {
        let translation = masked(Some(Asked::Plain));
        assert_eq!(translation.program.finished.container, Vec::<u8>::new());
        let first = translation.code_or(|_| Err(Arc::from("asked"))).unwrap();
        assert!(!first.is_empty());
        assert_eq!(translation.let_go(), first.len());
        assert_eq!(translation.let_go(), 0);
        let mut made = 0;
        let again = translation
            .code_or(|asked| {
                made += 1;
                assert_eq!(asked, Asked::Plain);
                Ok(Arc::clone(&first))
            })
            .unwrap();
        assert_eq!((made, &again[..]), (1, &first[..]));
        let held = translation.code_or(|_| Err(Arc::from("asked"))).unwrap();
        assert_eq!(&held[..], &first[..]);
        let own = masked(None);
        assert_eq!(own.let_go(), 0);
        assert!(own.code_or(|_| Err(Arc::from("asked"))).is_ok());
        let refused = masked(Some(Asked::Plain));
        assert!(refused.let_go() > 0);
        assert!(refused.code_or(|_| Err(Arc::from("no disk"))).is_err());
    }

    /// A folder of this test's own under the system's temporary folder.
    fn folder(name: &str) -> std::path::PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ravana-translation-{name}-{}-{number}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        path
    }

    /// The crate's tests keep their cache under the temporary folder, never
    /// in the user's home.
    #[test]
    fn tests_keep_a_cache_of_their_own() {
        let root = cache_root().unwrap();
        assert!(root.starts_with(std::env::temp_dir()));
        assert!(root.is_dir());
    }

    /// Spec 09 case 26: a refused container's reason comes back the same
    /// from the kept refusal, and the save folder holds the container but
    /// no PC program.
    #[test]
    fn refusals_are_kept_and_saved() {
        let root = folder("kept");
        let save = folder("save");
        let translator = Translator::new(HostFacts::default(), Some(&root), Some(save.clone()));
        let junk = [0x42_u8; 64];
        let first = translator.translate("pixel", "0011223344556677", &junk);
        let reason = first.err().map(|reason| reason.to_string());
        assert!(reason.is_some());
        let again = Translator::new(HostFacts::default(), Some(&root), None);
        let second = again.translate("pixel", "0011223344556677", &junk);
        assert_eq!(second.err().map(|reason| reason.to_string()), reason);
        assert!(save.join("0011223344556677.pixel.cdxil").is_file());
        assert!(!save.join("0011223344556677.pixel.dxil").exists());
        assert!(!save.join("0011223344556677.pixel.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&save);
    }

    /// Every file under `folder`, its subfolders' included.
    fn files(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    files(&path)
                } else {
                    vec![path]
                }
            })
            .collect()
    }

    /// A form leaving out signature elements is kept under its own file,
    /// named by what it leaves out, beside the whole translation's, and
    /// the bytes made again for it are asked for that form.
    #[test]
    fn forms_leaving_elements_out_are_kept_apart() {
        let root = folder("left");
        let translator = Translator::new(HostFacts::default(), Some(&root), None);
        let junk = [0x24_u8; 64];
        let left_out = LeftOut {
            elements: 0b110,
            primitives: 1,
        };
        let form = Form {
            quad: None,
            exports: ColourExports::default(),
            left_out,
        };
        assert!(
            translator
                .translate("mesh", "7766554433221100", &junk)
                .is_err()
        );
        assert!(
            translator
                .translate_form("mesh", "7766554433221100", &junk, form)
                .is_err()
        );
        let kept: Vec<String> = files(&root)
            .iter()
            .filter(|path| path.extension().is_some_and(|extension| extension == "bin"))
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        let suffix = format!(".left{}.bin", left_out.key());
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert_eq!(
            kept.iter().filter(|name| name.ends_with(&suffix)).count(),
            1
        );
        assert!(
            translator
                .program_again("mesh", "7766554433221100", &junk, Asked::Form(form))
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
