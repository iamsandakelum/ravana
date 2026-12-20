//! Translations kept on disk, so each container is translated once for a
//! translator build, its switches and its host: one file a container, in
//! 256 folders by the first byte of the container's digest,
//! `shaders/<fingerprint>/<byte>/<digest>.bin` under the cache, the
//! fingerprint's folder named by 16 hex digits of its hash and holding
//! `translator.txt`, which names it whole. The folders of the three
//! fingerprints opened last are kept side by side, so going back to an
//! earlier build or switch finds its translations; older ones are set aside
//! and deleted on a thread of their own. Refusals are kept too, so a
//! refused container is not translated again under the same fingerprint.
//!
//! ```text
//! "RVPG", u32 version, u8 status (0 translated, 1 refused)
//! refused     u32 length, the reason
//! translated  u8 kind; the PC container (u32 length, bytes); u32 user
//!             dwords; u32 sampler slots; u64 comparing slots; root CBV,
//!             SRV and UAV slots (u32 count, then each); u32 wave size (0
//!             for none); inexact forms (u32 count, each its number among
//!             the lowering's); ordered tables (u32 count, space, kind and
//!             element each); user words (u32 count, index, slot, kind 0
//!             constants, 1 table or a host word's code, dword each);
//!             sampler words (u32 count, four words each); root-indexed
//!             views (u32 count, table, constant, dword, offset and shift
//!             each); structure registers (u32 count, then each); traced
//!             structure views (u32 count, register, slot and dword each);
//!             the lift (u8 0 none, 1 walks lifted then u32 count, 2 kept
//!             then u32 length and the reason); copy registers (u32 count,
//!             then each); listed table entries (u32 count, slot and
//!             number each); the list words read (u8 0 not known, 1 then
//!             u32 count, slot and number each); the entries read through
//!             records (u32 count, slot and number each); the screen
//!             effects (u8 0 none, 1 left out, 2 kept, then u8 the effects'
//!             bits)
//! ```
//!
//! A listed program translated with the lift on is kept in a file of its
//! own, `<digest>.lift.bin`, beside the one without; a pixel program's
//! quad-mask form for a position in row `r` likewise, `<digest>.quad<r>.bin`,
//! after `.lift` where both hold, and its translation with colour exports
//! other than four 32-bit values for every target, `<digest>.exports<w>.bin`
//! after both, `w` their word in eight hex digits. A translation without
//! the signature elements a pipeline leaves out, a mesh program's outputs
//! its pixel program never reads or that pixel program's inputs of their
//! names, is kept as `<digest>.left<k>.bin` after all three, `k` the 16 hex
//! digits of the hash of what it leaves out. A program drawing screen
//! effects left out is kept by those it draws, `<digest>.effects<e>.bin`
//! after the rest, `e` their bits in hex, so leaving an effect out or in
//! translates again only the programs that draw it.
//!
//! The static samplers are made again from the sampler words and the
//! comparing slots, as the translation makes them.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::container::Container;
use crate::dxil::container::Kind;
use crate::emit::binding::{HostWord, OrderedTable, StructureView, UserWord, WordKind};
use crate::emit::program::Finished;
use crate::emit::samplers::StaticSampler;
use crate::emit::screen_effects::{self, EffectsLeftOut, ScreenEffects};
use crate::emit::translate::{HostProgram, Options, translate_lifted};
use crate::fingerprint::Hash128;
use crate::lift::{self, Lift, Lifted};
use crate::lower::INEXACT;
use crate::lower::options::LowerSwitches;
use crate::trace::View;

/// The first bytes of a kept translation's file.
const MAGIC: [u8; 4] = *b"RVPG";

/// The layout version of the files.
const VERSION: u32 = 8;

/// The folder of the kept translations, under the cache.
pub const FOLDER: &str = "shaders";

/// The file naming the fingerprint the kept translations were made under,
/// in their folder.
pub const MARK: &str = "translator.txt";

/// The suffix of folders set aside to be deleted.
const ASIDE: &str = ".aside-";

/// The fingerprints whose folders are kept side by side.
const KEPT: usize = 3;

/// The hex digits of a fingerprint's folder name.
const NAME_DIGITS: usize = 16;

/// The status byte of a translation.
const TRANSLATED: u8 = 0;

/// The status byte of a refusal.
const REFUSED: u8 = 1;

/// The kind code of a constants word, then a table word; a host word's is
/// its own code.
const WORD_KINDS: [u32; 2] = [0, 1];

/// The translations kept under one cache folder for one fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cache {
    /// The folder of the kept translations.
    root: PathBuf,
}

impl Cache {
    /// The kept translations under `cache` made under `fingerprint`, in
    /// their fingerprint's folder, whose mark is touched so it counts as
    /// opened last. A fingerprint first seen gets its folder, a folder of
    /// its name whose mark names another is set aside or else deleted now,
    /// and the folders past the newest three are set aside with anything
    /// loose; what is set aside, as what earlier starts set aside, is
    /// deleted on a thread of its own. Translations kept loose, as before
    /// each fingerprint had a folder, first go into the folder of the
    /// fingerprint they name.
    ///
    /// # Errors
    ///
    /// Returns the file system's error when the folder or its mark cannot
    /// be made.
    pub fn open(cache: &Path, fingerprint: &str) -> std::io::Result<Self> {
        let top = cache.join(FOLDER);
        delete_later(set_aside_before(cache));
        settle_loose(&top);
        let root = top.join(folder_name(fingerprint));
        let mark = root.join(MARK);
        let named = std::fs::read_to_string(&mark).ok();
        match named.as_deref().map(str::trim) {
            Some(named) if named == fingerprint => touch(&mark),
            named => {
                if named.is_some() {
                    match set_aside(cache, &root) {
                        Some(aside) => delete_later(vec![aside]),
                        None => std::fs::remove_dir_all(&root)?,
                    }
                }
                std::fs::create_dir_all(&root)?;
                std::fs::write(&mark, fingerprint)?;
                delete_later(past_kept(cache, &top));
            }
        }
        Ok(Self { root })
    }

    /// The folder the translations are kept in.
    pub fn folder(&self) -> &Path {
        &self.root
    }

    /// The file the translation of the container `data` is kept in.
    pub fn file(&self, data: &[u8]) -> PathBuf {
        self.file_lifted(data, Lift::Off)
    }

    /// The file the translation of the container `data` with `lift` is
    /// kept in: a listed program's lifted translation in one of its own.
    pub fn file_lifted(&self, data: &[u8], lift: Lift) -> PathBuf {
        self.file_of(data, lift, &LowerSwitches::default())
    }

    /// The file the translation of the container `data` with `lift` is
    /// kept in, as the quad-mask form for a position in the row `switches`
    /// give, with the colour exports they give the pipeline's targets and
    /// the screen effects and the signature elements they leave out: a
    /// listed program's lifted translation in one of its own, and each
    /// quad-mask form, each set of colour exports but four 32-bit values for
    /// every target, each set of elements left out and each set of the
    /// effects left out its program draws in one of its own beside it.
    pub fn file_of(&self, data: &[u8], lift: Lift, switches: &LowerSwitches) -> PathBuf {
        let drawn = screen_effects::left_out_by(data, switches.effects_out);
        self.file_drawing(data, lift, switches, drawn)
    }

    /// The file [`Cache::file_of`] names for the translation of the
    /// container `data` with `lift` and `switches`, its program drawing the
    /// screen effects `drawn` of those left out.
    fn file_drawing(
        &self,
        data: &[u8],
        lift: Lift,
        switches: &LowerSwitches,
        drawn: ScreenEffects,
    ) -> PathBuf {
        let digest = digest_of(data);
        let lifted = if lift == Lift::On && lift::listed(lift::key(data)) {
            ".lift"
        } else {
            ""
        };
        let quad = switches
            .quad_mask
            .map_or_else(String::new, |row| format!(".quad{row}"));
        let exports = &switches.colour_exports;
        let exported = if exports.full() {
            String::new()
        } else {
            format!(".exports{:08x}", exports.word())
        };
        let left_out = if switches.left_out.is_none() {
            String::new()
        } else {
            format!(".left{}", switches.left_out.key())
        };
        let effects = if drawn.is_empty() {
            String::new()
        } else {
            format!(".effects{:x}", drawn.bits())
        };
        self.root.join(format!("{:02x}", digest[0])).join(format!(
            "{}{lifted}{quad}{exported}{left_out}{effects}.bin",
            hex(&digest)
        ))
    }

    /// The file [`Cache::file_of`] gives the translation of the container
    /// `data` with `lift` and `options`, one whose host reads tables
    /// through lists but their constant buffers through views kept in one
    /// of its own beside it, as a program a replacement may take is
    /// translated so where the rest read them as root constant views.
    fn file_for(&self, data: &[u8], lift: Lift, options: &Options) -> PathBuf {
        let path = self.file_of(data, lift, &options.switches);
        if options.host.table_lists && !options.host.lists_by_address {
            path.with_extension("views.bin")
        } else {
            path
        }
    }

    /// The kept translation of the container `data`, or its refusal; none
    /// when none is kept or the file does not read.
    pub fn load(&self, data: &[u8]) -> Option<Result<HostProgram, String>> {
        self.load_lifted(data, Lift::Off)
    }

    /// The kept translation of the container `data` with `lift`, or its
    /// refusal; none when none is kept or the file does not read.
    pub fn load_lifted(&self, data: &[u8], lift: Lift) -> Option<Result<HostProgram, String>> {
        load_from(&self.file_lifted(data, lift))
    }

    /// Keeps `result` as the translation of the container `data`, written
    /// whole or not at all.
    ///
    /// # Errors
    ///
    /// Returns the file system's error.
    pub fn store(&self, data: &[u8], result: &Result<HostProgram, String>) -> std::io::Result<()> {
        self.store_lifted(data, Lift::Off, result)
    }

    /// Keeps `result` as the translation of the container `data` with
    /// `lift`, written whole or not at all.
    ///
    /// # Errors
    ///
    /// Returns the file system's error.
    pub fn store_lifted(
        &self,
        data: &[u8],
        lift: Lift,
        result: &Result<HostProgram, String>,
    ) -> std::io::Result<()> {
        store_at(&self.file_lifted(data, lift), result)
    }

    /// The translation of the container `data` with `options`, or why it is
    /// refused: the kept one, or one made now and kept; and whether it was
    /// kept before. A translation that cannot be kept is still given.
    pub fn translate(&self, data: &[u8], options: &Options) -> (Result<HostProgram, String>, bool) {
        self.translate_with(data, options, Lift::Off)
    }

    /// The translation of the container `data` with `options` and `lift`,
    /// or why it is refused, as [`Cache::translate`] gives it.
    pub fn translate_with(
        &self,
        data: &[u8],
        options: &Options,
        lift: Lift,
    ) -> (Result<HostProgram, String>, bool) {
        let path = self.file_for(data, lift, options);
        if let Some(kept) = load_from(&path) {
            return (kept, true);
        }
        let made = translate_lifted(data, options, lift)
            .0
            .map_err(|error| error.to_string());
        let _ = store_at(&path, &made);
        (made, false)
    }
}

/// The translation or refusal kept at `path`; none when none is kept there
/// or the file does not read.
fn load_from(path: &Path) -> Option<Result<HostProgram, String>> {
    decode(&std::fs::read(path).ok()?)
}

/// Keeps `result` at `path`, written whole beside it and then put in its
/// place, or not at all.
///
/// # Errors
///
/// Returns the file system's error.
fn store_at(path: &Path, result: &Result<HostProgram, String>) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension(format!(
        "{}-{:?}.part",
        std::process::id(),
        std::thread::current().id()
    ));
    let written =
        std::fs::write(&temporary, encode(result)).and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// Deletes the folders `aside` on a thread of its own, when there are any.
fn delete_later(aside: Vec<PathBuf>) {
    if aside.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name(String::from("ravana programs clearing"))
        .spawn(move || {
            for path in aside {
                if path.is_dir() {
                    let _ = std::fs::remove_dir_all(path);
                } else {
                    let _ = std::fs::remove_file(path);
                }
            }
        });
}

/// What earlier opens set aside under `cache`.
fn set_aside_before(cache: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(cache)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(FOLDER) && name.contains(ASIDE))
        })
        .collect()
}

/// The name of the folder the translations made under `fingerprint` are
/// kept in: 16 hex digits of its hash.
fn folder_name(fingerprint: &str) -> String {
    let mut hash = Hash128::new();
    hash.bytes(fingerprint.as_bytes());
    let mut name = hash.hex();
    name.truncate(NAME_DIGITS);
    name
}

/// Whether `name` is a fingerprint's folder's.
fn is_folder_name(name: &str) -> bool {
    name.len() == NAME_DIGITS && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Moves translations kept loose in `top`, as before each fingerprint had
/// a folder, into the folder of the fingerprint their mark names, entry by
/// entry and the mark last, so another process moving them at once finds
/// each entry gone; an entry that cannot be moved stays loose.
fn settle_loose(top: &Path) {
    let Ok(named) = std::fs::read_to_string(top.join(MARK)) else {
        return;
    };
    let into = top.join(folder_name(named.trim()));
    if std::fs::create_dir_all(&into).is_err() {
        return;
    }
    let loose: Vec<PathBuf> = std::fs::read_dir(top)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name != MARK && !is_folder_name(name))
        })
        .collect();
    for path in loose {
        if let Some(name) = path.file_name() {
            let _ = std::fs::rename(&path, into.join(name));
        }
    }
    let _ = std::fs::rename(top.join(MARK), into.join(MARK));
}

/// Marks `mark` as opened now.
fn touch(mark: &Path) {
    let _ = std::fs::File::options()
        .write(true)
        .open(mark)
        .and_then(|file| file.set_modified(std::time::SystemTime::now()));
}

/// Moves `path` under `cache` with a name of the set-aside, to be deleted;
/// where it went, none when it could not be moved.
fn set_aside(cache: &Path, path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let aside = cache.join(format!("{FOLDER}{ASIDE}{}-{name}", std::process::id()));
    std::fs::rename(path, &aside).ok().map(|()| aside)
}

/// Sets aside, under `cache`, the fingerprints' folders in `top` past the
/// newest three by when each was opened last, and anything else there but
/// a mark of translations still loose; what was set aside.
fn past_kept(cache: &Path, top: &Path) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    let mut aside = Vec::new();
    for path in std::fs::read_dir(top)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
    {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if is_folder_name(name) && path.is_dir() {
            let opened = std::fs::metadata(path.join(MARK))
                .and_then(|meta| meta.modified())
                .ok();
            folders.push((opened, path));
        } else if name != MARK {
            aside.push(path);
        }
    }
    folders.sort_by_key(|(opened, _)| std::cmp::Reverse(*opened));
    aside.extend(folders.into_iter().skip(KEPT).map(|(_, path)| path));
    aside
        .iter()
        .filter_map(|path| set_aside(cache, path))
        .collect()
}

/// The digest a container is kept by: its header's, or for data that is no
/// container, or whose header holds no digest, a hash of its bytes.
pub fn digest_of(data: &[u8]) -> [u8; 16] {
    match Container::parse(data) {
        Ok(container) if container.digest != [0; 16] => container.digest,
        _ => {
            let mut hash = Hash128::new();
            hash.bytes(data);
            hash.digest()
        }
    }
}

/// `bytes` in lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The code of program kind `kind`.
const fn kind_code(kind: Kind) -> u8 {
    match kind {
        Kind::Pixel => 0,
        Kind::Vertex => 1,
        Kind::Geometry => 2,
        Kind::Compute => 3,
        Kind::Mesh => 4,
    }
}

/// The program kind of code `code`.
const fn kind_of(code: u8) -> Option<Kind> {
    Some(match code {
        0 => Kind::Pixel,
        1 => Kind::Vertex,
        2 => Kind::Geometry,
        3 => Kind::Compute,
        4 => Kind::Mesh,
        _ => return None,
    })
}

/// The kind code of a user word of kind `kind`.
const fn word_code(kind: WordKind) -> u32 {
    match kind {
        WordKind::Constants => WORD_KINDS[0],
        WordKind::Table => WORD_KINDS[1],
        WordKind::Host(word) => word.code(),
    }
}

/// The user word kind of code `code`.
fn word_kind(code: u32) -> Option<WordKind> {
    match code {
        0 => Some(WordKind::Constants),
        1 => Some(WordKind::Table),
        other => HostWord::of(other).map(WordKind::Host),
    }
}

/// A kept file's bytes being written.
#[derive(Debug, Default)]
struct Writer(Vec<u8>);

impl Writer {
    /// Adds `word`.
    fn word(&mut self, word: u32) {
        self.0.extend(word.to_le_bytes());
    }

    /// Adds `length` as a word.
    fn length(&mut self, length: usize) {
        self.word(u32::try_from(length).unwrap_or(u32::MAX));
    }

    /// Adds `bytes` after their length.
    fn list(&mut self, bytes: &[u8]) {
        self.length(bytes.len());
        self.0.extend(bytes);
    }

    /// Adds `words` after their count.
    fn words(&mut self, words: &[u32]) {
        self.length(words.len());
        for &word in words {
            self.word(word);
        }
    }

    /// Adds table `entries`, root slot and number, after their count.
    fn entries(&mut self, entries: &[(u8, u32)]) {
        self.length(entries.len());
        for &(slot, number) in entries {
            self.word(u32::from(slot));
            self.word(number);
        }
    }
}

/// `result` as a kept file's bytes.
pub fn encode(result: &Result<HostProgram, String>) -> Vec<u8> {
    let mut out = Writer(MAGIC.to_vec());
    out.word(VERSION);
    match result {
        Err(reason) => {
            out.0.push(REFUSED);
            out.list(reason.as_bytes());
        }
        Ok(program) => {
            out.0.push(TRANSLATED);
            out.0.push(kind_code(program.kind));
            let finished = &program.finished;
            out.list(&finished.container);
            out.word(finished.user_dwords);
            out.word(finished.samplers);
            out.0.extend(finished.comparisons.to_le_bytes());
            for slots in [
                &finished.root_cbvs,
                &finished.root_srvs,
                &finished.root_uavs,
            ] {
                out.words(slots);
            }
            out.word(finished.wave_size.unwrap_or(0));
            out.length(finished.inexact.len());
            for &form in &finished.inexact {
                let place = INEXACT.iter().position(|&known| known == form);
                out.word(
                    place
                        .and_then(|place| u32::try_from(place).ok())
                        .unwrap_or(u32::MAX),
                );
            }
            out.length(finished.ordered.len());
            for table in &finished.ordered {
                for value in [table.space, table.kind, table.element] {
                    out.word(value);
                }
            }
            out.length(program.user_words.len());
            for word in &program.user_words {
                for value in [word.index, word.slot, word_code(word.kind), word.dword] {
                    out.word(value);
                }
            }
            out.length(program.sampler_words.len());
            for words in &program.sampler_words {
                for &word in words {
                    out.word(word);
                }
            }
            out.length(program.views.len());
            for view in &program.views {
                for value in [
                    u32::from(view.table),
                    u32::from(view.constant),
                    view.dword,
                    view.offset,
                    view.shift,
                ] {
                    out.word(value);
                }
            }
            out.words(&finished.structures);
            out.length(program.structures.len());
            for view in &program.structures {
                for value in [view.register, view.slot, view.dword] {
                    out.word(value);
                }
            }
            match &program.lift {
                None => out.0.push(0),
                Some(Lifted::Walks(walks)) => {
                    out.0.push(1);
                    out.word(*walks);
                }
                Some(Lifted::Kept(why)) => {
                    out.0.push(2);
                    out.list(why.as_bytes());
                }
            }
            out.words(&finished.copies);
            out.entries(&program.listed);
            match &program.list_reads {
                None => out.0.push(0),
                Some(reads) => {
                    out.0.push(1);
                    out.entries(reads);
                }
            }
            out.entries(&program.record_reads);
            out.entries(&program.image_reads);
            match program.effects {
                None => out.0.push(0),
                Some(EffectsLeftOut::Changed(effects)) => out.0.extend([1, effects.bits()]),
                Some(EffectsLeftOut::Kept(effects)) => out.0.extend([2, effects.bits()]),
            }
        }
    }
    out.0
}

/// The screen effects' note of kind `kind`, 1 left out or 2 kept, of the
/// effects of `bits`; none for another kind or a bit naming no effect.
fn effects_note(kind: u8, bits: u8) -> Option<EffectsLeftOut> {
    let effects = ScreenEffects::of_bits(bits)?;
    match kind {
        1 => Some(EffectsLeftOut::Changed(effects)),
        2 => Some(EffectsLeftOut::Kept(effects)),
        _ => None,
    }
}

/// A cursor over a kept file's bytes.
#[derive(Debug)]
struct Reader<'a> {
    /// The bytes.
    bytes: &'a [u8],
    /// Where the next read starts.
    at: usize,
}

impl<'a> Reader<'a> {
    /// The next `len` bytes.
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let taken = self.bytes.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(taken)
    }

    /// The next byte.
    fn byte(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    /// The next `u32`.
    fn word(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_le_bytes)
    }

    /// The next `u64`.
    fn wide(&mut self) -> Option<u64> {
        self.take(8)?.try_into().ok().map(u64::from_le_bytes)
    }

    /// The next count, no more than the bytes left could hold at `each`
    /// bytes an item.
    fn count(&mut self, each: usize) -> Option<usize> {
        let count = usize::try_from(self.word()?).ok()?;
        (count.checked_mul(each)? <= self.bytes.len().saturating_sub(self.at)).then_some(count)
    }

    /// The next list of bytes.
    fn list(&mut self) -> Option<&'a [u8]> {
        let length = self.count(1)?;
        self.take(length)
    }

    /// The next list of words.
    fn words(&mut self) -> Option<Vec<u32>> {
        let count = self.count(4)?;
        (0..count).map(|_| self.word()).collect()
    }

    /// The next list of table entries, root slot and number.
    fn entries(&mut self) -> Option<Vec<(u8, u32)>> {
        (0..self.count(8)?)
            .map(|_| Some((u8::try_from(self.word()?).ok()?, self.word()?)))
            .collect()
    }
}

/// The translation or refusal a kept file's `bytes` hold; none when they
/// are not one, run short or hold more.
pub fn decode(bytes: &[u8]) -> Option<Result<HostProgram, String>> {
    let mut reader = Reader { bytes, at: 0 };
    if reader.take(4)? != MAGIC || reader.word()? != VERSION {
        return None;
    }
    let result = match reader.byte()? {
        REFUSED => Err(String::from_utf8(reader.list()?.to_vec()).ok()?),
        TRANSLATED => Ok(translated(&mut reader)?),
        _ => return None,
    };
    (reader.at == bytes.len()).then_some(result)
}

/// The structure registers, traced structure views and lift note `reader`
/// holds next.
fn traced_structures(
    reader: &mut Reader<'_>,
) -> Option<(Vec<u32>, Vec<StructureView>, Option<Lifted>)> {
    let structures = reader.words()?;
    let traced = (0..reader.count(12)?)
        .map(|_| {
            Some(StructureView {
                register: reader.word()?,
                slot: reader.word()?,
                dword: reader.word()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let lift = match reader.byte()? {
        0 => None,
        1 => Some(Lifted::Walks(reader.word()?)),
        2 => Some(Lifted::Kept(
            String::from_utf8(reader.list()?.to_vec()).ok()?,
        )),
        _ => return None,
    };
    Some((structures, traced, lift))
}

/// The table entries a program reads as root constant views, the list
/// words its code reads where they are known, and the entries whose
/// buffers and those whose textures it reads through records, as a kept
/// file holds them.
type ListedEntries = (
    Vec<(u8, u32)>,
    Option<Vec<(u8, u32)>>,
    Vec<(u8, u32)>,
    Vec<(u8, u32)>,
);

/// The static samplers of the immediate samplers' `words`, by slot, each
/// comparing where its bit of `comparisons` is set.
fn static_samplers(words: &[[u32; 4]], comparisons: u64) -> Vec<StaticSampler> {
    (0_u32..)
        .zip(words)
        .map(|(slot, &words)| {
            let compares = comparisons
                .checked_shr(slot)
                .is_some_and(|bits| bits & 1 == 1);
            StaticSampler::decode(words, compares)
        })
        .collect()
}

/// The [`ListedEntries`] `reader` holds next.
fn listed_entries(reader: &mut Reader<'_>) -> Option<ListedEntries> {
    let listed = reader.entries()?;
    let list_reads = match reader.byte()? {
        0 => None,
        1 => Some(reader.entries()?),
        _ => return None,
    };
    let record_reads = reader.entries()?;
    Some((listed, list_reads, record_reads, reader.entries()?))
}

/// The translation `reader` holds next.
fn translated(reader: &mut Reader<'_>) -> Option<HostProgram> {
    let kind = kind_of(reader.byte()?)?;
    let container = reader.list()?.to_vec();
    let dwords = reader.word()?;
    let samplers = reader.word()?;
    let comparisons = reader.wide()?;
    let root_cbvs = reader.words()?;
    let root_srvs = reader.words()?;
    let root_uavs = reader.words()?;
    let wave_size = Some(reader.word()?).filter(|&size| size != 0);
    let inexact = (0..reader.count(4)?)
        .map(|_| INEXACT.get(usize::try_from(reader.word()?).ok()?).copied())
        .collect::<Option<Vec<_>>>()?;
    let ordered = (0..reader.count(12)?)
        .map(|_| {
            Some(OrderedTable {
                space: reader.word()?,
                kind: reader.word()?,
                element: reader.word()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let user_words = (0..reader.count(16)?)
        .map(|_| {
            Some(UserWord {
                index: reader.word()?,
                slot: reader.word()?,
                kind: word_kind(reader.word()?)?,
                dword: reader.word()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let sampler_words = (0..reader.count(16)?)
        .map(|_| {
            Some([
                reader.word()?,
                reader.word()?,
                reader.word()?,
                reader.word()?,
            ])
        })
        .collect::<Option<Vec<_>>>()?;
    let views = (0..reader.count(20)?)
        .map(|_| {
            let table = u8::try_from(reader.word()?).ok()?;
            let constant = u8::try_from(reader.word()?).ok()?;
            let dword = reader.word()?;
            let offset = reader.word()?;
            let shift = reader.word()?;
            (shift < 32).then_some(View {
                table,
                constant,
                dword,
                offset,
                shift,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let (structures, traced, lift) = traced_structures(reader)?;
    let copies = reader.words()?;
    let (listed, list_reads, record_reads, image_reads) = listed_entries(reader)?;
    let effects = match reader.byte()? {
        0 => None,
        kind => Some(effects_note(kind, reader.byte()?)?),
    };
    let static_samplers = static_samplers(&sampler_words, comparisons);
    Some(HostProgram {
        kind,
        finished: Finished {
            container,
            user_dwords: dwords,
            samplers,
            comparisons,
            root_cbvs,
            root_srvs,
            root_uavs,
            structures,
            copies,
            wave_size,
            inexact,
            ordered,
        },
        user_words,
        sampler_words,
        static_samplers,
        views,
        structures: traced,
        lift,
        listed,
        list_reads,
        record_reads,
        image_reads,
        effects,
    })
}

#[cfg(test)]
mod tests {
    use super::{Cache, FOLDER, MARK, decode, encode};
    use crate::container::Tag;
    use crate::container::tests::build;
    use crate::dxil::container::Kind;
    use crate::emit::binding::{HostWord, OrderedTable, StructureView, UserWord, WordKind};
    use crate::emit::named::{Word, fnv1a64};
    use crate::emit::program::Finished;
    use crate::emit::samplers::StaticSampler;
    use crate::emit::screen_effects::{EffectsLeftOut, Listed, ScreenEffects, left_out_of};
    use crate::emit::translate::{HostProgram, Options};
    use crate::lift::{Lift, Lifted};
    use crate::lower::INEXACT;
    use crate::lower::options::{LeftOut, LowerSwitches};
    use crate::native::tests::{fssm, part};
    use crate::native::{ColourExport, ColourExports, Stage};
    use crate::trace::View;

    /// A host program with every field holding something.
    fn program() -> HostProgram {
        let sampler_words = vec![[0x92, 0x00C0_0000, 0x1450_0000, 0], [1, 2, 3, 4]];
        let comparisons = 0b10;
        HostProgram {
            kind: Kind::Pixel,
            finished: Finished {
                container: vec![1, 2, 3, 4, 5],
                user_dwords: 7,
                samplers: 2,
                comparisons,
                root_cbvs: vec![1, 255],
                root_srvs: vec![3],
                root_uavs: vec![4, 253],
                structures: vec![248, 249],
                copies: vec![240, 244],
                wave_size: Some(32),
                inexact: INEXACT.to_vec(),
                ordered: vec![OrderedTable {
                    space: 2,
                    kind: 2,
                    element: 0x409,
                }],
            },
            user_words: vec![
                UserWord {
                    index: 0,
                    slot: 0,
                    kind: WordKind::Constants,
                    dword: 0,
                },
                UserWord {
                    index: 1,
                    slot: 2,
                    kind: WordKind::Table,
                    dword: 0,
                },
                UserWord {
                    index: 2,
                    slot: 0,
                    kind: WordKind::Host(HostWord::DispatchThreads),
                    dword: 64,
                },
            ],
            static_samplers: sampler_words
                .iter()
                .zip(0_u32..)
                .map(|(&words, slot)| StaticSampler::decode(words, (comparisons >> slot) & 1 == 1))
                .collect(),
            sampler_words,
            views: vec![View {
                table: 1,
                constant: 0,
                dword: 2,
                offset: 32,
                shift: 5,
            }],
            structures: vec![
                StructureView {
                    register: 248,
                    slot: 1,
                    dword: 8,
                },
                StructureView {
                    register: 249,
                    slot: 1,
                    dword: 24,
                },
            ],
            lift: Some(Lifted::Kept(String::from("a reason"))),
            listed: vec![(1, 4)],
            list_reads: Some(vec![(0, 3), (1, 4), (1, 9)]),
            record_reads: vec![(1, 2), (1, 4)],
            image_reads: vec![(1, 3)],
            effects: Some(EffectsLeftOut::Changed(
                ScreenEffects::DEPTH_OF_FIELD.union(ScreenEffects::HEAT_HAZE),
            )),
        }
    }

    /// The list words a program reads read back as they were kept, known,
    /// none or not known; a note of another kind does not read.
    #[test]
    fn keeps_the_list_words_read() {
        for list_reads in [Some(vec![(2, 0), (2, 57)]), Some(Vec::new()), None] {
            let made = Ok(HostProgram {
                list_reads,
                ..program()
            });
            assert_eq!(decode(&encode(&made)), Some(made));
        }
        let unknown = HostProgram {
            list_reads: None,
            record_reads: Vec::new(),
            image_reads: Vec::new(),
            effects: None,
            ..program()
        };
        let mut bytes = encode(&Ok(unknown));
        let note = bytes.len() - 10;
        assert_eq!(bytes[note], 0);
        bytes[note] = 2;
        assert_eq!(decode(&bytes), None);
    }

    /// The entries a program reads through records read back as they were
    /// kept, some or none; a count past the bytes left does not read.
    #[test]
    fn keeps_the_entries_read_through_records() {
        for record_reads in [vec![(2, 0), (2, 1), (5, 70)], Vec::new()] {
            let made = Ok(HostProgram {
                record_reads,
                ..program()
            });
            assert_eq!(decode(&encode(&made)), Some(made));
        }
        let none = HostProgram {
            record_reads: Vec::new(),
            image_reads: Vec::new(),
            effects: None,
            ..program()
        };
        let mut bytes = encode(&Ok(none));
        let count = bytes.len() - 9;
        assert_eq!(bytes[count..count + 4], [0; 4]);
        bytes[count] = 1;
        assert_eq!(decode(&bytes), None);
    }

    /// The entries whose textures a program reads through records read back
    /// as they were kept, some or none, after those of its buffers; a count
    /// past the bytes left does not read.
    #[test]
    fn keeps_the_textures_read_through_records() {
        for image_reads in [vec![(2, 3), (4, 0), (4, 9)], Vec::new()] {
            let made = Ok(HostProgram {
                image_reads,
                ..program()
            });
            assert_eq!(decode(&encode(&made)), Some(made));
        }
        let none = HostProgram {
            image_reads: Vec::new(),
            effects: None,
            ..program()
        };
        let mut bytes = encode(&Ok(none));
        let count = bytes.len() - 5;
        assert_eq!(bytes[count..count + 4], [0; 4]);
        bytes[count] = 1;
        assert_eq!(decode(&bytes), None);
    }

    /// A translation and a refusal read back as they were kept; a file cut
    /// short, with a byte more, or of another magic does not read.
    #[test]
    fn keeps_translations_and_refusals() {
        let made = Ok(program());
        let bytes = encode(&made);
        assert_eq!(decode(&bytes), Some(made));
        let refused: Result<HostProgram, String> =
            Err(String::from("refused at byte 0x10: a reason"));
        assert_eq!(decode(&encode(&refused)), Some(refused));
        assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(decode(&longer), None);
        let mut other = bytes;
        other[0] ^= 1;
        assert_eq!(decode(&other), None);
    }

    /// What leaving screen effects out did to a program reads back as it
    /// was kept, none, its code changed or kept; a note of an effect not
    /// known or of another kind does not read.
    #[test]
    fn keeps_the_screen_effects_note() {
        for effects in [
            None,
            Some(EffectsLeftOut::Changed(ScreenEffects::ALL)),
            Some(EffectsLeftOut::Kept(ScreenEffects::VIGNETTE)),
        ] {
            let made = Ok(HostProgram {
                effects,
                ..program()
            });
            assert_eq!(decode(&encode(&made)), Some(made));
        }
        let bytes = encode(&Ok(program()));
        let last = bytes.len() - 1;
        let mut unknown = bytes.clone();
        unknown[last] = 0x10;
        assert_eq!(decode(&unknown), None);
        let mut other = bytes;
        other[last - 1] = 3;
        assert_eq!(decode(&other), None);
    }

    /// A translation lowered in local waves, which names their forms, reads
    /// back as it was kept, so it is not made again at every start.
    #[test]
    fn keeps_translations_in_local_waves() {
        use crate::emit::ladder::{ANY_MASK, LOCAL_APPROXIMATE};
        let mut made = program();
        made.finished.inexact = vec![ANY_MASK, LOCAL_APPROXIMATE];
        let made = Ok(made);
        assert_eq!(decode(&encode(&made)), Some(made));
    }

    /// B9 and T8 F3, the cache keyed by its fingerprint: what is kept under
    /// one fingerprint is found under it again, refusals too, and nothing of
    /// it under another; going back finds it still, as the three
    /// fingerprints opened last keep their folders side by side, and a
    /// fourth sets aside the one opened longest ago, which then starts
    /// afresh.
    #[test]
    fn keeps_three_fingerprints_side_by_side() {
        let folder =
            std::env::temp_dir().join(format!("ravana-programs-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let data = b"not a container, so kept by its bytes' hash".to_vec();
        let other = b"another".to_vec();
        let open = |fingerprint: &str| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            Cache::open(&folder, fingerprint).unwrap()
        };
        let cache = open("first");
        cache.store(&data, &Ok(program())).unwrap();
        let refused: Result<HostProgram, String> = Err(String::from("a reason"));
        cache.store(&other, &refused).unwrap();
        let again = open("first");
        assert_eq!(again.load(&data), Some(Ok(program())));
        assert_eq!(again.load(&other), Some(refused.clone()));
        let second = open("second");
        assert_eq!(second.load(&data), None);
        assert_eq!(second.load(&other), None);
        let mark = std::fs::read_to_string(second.folder().join(MARK)).unwrap();
        assert_eq!(mark, "second");
        second.store(&data, &refused).unwrap();
        assert_eq!(open("first").load(&data), Some(Ok(program())));
        assert_eq!(open("third").load(&data), None);
        let fourth = open("fourth");
        assert!(!second.folder().exists());
        assert_eq!(fourth.load(&data), None);
        assert_eq!(open("first").load(&other), Some(refused));
        assert_eq!(open("second").load(&data), None);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Translations kept loose, as before each fingerprint had a folder,
    /// go into the folder of the fingerprint their mark names with
    /// whatever lay beside them, and are found under it.
    #[test]
    fn moves_loose_translations_into_their_folder() {
        let folder =
            std::env::temp_dir().join(format!("ravana-programs-loose-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let data = b"kept loose".to_vec();
        let loose = Cache {
            root: folder.join(FOLDER),
        };
        std::fs::create_dir_all(&loose.root).unwrap();
        std::fs::write(loose.root.join(MARK), "first").unwrap();
        loose.store(&data, &Ok(program())).unwrap();
        std::fs::write(loose.root.join("all-kept.txt"), "1\n").unwrap();
        let cache = Cache::open(&folder, "first").unwrap();
        assert_eq!(cache.load(&data), Some(Ok(program())));
        assert!(cache.folder().join("all-kept.txt").is_file());
        assert!(!folder.join(FOLDER).join(MARK).exists());
        assert_eq!(std::fs::read_dir(folder.join(FOLDER)).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A pixel program's quad-mask form is kept in a file of its own for
    /// each position row, so neither the plain translation nor another
    /// row's form stands for it, and keeping it leaves the plain one as it
    /// was.
    #[test]
    fn keeps_quad_mask_forms_apart() {
        let folder =
            std::env::temp_dir().join(format!("ravana-programs-quad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let data = b"no container either, kept by its bytes' hash".to_vec();
        let cache = Cache::open(&folder, "first").unwrap();
        let quad = |row: Option<u32>| LowerSwitches {
            quad_mask: row,
            ..LowerSwitches::default()
        };
        let plain = cache.file_of(&data, Lift::Off, &quad(None));
        let first = cache.file_of(&data, Lift::Off, &quad(Some(0)));
        let third = cache.file_of(&data, Lift::Off, &quad(Some(2)));
        assert_eq!(plain, cache.file(&data));
        assert_ne!(first, plain);
        assert_ne!(third, first);
        assert!(first.to_string_lossy().ends_with(".quad0.bin"));
        cache.store(&data, &Ok(program())).unwrap();
        let mut options = Options::default();
        options.switches.quad_mask = Some(0);
        let (made, kept) = cache.translate_with(&data, &options, Lift::Off);
        assert!(!kept && made.is_err());
        let (again, kept) = cache.translate_with(&data, &options, Lift::Off);
        assert!(kept);
        assert_eq!(again, made);
        assert!(first.is_file() && !third.exists());
        assert_eq!(cache.load(&data), Some(Ok(program())));
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A translation with colour exports other than four 32-bit values for
    /// every target is kept in a file of its own for each set of them, its
    /// word in the name after a quad-mask form's row, so neither the plain
    /// translation nor another set stands for it; four 32-bit values for
    /// every target named outright is the plain translation's file.
    #[test]
    fn keeps_colour_export_forms_apart() {
        let folder =
            std::env::temp_dir().join(format!("ravana-programs-exports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let data = b"no container at all, only bytes to key a file by".to_vec();
        let cache = Cache::open(&folder, "first").unwrap();
        let switches = |exports: [ColourExport; 8], quad: Option<u32>| LowerSwitches {
            quad_mask: quad,
            colour_exports: ColourExports(exports),
            ..LowerSwitches::default()
        };
        let mut halves = [ColourExport::Full32; 8];
        halves[0] = ColourExport::Float16;
        let mut second = halves;
        second[1] = ColourExport::Uint16;
        let plain = cache.file_of(&data, Lift::Off, &LowerSwitches::default());
        let named = cache.file_of(&data, Lift::Off, &switches([ColourExport::Full32; 8], None));
        let first = cache.file_of(&data, Lift::Off, &switches(halves, None));
        let both = cache.file_of(&data, Lift::Off, &switches(second, None));
        let masked = cache.file_of(&data, Lift::Off, &switches(halves, Some(1)));
        assert_eq!(named, plain);
        assert_ne!(first, plain);
        assert_ne!(both, first);
        assert!(first.to_string_lossy().ends_with(".exports99999994.bin"));
        assert!(both.to_string_lossy().ends_with(".exports99999974.bin"));
        assert!(
            masked
                .to_string_lossy()
                .ends_with(".quad1.exports99999994.bin")
        );
        cache.store(&data, &Ok(program())).unwrap();
        let options = Options {
            switches: switches(halves, None),
            ..Options::default()
        };
        let (made, kept) = cache.translate_with(&data, &options, Lift::Off);
        assert!(!kept && made.is_err());
        let (again, kept) = cache.translate_with(&data, &options, Lift::Off);
        assert!(kept);
        assert_eq!(again, made);
        assert!(first.is_file() && !both.exists());
        assert_eq!(cache.load(&data), Some(Ok(program())));
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The compare a test program draws the vignette behind, and the
    /// compare of 0 with 0 leaving it out puts there.
    const COMPARE: Word = Word {
        at: 8,
        expected: 0xBF06_800B,
        put: 0xBF06_8080,
    };

    /// A container whose pixel program's code is `code`.
    fn pixel(code: &[u8]) -> Vec<u8> {
        build(&[(Tag::DXIL, &part(&[(0x0c, &fssm(&[(Stage::Ps, code)]))]))])
    }

    /// A program the table lists as drawing the vignette is kept in a file
    /// of its own while the vignette is left out, whatever else is, and in
    /// its plain file while it is kept, whatever else is left out; a
    /// program drawing no effect left out keeps its plain file, and the
    /// quad-mask forms take the effects after their row. Neither the
    /// fingerprint nor another program's file changes with the effects.
    #[test]
    fn keeps_programs_by_the_effects_left_out_they_draw() {
        let folder =
            std::env::temp_dir().join(format!("ravana-programs-effects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let cache = Cache::open(&folder, "first").unwrap();
        let code: Vec<u8> = [0_u32, 1, COMPARE.expected, 3]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let listed = [Listed {
            effect: ScreenEffects::VIGNETTE,
            length: code.len(),
            hash: fnv1a64(&code),
            words: &[COMPARE],
        }];
        let drawing = pixel(&code);
        let other = pixel(&[0; 16]);
        let file = |data: &[u8], out: ScreenEffects, quad: Option<u32>| {
            let switches = LowerSwitches {
                quad_mask: quad,
                effects_out: out,
                ..LowerSwitches::default()
            };
            cache.file_drawing(data, Lift::Off, &switches, left_out_of(data, out, &listed))
        };
        let plain = cache.file(&drawing);
        let haze = ScreenEffects::HEAT_HAZE.union(ScreenEffects::DARK_EDGES);
        assert_eq!(file(&drawing, ScreenEffects::NONE, None), plain);
        assert_eq!(file(&drawing, haze, None), plain);
        let apart = file(&drawing, ScreenEffects::VIGNETTE, None);
        assert_ne!(apart, plain);
        assert!(apart.to_string_lossy().ends_with(".effects1.bin"));
        assert_eq!(file(&drawing, ScreenEffects::ALL, None), apart);
        assert!(
            file(&drawing, ScreenEffects::ALL, Some(2))
                .to_string_lossy()
                .ends_with(".quad2.effects1.bin")
        );
        for out in [ScreenEffects::NONE, ScreenEffects::ALL] {
            assert_eq!(file(&other, out, None), cache.file(&other));
        }
        let everything = LowerSwitches {
            effects_out: ScreenEffects::ALL,
            ..LowerSwitches::default()
        };
        assert_eq!(cache.file_of(&drawing, Lift::Off, &everything), plain);
        let mut options = Options::default();
        options.switches.effects_out = ScreenEffects::ALL;
        assert_eq!(
            crate::fingerprint::fingerprint_with(&options, |_| None),
            crate::fingerprint::fingerprint_with(&Options::default(), |_| None)
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A translation without signature elements its pipeline leaves out is
    /// kept in a file of its own for each set of them, after the quad-mask
    /// row and the colour exports, so neither the whole translation nor one
    /// leaving out other elements, or the same places of another list,
    /// stands for it; leaving nothing out is the plain translation's file.
    #[test]
    fn keeps_left_out_forms_apart() {
        let folder =
            std::env::temp_dir().join(format!("ravana-programs-left-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let data = b"bytes standing for a mesh program's container".to_vec();
        let cache = Cache::open(&folder, "first").unwrap();
        let switches = |left_out: LeftOut, quad: Option<u32>| LowerSwitches {
            quad_mask: quad,
            left_out,
            ..LowerSwitches::default()
        };
        let outputs = LeftOut {
            elements: 0b110,
            primitives: 0,
        };
        let more = LeftOut {
            elements: 0b111,
            primitives: 0,
        };
        let primitives = LeftOut {
            elements: 0,
            primitives: 0b110,
        };
        let plain = cache.file_of(&data, Lift::Off, &LowerSwitches::default());
        let none = cache.file_of(&data, Lift::Off, &switches(LeftOut::NONE, None));
        let left = cache.file_of(&data, Lift::Off, &switches(outputs, None));
        let wider = cache.file_of(&data, Lift::Off, &switches(more, None));
        let other = cache.file_of(&data, Lift::Off, &switches(primitives, None));
        let masked = cache.file_of(&data, Lift::Off, &switches(primitives, Some(3)));
        assert_eq!(none, plain);
        assert_ne!(left, plain);
        assert_ne!(wider, left);
        assert_ne!(other, left);
        let named = format!(".left{}.bin", outputs.key());
        assert!(left.to_string_lossy().ends_with(&named));
        assert_eq!(outputs.key().len(), 16);
        let after = format!(".quad3.left{}.bin", primitives.key());
        assert!(masked.to_string_lossy().ends_with(&after));
        cache.store(&data, &Ok(program())).unwrap();
        let options = Options {
            switches: switches(outputs, None),
            ..Options::default()
        };
        let (made, kept) = cache.translate_with(&data, &options, Lift::Off);
        assert!(!kept && made.is_err());
        let (again, kept) = cache.translate_with(&data, &options, Lift::Off);
        assert!(kept);
        assert_eq!(again, made);
        assert!(left.is_file() && !wider.exists() && !other.exists());
        assert_eq!(cache.load(&data), Some(Ok(program())));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
