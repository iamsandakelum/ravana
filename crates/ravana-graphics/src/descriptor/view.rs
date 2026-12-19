//! The views the title makes, as the view table keeps them, and placed
//! views made alike: a placed view as the title gives it carries bytes
//! nothing reads, left as its stack held them, so nearly every one would
//! be a pattern of its own and the table would grow without end. Those
//! bytes are cleared, and a buffer view of placed buffer memory folds its
//! first element into its address, so views of one ring of buffers at
//! many offsets are one pattern.

use ravana_core::switches::{Flag, Rule};

use crate::resource::formats::element;

/// Whether placed views are made alike: `RAVANA_PLACED_NORMAL`, on unless
/// 0.
static PLACED_NORMAL: Flag = Flag::new("RAVANA_PLACED_NORMAL", Rule::OnUnlessZero);

/// A buffer, as a resource's or a view's dimension.
const BUFFER: u32 = 1;

/// The view words that hold a placed view's address.
const ADDRESS_WORDS: usize = 10;

/// The first word of a shader-resource view's union.
const RESOURCE_UNION: usize = 4;

/// The first word of an unordered-access view's union.
const UNORDERED_UNION: usize = 2;

/// The words of a view's description, the PC's layout.
const DESCRIPTION_WORDS: usize = 10;

/// The flag of a raw buffer view.
const RAW: u32 = 1;

/// A view the title made.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TitleView {
    /// A constant view.
    Constant {
        /// Its address.
        address: u64,
        /// Its bytes.
        size: u32,
    },
    /// A shader-resource view of a resource object.
    Resource {
        /// The resource; 0 for none.
        resource: usize,
        /// Its description in the PC's layout, when given.
        description: Option<[u32; DESCRIPTION_WORDS]>,
    },
    /// An unordered-access view of a resource object.
    Unordered {
        /// The resource; 0 for none.
        resource: usize,
        /// The counter's resource; 0 for none.
        counter: usize,
        /// Its description in the PC's layout, when given.
        description: Option<[u32; DESCRIPTION_WORDS]>,
    },
    /// A sampler in the PC's description.
    PcSampler([u32; 13]),
    /// A sampler in the console's description.
    ConsoleSampler([u32; 27]),
    /// A view of placed memory.
    Placed {
        /// Whether it is an unordered-access view.
        unordered: bool,
        /// The resource's description.
        resource: [u32; 14],
        /// The view's description, its address at words 10 and 11.
        view: [u32; 16],
    },
}

impl TitleView {
    /// Whether it names the resource object at `resource`, as resource or
    /// counter.
    pub fn names(&self, resource: usize) -> bool {
        match *self {
            Self::Resource {
                resource: named, ..
            } => named == resource,
            Self::Unordered {
                resource: named,
                counter,
                ..
            } => named == resource || counter == resource,
            _ => false,
        }
    }

    /// The resource objects it names, none null.
    pub fn resources(&self) -> Vec<usize> {
        let named = match *self {
            Self::Resource { resource, .. } => vec![resource],
            Self::Unordered {
                resource, counter, ..
            } => vec![resource, counter],
            _ => Vec::new(),
        };
        named
            .into_iter()
            .filter(|&resource| resource != 0)
            .collect()
    }

    /// What it shows, as the tables' census sorts views.
    pub fn shown(&self) -> Shown {
        match self {
            Self::Constant { .. } => Shown::Constant,
            Self::Unordered { .. }
            | Self::Placed {
                unordered: true, ..
            } => Shown::Written,
            Self::PcSampler(_) | Self::ConsoleSampler(_) => Shown::Sampler,
            Self::Resource {
                description: Some(description),
                ..
            } if description[1] == BUFFER => {
                if raw_or_structured(description) {
                    Shown::RawBuffer
                } else {
                    Shown::TypedBuffer
                }
            }
            Self::Resource { .. } => Shown::Texture,
            Self::Placed { resource, view, .. } if resource[0] == BUFFER && view[1] == BUFFER => {
                if raw_or_structured(view) {
                    Shown::PlacedRaw
                } else {
                    Shown::PlacedTyped
                }
            }
            Self::Placed { view, .. }
                if crate::resource::tokens::is_token(placed_address(view)) =>
            {
                Shown::Token
            }
            Self::Placed { .. } => Shown::PlacedTexture,
        }
    }

    /// The buffer a shader-resource view of a buffer reads, and its
    /// description's first ten words, the PC's layout: a resource object's
    /// described as a buffer, or placed buffer memory's from the address
    /// its description gives; none for any other view.
    pub fn buffer_read(&self) -> Option<(BufferShown, [u32; DESCRIPTION_WORDS])> {
        match self {
            Self::Resource {
                resource,
                description: Some(words),
            } if words[1] == BUFFER => Some((BufferShown::Object(*resource), *words)),
            Self::Placed {
                unordered: false,
                resource,
                view,
            } if resource[0] == BUFFER && view[1] == BUFFER => Some((
                BufferShown::Placed(placed_address(view)),
                std::array::from_fn(|at| view[at]),
            )),
            _ => None,
        }
    }

    /// The title memory, address and bytes, a shader-resource view of a
    /// buffer in placed memory read raw or as structures shows: from its
    /// first element, its elements of their stride, or of four bytes read
    /// raw; none for another view.
    pub fn placed_buffer(&self) -> Option<(u64, u64)> {
        let Self::Placed {
            unordered: false,
            resource,
            view,
        } = self
        else {
            return None;
        };
        if resource[0] != BUFFER || view[1] != BUFFER || !raw_or_structured(view) {
            return None;
        }
        let stride = u64::from(view[RESOURCE_UNION + 3]);
        let element = if stride == 0 { 4 } else { stride };
        let first = wide(view, RESOURCE_UNION).checked_mul(element)?;
        let bytes = u64::from(view[RESOURCE_UNION + 2]).checked_mul(element)?;
        Some((placed_address(view).checked_add(first)?, bytes))
    }
}

/// Where a shader-resource view of a buffer finds the memory it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferShown {
    /// The buffer object at this address, from the first byte of its
    /// memory; 0 for none.
    Object(usize),
    /// Title memory from this address.
    Placed(u64),
}

/// What a view shows, as the tables' census sorts views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// A texture of a resource object.
    Texture,
    /// A buffer of a resource object read through a format.
    TypedBuffer,
    /// A buffer of a resource object read raw or as structures.
    RawBuffer,
    /// Constants by address.
    Constant,
    /// A texture in placed memory.
    PlacedTexture,
    /// A buffer in placed memory read through a format.
    PlacedTyped,
    /// A buffer in placed memory read raw or as structures.
    PlacedRaw,
    /// A token's texture.
    Token,
    /// A view shaders write through.
    Written,
    /// A sampler.
    Sampler,
}

/// Whether the shader-resource view description `view`, of a buffer, reads
/// it raw or as structures of a stride.
fn raw_or_structured(view: &[u32]) -> bool {
    let word = |at: usize| view.get(at).copied().unwrap_or(0);
    word(RESOURCE_UNION + 3) != 0 || word(RESOURCE_UNION + 4) & RAW != 0
}

/// The address at words 10 and 11 of a placed view's description.
pub fn placed_address(view: &[u32; 16]) -> u64 {
    wide(view, ADDRESS_WORDS)
}

/// `view` with `address` at words 10 and 11.
pub fn with_address(mut view: [u32; 16], address: u64) -> [u32; 16] {
    set_wide(&mut view, ADDRESS_WORDS, address);
    view
}

/// The union words a view of `dimension` uses: a shader-resource view's,
/// or an unordered-access view's when `unordered`.
pub const fn union_used(dimension: u32, unordered: bool) -> usize {
    if unordered {
        match dimension {
            1 => 7,
            2 | 6 => 1,
            4 | 7 => 2,
            3 | 8 => 3,
            5 => 4,
            _ => 8,
        }
    } else {
        match dimension {
            1 | 3 | 10 => 5,
            2 | 8 | 9 => 3,
            4 => 4,
            6 => 1,
            7 | 11 => 2,
            _ => 6,
        }
    }
}

/// The two words at `at` and `at + 1` of `words` as one.
fn wide(words: &[u32], at: usize) -> u64 {
    let word = |index: usize| words.get(index).copied().map_or(0, u64::from);
    word(at + 1) << 32 | word(at)
}

/// Puts `value` into the two words at `at` and `at + 1` of `words`.
fn set_wide(words: &mut [u32], at: usize, value: u64) {
    if let Some(pair) = words.get_mut(at..at + 2) {
        pair[0] = u32::try_from(value & 0xFFFF_FFFF).unwrap_or(0);
        pair[1] = u32::try_from(value >> 32).unwrap_or(0);
    }
}

/// A placed view made alike, or as given with `RAVANA_PLACED_NORMAL=0`:
/// the resource description's padding cleared, the view's union words
/// past those its dimension uses cleared (and an SRV's padding word), and
/// a buffer view of placed buffer memory with its first element folded
/// into its address and the resource's width made its elements.
pub fn normalized(
    unordered: bool,
    mut resource: [u32; 14],
    mut view: [u32; 16],
) -> ([u32; 14], [u32; 16]) {
    if !PLACED_NORMAL.on() {
        return (resource, view);
    }
    resource[1] = 0;
    resource[13] = 0;
    let start = if unordered {
        UNORDERED_UNION
    } else {
        view[3] = 0;
        RESOURCE_UNION
    };
    let dimension = view[1];
    for word in view
        .iter_mut()
        .take(DESCRIPTION_WORDS)
        .skip(start + union_used(dimension, unordered))
    {
        *word = 0;
    }
    if resource[0] == BUFFER && dimension == BUFFER {
        let (count, stride) = if unordered { (4, 5) } else { (6, 7) };
        let element = if view[stride] != 0 {
            u64::from(view[stride])
        } else if view[8] & RAW != 0 {
            4
        } else {
            element(view[0]).map_or(0, |(bytes, side)| if side == 1 { bytes } else { 0 })
        };
        if element > 0 {
            let first = wide(&view, start);
            let moved = placed_address(&view).wrapping_add(first.wrapping_mul(element));
            view = with_address(view, moved);
            set_wide(&mut view, start, 0);
            set_wide(
                &mut resource,
                4,
                u64::from(view[count]).wrapping_mul(element),
            );
        }
    }
    (resource, view)
}

#[cfg(test)]
mod tests {
    use super::{BUFFER, RAW, RESOURCE_UNION, Shown, TitleView};

    /// A placed shader-resource view of a buffer at `address`, its first
    /// element `first`, `count` elements of `stride` bytes, raw where
    /// `raw`.
    fn placed(address: u64, (first, count, stride): (u64, u32, u32), raw: bool) -> TitleView {
        let mut view = [0_u32; 16];
        view[1] = BUFFER;
        view[RESOURCE_UNION] = u32::try_from(first).unwrap();
        view[RESOURCE_UNION + 2] = count;
        view[RESOURCE_UNION + 3] = stride;
        view[RESOURCE_UNION + 4] = if raw { RAW } else { 0 };
        view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
        view[11] = u32::try_from(address >> 32).unwrap();
        let mut resource = [0_u32; 14];
        resource[0] = BUFFER;
        TitleView::Placed {
            unordered: false,
            resource,
            view,
        }
    }

    /// A placed view of a buffer read raw shows its elements of four bytes
    /// from its first, one of structures its elements of their stride, and
    /// one read through a format, or one for writing, none.
    #[test]
    fn placed_buffers_show_their_bytes() {
        let raw = placed(0x10_0000, (2, 16, 0), true);
        assert_eq!(raw.shown(), Shown::PlacedRaw);
        assert_eq!(raw.placed_buffer(), Some((0x10_0008, 64)));
        let structures = placed(0x10_0000, (1, 4, 24), false);
        assert_eq!(structures.placed_buffer(), Some((0x10_0018, 96)));
        let typed = placed(0x10_0000, (0, 4, 0), false);
        assert_eq!(typed.shown(), Shown::PlacedTyped);
        assert_eq!(typed.placed_buffer(), None);
        let TitleView::Placed { resource, view, .. } = raw else {
            unreachable!("a placed view");
        };
        let written = TitleView::Placed {
            unordered: true,
            resource,
            view,
        };
        assert_eq!(written.placed_buffer(), None);
    }
}
