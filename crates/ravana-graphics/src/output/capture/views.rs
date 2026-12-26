//! What each call of a kept frame reads, beside the order of its calls:
//! with `RAVANA_CAPTURE_TARGETS` on, as a list of a frame `RAVANA_CAPTURE`
//! keeps binds a call, its root arguments are told, tables by their first
//! slot's title handle and constants word by word, and so is every slot
//! the call's programs read: the view's kind and format, the levels or the
//! level it covers, the slices or the elements, and what it views, a
//! texture's format, size and levels with its object, or a buffer's title
//! memory at the view's first element. So the levels a pass reads and
//! writes, one table to a level, show in `frame-<process>-<frame>-calls.txt`
//! before the call that reads them.
//!
//! With `RAVANA_CAPTURE_CONSTANTS` naming constant views by title address
//! (`0x...`) or by size (`s<bytes>`), comma-separated, or `all`, a constant
//! view it names is told with its bytes as title memory holds them as the
//! call is bound, word by word, at most 4 KiB; and a call `RAVANA_CAPTURE_AT`
//! watches copies those it binds out of the fed heap's buffer on the card
//! just before it runs (`super::at`), so what the game wrote and what the
//! card read can be told apart.

use std::sync::OnceLock;

use ravana_core::switches::Text;

use super::targets::{add_op, listing, switched_on};
use crate::descriptor::view::{TitleView, placed_address};
use crate::descriptor::write::view_at;
use crate::list::state::Root;
use crate::resource::formats::element;
use crate::resource::objects::{buffer_memory_at, description_at};

/// The constant views whose bytes are told: `RAVANA_CAPTURE_CONSTANTS`.
static CONSTANTS: Text = Text::new("RAVANA_CAPTURE_CONSTANTS");

/// The most bytes of one constant view told.
pub const CONSTANT_BYTES_MOST: u32 = 4096;

/// The constant views `CONSTANTS` names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    /// Every constant view.
    all: bool,
    /// Views at these title addresses.
    addresses: Vec<u64>,
    /// Views of these sizes in bytes.
    sizes: Vec<u32>,
}

impl Named {
    /// The views `list` names: `all`, title addresses as `0x...` and sizes
    /// as `s<bytes>`, comma-separated; anything else left out.
    pub fn parse(list: &str) -> Self {
        let mut named = Self::default();
        for item in list
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
        {
            let lower = item.to_ascii_lowercase();
            if lower == "all" {
                named.all = true;
            } else if let Some(hex) = lower.strip_prefix("0x") {
                named.addresses.extend(u64::from_str_radix(hex, 16).ok());
            } else if let Some(size) = lower.strip_prefix('s') {
                named.sizes.extend(size.parse::<u32>().ok());
            }
        }
        named
    }

    /// Whether a constant view at `address` of `size` bytes is named.
    pub fn names(&self, address: u64, size: u32) -> bool {
        self.all || self.addresses.contains(&address) || self.sizes.contains(&size)
    }

    /// Whether it names nothing.
    pub fn none(&self) -> bool {
        !self.all && self.addresses.is_empty() && self.sizes.is_empty()
    }
}

/// The views [`CONSTANTS`] names, read once.
fn named() -> &'static Named {
    static NAMED: OnceLock<Named> = OnceLock::new();
    NAMED.get_or_init(|| CONSTANTS.get().map_or_else(Named::default, Named::parse))
}

/// Whether a constant view at `address` of `size` bytes has its bytes
/// told: `RAVANA_CAPTURE_CONSTANTS` names it, or the refresh trigger's
/// `constants` holds (`crate::output::refresh`).
pub fn constant_named(address: u64, size: u32) -> bool {
    if crate::output::refresh::constants() {
        return true;
    }
    let named = named();
    !named.none() && named.names(address, size)
}

/// `bytes` as little-endian words in hexadecimal, eight to a group, a
/// trailing part of a word padded with zeros.
pub fn words(bytes: &[u8]) -> String {
    bytes
        .chunks(4)
        .map(|word| {
            let mut whole = [0_u8; 4];
            whole[..word.len()].copy_from_slice(word);
            format!("{:08x}", u32::from_le_bytes(whole))
        })
        .collect::<Vec<_>>()
        .chunks(8)
        .map(|group| group.join(" "))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The bytes title memory holds of a constant view at `address` of
/// `size` bytes, at most [`CONSTANT_BYTES_MOST`], as words; what could not
/// be read reads as zeros.
fn constant_bytes(address: u64, size: u32) -> String {
    let length = size.min(CONSTANT_BYTES_MOST);
    let mut bytes = vec![0_u8; usize::try_from(length).unwrap_or(0)];
    if let Ok(source) = usize::try_from(address) {
        crate::memory::copy::read_title(source, &mut bytes);
    }
    words(&bytes)
}

/// A view's or a resource's dimension: a buffer.
const BUFFER: u32 = 1;

/// The flag of a raw buffer view.
const RAW: u32 = 1;

/// The words of a view's description, the PC's layout.
const DESCRIPTION_WORDS: usize = 10;

/// Whether a call's slots may be told at all, `RAVANA_CAPTURE_TARGETS`
/// being on: where not, [`slot`] tells nothing of any slot, so a bind
/// readying many need not ask it of each.
pub fn telling() -> bool {
    switched_on()
}

/// Adds to the order of calls of the frame being built, when it is one
/// kept with its order of calls, what the slot at title handle `handle` shows
/// as list number `list` readies it for its next call, a constant view's
/// bytes with it where `RAVANA_CAPTURE_CONSTANTS` names it; and notes a
/// constant view for the call being watched on this thread, if any.
///
/// # Safety
///
/// `handle` is 0 or twelve readable bytes.
pub unsafe fn slot(list: u64, handle: usize) {
    let frame = crate::queue::presents() + 1;
    let listed = listing(frame);
    if !listed && !super::at::watching() {
        return;
    }
    let view = unsafe { view_at(handle) };
    let constant = match view {
        Some(TitleView::Constant { address, size }) => Some((address, size)),
        _ => None,
    };
    if let Some((address, size)) = constant {
        super::at::seen_constant(address, size);
    }
    if !listed {
        return;
    }
    let shown = view.as_ref().map_or_else(|| "nothing".to_owned(), told);
    let bytes = constant
        .filter(|&(address, size)| constant_named(address, size))
        .map_or_else(String::new, |(address, size)| {
            format!(" = {}", constant_bytes(address, size))
        });
    add_op(
        frame,
        format!("list {list}   slot {handle:#x}: {shown}{bytes}"),
    );
}

/// Adds to the order of calls of the frame being built, when it is one
/// kept with its order of calls, the root arguments `roots` list number `list`
/// binds for its next call, each by its number.
pub fn roots(list: u64, roots: &[Root]) {
    let frame = crate::queue::presents() + 1;
    if !listing(frame) {
        return;
    }
    let told: Vec<String> = roots
        .iter()
        .enumerate()
        .filter_map(|(at, root)| match root {
            Root::None => None,
            Root::Table(address) => Some(format!("{at} table {address:#x}")),
            Root::Constants(words) => Some(format!(
                "{at} constants {}",
                words
                    .iter()
                    .map(|word| format!("{word:x}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )),
            Root::View(address) => Some(format!("{at} view {address:#x}")),
        })
        .collect();
    add_op(frame, format!("list {list}   roots: {}", told.join("; ")));
}

/// What `view` shows, in a line.
pub(super) fn told(view: &TitleView) -> String {
    match view {
        TitleView::Constant { address, size } => format!("constants at {address:#x}, {size} bytes"),
        TitleView::Resource {
            resource,
            description,
        } => format!(
            "shader view {}",
            of_object(*resource, description.as_ref(), false)
        ),
        TitleView::Unordered {
            resource,
            counter,
            description,
        } => {
            let counted = if *counter == 0 {
                String::new()
            } else {
                format!(", counted in {counter:#x}")
            };
            format!(
                "unordered view {}{counted}",
                of_object(*resource, description.as_ref(), true)
            )
        }
        TitleView::Placed {
            unordered,
            resource,
            view,
        } => {
            let kind = if *unordered { "unordered" } else { "shader" };
            let mut words = [0_u32; DESCRIPTION_WORDS];
            words.copy_from_slice(&view[..DESCRIPTION_WORDS]);
            let (dimension, width, height) = (resource[0], resource[4], resource[6]);
            let (depth, levels) = (resource[7] & 0xFFFF, resource[7] >> 16);
            let shape = if dimension == BUFFER {
                format!("buffer of {width} bytes")
            } else {
                format!(
                    "texture f{} {width}x{height}x{depth} levels {levels} layout {:#x}",
                    resource[8], resource[11]
                )
            };
            format!(
                "{kind} view {} of placed memory at {:#x}, {shape}",
                covers(&words, *unordered),
                placed_address(view)
            )
        }
        TitleView::PcSampler(_) | TitleView::ConsoleSampler(_) => "a sampler".to_owned(),
    }
}

/// What a view described by `words`, unordered when `unordered`, shows of
/// the resource object at `resource`: what it covers and the resource, a
/// buffer's title memory at the view's first element.
fn of_object(resource: usize, words: Option<&[u32; DESCRIPTION_WORDS]>, unordered: bool) -> String {
    if resource == 0 {
        return words.map_or_else(
            || "of nothing".to_owned(),
            |words| format!("{} of nothing", covers(words, unordered)),
        );
    }
    if let Some((address, bytes)) = unsafe { buffer_memory_at(resource) } {
        let Some(words) = words.filter(|words| words[1] == BUFFER) else {
            return format!("of buffer {resource:#x} at {address:#x}, {bytes} bytes, whole");
        };
        let (first, count, stride, flags) = elements(words, unordered);
        let size = if stride != 0 {
            u64::from(stride)
        } else if flags & RAW != 0 {
            4
        } else {
            element(words[0]).map_or(0, |(bytes, _)| bytes)
        };
        return format!(
            "f{} elements {count} from {first}, {size} bytes each, at {:#x} of buffer {resource:#x} at {address:#x}, {bytes} bytes",
            words[0],
            address.wrapping_add(first.wrapping_mul(size))
        );
    }
    let shape = unsafe { description_at(resource) }.map_or_else(
        || "an object".to_owned(),
        |title| {
            format!(
                "f{} {}x{}x{} levels {}",
                title.format, title.width, title.height, title.depth_or_array, title.mips
            )
        },
    );
    let covered = words.map_or_else(|| "whole".to_owned(), |words| covers(words, unordered));
    format!("{covered} of texture {resource:#x} {shape}")
}

/// A buffer view's first element, element count, stride and flags, from
/// its description `words`, unordered when `unordered`.
fn elements(words: &[u32; DESCRIPTION_WORDS], unordered: bool) -> (u64, u32, u32, u32) {
    let at = if unordered { 2 } else { 4 };
    let first = u64::from(words[at + 1]) << 32 | u64::from(words[at]);
    let flags = if unordered { words[8] } else { words[at + 4] };
    (first, words[at + 2], words[at + 3], flags)
}

/// What a view described by `words`, unordered when `unordered`, covers:
/// its format and dimension, then a shader view's levels from its first,
/// an unordered view's level, and the slices of an array or a volume.
pub(super) fn covers(words: &[u32; DESCRIPTION_WORDS], unordered: bool) -> String {
    let (format, dimension) = (words[0], words[1]);
    let levels = |count: u32| {
        if count == u32::MAX {
            "all".to_owned()
        } else {
            count.to_string()
        }
    };
    let part = match (unordered, dimension) {
        (_, BUFFER) => {
            let (first, count, stride, _) = elements(words, unordered);
            format!("elements {count} from {first} stride {stride}")
        }
        (false, 2 | 4 | 8 | 9) => format!("levels {} from {}", levels(words[5]), words[4]),
        (false, 3 | 5) => format!(
            "levels {} from {}, slices {} from {}",
            levels(words[5]),
            words[4],
            words[7],
            words[6]
        ),
        (false, 10) => format!(
            "levels {} from {}, cubes {} from face {}",
            levels(words[5]),
            words[4],
            words[7],
            words[6]
        ),
        (true, 2 | 4) => format!("level {}", words[2]),
        (true, 3 | 5) => format!("level {}, slices {} from {}", words[2], words[4], words[3]),
        (true, 8) => format!("level {}, depth {} from {}", words[2], words[4], words[3]),
        (_, 6 | 7) => "multisampled".to_owned(),
        _ => "of another kind".to_owned(),
    };
    format!("f{format} dimension {dimension} {part}")
}
