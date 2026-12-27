//! The game's interface movies as the interface runtime lays them onto
//! the interface stage, on the build Ravana knows.
//!
//! The loading screens and their slides are movies authored at 16:9 that
//! the game lays over the whole stage in the scale mode that fills the
//! viewport and cuts away what passes its edges, aligned to the top left.
//! On the console's 16:9 stage that fits them exactly. On a stage of
//! another shape they were enlarged and cut at one side only, so their
//! pictures stood too tall and the new game's loading screen sat pushed to
//! the left with a black band at the right. While `RAVANA_SCREEN_SHAPE` is
//! not 0, such a movie is handed the centred 16:9 box of the stage as its
//! viewport instead, so it is laid out as on the console. The game's own
//! viewport is kept and handed back should the movie take another scale
//! mode. Movies in the other modes, the HUD and the menus among them, keep
//! the whole stage.
//!
//! Code put in place of the movie class's viewport setter also tells a
//! line for each movie once the setter ran, and again whenever the line
//! would change: the movie's number in the order the movies were first
//! seen, its file name, the size it was authored at, its scale mode and
//! alignment, and its viewport in the stage's buffer with the viewport's
//! flags, scale and pixel aspect. Code put in place of the scale mode
//! setter tells each mode a movie is asked for that differs from the last
//! one asked. Every read of the game's memory is guarded. At most
//! [`LINES_A_MOVIE`] lines a movie and [`LINES`] in all are told, but a
//! movie's first view is told past [`LINES`] too, so a menu opened late in
//! a session is still named.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_graphics::output::fit::{Place, within};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{InterfaceMovies, NAME_CHARS, NO_BORDER, SCALE_MODES, VIEWPORT_WORDS};

/// `RAVANA_SCREEN_SHAPE`, on unless 0: movies that fill the stage and cut
/// what passes its edges are laid out in its centred 16:9 box.
static SCREEN_SHAPE: Flag = Flag::new("RAVANA_SCREEN_SHAPE", Rule::OnUnlessZero);

/// The movies' offsets, once the build is known.
static AT: OnceLock<InterfaceMovies> = OnceLock::new();

/// The scale mode setter as it was.
static SET_SCALE_MODE: AtomicUsize = AtomicUsize::new(0);

/// The viewport setter as it was.
static SET_VIEWPORT: AtomicUsize = AtomicUsize::new(0);

/// What is known and was told of each movie, by its address.
static TOLD: Mutex<Option<HashMap<usize, Told>>> = Mutex::new(None);

/// The movies seen so far, which numbers each in the order it was first
/// seen.
static SEEN: AtomicU32 = AtomicU32::new(0);

/// The lines told so far, of all movies.
static LINES_TOLD: AtomicU32 = AtomicU32::new(0);

/// Whether a movie laid out in the stage's 16:9 box was told.
static BOXED_SAID: AtomicBool = AtomicBool::new(false);

/// The most lines told of one movie.
const LINES_A_MOVIE: u32 = 16;

/// The most lines told in all.
const LINES: u32 = 400;

/// The most movies recorded; past it the record starts again.
const MOVIES: usize = 1024;

/// The longest file name read, in bytes.
const NAME_BYTES: usize = 160;

/// The shape of the console's stage, which the movies are made for.
const CONSOLE: (u32, u32) = (3840, 2160);

/// Where a viewport's flags lie, followed by its scale and its pixels'
/// aspect as floats, in words from its start.
const FLAGS_WORD: usize = 10;

/// The lowest address a pointer read from the game may name.
const LOWEST: usize = 0x1_0000;

/// The end of the addresses a pointer read from the game may name.
const HIGHEST: usize = 1 << 47;

/// A viewport's words: the buffer's width and height, the viewport's
/// left, top, width and height, its scissor's four, its flags, its scale
/// and its pixels' aspect.
type Viewport = [u32; VIEWPORT_WORDS];

/// The scale mode setter: the movie and the mode.
type SetScaleMode = extern "system" fn(usize, u32);

/// The viewport setter: the movie and the address of the viewport.
type SetViewport = extern "system" fn(usize, usize);

/// What a movie's two setters set, read after each; none for what cannot
/// be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    /// The movie's definition, by address.
    definition: Option<usize>,
    /// The movie's scale mode.
    mode: Option<u32>,
    /// The movie's alignment.
    alignment: Option<u32>,
    /// The movie's viewport.
    viewport: Option<Viewport>,
}

/// A movie's file name and the size it was authored at; none for what
/// cannot be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Identity {
    /// The file name the movie was loaded from.
    name: Option<String>,
    /// The size the movie was authored at, in pixels.
    authored: Option<[u32; 2]>,
}

/// What is known and was told of one movie.
#[derive(Debug, Clone, Default)]
struct Told {
    /// Its number in the order the movies were first seen, from 1.
    index: u32,
    /// The definition its identity was read from.
    definition: Option<usize>,
    /// Its identity.
    identity: Identity,
    /// Its layout as last told.
    layout: Option<Layout>,
    /// The scale mode it was last asked for.
    asked: Option<u32>,
    /// The game's own viewport words and the box handed in their place,
    /// while the movie is laid out in the stage's 16:9 box.
    boxed: Option<(Viewport, Viewport)>,
    /// The lines told of it.
    lines: u32,
}

impl Told {
    /// The movie's identity for its definition `definition`, read through
    /// `movies` when the definition changed or nothing could be read yet.
    fn identity(&mut self, movies: &InterfaceMovies, definition: Option<usize>) -> &Identity {
        if self.definition != definition || self.identity.name.is_none() {
            self.definition = definition;
            self.identity = definition.map_or_else(Identity::default, |definition| {
                identity_of(movies, definition)
            });
        }
        &self.identity
    }

    /// Whether `layout` is told: it differs from the layout last told and
    /// the movie has lines left. A layout that differs is kept either way.
    fn tells_layout(&mut self, layout: Layout) -> bool {
        if self.layout == Some(layout) {
            return false;
        }
        self.layout = Some(layout);
        self.takes_line()
    }

    /// Whether the ask for `mode` is told: it differs from the last ask and
    /// the movie has lines left. An ask that differs is kept either way.
    fn tells_ask(&mut self, mode: u32) -> bool {
        if self.asked == Some(mode) {
            return false;
        }
        self.asked = Some(mode);
        self.takes_line()
    }

    /// Whether the movie has a line left, which is then counted.
    fn takes_line(&mut self) -> bool {
        if self.lines >= LINES_A_MOVIE {
            return false;
        }
        self.lines += 1;
        true
    }
}

/// In the place of the scale mode setter: the ask is told when it differs
/// from the movie's last, then the setter runs.
extern "system" fn scale_mode_set(movie: usize, mode: u32) {
    if let Some(movies) = AT.get() {
        asked(movies, movie, mode);
    }
    let at = SET_SCALE_MODE.load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, SetScaleMode>(at) };
    original(movie, mode);
}

/// In the place of the viewport setter: the setter runs with the viewport
/// [`handed`] gives, then the movie's layout is told when it differs from
/// the one last told.
extern "system" fn viewport_set(movie: usize, viewport: usize) {
    let at = SET_VIEWPORT.load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, SetViewport>(at) };
    let Some(movies) = AT.get() else {
        original(movie, viewport);
        return;
    };
    match handed(movies, movie, viewport) {
        Some(words) => original(movie, std::ptr::from_ref(&words).expose_provenance()),
        None => original(movie, viewport),
    }
    viewed(movies, movie);
}

/// The viewport to hand the setter in the place of the one at `viewport`
/// for the movie at `movie`, or none to hand it as the game gave it: in
/// the scale mode that fills and cuts, a viewport over the whole of a
/// buffer of another shape than 16:9 becomes the buffer's centred 16:9
/// box, while `RAVANA_SCREEN_SHAPE` is not 0; a box Ravana handed in
/// becomes the game's own viewport again once the movie is in another mode.
fn handed(movies: &InterfaceMovies, movie: usize, viewport: usize) -> Option<Viewport> {
    let given = viewport_at(viewport)?;
    let mode = word(movie + movies.scale_mode);
    let mut told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    let record = record_of(told.get_or_insert_with(HashMap::new), movie);
    if mode == Some(NO_BORDER) && SCREEN_SHAPE.on() {
        if let Some(words) = boxed(given) {
            record.boxed = Some((given, words));
            drop(told);
            tell_boxed(&words);
            return Some(words);
        }
        return None;
    }
    let (own, words) = record.boxed?;
    if same_place(&given, &words) {
        let mut back = given;
        back[..6].copy_from_slice(&own[..6]);
        return Some(back);
    }
    record.boxed = None;
    None
}

/// `viewport`'s words with its place moved to the centred 16:9 box of its
/// buffer, where it covers that whole buffer and the buffer has another
/// shape; none otherwise.
fn boxed(viewport: Viewport) -> Option<Viewport> {
    let [width, height, left, top, wide, high, ..] = viewport;
    let whole = Place {
        left: 0,
        top: 0,
        width,
        height,
    };
    if left != 0 || top != 0 || wide != width || high != height {
        return None;
    }
    let place = within(CONSOLE, whole);
    if place == whole {
        return None;
    }
    let mut words = viewport;
    words[2..6].copy_from_slice(&[place.left, place.top, place.width, place.height]);
    Some(words)
}

/// Whether two viewports lie in the same place of the same buffer, their
/// first six words.
fn same_place(one: &Viewport, other: &Viewport) -> bool {
    one[..6] == other[..6]
}

/// Tells once that a movie is laid out in the stage's 16:9 box, `words`.
fn tell_boxed(words: &Viewport) {
    if BOXED_SAID.swap(true, Ordering::Relaxed) {
        return;
    }
    tracing::info!(
        target: "display",
        viewport = %viewport_words(Some(*words)),
        "a movie that fills the stage and cuts what passes its edges is laid out in the stage's centred 16:9 box, as on the console (RAVANA_SCREEN_SHAPE)"
    );
}

/// Tells that the movie at `movie` is asked for `mode`, when the ask
/// differs from its last and lines are left.
fn asked(movies: &InterfaceMovies, movie: usize, mode: u32) {
    let definition = pointer(movie + movies.definition);
    let held = word(movie + movies.scale_mode);
    let (index, identity) = {
        let mut told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
        let record = record_of(told.get_or_insert_with(HashMap::new), movie);
        if !record.tells_ask(mode) {
            return;
        }
        (record.index, record.identity(movies, definition).clone())
    };
    if !line_left() {
        return;
    }
    tracing::info!(
        target: "display",
        instance = index,
        movie = %identity.name.as_deref().unwrap_or("none"),
        authored = %size_words(identity.authored),
        asked = %mode_words(Some(mode)),
        held = %mode_words(held),
        "an interface movie is asked for a scale mode"
    );
}

/// Tells the layout of the movie at `movie`, when it differs from the one
/// last told and lines are left, or when it is the movie's first.
fn viewed(movies: &InterfaceMovies, movie: usize) {
    let layout = layout_of(movies, movie);
    let (index, identity, first) = {
        let mut told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
        let record = record_of(told.get_or_insert_with(HashMap::new), movie);
        if !record.tells_layout(layout) {
            return;
        }
        (
            record.index,
            record.identity(movies, layout.definition).clone(),
            record.lines == 1,
        )
    };
    if !line_left() && !first {
        return;
    }
    tracing::info!(
        target: "display",
        instance = index,
        movie = %identity.name.as_deref().unwrap_or("none"),
        authored = %size_words(identity.authored),
        scale_mode = %mode_words(layout.mode),
        alignment = %layout.alignment.map_or_else(none, |alignment| alignment.to_string()),
        viewport = %viewport_words(layout.viewport),
        look = %look_words(layout.viewport),
        "an interface movie's view: its file, the size it was authored at, its scale mode and alignment, and its viewport in the stage's buffer"
    );
}

/// The record of the movie at `movie` among `movies`, made and numbered
/// when missing; the records start again past [`MOVIES`] movies.
fn record_of(movies: &mut HashMap<usize, Told>, movie: usize) -> &mut Told {
    if movies.len() >= MOVIES && !movies.contains_key(&movie) {
        movies.clear();
    }
    movies.entry(movie).or_insert_with(|| Told {
        index: SEEN.fetch_add(1, Ordering::Relaxed) + 1,
        ..Told::default()
    })
}

/// Whether a line is left of all the movies' lines, which is then counted.
/// The first line refused is replaced by one that says no more are told.
fn line_left() -> bool {
    let before = LINES_TOLD.fetch_add(1, Ordering::Relaxed);
    if before == LINES {
        tracing::info!(target: "display", lines = LINES, "the interface movies' views are no longer told");
    }
    before < LINES
}

/// The layout of the movie at `movie` through `movies`.
fn layout_of(movies: &InterfaceMovies, movie: usize) -> Layout {
    Layout {
        definition: pointer(movie + movies.definition),
        mode: word(movie + movies.scale_mode),
        alignment: word(movie + movies.alignment),
        viewport: viewport_at(movie + movies.viewport),
    }
}

/// The viewport's words at `at`, none where they cannot be read.
fn viewport_at(at: usize) -> Option<Viewport> {
    let mut bytes = [0_u8; 4 * VIEWPORT_WORDS];
    ravana_sys::safe::read(at, &mut bytes).then(|| {
        std::array::from_fn(|index| {
            let start = 4 * index;
            u32::from_le_bytes([
                bytes[start],
                bytes[start + 1],
                bytes[start + 2],
                bytes[start + 3],
            ])
        })
    })
}

/// The identity of the definition at `definition`: the file name and the
/// authored size its loaded data keeps.
fn identity_of(movies: &InterfaceMovies, definition: usize) -> Identity {
    let data = movies
        .data_chain
        .iter()
        .try_fold(definition, |at, &offset| pointer(at + offset));
    Identity {
        name: data.and_then(|data| file_name(movies, data)),
        authored: data.and_then(|data| authored_size(movies, data)),
    }
}

/// The file name the loaded data at `data` keeps.
fn file_name(movies: &InterfaceMovies, data: usize) -> Option<String> {
    let record = pointer(data + movies.file_name)? & !3;
    let mut length = [0_u8; 8];
    if !ravana_sys::safe::read(record, &mut length) {
        return None;
    }
    let length = u64::from_le_bytes(length) & (u64::MAX >> 1);
    let length = usize::try_from(length)
        .unwrap_or(NAME_BYTES)
        .min(NAME_BYTES);
    let mut bytes = vec![0_u8; length];
    if !ravana_sys::safe::read(record + NAME_CHARS, &mut bytes) {
        return None;
    }
    let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(length);
    let name = String::from_utf8_lossy(&bytes[..end]).into_owned();
    (!name.is_empty()).then_some(name)
}

/// The size the loaded data at `data` was authored at, from its frame.
fn authored_size(movies: &InterfaceMovies, data: usize) -> Option<[u32; 2]> {
    let side = |from: usize, to: usize| {
        let start = float(data + movies.frame + from)?;
        let end = float(data + movies.frame + to)?;
        pixels(end - start)
    };
    Some([side(0, 8)?, side(4, 12)?])
}

/// `twentieths` of a pixel as whole pixels rounded up; none outside 1 to
/// 16384.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the side is checked to lie within 1 to 16384 first"
)]
fn pixels(twentieths: f32) -> Option<u32> {
    let side = (twentieths / 20.0).ceil();
    (1.0..=16384.0).contains(&side).then_some(side as u32)
}

/// The address at `at`, none where it cannot be read or names no address
/// the game uses.
fn pointer(at: usize) -> Option<usize> {
    let mut bytes = [0_u8; 8];
    if !ravana_sys::safe::read(at, &mut bytes) {
        return None;
    }
    let value = usize::try_from(u64::from_le_bytes(bytes)).ok()?;
    (LOWEST..HIGHEST).contains(&value).then_some(value)
}

/// The four-byte word at `at`, none where it cannot be read.
fn word(at: usize) -> Option<u32> {
    let mut bytes = [0_u8; 4];
    ravana_sys::safe::read(at, &mut bytes).then_some(u32::from_le_bytes(bytes))
}

/// The float at `at`, none where it cannot be read.
fn float(at: usize) -> Option<f32> {
    word(at).map(f32::from_bits)
}

/// The word for what cannot be read.
fn none() -> String {
    String::from("none")
}

/// A scale mode's name, its number where it has none, or the word for
/// none.
fn mode_words(mode: Option<u32>) -> String {
    let Some(mode) = mode else {
        return none();
    };
    usize::try_from(mode)
        .ok()
        .and_then(|index| SCALE_MODES.get(index))
        .map_or_else(|| mode.to_string(), |name| (*name).to_owned())
}

/// A size as width by height, or the word for none.
fn size_words(size: Option<[u32; 2]>) -> String {
    size.map_or_else(none, |[width, height]| format!("{width}x{height}"))
}

/// A viewport as its left and top, its size and the buffer's size, or the
/// word for none.
fn viewport_words(viewport: Option<Viewport>) -> String {
    viewport.map_or_else(none, |words| {
        let [buffer_width, buffer_height, left, top, width, height, ..] = words;
        format!("{left},{top} {width}x{height} in {buffer_width}x{buffer_height}")
    })
}

/// A viewport's flags, scale and pixels' aspect, or the word for none.
fn look_words(viewport: Option<Viewport>) -> String {
    viewport.map_or_else(none, |words| {
        let flags = words[FLAGS_WORD];
        let scale = f32::from_bits(words[FLAGS_WORD + 1]);
        let aspect = f32::from_bits(words[FLAGS_WORD + 2]);
        format!("flags {flags:#x} scale {scale:.3} aspect {aspect:.3}")
    })
}

/// Puts the code in place of both setters in the image at `base` whose
/// executable hashes to `build`, when the build is known and its movie
/// class is as expected. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let Some(movies) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.interface_movies)
    else {
        return;
    };
    if let Some(offset) = movies.verify(base, patch::holds) {
        tracing::warn!(target: "display", offset = format_args!("{offset:#x}"), "the game's interface movie class differs from the known build's; its movies keep the whole stage and their views are not told");
        return;
    }
    if AT.set(movies).is_err() {
        return;
    }
    let hooks = [
        (scale_mode_set as *const () as usize, &SET_SCALE_MODE),
        (viewport_set as *const () as usize, &SET_VIEWPORT),
    ];
    for ((setter, function), (hook, original)) in movies.functions().into_iter().zip(hooks) {
        let placed = unsafe {
            detour::detour(
                base + function.offset,
                function.start,
                function.moved,
                hook,
                original,
            )
        };
        if let Err(error) = placed {
            tracing::warn!(target: "display", %error, setter, "an interface movie setter could not be taken over; its movies keep the whole stage and their lines are not told");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ravana_graphics::draw::canvas::bars;
    use ravana_graphics::output::fit::Place;
    use ravana_title::hooks::InterfaceMovies;

    use super::{
        Identity, LINES_A_MOVIE, Layout, Told, Viewport, boxed, identity_of, layout_of, look_words,
        mode_words, pixels, record_of, viewport_words,
    };

    /// The offsets of the known build.
    fn movies() -> InterfaceMovies {
        ravana_title::hooks::hooks(ravana_title::identity::KNOWN_BUILDS[0].blake3)
            .unwrap()
            .interface_movies
    }

    /// `bytes` written into `words` at byte `offset`.
    fn put(words: &mut [u64], offset: usize, bytes: &[u8]) {
        for (index, &byte) in bytes.iter().enumerate() {
            let at = offset + index;
            let shift = 8 * (at % 8);
            words[at / 8] = (words[at / 8] & !(0xFF << shift)) | (u64::from(byte) << shift);
        }
    }

    /// The address of `words`.
    fn address(words: &[u64]) -> usize {
        words.as_ptr().expose_provenance()
    }

    /// A movie laid out as the known build keeps one: its definition's
    /// chain leads to loaded data authored at 1920x1080 under a file name
    /// whose record pointer carries a flag.
    struct Fake {
        /// The movie.
        movie: Vec<u64>,
        /// Its definition.
        definition: Vec<u64>,
        /// The objects between the definition and the loaded data, the
        /// loaded data and the name's record.
        rest: [Vec<u64>; 4],
    }

    /// A movie named `name`, in noBorder, aligned top left, with a viewport
    /// of the whole 3840x2400 buffer.
    fn fake(movies: &InterfaceMovies, name: &[u8]) -> Fake {
        let mut record = vec![0_u64; 8];
        put(
            &mut record,
            0,
            &u64::try_from(name.len()).unwrap().to_le_bytes(),
        );
        put(&mut record, 12, name);
        let mut data = vec![0_u64; 0x80 / 8];
        put(
            &mut data,
            movies.file_name,
            &(address(&record) | 1).to_le_bytes(),
        );
        for (index, value) in [0.0_f32, 0.0, 38400.0, 21600.0].into_iter().enumerate() {
            put(&mut data, movies.frame + 4 * index, &value.to_le_bytes());
        }
        let mut third = vec![0_u64; 0x80 / 8];
        put(
            &mut third,
            movies.data_chain[2],
            &address(&data).to_le_bytes(),
        );
        let mut second = vec![0_u64; 0x80 / 8];
        put(
            &mut second,
            movies.data_chain[1],
            &address(&third).to_le_bytes(),
        );
        let mut definition = vec![0_u64; 0x80 / 8];
        put(
            &mut definition,
            movies.data_chain[0],
            &address(&second).to_le_bytes(),
        );
        let mut movie = vec![0_u64; 0x100 / 8];
        put(
            &mut movie,
            movies.definition,
            &address(&definition).to_le_bytes(),
        );
        let words: Viewport = [3840, 2400, 0, 0, 3840, 2400, 0, 0, 0, 0, 4, 0, 0];
        for (index, value) in words.into_iter().enumerate() {
            put(
                &mut movie,
                movies.viewport + 4 * index,
                &value.to_le_bytes(),
            );
        }
        put(&mut movie, movies.scale_mode, &3_u32.to_le_bytes());
        put(&mut movie, movies.alignment, &5_u32.to_le_bytes());
        Fake {
            movie,
            definition,
            rest: [second, third, data, record],
        }
    }

    /// A movie's layout and identity read back whole; without a definition
    /// the layout reads alone and the identity is none; a record keeps the
    /// identity while the definition stays, reads it again when it
    /// changes, and tells a layout once until it changes.
    #[test]
    fn reads_a_movie() {
        let movies = movies();
        let mut fake = fake(&movies, b"ui/loading_screen.gfx");
        let movie = address(&fake.movie);
        let definition = address(&fake.definition);
        let layout = layout_of(&movies, movie);
        assert_eq!(
            layout,
            Layout {
                definition: Some(definition),
                mode: Some(3),
                alignment: Some(5),
                viewport: Some([3840, 2400, 0, 0, 3840, 2400, 0, 0, 0, 0, 4, 0, 0]),
            }
        );
        let identity = Identity {
            name: Some("ui/loading_screen.gfx".to_owned()),
            authored: Some([1920, 1080]),
        };
        assert_eq!(identity_of(&movies, definition), identity);
        let mut told = HashMap::new();
        let record = record_of(&mut told, movie);
        assert_eq!(record.identity(&movies, Some(definition)), &identity);
        fake.rest[3][2] = 0;
        assert_eq!(record.identity(&movies, Some(definition)), &identity);
        assert_eq!(record.identity(&movies, None), &Identity::default());
        assert!(record.tells_layout(layout));
        assert!(!record.tells_layout(layout));
        put(&mut fake.movie, movies.definition, &0_u64.to_le_bytes());
        let alone = layout_of(&movies, movie);
        assert_eq!(alone.definition, None);
        assert_eq!((alone.mode, alone.viewport), (layout.mode, layout.viewport));
    }

    /// An ask is told once until it differs, and no movie is told more than
    /// its lines.
    #[test]
    fn tells_each_change_once() {
        let layout = |mode: u32| Layout {
            definition: Some(0x1_0000),
            mode: Some(mode),
            alignment: Some(0),
            viewport: None,
        };
        let mut record = Told::default();
        assert!(record.tells_ask(2));
        assert!(!record.tells_ask(2));
        assert!(record.tells_ask(1));
        let mut busy = Told::default();
        let told_lines = (0..2 * LINES_A_MOVIE)
            .filter(|&mode| busy.tells_layout(layout(mode)))
            .count();
        assert_eq!(told_lines, usize::try_from(LINES_A_MOVIE).unwrap());
    }

    /// The output sizes every rule is checked at: 16:9 ones, 16:10, 4:3,
    /// 21:9, 32:9, odd window sizes and a portrait window.
    const OUTPUTS: [(u32, u32); 15] = [
        (1280, 720),
        (1366, 768),
        (1600, 900),
        (1920, 1080),
        (2560, 1440),
        (3840, 2160),
        (1920, 1200),
        (2560, 1600),
        (1600, 1200),
        (2560, 1080),
        (3440, 1440),
        (3840, 1080),
        (5120, 1440),
        (1913, 1007),
        (1000, 1400),
    ];

    /// At every output size, on the stage the game is made to lay out on
    /// for it: a viewport over the whole stage in the scale mode that fills
    /// and cuts becomes the stage's centred 16:9 box, whose sides keep the
    /// console's shape to a pixel, whose margins differ by a pixel at most
    /// and which lies whole in the stage, or the whole stage where it is
    /// 16:9 within a hundredth; the bars around the box, as the movie box
    /// fills them black, cover the rest of the stage once; the viewport's
    /// other words are kept; a viewport over part of the stage is left.
    #[test]
    fn boxes_hold_at_every_output() {
        for output in OUTPUTS {
            let stage = ravana_title::output::stage(output);
            let (width, height) = stage;
            let given: Viewport = [width, height, 0, 0, width, height, 1, 2, 3, 4, 5, 6, 7];
            let Some(words) = boxed(given) else {
                let console = u64::from(width) * 2160;
                let wide = u64::from(height) * 3840;
                assert!(
                    console.abs_diff(wide) * 100 <= console.max(wide),
                    "{output:?} {stage:?}"
                );
                assert!(bars(stage, whole(stage)).is_empty(), "{output:?}");
                continue;
            };
            let [_, _, left, top, wide, high, ..] = words;
            assert_eq!(words[..2], given[..2], "{output:?}");
            assert_eq!(words[6..], given[6..], "{output:?}");
            assert!(
                left + wide <= width && top + high <= height,
                "{output:?} {words:?}"
            );
            let right = width - left - wide;
            let bottom = height - top - high;
            assert!(
                left.abs_diff(right) <= 1 && top.abs_diff(bottom) <= 1,
                "{output:?} {words:?}"
            );
            assert!(
                (left == 0 && right == 0) || (top == 0 && bottom == 0),
                "{output:?} {words:?}"
            );
            assert!(
                (u64::from(wide) * 2160).abs_diff(u64::from(high) * 3840) <= 3840,
                "{output:?} {words:?}"
            );
            let place = Place {
                left,
                top,
                width: wide,
                height: high,
            };
            let covered: u64 = bars(stage, place)
                .iter()
                .map(|bar| {
                    let across = u64::try_from(bar.right - bar.left).unwrap();
                    let down = u64::try_from(bar.bottom - bar.top).unwrap();
                    across * down
                })
                .sum();
            let total = u64::from(width) * u64::from(height);
            assert_eq!(
                covered + u64::from(wide) * u64::from(high),
                total,
                "{output:?}"
            );
            let part: Viewport = [width, height, 0, 0, width / 2, height, 0, 0, 0, 0, 0, 0, 0];
            assert_eq!(boxed(part), None, "{output:?}");
        }
    }

    /// The whole of a stage of `stage`.
    fn whole(stage: (u32, u32)) -> Place {
        Place {
            left: 0,
            top: 0,
            width: stage.0,
            height: stage.1,
        }
    }

    /// Twentieths of a pixel round up to whole pixels within 1 to 16384;
    /// the words name each scale mode and lay a viewport out.
    #[test]
    fn words_and_sizes() {
        assert_eq!(pixels(38400.0), Some(1920));
        assert_eq!(pixels(25601.0), Some(1281));
        assert_eq!(pixels(0.0), None);
        assert_eq!(pixels(f32::NAN), None);
        assert_eq!(mode_words(Some(2)), "exactFit");
        assert_eq!(mode_words(Some(3)), "noBorder");
        assert_eq!(mode_words(Some(7)), "7");
        assert_eq!(mode_words(None), "none");
        let words: Viewport = [
            3840,
            2400,
            0,
            120,
            3840,
            2160,
            0,
            0,
            0,
            0,
            4,
            1.0_f32.to_bits(),
            1.6_f32.to_bits(),
        ];
        assert_eq!(viewport_words(Some(words)), "0,120 3840x2160 in 3840x2400");
        assert_eq!(
            look_words(Some(words)),
            "flags 0x4 scale 1.000 aspect 1.600"
        );
    }
}
