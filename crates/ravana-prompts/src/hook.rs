//! Hands the game its icon movie with keys drawn in. The interface runtime
//! asks one game function, through a pointer, for the address of every
//! movie it loads; that pointer is made to lead here. When the store
//! hands a movie over in memory and it is the icon movie, a redrawn copy
//! is made once and kept; when a movie then loads it by name while the
//! keyboard and mouse are in use, the answer names the copy instead.
//! Nothing else about a request changes.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_input::device::{self, Device};
use ravana_sys::{patch, vm};

use crate::art;
use crate::font::Font;
use crate::redraw::{self, Refusal};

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

/// The game's functions, kept before the pointer is replaced.
struct Game {
    /// Its address function.
    build_url: BuildUrl,
    /// Its string setter.
    assign_text: AssignText,
}

/// The game's functions.
static GAME: OnceLock<Game> = OnceLock::new();

/// A movie the store holds and the redrawn copy of it.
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

/// The icon movie at `memory`, redrawn with the keys the menus bind;
/// `None` when it is not the icon movie or nothing could be drawn.
fn redrawn(memory: &InMemory<'_>) -> Option<&'static [u8]> {
    if !vm::readable(memory.address, memory.length) {
        return None;
    }
    let original =
        unsafe { std::slice::from_raw_parts(memory.address as *const u8, memory.length) }.to_vec();
    let font = Font::open();
    let table = ravana_input::bindings::current();
    let draw = |number: i32| {
        let font = font.as_ref()?;
        let keys = ravana_input::icon::keys(
            table,
            ravana_input::layer::Stack::Exclusive(ravana_input::layer::Layer::Menu),
            number,
            Some(ravana_input::action::Kind::Tap),
        )?;
        art::icon(font, number, &keys)
    };
    match redraw::redraw(&original, &draw) {
        Ok(drawn) => {
            tracing::info!(
                target: "prompts",
                icons = drawn.icons,
                bytes = drawn.bytes.len(),
                "keys drawn into the icon movie"
            );
            Some(Vec::leak(drawn.bytes))
        }
        Err(Refusal::NotIcons) => None,
        Err(refusal) => {
            tracing::warn!(target: "prompts", ?refusal, "the icon movie keeps its pad pictures");
            None
        }
    }
}

/// Keeps a redrawn copy of the movie at `memory` when it is the icon
/// movie, and forgets what the store held under its tag before.
fn keep(memory: &InMemory<'_>) {
    let copy = redrawn(memory);
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.retain(|kept| kept.tag != memory.tag);
    if let Some(copy) = copy {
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

/// Whether prompts show keys now: while the keyboard and mouse are in
/// use, and before any device is known unless `RAVANA_PROMPTS` asks for
/// the controller.
fn keys_shown() -> bool {
    if device::known() {
        return device::current() == Device::Keyboard;
    }
    std::env::var("RAVANA_PROMPTS").as_deref() != Ok("controller")
}

/// The game's address function, with the icon movie's address replaced
/// by its copy's while keys are shown.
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
    let Some(answer) = (unsafe { read_text(answer) }) else {
        return;
    };
    let Some(memory) = InMemory::parse(&answer) else {
        return;
    };
    if kind == HANDED_OVER {
        keep(&memory);
        return;
    }
    if !keys_shown() {
        return;
    }
    let Some(copy) = copy_of(&memory) else {
        return;
    };
    let name = unsafe { read_text(name) }.unwrap_or_else(|| "icons".to_owned());
    let text = address_text(copy, &name);
    unsafe { (game.assign_text)(out, text.as_ptr()) };
    if !SERVED.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "prompts", movie = %name, "prompts show keys");
    }
}

/// Points the game's movie address function at the hook here, for the
/// image at `base` whose executable hashes to `build`; logged and left
/// alone when the build is unknown or any of its prompt sites differ.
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
    let build_url_at = base + sites.movie_address;
    let assign_text_at = base + sites.assign_text;
    let game = Game {
        build_url: unsafe { std::mem::transmute::<usize, BuildUrl>(build_url_at) },
        assign_text: unsafe { std::mem::transmute::<usize, AssignText>(assign_text_at) },
    };
    if GAME.set(game).is_err() {
        return;
    }
    let hook: BuildUrl = build_url;
    let slot = base + sites.movie_address_slot;
    match unsafe { patch::swap_pointer(slot, base + sites.movie_address, hook as usize) } {
        Ok(()) => {
            tracing::info!(target: "prompts", "prompts follow the keys while they are in use");
        }
        Err(error) => tracing::warn!(target: "prompts", ?error, "prompts stay the game's own"),
    }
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
