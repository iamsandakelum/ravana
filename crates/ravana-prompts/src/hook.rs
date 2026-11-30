//! The game's side of prompts. The interface runtime asks one game
//! function, through a pointer, for the address of every movie it loads;
//! that pointer leads here. When the store hands the icon movie over, a
//! copy with every picture of the keyboard and mouse added is made once,
//! and every movie that then loads the icon movie by name is answered with
//! the copy. The one call that draws a prompt's icons and the four places
//! that hand a widget an icon by number are sent through here too, and
//! swap each icon number for its picture's while the keyboard and mouse
//! are in use. Nothing else about a request or a call changes.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_sys::{patch, vm};

use crate::art;
use crate::catalogue::Catalogue;
use crate::font::Font;
use crate::remap::{self, remap};
use crate::splice::{self, Refusal};

/// The longest movie copied; the icon movie is about 28 KB.
const LARGEST_MOVIE: usize = 256 << 10;

/// The longest string read.
const LONGEST_TEXT: usize = 512;

/// The low bits of an interface string's pointer, which carry flags.
const FLAGS: usize = 3;

/// Where an interface string's text starts in its block.
const TEXT_AT: usize = 12;

/// The kind of request the store hands a movie over with.
const HANDED_OVER: u32 = 0;

/// The kind of request a movie loads another by name with.
const LOADED_BY_NAME: u32 = 3;

/// The icon movie's name, as movies ask for it.
const ICON_MOVIE: &str = "input_icons.gfx";

/// Where a prompt's icon list keeps its count: after its six icons.
const COUNT_AT: usize = 6;

/// The most icons a prompt's list holds.
const MOST_ICONS: usize = 6;

/// An interface string: a pointer to its block, flags in the low bits.
type UiString = usize;

/// The start of what the interface runtime passes to say which movie it
/// wants: the kind of request, then the movie's name.
#[repr(C)]
struct Location {
    /// The kind of request.
    kind: u32,
    /// Padding.
    _gap: u32,
    /// The movie's name.
    name: UiString,
}

/// The game's function that answers a movie's address.
type BuildUrl = unsafe extern "system" fn(*mut c_void, *mut UiString, *const Location);

/// The game's function that sets an interface string to C text.
type AssignText = unsafe extern "system" fn(*mut UiString, *const u8);

/// The game's function that draws a prompt's icons: a manager, the icon
/// list, then nine values passed through as they come.
type DrawIcons =
    unsafe extern "system" fn(u64, *mut i32, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64;

/// The game's function that hands a widget's slot an icon by number.
type BindIcon = unsafe extern "system" fn(u64, u64, u64) -> u64;

/// The game's functions, kept before anything leads here.
struct Game {
    /// Its address function.
    build_url: BuildUrl,
    /// Its string setter.
    assign_text: AssignText,
    /// Its icon drawer.
    draw_icons: DrawIcons,
    /// Its icon binder.
    bind_icon: BindIcon,
}

/// The game's functions.
static GAME: OnceLock<Game> = OnceLock::new();

/// A movie the store holds and the copy with keys added.
struct Held {
    /// The store's tag for it.
    tag: String,
    /// Where the store holds it.
    address: usize,
    /// Its length.
    length: usize,
    /// The copy, kept for as long as the game runs.
    copy: &'static [u8],
}

/// The icon movies the store holds, with their copies.
static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());

/// Whether a copy has been served yet.
static SERVED: AtomicBool = AtomicBool::new(false);

/// Whether a load of the icon movie went unanswered by a copy.
static MISSED: AtomicBool = AtomicBool::new(false);

/// The game's "controls changed" flag.
static FLAG: AtomicUsize = AtomicUsize::new(0);

/// The device and binding generations prompts were last rebuilt for:
/// the device's in the high half, the bindings' in the low; `u64::MAX`
/// before the first frame.
static REFRESHED_FOR: AtomicU64 = AtomicU64::new(u64::MAX);

/// When prompts were last rebuilt, in microseconds since the first frame.
static REFRESHED_AT: AtomicU64 = AtomicU64::new(0);

/// The least time between two rebuilds of the prompts.
const REFRESH_GAP_MICROS: u64 = 250_000;

/// The first frame's time.
static FIRST_FRAME: OnceLock<std::time::Instant> = OnceLock::new();

/// A movie in memory, as an address names it:
/// `memory:$<address>,<length>,<number>:<tag>`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InMemory<'a> {
    /// Where it is.
    pub(crate) address: usize,
    /// Its length.
    pub(crate) length: usize,
    /// The store's tag.
    pub(crate) tag: &'a str,
}

impl<'a> InMemory<'a> {
    /// The movie `text` names; `None` when it names none, or one too
    /// short or too long to be the icon movie.
    pub(crate) fn parse(text: &'a str) -> Option<Self> {
        let (fields, tag) = text.strip_prefix("memory:$")?.split_once(':')?;
        let mut fields = fields.split(',');
        let address = usize::from_str_radix(fields.next()?, 16).ok()?;
        let length: usize = fields.next()?.parse().ok()?;
        let wanted = (8..=LARGEST_MOVIE).contains(&length) && address != 0;
        wanted.then_some(Self {
            address,
            length,
            tag,
        })
    }
}

/// The address text naming `copy`, tagged with the name it was asked
/// for by, NUL-terminated.
pub(crate) fn address_text(copy: &[u8], name: &str) -> Vec<u8> {
    let mut text = format!(
        "memory:${:016X},{},0:ravana:{name}",
        copy.as_ptr().addr(),
        copy.len()
    )
    .into_bytes();
    text.push(0);
    text
}

/// The text of an interface string; `None` when it is empty, too long,
/// unreadable or not UTF-8.
///
/// # Safety
///
/// `string` is a live interface string no thread changes meanwhile.
unsafe fn read_text(string: UiString) -> Option<String> {
    let block = string & !FLAGS;
    if block == 0 || !vm::readable(block, TEXT_AT + 1) {
        return None;
    }
    let start = block + TEXT_AT;
    let mut bytes = Vec::with_capacity(64);
    for at in 0..LONGEST_TEXT {
        if (start + at).is_multiple_of(4096) && !vm::readable(start + at, 1) {
            return None;
        }
        let byte = unsafe { ((start + at) as *const u8).read() };
        if byte == 0 {
            return String::from_utf8(bytes)
                .ok()
                .filter(|text| !text.is_empty());
        }
        bytes.push(byte);
    }
    None
}

/// The icon movie at `memory` with every picture of the keys added, and
/// the pictures; `None` when it is not the icon movie or nothing could be
/// added.
fn spliced(memory: &InMemory<'_>) -> Option<(&'static [u8], Catalogue)> {
    if !vm::readable(memory.address, memory.length) {
        return None;
    }
    let original =
        unsafe { std::slice::from_raw_parts(memory.address as *const u8, memory.length) }.to_vec();
    let started = std::time::Instant::now();
    let font = Font::open()?;
    let table = ravana_input::bindings::current();
    let catalogue = Catalogue::new(table, &|picture| art::draw(&font, picture));
    match splice::splice(&original, &catalogue) {
        Ok(bytes) => {
            tracing::info!(
                target: "prompts",
                pictures = catalogue.len(),
                bytes = bytes.len(),
                ms = started.elapsed().as_millis(),
                "keys added to the icon movie"
            );
            Some((Vec::leak(bytes), catalogue))
        }
        Err(Refusal::NotIcons | Refusal::Spliced) => None,
        Err(refusal) => {
            tracing::warn!(target: "prompts", ?refusal, "the icon movie keeps only its controller pictures");
            None
        }
    }
}

/// Keeps a copy of the movie at `memory` with keys added when it is the
/// icon movie, and forgets what the store held under its tag before.
fn keep(memory: &InMemory<'_>) {
    let made = spliced(memory);
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.retain(|kept| kept.tag != memory.tag);
    if let Some((copy, catalogue)) = made {
        remap::keep(catalogue);
        held.push(Held {
            tag: memory.tag.to_owned(),
            address: memory.address,
            length: memory.length,
            copy,
        });
    }
}

/// The copy of the movie the store holds at `memory`.
fn copy_of(memory: &InMemory<'_>) -> Option<&'static [u8]> {
    HELD.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|kept| {
            kept.tag == memory.tag && kept.address == memory.address && kept.length == memory.length
        })
        .map(|kept| kept.copy)
}

/// Notes that a movie loaded the icon movie without keys: icons keep the
/// game's numbers from then on, as a picture's number would name nothing
/// there.
fn missed(name: &str) {
    remap::served(false);
    if !MISSED.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "prompts", movie = %name, "a movie loaded the icon movie without keys; prompts show controller buttons");
    }
}

/// The game's address function, answering loads of the icon movie with
/// its copy with keys added.
unsafe extern "system" fn build_url(
    this: *mut c_void,
    out: *mut UiString,
    location: *const Location,
) {
    let Some(game) = GAME.get() else {
        return;
    };
    unsafe { (game.build_url)(this, out, location) };
    if out.is_null() || location.is_null() {
        return;
    }
    let kind = unsafe { (*location).kind };
    let name = unsafe { (*location).name };
    if kind != HANDED_OVER && kind != LOADED_BY_NAME {
        return;
    }
    let answer = unsafe { out.read() };
    let answer = unsafe { read_text(answer) };
    let memory = answer.as_deref().and_then(InMemory::parse);
    if kind == HANDED_OVER {
        if let Some(memory) = memory {
            keep(&memory);
        }
        return;
    }
    let name = unsafe { read_text(name) }.unwrap_or_default();
    let Some(copy) = memory.as_ref().and_then(copy_of) else {
        if name.ends_with(ICON_MOVIE) {
            missed(&name);
        }
        return;
    };
    let text = address_text(copy, &name);
    unsafe { (game.assign_text)(out, text.as_ptr()) };
    if !SERVED.swap(true, Ordering::Relaxed) {
        if !MISSED.load(Ordering::Relaxed) {
            remap::served(true);
        }
        tracing::info!(target: "prompts", movie = %name, "the icon movie loads with keys added");
    }
}

/// The game's icon drawer, drawing each icon of `list` as the picture of
/// its keys while they are in use.
unsafe extern "system" fn draw_icons(
    manager: u64,
    list: *mut i32,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
    a7: u64,
    a8: u64,
    a9: u64,
    a10: u64,
    a11: u64,
) -> u64 {
    let Some(game) = GAME.get() else {
        return 0;
    };
    let mut kept = [0i32; MOST_ICONS];
    let mut count = 0;
    if !list.is_null() {
        let count_at = unsafe { list.add(COUNT_AT) };
        let stated = unsafe { count_at.read() };
        count = usize::try_from(stated).unwrap_or(0).min(MOST_ICONS);
        for (at, slot) in kept.iter_mut().enumerate().take(count) {
            let icon = unsafe { list.add(at) };
            *slot = unsafe { icon.read() };
            unsafe { icon.write(remap(*slot)) };
        }
    }
    let drawn = unsafe { (game.draw_icons)(manager, list, a3, a4, a5, a6, a7, a8, a9, a10, a11) };
    for (at, &icon) in kept.iter().enumerate().take(count) {
        let slot = unsafe { list.add(at) };
        unsafe { slot.write(icon) };
    }
    drawn
}

/// The game's icon binder, handing the widget the picture of the keys
/// while they are in use.
unsafe extern "system" fn bind_icon(widget: u64, slot: u64, icon: u64) -> u64 {
    let Some(game) = GAME.get() else {
        return 0;
    };
    let low = u32::try_from(icon & 0xFFFF_FFFF).unwrap_or(0);
    let shown = remap(low.cast_signed()).cast_unsigned();
    let passed = (icon & !0xFFFF_FFFF) | u64::from(shown);
    unsafe { (game.bind_icon)(widget, slot, passed) }
}

/// Whether the prompts should be rebuilt this frame: the device in use or
/// the bindings changed since they last were, and the last rebuild is a
/// quarter of a second old. A change inside that quarter is answered when
/// it ends.
fn refresh_due() -> bool {
    let device = ravana_input::device::generation() & 0xFFFF_FFFF;
    let bindings = ravana_input::bindings::current().generation() & 0xFFFF_FFFF;
    let now_for = (device << 32) | bindings;
    let before = REFRESHED_FOR.load(Ordering::Acquire);
    let elapsed = FIRST_FRAME.get_or_init(std::time::Instant::now).elapsed();
    let now = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
    if before == u64::MAX {
        REFRESHED_FOR.store(now_for, Ordering::Release);
        REFRESHED_AT.store(now, Ordering::Release);
        return false;
    }
    if before == now_for || now < REFRESHED_AT.load(Ordering::Acquire) + REFRESH_GAP_MICROS {
        return false;
    }
    REFRESHED_FOR.store(now_for, Ordering::Release);
    REFRESHED_AT.store(now, Ordering::Release);
    true
}

/// The game's clearing of its "controls changed" flag, first in its input
/// update each frame: the flag is set instead when the prompts should be
/// rebuilt for a new device or new bindings, as the game sets it after a
/// remap of its controls.
unsafe extern "system" fn refresh() {
    let flag = FLAG.load(Ordering::Acquire);
    if flag == 0 {
        return;
    }
    let raised = u8::from(refresh_due());
    unsafe { (flag as *mut u8).write_volatile(raised) };
}

/// Leads the game's movie address function, its icon drawer and its icon
/// binder here, for the image at `base` whose executable hashes to
/// `build`; logged and left alone when the build is unknown or any of its
/// prompt sites differ. Runs before any game thread does.
pub fn install(base: usize, build: Option<&str>) {
    let Some(sites) = build.and_then(ravana_title::sites::prompts) else {
        tracing::info!(target: "prompts", "this build is unknown to Ravana; prompts stay the game's own");
        return;
    };
    if let Some(offset) = sites.verify(base, patch::holds) {
        tracing::warn!(
            target: "prompts",
            site = format_args!("{offset:#x}"),
            "a prompt site differs from the known build; prompts stay the game's own"
        );
        return;
    }
    let game = Game {
        build_url: unsafe { std::mem::transmute::<usize, BuildUrl>(base + sites.movie_address) },
        assign_text: unsafe { std::mem::transmute::<usize, AssignText>(base + sites.assign_text) },
        draw_icons: unsafe {
            std::mem::transmute::<usize, DrawIcons>(base + sites.draw_icons.target)
        },
        bind_icon: unsafe {
            std::mem::transmute::<usize, BindIcon>(base + sites.bind_icon[0].target)
        },
    };
    if GAME.set(game).is_err() {
        return;
    }
    let hook: BuildUrl = build_url;
    let slot = base + sites.movie_address_slot;
    if let Err(error) =
        unsafe { patch::swap_pointer(slot, base + sites.movie_address, hook as usize) }
    {
        tracing::warn!(target: "prompts", ?error, "prompts stay the game's own");
        return;
    }
    FLAG.store(base + sites.controls_changed, Ordering::Release);
    let draw: DrawIcons = draw_icons;
    let bind: BindIcon = bind_icon;
    let rebuild: unsafe extern "system" fn() = refresh;
    let mut branches = vec![
        (sites.draw_icons, draw as usize),
        (sites.refresh, rebuild as usize),
    ];
    branches.extend(
        sites
            .bind_icon
            .iter()
            .map(|branch| (*branch, bind as usize)),
    );
    for (branch, replacement) in branches {
        let site = base + branch.site;
        let expected = base + branch.target;
        if let Err(error) = unsafe { patch::retarget(site, expected, replacement) } {
            tracing::warn!(
                target: "prompts",
                ?error,
                site = format_args!("{:#x}", branch.site),
                "a prompt site was not taken; its prompts stay the game's own"
            );
        }
    }
    tracing::info!(target: "prompts", "prompts follow the keys while they are in use");
}

#[cfg(test)]
mod tests {
    use super::{InMemory, address_text};

    /// A movie in memory is read from its address text, and anything else
    /// or a movie of an unlikely length is not.
    #[test]
    fn reads_memory_addresses() {
        assert_eq!(
            InMemory::parse("memory:$00000000DEADBEEF,300,0:tag"),
            Some(InMemory {
                address: 0xDEAD_BEEF,
                length: 300,
                tag: "tag",
            })
        );
        for text in [
            "disk:/a/movie",
            "memory:$0,300,0:tag",
            "memory:$DEADBEEF,7,0:tag",
            "memory:$DEADBEEF,ten,0:tag",
            "memory:$DEADBEEF,300,0",
            "memory:$XYZ,300,0:tag",
            "memory:$DEADBEEF,999999999,0:tag",
        ] {
            assert_eq!(InMemory::parse(text), None, "{text}");
        }
    }

    /// Our address text names our copy and parses back to it.
    #[test]
    fn our_text_names_our_copy() {
        let copy = [1u8; 40];
        let text = address_text(&copy, "input_icons.gfx");
        assert_eq!(text.last(), Some(&0));
        let text = std::str::from_utf8(&text[..text.len() - 1]).unwrap();
        assert_eq!(
            InMemory::parse(text),
            Some(InMemory {
                address: copy.as_ptr().addr(),
                length: 40,
                tag: "ravana:input_icons.gfx",
            })
        );
    }
}
