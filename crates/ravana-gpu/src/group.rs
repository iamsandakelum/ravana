//! View groups and the T#s that name them. A shader-resource or
//! unordered-access view of a texture becomes a group of PC views in the
//! shader-visible heap, made once per texture and description: the array
//! form of the view's kind at the group's first index, because translated
//! programs annotate the kind from the instruction, and for cubes the
//! faces as a 2D array next to it, for loads. The 32-byte T# Ravana writes
//! names the group in its last word and the view's numeric class and
//! whether it is writable in bits 27..25 of word 6, where translated
//! programs read them; the hardware fields elsewhere describe the view as
//! the console's would.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE1D, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_UNORDERED_ACCESS_VIEW_DESC,
};

/// The tag Ravana puts in the top nibble of word 6 of its T#s.
const TAG: u32 = 0xA;

/// The identity component mapping of a shader-resource view.
const IDENTITY: u32 = 0x1688;

/// DXGI formats of unsigned integers, whose views are class 1.
const UNSIGNED: [u32; 13] = [3, 7, 12, 17, 22, 25, 30, 36, 42, 47, 50, 57, 62];

/// DXGI formats of signed integers, whose views are class 2.
const SIGNED: [u32; 10] = [4, 8, 14, 18, 32, 38, 43, 52, 59, 64];

/// Depth formats and the format shaders read their depth through.
const DEPTH_READS: [(u32, u32); 5] = [(20, 21), (40, 41), (45, 46), (55, 56), (19, 21)];

/// Stencil formats, read through plane 1 of their texture.
const STENCIL_READS: [u32; 2] = [22, 47];

/// Shader-resource and unordered-access view dimensions.
mod dimension {
    /// A 1D texture.
    pub(super) const TEXTURE_1D: u32 = 2;
    /// A 1D texture array.
    pub(super) const TEXTURE_1D_ARRAY: u32 = 3;
    /// A 2D texture.
    pub(super) const TEXTURE_2D: u32 = 4;
    /// A 2D texture array.
    pub(super) const TEXTURE_2D_ARRAY: u32 = 5;
    /// A multisampled 2D texture.
    pub(super) const TEXTURE_2D_MS: u32 = 6;
    /// A multisampled 2D texture array.
    pub(super) const TEXTURE_2D_MS_ARRAY: u32 = 7;
    /// A 3D texture.
    pub(super) const TEXTURE_3D: u32 = 8;
    /// A cube, for shader resources.
    pub(super) const TEXTURE_CUBE: u32 = 9;
    /// A cube array, for shader resources.
    pub(super) const TEXTURE_CUBE_ARRAY: u32 = 10;
}

/// The console's image resource types, in word 3 of a T#.
mod image_type {
    /// A 1D texture.
    pub(super) const TEXTURE_1D: u32 = 8;
    /// A 2D texture.
    pub(super) const TEXTURE_2D: u32 = 9;
    /// A 3D texture.
    pub(super) const TEXTURE_3D: u32 = 10;
    /// A cube.
    pub(super) const CUBE: u32 = 11;
    /// A 1D texture array.
    pub(super) const TEXTURE_1D_ARRAY: u32 = 12;
    /// A 2D texture array.
    pub(super) const TEXTURE_2D_ARRAY: u32 = 13;
    /// A multisampled 2D texture.
    pub(super) const TEXTURE_2D_MS: u32 = 14;
    /// A multisampled 2D texture array.
    pub(super) const TEXTURE_2D_MS_ARRAY: u32 = 15;
}

/// The numeric class of views of DXGI format `format`: 1 for unsigned
/// integers, 2 for signed integers, 0 for the rest.
pub(crate) fn class(format: u32) -> u32 {
    if UNSIGNED.contains(&format) {
        1
    } else if SIGNED.contains(&format) {
        2
    } else {
        0
    }
}

/// The format a shader reads a texture of `format` through: depth formats
/// through their colour form, the rest as they are.
pub(crate) fn readable(format: u32) -> u32 {
    DEPTH_READS
        .iter()
        .find(|&&(depth, _)| depth == format)
        .map_or(format, |&(_, read)| read)
}

/// The plane a view of `format` reads: 1 for stencil formats.
pub(crate) fn plane(format: u32) -> u32 {
    u32::from(STENCIL_READS.contains(&format))
}

/// What a group's first view shows of its texture, from a console view
/// description: the levels and slices, and whether it is a cube.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shape {
    /// The console view dimension.
    pub(crate) dimension: u32,
    /// The first level shown.
    pub(crate) mip: u32,
    /// Levels shown, `u32::MAX` for all from the first.
    pub(crate) levels: u32,
    /// The first slice, or face of a cube array.
    pub(crate) first: u32,
    /// Slices shown, cubes for a cube array.
    pub(crate) slices: u32,
    /// The plane shown.
    pub(crate) plane: u32,
    /// The lowest level the view samples, as the bits of an `f32`.
    pub(crate) min_lod: u32,
}

/// What makes a group: the view's shape, its PC format and component
/// mapping, and whether it is writable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Key {
    /// The view's shape.
    pub(crate) shape: Shape,
    /// The PC format of its views.
    pub(crate) format: u32,
    /// The component mapping.
    pub(crate) mapping: u32,
    /// Whether it is writable.
    pub(crate) writable: bool,
}

/// The first slot of the groups of views of nothing, one per kind of group,
/// which T#s of nothing name.
pub(crate) const NULL_GROUPS: u32 = 2;

/// The views of the groups of nothing from [`NULL_GROUPS`] on, and whether
/// each is writable: 2D, cube and its faces, 3D, 1D and multisampled read
/// views, then 2D, 3D and 1D written views.
pub(crate) const NULL_VIEWS: [([u32; 10], bool); 9] = [
    ([28, 5, 0x1688, 0, 0, 1, 0, 1, 0, 0], false),
    ([28, 10, 0x1688, 0, 0, 1, 0, 1, 0, 0], false),
    ([28, 5, 0x1688, 0, 0, 1, 0, 6, 0, 0], false),
    ([28, 8, 0x1688, 0, 0, 1, 0, 0, 0, 0], false),
    ([28, 3, 0x1688, 0, 0, 1, 0, 1, 0, 0], false),
    ([28, 7, 0x1688, 0, 0, 1, 0, 0, 0, 0], false),
    ([42, 5, 0, 0, 1, 0, 0, 0, 0, 0], true),
    ([42, 8, 0, 0, 1, 0, 0, 0, 0, 0], true),
    ([42, 3, 0, 0, 1, 0, 0, 0, 0, 0], true),
];

/// The group of views of nothing a view of console `dimension` names,
/// writable or not.
pub(crate) const fn null_group(dimension: u32, writable: bool) -> u32 {
    let offset = match (writable, dimension) {
        (true, dimension::TEXTURE_3D) => 7,
        (true, dimension::TEXTURE_1D | dimension::TEXTURE_1D_ARRAY) => 8,
        (true, _) => 6,
        (false, dimension::TEXTURE_CUBE | dimension::TEXTURE_CUBE_ARRAY) => 1,
        (false, dimension::TEXTURE_3D) => 3,
        (false, dimension::TEXTURE_1D | dimension::TEXTURE_1D_ARRAY) => 4,
        (false, dimension::TEXTURE_2D_MS | dimension::TEXTURE_2D_MS_ARRAY) => 5,
        (false, _) => 0,
    };
    NULL_GROUPS + offset
}

/// Writes views of nothing over `slots`, the group `key` named, so that a
/// copy of its T# the game still holds reads nothing once the texture is
/// gone, not freed memory.
pub(crate) fn empty(key: Key, slots: &std::ops::Range<u32>) {
    let Some(views) = crate::title::title().views() else {
        return;
    };
    let first = null_group(key.shape.dimension, key.writable) - NULL_GROUPS;
    for (index, at) in slots.clone().zip(first..) {
        let Some(&(words, writable)) = usize::try_from(at).ok().and_then(|at| NULL_VIEWS.get(at))
        else {
            continue;
        };
        if writable {
            views.unordered(index, None, &unordered_access_desc(words));
        } else {
            views.shader_resource(index, None, &shader_resource_desc(words));
        }
    }
}

/// The group a T# Ravana wrote names, and whether its view is writable;
/// `None` for the words of anything else.
pub(crate) const fn named(words: &[u32; 8]) -> Option<(u32, bool)> {
    if words[6] >> 28 != TAG {
        return None;
    }
    Some((words[7], (words[6] >> 27) & 1 != 0))
}

/// The numeric class of the view a T# Ravana wrote names, as [`words`]
/// puts it: 0 for float, 1 for unsigned and 2 for signed integers.
pub(crate) const fn class_of(words: &[u32; 8]) -> u32 {
    (words[6] >> 25) & 3
}

/// The width and height of the first level of the texture a T# Ravana
/// wrote describes, as [`words`] puts them.
pub(crate) const fn extent(words: &[u32; 8]) -> [u32; 2] {
    let width = (words[1] >> 30) | (words[2] & 0xFFF) << 2;
    let height = (words[2] >> 14) & 0x3FFF;
    [width + 1, height + 1]
}

/// The T# of a view of nothing of console `dimension`, writable or not: it
/// names the matching group of views of nothing.
pub(crate) const fn null_words(dimension: u32, writable: bool) -> [u32; 8] {
    let writes = if writable { 1 } else { 0 };
    [
        0,
        0,
        0,
        0,
        0,
        0,
        TAG << 28 | writes << 27,
        null_group(dimension, writable),
    ]
}

/// The description, as the game would give it, of the view D3D12 makes of
/// all of texture `texture` when it is given none, writable or not.
pub(crate) fn default_view(texture: &D3D12_RESOURCE_DESC, writable: bool) -> [u32; 10] {
    let layers = u32::from(texture.DepthOrArraySize).max(1);
    let all = u32::MAX;
    let (kind, union): (u32, [u32; 6]) = if texture.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D
    {
        if writable {
            (dimension::TEXTURE_3D, [0, 0, all, 0, 0, 0])
        } else {
            (dimension::TEXTURE_3D, [0, all, 0, 0, 0, 0])
        }
    } else if texture.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D {
        if writable {
            (dimension::TEXTURE_1D_ARRAY, [0, 0, layers, 0, 0, 0])
        } else {
            (dimension::TEXTURE_1D_ARRAY, [0, all, 0, layers, 0, 0])
        }
    } else if texture.SampleDesc.Count > 1 {
        (dimension::TEXTURE_2D_MS_ARRAY, [0, layers, 0, 0, 0, 0])
    } else if writable {
        (dimension::TEXTURE_2D_ARRAY, [0, 0, layers, 0, 0, 0])
    } else {
        (dimension::TEXTURE_2D_ARRAY, [0, all, 0, layers, 0, 0])
    };
    if writable {
        [0, kind, union[0], union[1], union[2], union[3], 0, 0, 0, 0]
    } else {
        [
            0, kind, IDENTITY, 0, union[0], union[1], union[2], union[3], union[4], union[5],
        ]
    }
}

impl Shape {
    /// The shape of shader-resource description `desc` (10 words, as the
    /// game gives it) of a texture of `layers` slices.
    pub(crate) fn of_shader_resource(desc: &[u32; 10], layers: u32) -> Option<Self> {
        let union = &desc[4..];
        let (mip, levels, first, slices, plane, min_lod) = match desc[1] {
            dimension::TEXTURE_1D | dimension::TEXTURE_3D | dimension::TEXTURE_CUBE => {
                (union[0], union[1], 0, 1, 0, union[2])
            }
            dimension::TEXTURE_1D_ARRAY | dimension::TEXTURE_CUBE_ARRAY => {
                (union[0], union[1], union[2], union[3], 0, union[4])
            }
            dimension::TEXTURE_2D => (union[0], union[1], 0, 1, union[2], union[3]),
            dimension::TEXTURE_2D_ARRAY => {
                (union[0], union[1], union[2], union[3], union[4], union[5])
            }
            dimension::TEXTURE_2D_MS => (0, 1, 0, 1, 0, 0),
            dimension::TEXTURE_2D_MS_ARRAY => (0, 1, union[0], union[1], 0, 0),
            _ => return None,
        };
        let slices = if slices == u32::MAX {
            layers.saturating_sub(first)
        } else {
            slices
        };
        Some(Self {
            dimension: desc[1],
            mip,
            levels,
            first,
            slices,
            plane,
            min_lod,
        })
    }

    /// The shape of unordered-access description `desc` (10 words, as the
    /// game gives it) of a texture of `layers` slices; a volume's slices
    /// stay as given, all of them being the card's own default.
    pub(crate) fn of_unordered_access(desc: &[u32; 10], layers: u32) -> Option<Self> {
        let union = &desc[2..];
        let (mip, first, slices, plane) = match desc[1] {
            dimension::TEXTURE_1D => (union[0], 0, 1, 0),
            dimension::TEXTURE_1D_ARRAY | dimension::TEXTURE_3D => {
                (union[0], union[1], union[2], 0)
            }
            dimension::TEXTURE_2D => (union[0], 0, 1, union[1]),
            dimension::TEXTURE_2D_ARRAY => (union[0], union[1], union[2], union[3]),
            _ => return None,
        };
        let slices = if slices == u32::MAX && desc[1] != dimension::TEXTURE_3D {
            layers.saturating_sub(first)
        } else {
            slices
        };
        Some(Self {
            dimension: desc[1],
            mip,
            levels: 1,
            first,
            slices,
            plane,
            min_lod: 0,
        })
    }

    /// Whether the view is of cubes.
    pub(crate) const fn cube(&self) -> bool {
        matches!(
            self.dimension,
            dimension::TEXTURE_CUBE | dimension::TEXTURE_CUBE_ARRAY
        )
    }

    /// The console image type of the view.
    const fn image_type(&self) -> u32 {
        match self.dimension {
            dimension::TEXTURE_1D => image_type::TEXTURE_1D,
            dimension::TEXTURE_1D_ARRAY => image_type::TEXTURE_1D_ARRAY,
            dimension::TEXTURE_2D => image_type::TEXTURE_2D,
            dimension::TEXTURE_2D_MS => image_type::TEXTURE_2D_MS,
            dimension::TEXTURE_2D_MS_ARRAY => image_type::TEXTURE_2D_MS_ARRAY,
            dimension::TEXTURE_3D => image_type::TEXTURE_3D,
            dimension::TEXTURE_CUBE | dimension::TEXTURE_CUBE_ARRAY => image_type::CUBE,
            _ => image_type::TEXTURE_2D_ARRAY,
        }
    }
}

/// The words of the shader-resource views of a group for `shape` of a
/// texture in `format` with component `mapping`: the array form of its
/// kind, and for cubes the faces as a 2D array after it. Each is the 10
/// words of a PC description.
pub(crate) fn shader_resource_views(shape: &Shape, format: u32, mapping: u32) -> Vec<[u32; 10]> {
    let head = |kind: u32| [format, kind, mapping, 0];
    let with = |kind: u32, union: [u32; 6]| -> [u32; 10] {
        let [a, b, c, d] = head(kind);
        [
            a, b, c, d, union[0], union[1], union[2], union[3], union[4], union[5],
        ]
    };
    let slices = shape.slices.max(1);
    let clamp = shape.min_lod;
    match shape.dimension {
        dimension::TEXTURE_1D | dimension::TEXTURE_1D_ARRAY => vec![with(
            dimension::TEXTURE_1D_ARRAY,
            [shape.mip, shape.levels, shape.first, slices, clamp, 0],
        )],
        dimension::TEXTURE_2D_MS | dimension::TEXTURE_2D_MS_ARRAY => {
            vec![with(
                dimension::TEXTURE_2D_MS_ARRAY,
                [shape.first, slices, 0, 0, 0, 0],
            )]
        }
        dimension::TEXTURE_3D => vec![with(
            dimension::TEXTURE_3D,
            [shape.mip, shape.levels, clamp, 0, 0, 0],
        )],
        dimension::TEXTURE_CUBE | dimension::TEXTURE_CUBE_ARRAY => {
            let cubes = if shape.dimension == dimension::TEXTURE_CUBE {
                1
            } else {
                slices
            };
            vec![
                with(
                    dimension::TEXTURE_CUBE_ARRAY,
                    [shape.mip, shape.levels, shape.first, cubes, clamp, 0],
                ),
                with(
                    dimension::TEXTURE_2D_ARRAY,
                    [shape.mip, shape.levels, shape.first, 6 * cubes, 0, clamp],
                ),
            ]
        }
        _ => vec![with(
            dimension::TEXTURE_2D_ARRAY,
            [
                shape.mip,
                shape.levels,
                shape.first,
                slices,
                shape.plane,
                clamp,
            ],
        )],
    }
}

/// The words of the unordered-access view of a group for `shape` in
/// `format`: the array form of its kind, a 3D texture's slices as depth.
pub(crate) fn unordered_access_view(shape: &Shape, format: u32) -> [u32; 10] {
    let slices = shape.slices.max(1);
    let (kind, union) = match shape.dimension {
        dimension::TEXTURE_1D | dimension::TEXTURE_1D_ARRAY => (
            dimension::TEXTURE_1D_ARRAY,
            [shape.mip, shape.first, slices, 0],
        ),
        dimension::TEXTURE_3D => (dimension::TEXTURE_3D, [shape.mip, shape.first, slices, 0]),
        _ => (
            dimension::TEXTURE_2D_ARRAY,
            [shape.mip, shape.first, slices, shape.plane],
        ),
    };
    [
        format, kind, union[0], union[1], union[2], union[3], 0, 0, 0, 0,
    ]
}

/// The console channel selection of a view's component `mapping`.
fn channel_selection(mapping: u32) -> u32 {
    (0..4).fold(0, |selection, channel| {
        let source = (mapping >> (3 * channel)) & 7;
        let code = match source {
            0..=3 => 4 + source,
            5 => 1,
            _ => 0,
        };
        selection | code << (3 * channel)
    })
}

/// The T# of group `group` for `shape` of `texture` at title address
/// `address`, in view `format` with component `mapping`, writable or not.
pub(crate) fn words(
    group: u32,
    texture: &D3D12_RESOURCE_DESC,
    shape: &Shape,
    address: u64,
    [format, mapping]: [u32; 2],
    writable: bool,
) -> [u32; 8] {
    let width = u32::try_from(texture.Width).unwrap_or(u32::MAX).max(1) - 1;
    let height = texture.Height.max(1) - 1;
    let all_levels = u32::from(texture.MipLevels).max(1);
    let last_level = if shape.levels == u32::MAX {
        all_levels - 1
    } else {
        (shape.mip + shape.levels.max(1) - 1).min(all_levels - 1)
    };
    let volume = texture.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
    let depth = if volume {
        u32::from(texture.DepthOrArraySize).max(1) - 1
    } else {
        let faces = if shape.cube() { 6 } else { 1 };
        (shape.first + shape.slices.max(1) * faces).saturating_sub(1)
    };
    [
        u32::try_from((address >> 8) & 0xFFFF_FFFF).unwrap_or(0),
        u32::try_from((address >> 40) & 0xFF).unwrap_or(0) | (width & 3) << 30,
        (width >> 2) & 0xFFF | (height & 0x3FFF) << 14 | 1 << 31,
        channel_selection(mapping)
            | (shape.mip & 0xF) << 12
            | (last_level & 0xF) << 16
            | shape.image_type() << 28,
        (depth & 0x1FFF) | (shape.first & 0x1FFF) << 16,
        (all_levels - 1) << 4 | 4 << 20,
        TAG << 28 | u32::from(writable) << 27 | class(format) << 25,
        group,
    ]
}

/// Typeless formats of two planes, depth and stencil, whose views may show
/// plane 1.
const TWO_PLANES: [u32; 2] = [19, 44];

/// Why a view cannot be made of a PC texture as the card would take it, or
/// `None` when it can: `texture` is the PC texture, `format` the view's PC
/// format, `family` the typeless format of a format's family, and `typed`
/// whether the card writes a format through typed views.
pub(crate) fn unfit(
    texture: &D3D12_RESOURCE_DESC,
    shape: &Shape,
    format: u32,
    writable: bool,
    family: impl Fn(u32) -> Option<u32>,
    typed: impl Fn(u32) -> bool,
) -> Option<&'static str> {
    let flags = texture.Flags.0;
    let own = u32::try_from(texture.Format.0).unwrap_or(0);
    if writable && flags & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 == 0 {
        return Some("a written view of a texture shaders never write");
    }
    if !writable && flags & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE.0 != 0 {
        return Some("a read view of a texture shaders never read");
    }
    if writable && !typed(format) {
        return Some("a written view in a format the card cannot write");
    }
    if format != own && family(format) != Some(own) {
        return Some("a view format outside the texture's family");
    }
    let wanted = match shape.dimension {
        dimension::TEXTURE_1D | dimension::TEXTURE_1D_ARRAY => D3D12_RESOURCE_DIMENSION_TEXTURE1D,
        dimension::TEXTURE_3D => D3D12_RESOURCE_DIMENSION_TEXTURE3D,
        _ => D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    };
    if texture.Dimension != wanted {
        return Some("a view of another dimension than the texture's");
    }
    let multisampled = matches!(
        shape.dimension,
        dimension::TEXTURE_2D_MS | dimension::TEXTURE_2D_MS_ARRAY
    );
    if multisampled != (texture.SampleDesc.Count > 1) {
        return Some("a view that does not match the texture's samples");
    }
    let mips = u32::from(texture.MipLevels).max(1);
    let levels_fit = shape.levels == u32::MAX
        || (shape.levels >= 1
            && shape
                .mip
                .checked_add(shape.levels)
                .is_some_and(|end| end <= mips));
    if shape.mip >= mips || !levels_fit {
        return Some("a view of levels the texture does not have");
    }
    let layers = u32::from(texture.DepthOrArraySize).max(1);
    let faces = if shape.cube() { 6 } else { 1 };
    let slices_fit = wanted == D3D12_RESOURCE_DIMENSION_TEXTURE3D
        || (shape.slices >= 1
            && shape
                .slices
                .checked_mul(faces)
                .and_then(|count| count.checked_add(shape.first))
                .is_some_and(|end| end <= layers));
    if !slices_fit {
        return Some("a view of slices the texture does not have");
    }
    if shape.plane > u32::from(TWO_PLANES.contains(&own)) {
        return Some("a view of a plane the texture does not have");
    }
    None
}

/// The format a writable view of `format` takes: pairs of 32-bit values as
/// unsigned integers, the form 64-bit image atomics need; the rest as they
/// are.
pub(crate) const fn writable(format: u32) -> u32 {
    if matches!(format, 15 | 16 | 18) {
        17
    } else {
        format
    }
}

/// The PC shader-resource view description of view words `words`, which
/// are laid out as the description is.
pub(crate) fn shader_resource_desc(words: [u32; 10]) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    unsafe { std::mem::transmute::<[u32; 10], D3D12_SHADER_RESOURCE_VIEW_DESC>(words) }
}

/// The PC unordered-access view description of view words `words`, which
/// are laid out as the description is.
pub(crate) fn unordered_access_desc(words: [u32; 10]) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    unsafe { std::mem::transmute::<[u32; 10], D3D12_UNORDERED_ACCESS_VIEW_DESC>(words) }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    };

    use windows::Win32::Graphics::Direct3D12::{
        D3D12_SRV_DIMENSION_TEXTURE2DARRAY, D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32G32_UINT,
    };

    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R32_TYPELESS,
    };

    use super::{
        Shape, class, readable, shader_resource_desc, shader_resource_views, unfit,
        unordered_access_desc, unordered_access_view, words, writable,
    };

    /// A 2D texture description of `width` by `height`, `layers` slices
    /// and `mips` levels.
    fn texture(width: u64, height: u32, layers: u16, mips: u16) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: layers,
            MipLevels: mips,
            ..Default::default()
        }
    }

    /// Views of every kind become the array form; cubes add their faces.
    #[test]
    fn makes_array_views() {
        let two_d = Shape::of_shader_resource(&[28, 4, 0x1688, 0, 2, 3, 0, 0, 0, 0], 1).unwrap();
        let views = shader_resource_views(&two_d, 28, 0x1688);
        assert_eq!(views, vec![[28, 5, 0x1688, 0, 2, 3, 0, 1, 0, 0]]);
        let cube =
            Shape::of_shader_resource(&[10, 9, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0], 6).unwrap();
        let views = shader_resource_views(&cube, 10, 0x1688);
        assert_eq!(views.len(), 2);
        assert_eq!(views[0][1], 10);
        assert_eq!(views[1][1], 5);
        assert_eq!(views[1][7], 6);
        let all = Shape::of_unordered_access(&[42, 5, 1, 2, u32::MAX, 0, 0, 0, 0, 0], 8).unwrap();
        assert_eq!(
            unordered_access_view(&all, 42),
            [42, 5, 1, 2, 6, 0, 0, 0, 0, 0]
        );
    }

    /// The T# carries the group, the class and writability where programs
    /// read them, and the texture's size where the console has it.
    #[test]
    fn writes_what_programs_read() {
        let shape = Shape::of_shader_resource(&[42, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0], 1).unwrap();
        let t = words(
            77,
            &texture(1920, 1080, 1, 1),
            &shape,
            0x12_3456_7800,
            [42, 0x1688],
            true,
        );
        assert_eq!(t[7], 77);
        assert_eq!((t[6] >> 25) & 7, 4 | 1);
        assert_eq!(t[6] >> 28, 0xA);
        let width = ((t[1] >> 30) | (t[2] & 0xFFF) << 2) + 1;
        let height = ((t[2] >> 14) & 0x3FFF) + 1;
        assert_eq!((width, height), (1920, 1080));
        assert_eq!(t[3] & 0xFFF, 0xFAC);
        assert_eq!(class(43), 2);
        assert_eq!(class(41), 0);
        assert_eq!(readable(40), 41);
    }

    /// The family of `format` among the few the tests use.
    fn family(format: u32) -> Option<u32> {
        match format {
            28 | 29 => Some(27),
            40..=43 => Some(39),
            _ => None,
        }
    }

    /// T#s of nothing name a group of views of nothing of their kind, and
    /// a default view shows the whole texture.
    #[test]
    fn names_views_of_nothing_and_defaults() {
        use super::{NULL_GROUPS, NULL_VIEWS, default_view, null_group, null_words};
        assert_eq!(null_group(4, false), NULL_GROUPS);
        assert_eq!(null_group(10, false), NULL_GROUPS + 1);
        assert_eq!(NULL_VIEWS[1].0[1], 10);
        assert_eq!(NULL_VIEWS[2].0[7], 6);
        assert_eq!(
            NULL_VIEWS[usize::try_from(null_group(8, true) - NULL_GROUPS).unwrap()].0[1],
            8
        );
        assert!(NULL_VIEWS[usize::try_from(null_group(5, true) - NULL_GROUPS).unwrap()].1);
        let words = null_words(4, true);
        assert_eq!(words[7], null_group(4, true));
        assert_eq!(words[6] >> 27, 0xA << 1 | 1);
        let whole = default_view(&texture(64, 64, 3, 5), false);
        let shape = Shape::of_shader_resource(&whole, 3).unwrap();
        assert_eq!((shape.levels, shape.first, shape.slices), (u32::MAX, 0, 3));
        let written = default_view(&texture(64, 64, 3, 5), true);
        let shape = Shape::of_unordered_access(&written, 3).unwrap();
        assert_eq!((shape.mip, shape.slices), (0, 3));
    }

    /// Views are checked against the PC texture as the card would.
    #[test]
    fn refuses_views_the_card_would_not_take() {
        let mut colour = texture(64, 64, 1, 4);
        colour.Format = DXGI_FORMAT_R8G8B8A8_TYPELESS;
        let read =
            Shape::of_shader_resource(&[28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0], 1).unwrap();
        assert_eq!(unfit(&colour, &read, 28, false, family, |_| true), None);
        assert!(unfit(&colour, &read, 41, false, family, |_| true).is_some());
        let deep = Shape::of_shader_resource(&[28, 4, 0x1688, 0, 2, 3, 0, 0, 0, 0], 1).unwrap();
        assert!(unfit(&colour, &deep, 28, false, family, |_| true).is_some());
        let written = Shape::of_unordered_access(&[28, 4, 0, 0, 0, 0, 0, 0, 0, 0], 1).unwrap();
        assert!(unfit(&colour, &written, 28, true, family, |_| true).is_some());
        colour.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        assert_eq!(unfit(&colour, &written, 28, true, family, |_| true), None);
        assert!(unfit(&colour, &written, 29, true, family, |format| format != 29).is_some());
        let mut depth = texture(64, 64, 1, 1);
        depth.Format = DXGI_FORMAT_R32_TYPELESS;
        depth.Flags = D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE;
        let plain = Shape::of_shader_resource(&[41, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0], 1).unwrap();
        assert!(unfit(&depth, &plain, 41, false, family, |_| true).is_some());
        let cube = Shape::of_shader_resource(&[28, 9, 0x1688, 0, 0, 1, 0, 0, 0, 0], 1).unwrap();
        assert!(unfit(&colour, &cube, 28, false, family, |_| true).is_some());
    }

    /// View words become PC descriptions field by field, and writable pairs
    /// of 32-bit values become unsigned integers.
    #[test]
    fn describes_views_for_the_card() {
        let srv = shader_resource_desc([28, 5, 0x1688, 0, 2, 3, 4, 5, 0, 0]);
        assert_eq!(srv.Format, DXGI_FORMAT_R8G8B8A8_UNORM);
        assert_eq!(srv.ViewDimension, D3D12_SRV_DIMENSION_TEXTURE2DARRAY);
        assert_eq!(srv.Shader4ComponentMapping, 0x1688);
        let array = unsafe { srv.Anonymous.Texture2DArray };
        assert_eq!(
            (
                array.MostDetailedMip,
                array.MipLevels,
                array.FirstArraySlice,
                array.ArraySize
            ),
            (2, 3, 4, 5)
        );
        assert!(array.ResourceMinLODClamp.abs() < f32::EPSILON);
        let uav = unordered_access_desc([17, 5, 1, 2, 6, 0, 0, 0, 0, 0]);
        assert_eq!(uav.Format, DXGI_FORMAT_R32G32_UINT);
        assert_eq!(uav.ViewDimension, D3D12_UAV_DIMENSION_TEXTURE2DARRAY);
        let array = unsafe { uav.Anonymous.Texture2DArray };
        assert_eq!(
            (array.MipSlice, array.FirstArraySlice, array.ArraySize),
            (1, 2, 6)
        );
        assert_eq!(writable(16), 17);
        assert_eq!(writable(28), 28);
    }
}
