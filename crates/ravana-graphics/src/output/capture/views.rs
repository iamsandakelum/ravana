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

use super::targets::{add_op, listing, switched_on};
use crate::descriptor::view::{TitleView, placed_address};
use crate::descriptor::write::view_at;
use crate::list::state::Root;
use crate::resource::formats::element;
use crate::resource::objects::{buffer_memory_at, description_at};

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
/// as list number `list` readies it for its next call.
///
/// # Safety
///
/// `handle` is 0 or twelve readable bytes.
pub unsafe fn slot(list: u64, handle: usize) {
    let frame = crate::queue::presents() + 1;
    if !listing(frame) {
        return;
    }
    let shown = unsafe { view_at(handle) }.map_or_else(|| "nothing".to_owned(), |view| told(&view));
    add_op(frame, format!("list {list}   slot {handle:#x}: {shown}"));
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
