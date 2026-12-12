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
//! pixel program whose form for its targets is refused hands them four
//! 32-bit values, as its plain translation does.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError};

use ravana_core::config::{Config, ConfigOverrides};
use ravana_core::switches::{Flag, Rule, Text};
use ravana_programs::cache::Cache;
use ravana_programs::container::{Container, Tag};
use ravana_programs::emit::exports::written_in;
use ravana_programs::emit::quad_mask;
use ravana_programs::emit::switches::{ladder_switches, lower_switches};
use ravana_programs::emit::translate::{HostProgram, Options, translate_lifted};
use ravana_programs::fingerprint::fingerprint;
use ravana_programs::lift::{Lift, Lifted};
use ravana_programs::lower::options::HostFacts;
use ravana_programs::native::{self, Binding, ColourExports, Stage, StageIo};
use ravana_programs::picked::{Stores, container_stores};

use super::Shader;

/// The folder each container and its translation is written to.
static SAVE: Text = Text::new("RAVANA_SHADER_SAVE");

/// Lifts the listed programs' walks while host structures are built: on
/// unless `0`.
static RAY_LIFT: Flag = Flag::new("RAVANA_RAY_LIFT", Rule::OnUnlessZero);

/// Why a shader is not translated when there is no host device.
const NO_HOST: &str = "no host graphics device";

/// Why a shader is not translated when its container left memory and
/// could not be read back from the book.
const NOT_READ_BACK: &str = "its container left memory and could not be read back from the book";

/// Why a pixel program whose code a replacement takes has no quad-mask
/// form.
const REPLACED_UNMASKED: &str = "a replaced program has no quad-mask form";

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
    /// The PC program and what the host binds for it.
    pub program: HostProgram,
    /// What its code, as the console ships it, can store to.
    pub stores: Stores,
    /// The console's thread-group size of its compute program; zeros when
    /// it has none.
    pub group: [u32; 3],
    /// The descriptors its program reads: those of its first vertex,
    /// pixel, mesh or compute program.
    pub resources: Vec<Binding>,
    /// Whether its program reads the constant buffers its tables' lists
    /// give by address from title memory, as it was translated to
    /// (`HostFacts::constants_by_address`).
    pub constants_by_address: bool,
}

/// A translation, or why the container has none.
pub type Translated = Result<Arc<Translation>, Arc<str>>;

/// A shader's translation, made the first time a thread needs it; other
/// threads wait for that one.
#[derive(Debug, Default)]
pub struct Slot(OnceLock<Translated>);

/// What a pixel shader's form is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Form {
    /// The row the stage before writes its position in, where it is the
    /// quad-mask form; none where it draws every pixel.
    pub quad: Option<u32>,
    /// The colour exports its pipeline's render targets take.
    pub exports: ColourExports,
}

/// A pixel shader's forms for its pipelines, made the first time a thread
/// needs one.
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
        super::replace::replaced(shader.stage, &shader.short, &translator.options().host)
    });
    if exports.full() || replaced {
        return of(shader).clone();
    }
    form_of(
        shader,
        Form {
            quad: None,
            exports,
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
/// once, one for each row.
pub fn mask_stage(row: u32) -> Arc<Shader> {
    static STAGES: Mutex<Vec<(u32, Arc<Shader>)>> = Mutex::new(Vec::new());
    let mut stages = STAGES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, shader)) = stages.iter().find(|(made_for, _)| *made_for == row) {
        return Arc::clone(shader);
    }
    let mut bytes = MASK_STAGE.to_vec();
    bytes.extend(row.to_le_bytes());
    let program = quad_mask::mask_stage(row);
    super::translation_kept(program.finished.container.len());
    let translation = Arc::new(Translation {
        program,
        stores: Stores::default(),
        group: [0; 3],
        resources: Vec::new(),
        constants_by_address: false,
    });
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
        tracing::info!(target: "pipelines", %fingerprint, null_slot = facts.null_slot, float_forms = facts.float_forms, raw_twins = facts.raw_twins, widest_wave = facts.widest_wave, table_lists = facts.table_lists, amd = facts.amd, early_depth = options.switches.early_depth, "translations are kept under the fingerprint of this build, card and switches");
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
    /// replacement is written for reads its constant buffers through views,
    /// as the replacements were written against, and as `ravana warm`
    /// translates it.
    fn options_of(&self, short: &str) -> Options {
        let mut options = self.options;
        if options.host.constants_by_address
            && ravana_programs::replace::built_in_for(&self.options.host, short)
        {
            options.host.constants_by_address = false;
        }
        options
    }

    /// The fingerprint of its translations.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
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
        }
        if let Some(folder) = &self.save {
            save(folder, stage, short, data, made.as_ref().ok());
        }
        let made =
            made.map(|program| super::replace::apply(stage, short, program, &self.options.host));
        match made {
            Ok(program) => {
                TRANSLATED.fetch_add(1, Ordering::Relaxed);
                let bytes = program.finished.container.len() as u64;
                PROGRAM_BYTES.fetch_add(bytes, Ordering::Relaxed);
                tracing::info!(target: "pipelines", stage, hash = short, kept, user = program.finished.user_dwords, samplers = program.finished.samplers, "a shader is translated");
                Ok(translation_of(
                    data,
                    program,
                    options.host.constants_by_address,
                ))
            }
            Err(reason) => {
                REFUSED.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(target: "pipelines", stage, hash = short, kept, %reason, "a shader does not translate: its pipelines' draws are dropped");
                Err(Arc::from(reason))
            }
        }
    }

    /// The form `form` of the pixel program in the container `data` of a
    /// shader of `stage` whose short hash is `short`: its quad-mask form,
    /// its position in the row the form gives where its signature has none,
    /// or its form drawing every pixel, its render targets taking the
    /// form's colour exports; the kept one or one made now, with what draws
    /// ask of it. A program whose code a replacement takes has no
    /// quad-mask form, as the replacement would not discard.
    ///
    /// # Errors
    ///
    /// Returns why the form is refused, kept or found now, or that the
    /// program's code is replaced.
    pub fn translate_form(&self, stage: &str, short: &str, data: &[u8], form: Form) -> Translated {
        if form.quad.is_some() && super::replace::replaced(stage, short, &self.options.host) {
            return Err(Arc::from(REPLACED_UNMASKED));
        }
        let mut options = self.options_of(short);
        options.switches.quad_mask = form.quad;
        options.switches.colour_exports = form.exports;
        let (made, kept) = self.made_with(data, &options, lift_mode());
        let exports = format!("{:08x}", form.exports.word());
        match (made, form.quad) {
            (Ok(program), Some(row)) => {
                tracing::info!(target: "pipelines", stage, hash = short, kept, row, exports, user = program.finished.user_dwords, "a shader's quad-mask form is translated");
                Ok(translation_of(
                    data,
                    program,
                    options.host.constants_by_address,
                ))
            }
            (Ok(program), None) => {
                tracing::info!(target: "pipelines", stage, hash = short, kept, exports, user = program.finished.user_dwords, "a pixel shader is translated for its targets' formats");
                Ok(translation_of(
                    data,
                    program,
                    options.host.constants_by_address,
                ))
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

/// The translation of the container `data` as `program`, with what draws
/// ask of it, its constant buffers read from title memory by address where
/// `constants_by_address`.
fn translation_of(
    data: &[u8],
    program: HostProgram,
    constants_by_address: bool,
) -> Arc<Translation> {
    let (group, resources) = native_facts(data);
    super::translation_kept(program.finished.container.len());
    Arc::new(Translation {
        stores: container_stores(data),
        group,
        resources,
        program,
        constants_by_address,
    })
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

    use ravana_programs::lower::options::HostFacts;

    use super::{Translator, cache_root};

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
}
