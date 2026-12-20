//! Where the passes after a program find what they work on, spec 09 3.19.3:
//! among the views of the tables its dispatch bound. The image is the one
//! the program writes at its place, or for the reflections the first
//! R11G11B10 image of the program's own views. The depth is the one it
//! reads at its place unless that view shows a stencil plane; else, for the
//! diffuse resolve and the gather before it, the first depth among its own
//! views of the image's size. The title address of the texture a view
//! shows tells the gather's image from the light the resolve reads as its
//! own frame's. For the reflections it is the depth their pre-pass read, kept
//! lately at twice the image's size, before any view their program is
//! given, as the view at their depth's place may show no surface where the
//! picture does; then that view, then the first 32-bit depth among their
//! own views, each of twice the image's size; with the kept depth asked for
//! after their own views, it comes only after those. Where none suits, the
//! first of twice its size among the first 200 views of the frame's table,
//! the one in root parameter 0, a depth with stencil before one without.
//! The pre-pass's
//! own depth is the largest 32-bit depth among its own views, which it
//! reads itself. The keeper, the haze pass and the particles' light's last
//! pass read no depth; for the last, the image is the R11G11B10 volume at
//! its place, else the first among its own views.
//! For the reflections' passes the glass's own depth, which the alpha
//! layer's rays start from, and the camera's rows the miss program forms
//! its view rays by are its own views too, each taken only as it suits.
//! Each view is the title's, judged by its PC copy's description; those
//! the passes bind are bound by the scratch slots the dispatch's bind made
//! their table in, where it made it afresh, as the title's heap may hold
//! more views than the PC's mirrors, else by their mirrored PC slots,
//! readied as a draw readies its table's entries.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use ravana_programs::native::{Binding, ResourceKind, RootKind};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
};

use super::{Program, Targets};
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::{BufferView, readable, view_address};
use crate::descriptor::view::{TitleView, placed_address};
use crate::descriptor::write::view_at;
use crate::draw::binder::Heaps;
use crate::draw::heap_pass;
use crate::draw::listing;
use crate::draw::plan::{DESCRIPTOR_DWORDS, TablePlan};
use crate::draw::run::CardHeaps;
use crate::host::Host;
use crate::list::host::HostList;
use crate::list::state::Root;
use crate::object::Object;
use crate::resource::copies::{Ask, copy_of};
use crate::resource::formats::pc_format;
use crate::resource::objects::{Resource, is_resource};
use crate::resource::placed::placed_texture;
use crate::resource::tokens;

/// The DXGI format of the diffuse light: R9G9B9E5 as 32-bit integers.
pub const DIFFUSE_FORMAT: u32 = 42;

/// The DXGI format of the other images: R11G11B10 floats.
pub const PACKED_FORMAT: u32 = 26;

/// The 32-bit depth formats with stencil: typeless, and depth.
const DEPTH_STENCIL_32: [u32; 2] = [19, 20];

/// The 32-bit depth formats without stencil: typeless, and depth.
const DEPTH_32: [u32; 2] = [39, 40];

/// The 24-bit depth formats with stencil: typeless, and depth.
const DEPTH_STENCIL_24: [u32; 2] = [44, 45];

/// A 32-bit float, as the reflections' depth may be read.
const FLOAT_32: u32 = 41;

/// The formats that read only a depth's stencil plane.
const STENCIL_READS: [u32; 2] = [22, 47];

/// A 2D view's dimension in a view description.
const VIEW_2D: u32 = 4;

/// A buffer view's dimension in a view description.
const VIEW_BUFFER: u32 = 1;

/// The views of the frame's table the reflections' last look covers, from
/// its first.
const FRAME_TABLE_VIEWS: u32 = 200;

/// Whether a depth place showing a stencil plane was said.
static STENCIL_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a depth taken from the frame's table was said.
static FRAME_DEPTH_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the depth kept from the reflections' pre-pass taken over a view
/// of the picture's size at the depth's place of their program was said.
static GIVEN_PASSED_SAID: AtomicBool = AtomicBool::new(false);

/// A descriptor in a table: the title root parameter holding the table and
/// the dword the descriptor starts at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// The root parameter.
    pub slot: u8,
    /// The dword in the table.
    pub dword: u32,
}

/// Where the diffuse resolve writes its light.
pub const DIFFUSE_LIGHT: Place = Place {
    slot: 1,
    dword: 176,
};

/// Where the diffuse resolve reads the light the gather wrote this frame,
/// the light it blends with its own of the frames before.
pub const GATHERED: Place = Place {
    slot: 1,
    dword: 120,
};

/// Where the gather writes the diffuse light it gathers from the screen
/// probes, in R9G9B9E5 as 32-bit integers.
pub const GATHER_LIGHT: Place = Place {
    slot: 1,
    dword: 120,
};

/// Where it reads the picture's depth.
pub const DIFFUSE_DEPTH: Place = Place {
    slot: 0,
    dword: 464,
};

/// Where the keeper writes the light visible surfaces send out.
pub const EMITTED_LIGHT: Place = Place { slot: 1, dword: 16 };

/// Where the haze pass keeps the light the air scatters.
pub const HAZE_LIGHT: Place = Place { slot: 1, dword: 32 };

/// Where the particles' light's last pass writes the volume of the light
/// transparent surfaces and particles are drawn with.
pub const PARTICLES_LIGHT: Place = Place { slot: 1, dword: 24 };

/// Where the miss program writes the reflected light, half the picture's
/// size.
pub const REFLECTED_LIGHT: Place = Place {
    slot: 1,
    dword: 104,
};

/// Where it reads the depth it is given, the picture's size.
pub const REFLECTED_DEPTH: Place = Place {
    slot: 0,
    dword: 1000,
};

/// Where it reads the depth its rays start from, linear, at its image's
/// size: in the alpha layer's dispatch the glass's own.
pub const ALPHA_ORIGIN: Place = Place { slot: 1, dword: 96 };

/// Where it reads the camera's rows: three rows of three floats from byte
/// 16, by which it forms a view ray from a place in the picture.
pub const CAMERA_ROWS: Place = Place { slot: 1, dword: 64 };

/// The bytes the camera's rows reach: the third ends at byte 52.
pub const CAMERA_BYTES: u64 = 52;

/// The place `program` writes the image the passes after it work on at;
/// none for the reflections' pre-pass, whose passes work on no image of
/// its.
pub const fn light_place(program: Program) -> Option<Place> {
    match program {
        Program::Diffuse => Some(DIFFUSE_LIGHT),
        Program::Gather => Some(GATHER_LIGHT),
        Program::Emitted => Some(EMITTED_LIGHT),
        Program::Haze => Some(HAZE_LIGHT),
        Program::Reflections => Some(REFLECTED_LIGHT),
        Program::Particles => Some(PARTICLES_LIGHT),
        Program::PrePass => None,
    }
}

/// A copy as the passes judge it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// Its D3D12 resource dimension.
    pub dimension: i32,
    /// Its width.
    pub width: u64,
    /// Its height.
    pub height: u32,
    /// Its depth as a volume, else its layers.
    pub layers: u16,
    /// Its DXGI format.
    pub format: u32,
}

impl Shape {
    /// The shape `description` gives.
    pub fn of(description: &D3D12_RESOURCE_DESC) -> Self {
        Self {
            dimension: description.Dimension.0,
            width: description.Width,
            height: description.Height,
            layers: description.DepthOrArraySize,
            format: u32::try_from(description.Format.0).unwrap_or(0),
        }
    }

    /// Whether it is a 2D texture.
    pub fn flat(&self) -> bool {
        self.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D.0
    }

    /// Whether it is a volume.
    pub fn volume(&self) -> bool {
        self.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D.0
    }
}

/// A view found: where it is and what its copy is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    /// Its place.
    pub place: Place,
    /// Its copy's shape.
    pub shape: Shape,
}

/// Where the passes read the picture's depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// A view in the tables the dispatch bound.
    View(Hit),
    /// The depth the reflections' pre-pass read, kept: its card address
    /// and its shape, a float a texel.
    Kept {
        /// Its address on the card.
        address: u64,
        /// Its shape.
        shape: Shape,
    },
}

impl Depth {
    /// The shape the passes judge it by.
    pub fn shape(&self) -> Shape {
        match self {
            Self::View(hit) => hit.shape,
            Self::Kept { shape, .. } => *shape,
        }
    }

    /// Where it is read, for the lines telling the programs followed.
    pub fn told(&self) -> String {
        match self {
            Self::View(hit) => format!("{:?}", hit.place),
            Self::Kept { .. } => String::from("kept from the pre-pass"),
        }
    }
}

/// The shape the depth kept at `size` is judged by: a 2D float of that
/// size.
pub fn kept_shape(size: [u32; 2]) -> Shape {
    Shape {
        dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D.0,
        width: u64::from(size[0]),
        height: size[1],
        layers: 1,
        format: FLOAT_32,
    }
}

/// The depth the reflections' passes read beside their `image`: with
/// `first`, the depth their pre-pass read, `kept`, where twice the image's
/// size; then the view their program reads at the depth's place, `usual`,
/// where twice its size; else the first of its `own` views of a 32-bit
/// depth that is; without `first`, the depth kept only after those; else
/// the view `frame_table` finds, looked for only then.
pub fn reflections_depth(
    image: &Shape,
    (usual, own): (Option<Hit>, impl IntoIterator<Item = Hit>),
    (kept, first): (Option<Depth>, bool),
    frame_table: impl FnOnce() -> Option<Hit>,
) -> Option<Depth> {
    let kept = kept.filter(|depth| twice(&depth.shape(), image));
    let given = || {
        usual
            .filter(|hit| twice(&hit.shape, image))
            .or_else(|| {
                own.into_iter().find(|hit| {
                    depth_like(&hit.shape) && depth_32(hit.shape.format) && twice(&hit.shape, image)
                })
            })
            .map(Depth::View)
    };
    let chosen = if first {
        kept.or_else(given)
    } else {
        given().or(kept)
    };
    chosen.or_else(|| frame_table().map(Depth::View))
}

/// The largest of the 2D 32-bit depths among `views`, the first of them
/// where two are as large.
pub fn largest_depth(views: impl IntoIterator<Item = Hit>) -> Option<Hit> {
    let texels = |hit: &Hit| hit.shape.width * u64::from(hit.shape.height);
    views
        .into_iter()
        .filter(|hit| depth_like(&hit.shape) && depth_32(hit.shape.format))
        .fold(None, |largest: Option<Hit>, hit| match largest {
            Some(kept) if texels(&kept) >= texels(&hit) => Some(kept),
            _ => Some(hit),
        })
}

/// Whether `shape` is a 2D depth of 32 bits with or without stencil, or
/// of 24 with it.
pub fn depth_like(shape: &Shape) -> bool {
    shape.flat()
        && (DEPTH_STENCIL_32.contains(&shape.format)
            || DEPTH_32.contains(&shape.format)
            || DEPTH_STENCIL_24.contains(&shape.format))
}

/// Whether `format` is a 32-bit depth, with stencil or without.
pub fn depth_32(format: u32) -> bool {
    DEPTH_STENCIL_32.contains(&format) || DEPTH_32.contains(&format)
}

/// Whether `depth` is twice `image`'s width and height, a texel either way.
pub fn twice(depth: &Shape, image: &Shape) -> bool {
    depth.width.abs_diff(image.width.saturating_mul(2)) <= 1
        && u64::from(depth.height).abs_diff(u64::from(image.height) * 2) <= 1
}

/// Whether the image and depth found suit the passes after `program`: the
/// diffuse light's format for the resolve and the gather and R11G11B10 for
/// the rest; a
/// volume for the haze pass and the particles' light alone; the depth the
/// image's size, or for the reflections a 32-bit depth or float from the
/// image's size to four times its width.
pub fn suits(program: Program, image: &Shape, depth: &Shape) -> bool {
    let format = if matches!(program, Program::Diffuse | Program::Gather) {
        DIFFUSE_FORMAT
    } else {
        PACKED_FORMAT
    };
    let sizes = match program {
        Program::Reflections => {
            (depth_32(depth.format) || depth.format == FLOAT_32)
                && depth.width >= image.width
                && depth.height >= image.height
                && depth.width <= image.width.saturating_mul(4)
        }
        _ => (depth.width, depth.height) == (image.width, image.height),
    };
    image.format == format
        && sizes
        && image.volume() == matches!(program, Program::Haze | Program::Particles)
}

/// Whether `view` reads only a depth's stencil plane: a described shader
/// view, a placed one among them, of a stencil format, or a 2D one of
/// plane 1.
pub fn stencil_plane(view: &TitleView) -> bool {
    let words = match view {
        TitleView::Resource {
            description: Some(words),
            ..
        } => words.as_slice(),
        TitleView::Placed {
            unordered: false,
            resource,
            view: placed,
        } if resource[0] != 1 => &placed[..10],
        _ => return false,
    };
    STENCIL_READS.contains(&pc_format(words[0])) || (words[1] == VIEW_2D && words[6] == 1)
}

/// The bytes from its first of the raw buffer `view` shows: a shader view
/// of placed memory or of a buffer object that reads raw words; none for
/// any other view.
pub fn raw_bytes(view: &TitleView) -> Option<u64> {
    let words: [u32; 10] = match view {
        TitleView::Placed {
            unordered: false,
            resource,
            view: placed,
        } if resource[0] == 1 => placed[..10].try_into().ok()?,
        TitleView::Resource {
            description: Some(words),
            ..
        } if words[1] == VIEW_BUFFER => *words,
        _ => return None,
    };
    let buffer = BufferView::of(&words, false);
    buffer.raw.then(|| u64::from(buffer.count) * 4)
}

/// The title address the texture `view` shows starts at: a resource
/// object's memory, or a placed view's own address; none for any other
/// view, a token's or one at no address.
pub fn shown_address(view: &TitleView) -> Option<u64> {
    let address = match view {
        TitleView::Resource { resource, .. } | TitleView::Unordered { resource, .. } => {
            if !is_resource(*resource) {
                return None;
            }
            let object = std::ptr::with_exposed_provenance::<c_void>(*resource);
            unsafe { Object::<Resource>::state(object) }.address()
        }
        TitleView::Placed { view: placed, .. } => placed_address(placed),
        _ => return None,
    };
    (address != 0 && !tokens::is_token(address)).then_some(address)
}

/// The title texture `view` shows, and whether through unordered access: a
/// resource object's, or the object standing for a placed texture a shader
/// view shows; none for anything else.
fn texture_of(view: &TitleView) -> Option<(usize, bool)> {
    match view {
        TitleView::Resource { resource, .. } => Some((*resource, false)),
        TitleView::Unordered { resource, .. } => Some((*resource, true)),
        TitleView::Placed {
            unordered: false,
            resource,
            view: placed,
        } => placed_texture(placed_address(placed), resource).map(|object| (object, false)),
        _ => None,
    }
}

/// The shape of the texture a slot made now shows for `view`, a shader view
/// of a token's texture; none for any other view, or a token with none to
/// show yet.
fn token_shape(view: &TitleView) -> Option<Shape> {
    let TitleView::Placed {
        unordered: false,
        resource,
        view: placed,
    } = view
    else {
        return None;
    };
    let token = placed_address(placed);
    if resource[0] == 1 || !tokens::is_token(token) {
        return None;
    }
    let finished = crate::host::made().map_or(0, Host::finished);
    let showing = tokens::layer().readable(token, finished)?;
    let texture = showing.levels.made()?;
    let description = unsafe { texture.texture().GetDesc() };
    Some(Shape::of(&description))
}

/// The shape of the copy of the title texture at `resource`, when it has
/// one.
fn copy_shape(resource: usize) -> Option<Shape> {
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }?;
    let description = unsafe { copy.texture().GetDesc() };
    Some(Shape::of(&description))
}

/// The title heap object at `heap`.
///
/// # Safety
///
/// `heap` is a live title descriptor heap.
pub unsafe fn title_heap<'a>(heap: usize) -> &'a DescriptorHeap {
    unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance::<c_void>(heap)) }
}

/// The tables a dispatch bound, as the passes after it look in them.
#[derive(Debug)]
pub struct Tables<'a> {
    /// The compute root arguments.
    roots: &'a [Root],
    /// The title view heap bound.
    heap: &'a DescriptorHeap,
    /// The descriptors the program reads.
    resources: &'a [Binding],
    /// What the program reads of its tables.
    plan: &'a TablePlan,
}

impl<'a> Tables<'a> {
    /// The tables of `roots` in `heap` for a program reading `resources`,
    /// its tables as `plan` says.
    pub fn new(
        roots: &'a [Root],
        heap: &'a DescriptorHeap,
        (resources, plan): (&'a [Binding], &'a TablePlan),
    ) -> Self {
        Self {
            roots,
            heap,
            resources,
            plan,
        }
    }

    /// The title handle of the descriptor at `place`, when its root
    /// argument is a table.
    fn handle(&self, place: Place) -> Option<u64> {
        match self.roots.get(usize::from(place.slot)) {
            Some(Root::Table(table)) => table.checked_add(u64::from(place.dword) * 4),
            _ => None,
        }
    }

    /// The view at `place`, when the view heap holds it.
    fn view(&self, place: Place) -> Option<TitleView> {
        let handle = usize::try_from(self.handle(place)?).ok()?;
        self.heap.slot(handle)?;
        unsafe { view_at(handle) }
    }

    /// Whether the program reads a descriptor of `kind` from a table at
    /// `place`.
    fn declares(&self, kind: ResourceKind, place: Place) -> bool {
        self.resources.iter().any(|binding| {
            binding.kind == kind
                && binding.root == RootKind::Table
                && (binding.slot, binding.table_offset) == (place.slot, place.dword)
        })
    }

    /// Whether the program reads a descriptor of any kind from a table at
    /// `place`.
    fn declares_any(&self, place: Place) -> bool {
        self.resources.iter().any(|binding| {
            binding.root == RootKind::Table
                && (binding.slot, binding.table_offset) == (place.slot, place.dword)
        })
    }

    /// The shader view at `place` the program reads, whatever kind it
    /// declares the descriptor as: of a texture with a copy, or of a
    /// token's texture a slot shows; none for an unordered view.
    fn shader_view(&self, place: Place) -> Option<Hit> {
        if !self.declares_any(place) {
            return None;
        }
        let view = self.view(place)?;
        let shape = match texture_of(&view) {
            Some((resource, false)) => copy_shape(resource)?,
            Some((_, true)) => return None,
            None => token_shape(&view)?,
        };
        Some(Hit { place, shape })
    }

    /// The program's own descriptor of `kind` at `place`, a shader or
    /// unordered view of a texture with a copy, or a shader view of a
    /// token's texture a slot shows.
    pub fn entry(&self, kind: ResourceKind, place: Place) -> Option<Hit> {
        if !self.declares(kind, place) {
            return None;
        }
        let view = self.view(place)?;
        let shape = match texture_of(&view) {
            Some((resource, _)) => copy_shape(resource)?,
            None => token_shape(&view)?,
        };
        Some(Hit { place, shape })
    }

    /// The title address of the texture the view at `place` shows, where
    /// the program reads a descriptor there, as [`shown_address`] gives it.
    pub fn address_at(&self, place: Place) -> Option<u64> {
        if !self.declares_any(place) {
            return None;
        }
        shown_address(&self.view(place)?)
    }

    /// Whether the view at `place` reads only a stencil plane.
    fn stencil_at(&self, place: Place) -> bool {
        self.view(place).is_some_and(|view| stencil_plane(&view))
    }

    /// The program's own table descriptors of `kind` that show a texture,
    /// as it declares them, each looked at as it is taken; shader views of
    /// a stencil plane passed over.
    fn own_views(&self, kind: ResourceKind) -> impl Iterator<Item = Hit> + '_ {
        self.resources
            .iter()
            .filter(move |binding| binding.kind == kind && binding.root == RootKind::Table)
            .map(|binding| Place {
                slot: binding.slot,
                dword: binding.table_offset,
            })
            .filter(move |&place| kind != ResourceKind::Srv || !self.stencil_at(place))
            .filter_map(move |place| self.entry(kind, place))
    }

    /// The first of the program's own table descriptors of `kind`, as it
    /// declares them, whose copy `fits`; shader views of a stencil plane
    /// passed over.
    fn scan(&self, kind: ResourceKind, fits: impl Fn(&Shape) -> bool) -> Option<Hit> {
        self.own_views(kind).find(|hit| fits(&hit.shape))
    }

    /// The depth the program reads at `place`, unless that view shows a
    /// stencil plane, said once.
    fn usual_depth(&self, program: Program, place: Place) -> Option<Hit> {
        if self.stencil_at(place) {
            if !STENCIL_SAID.swap(true, Ordering::Relaxed) {
                tracing::info!(target: "d3d12", ?program, slot = place.slot, dword = place.dword, "the fill light takes another depth: the depth's place shows a stencil plane");
            }
            return None;
        }
        self.entry(ResourceKind::Srv, place)
    }

    /// Among the first 200 views of the frame's table, the first shader
    /// view of a 2D texture twice `image`'s size: a 32-bit depth with
    /// stencil at once, said once, else the first without; stencil planes
    /// passed over.
    fn frame_depth(&self, image: &Shape) -> Option<Hit> {
        let mut plain = None;
        for number in 0..FRAME_TABLE_VIEWS {
            let dword = number * DESCRIPTOR_DWORDS;
            let place = Place { slot: 0, dword };
            let Some(view) = self.view(place) else {
                continue;
            };
            if stencil_plane(&view) {
                continue;
            }
            let Some((resource, false)) = texture_of(&view) else {
                continue;
            };
            let Some(shape) = copy_shape(resource) else {
                continue;
            };
            if !(shape.flat() && twice(&shape, image)) {
                continue;
            }
            let hit = Hit { place, shape };
            if DEPTH_STENCIL_32.contains(&shape.format) {
                if !FRAME_DEPTH_SAID.swap(true, Ordering::Relaxed) {
                    tracing::info!(target: "d3d12", dword, "the fill light takes the reflections' depth from the frame's table, a view the miss program does not read");
                }
                return Some(hit);
            }
            if plain.is_none() && DEPTH_32.contains(&shape.format) {
                plain = Some(hit);
            }
        }
        plain
    }

    /// The glass's own depth for the alpha layer's passes: the program's
    /// own shader view at [`ALPHA_ORIGIN`], whatever kind it declares it
    /// as, of a 32-bit float of `image`'s size.
    pub fn origin(&self, image: &Shape) -> Option<Hit> {
        self.shader_view(ALPHA_ORIGIN).filter(|hit| {
            hit.shape.flat()
                && hit.shape.format == FLOAT_32
                && (hit.shape.width, hit.shape.height) == (image.width, image.height)
        })
    }

    /// The camera's rows: the program's own shader view at [`CAMERA_ROWS`],
    /// whatever kind it declares it as, of a raw buffer reaching
    /// [`CAMERA_BYTES`], with the title address of its first byte.
    pub fn camera(&self) -> Option<(Place, u64)> {
        if !self.declares_any(CAMERA_ROWS) {
            return None;
        }
        let view = self.view(CAMERA_ROWS)?;
        if raw_bytes(&view)? < CAMERA_BYTES {
            return None;
        }
        let handle = usize::try_from(self.handle(CAMERA_ROWS)?).ok()?;
        let address = unsafe { view_address(handle) }?;
        Some((CAMERA_ROWS, address))
    }

    /// The image the passes after `program` work on: at its place, or for
    /// the reflections the first R11G11B10 image of the program's own
    /// views, and for the particles' light the first R11G11B10 volume.
    fn image(&self, program: Program) -> Option<Hit> {
        let found = light_place(program).and_then(|place| self.entry(ResourceKind::Uav, place));
        let fits: fn(&Shape) -> bool = match program {
            Program::Reflections => |shape| shape.flat() && shape.format == PACKED_FORMAT,
            Program::Particles => |shape| shape.volume() && shape.format == PACKED_FORMAT,
            _ => return found,
        };
        found.or_else(|| self.scan(ResourceKind::Uav, fits))
    }

    /// The picture's depth the reflections' pre-pass reads: the largest of
    /// the 2D 32-bit depths among its own shader views, stencil planes
    /// passed over, the first of them where two are as large.
    pub fn picture_depth(&self) -> Option<Hit> {
        largest_depth(self.own_views(ResourceKind::Srv))
    }

    /// The depth the passes after `program` read, with its `image`; for
    /// the reflections, as [`reflections_depth`] chooses among their
    /// program's views, the depth their pre-pass read, `kept`, before them
    /// where `first`, and the frame's table; the first time the kept depth
    /// is taken over a view of the picture's size at the depth's place of
    /// their program, that view is said.
    fn depth(
        &self,
        program: Program,
        image: Option<Hit>,
        (kept, first): (Option<Depth>, bool),
    ) -> Option<Depth> {
        let image = image.map(|hit| hit.shape);
        match program {
            Program::Emitted | Program::Haze | Program::Particles => None,
            Program::PrePass => self.picture_depth().map(Depth::View),
            Program::Diffuse | Program::Gather => self
                .usual_depth(program, DIFFUSE_DEPTH)
                .or_else(|| {
                    let size = image.map(|shape| (shape.width, shape.height));
                    self.scan(ResourceKind::Srv, |shape| {
                        depth_like(shape) && size == Some((shape.width, shape.height))
                    })
                })
                .map(Depth::View),
            Program::Reflections => {
                let image = image?;
                let usual = self.usual_depth(program, REFLECTED_DEPTH);
                let chosen = reflections_depth(
                    &image,
                    (usual, self.own_views(ResourceKind::Srv)),
                    (kept, first),
                    || self.frame_depth(&image),
                );
                if let (Some(Depth::Kept { .. }), Some(given)) = (chosen, usual)
                    && twice(&given.shape, &image)
                    && !GIVEN_PASSED_SAID.swap(true, Ordering::Relaxed)
                {
                    tracing::info!(target: "d3d12", slot = given.place.slot, dword = given.place.dword, size = ?[given.shape.width, u64::from(given.shape.height)], format = given.shape.format, "the fill light takes the reflections' depth kept from their pre-pass over the view of the picture's size their program is given");
                }
                chosen
            }
        }
    }

    /// The image and the depth the passes after `program` take, the image
    /// standing for the depth where they read none, and the reflections
    /// taking the depth their pre-pass read, `kept`, before the views their
    /// program is given where `first`, else after them, and before the
    /// frame's table either way; no image after the reflections' pre-pass,
    /// which the passes write nothing of.
    pub fn look(
        &self,
        program: Program,
        (kept, first): (Option<Depth>, bool),
    ) -> (Option<Hit>, Option<Depth>) {
        let image = self.image(program);
        let depth = match program {
            Program::Emitted | Program::Haze | Program::Particles => image.map(Depth::View),
            Program::Diffuse | Program::Gather | Program::Reflections | Program::PrePass => {
                self.depth(program, image, (kept, first))
            }
        };
        (image, depth)
    }

    /// The table views the program reads, each with its copy's shape, for
    /// the line telling of a program whose image or depth was not found.
    pub fn described(&self) -> String {
        self.resources
            .iter()
            .filter(|binding| {
                binding.root == RootKind::Table
                    && matches!(binding.kind, ResourceKind::Uav | ResourceKind::Srv)
            })
            .map(|binding| {
                let place = Place {
                    slot: binding.slot,
                    dword: binding.table_offset,
                };
                let at = format!("{:?} {}:{}", binding.kind, place.slot, place.dword);
                match self.entry(binding.kind, place) {
                    Some(hit) => format!(
                        "{at} {}x{} format {} dimension {}{}",
                        hit.shape.width,
                        hit.shape.height,
                        hit.shape.format,
                        hit.shape.dimension,
                        if self.stencil_at(place) {
                            " stencil plane"
                        } else {
                            ""
                        }
                    ),
                    None => format!("{at} nothing"),
                }
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Readies the view at `place` of `tables` on the list of `card` for the
/// passes, written by them when `writes`: the PC handle they bind it by.
/// Where the dispatch's bind made its table afresh and the table reaches
/// the view, the scratch slot it was made in, or where it took the table's
/// list and the list reaches the view, the slot the list names, a word the
/// list left out, `RAVANA_LIST_WORDS_READ`, or the null slot it gave an
/// entry the program reads through its record by address or whose texture
/// it reads through a record naming a view, which names no view of the
/// slot, made now as the list makes a word read through a view, its copy
/// made readable as the bind makes its own entries; else
/// its mirrored slot, readied as a draw readies its table's entries, when
/// the slot shows it.
fn readied(
    card: &mut CardHeaps<'_>,
    tables: &Tables<'_>,
    place: Place,
    writes: bool,
) -> Option<u64> {
    let Some(Root::Table(table)) = tables.roots.get(usize::from(place.slot)) else {
        return None;
    };
    let heap = tables.heap;
    let handle = usize::try_from(table.checked_add(u64::from(place.dword) * 4)?).ok()?;
    let slot = heap.slot(handle)?;
    let pc = heap.card_side()?;
    let number = place.dword / DESCRIPTOR_DWORDS;
    if let Some((first, count)) = card.list.tables.taken(place.slot)
        && number < count
    {
        readable(card.host, card.list, heap, slot, writes);
        heap_pass::table_slot(heap, slot, true);
        return Some(pc.gpu(first + number));
    }
    let listed = card.list.listed.taken(place.slot).and_then(|words| {
        let word = words.get(usize::try_from(number).ok()?).copied()?;
        Some((word, u32::try_from(words.len()).ok()?))
    });
    if let Some((word, count)) = listed {
        let null = card.host.views().null_slot();
        let left_out = tables
            .plan
            .slots
            .iter()
            .find(|plan| plan.slot == place.slot)
            .filter(|plan| {
                !listing::makes(plan, number)
                    || (word == null && (plan.reads_record(number) || plan.reads_image(number)))
            });
        let word = match left_out {
            Some(plan) => card.listed_word((*table, count), plan, number)?,
            None => word,
        };
        readable(card.host, card.list, heap, slot, writes);
        heap_pass::table_slot(heap, slot, true);
        return Some(pc.gpu(word));
    }
    card.ready(*table, place.dword, writes);
    (slot < pc.sizing().mirrored && pc.shows(slot)).then(|| pc.gpu(slot))
}

/// The targets of the passes over `image` and `depth`, found in `tables`
/// with the title `heaps` bound, readied on `pc` of `host`: the image for
/// writing and the depth for reading; where the image stands for the
/// depth, which the passes then read nothing of, or the depth is the one
/// kept from the reflections' pre-pass, which the passes read as a root
/// view, the view heap's null 2D shader view in the depth's place, as a
/// shader view of the image's unordered view is no view the depth's table
/// takes. The glass's depth and the camera's rows, where found, are
/// readied for reading too, each left out where its slot does not show
/// it. None when the image's or the depth's slot does not show its view.
pub fn bound(
    host: &Host,
    pc: &mut HostList,
    (tables, heaps): (&Tables<'_>, [usize; 2]),
    (image, depth): (Hit, Depth),
    (origin, camera): (Option<Hit>, Option<Place>),
) -> Option<Targets> {
    let mut card = CardHeaps {
        host,
        list: pc,
        title: heaps,
    };
    let image_slot = readied(&mut card, tables, image.place, true)?;
    let null = || {
        tables
            .heap
            .card_side()
            .map(|pc| pc.gpu(host.views().null_slot()))
    };
    let (depth_slot, kept) = match depth {
        Depth::View(hit) if hit.place == image.place => (null()?, None),
        Depth::View(hit) => (readied(&mut card, tables, hit.place, false)?, None),
        Depth::Kept { address, .. } => (null()?, Some(address)),
    };
    let origin_slot = origin.and_then(|hit| readied(&mut card, tables, hit.place, false));
    let camera_slot = camera.and_then(|place| readied(&mut card, tables, place, false));
    let shape = depth.shape();
    Some(Targets {
        image: image_slot,
        depth: depth_slot,
        size: [u32::try_from(image.shape.width).ok()?, image.shape.height],
        layers: u32::from(image.shape.layers),
        depth_size: [u32::try_from(shape.width).ok()?, shape.height],
        origin: origin_slot,
        camera: camera_slot,
        kept,
    })
}

/// The targets of the pass keeping the picture's depth the reflections'
/// pre-pass reads, `depth` among `tables` with the title `heaps` bound,
/// readied for reading on `pc` of `host`, into the buffer at card address
/// `kept`: the view heap's null 2D shader view in the image's place, as
/// the pass writes no image, and the depth's size for both. None when the
/// depth's slot does not show its view.
pub fn keeping(
    host: &Host,
    pc: &mut HostList,
    (tables, heaps): (&Tables<'_>, [usize; 2]),
    depth: Hit,
    kept: u64,
) -> Option<Targets> {
    let mut card = CardHeaps {
        host,
        list: pc,
        title: heaps,
    };
    let depth_slot = readied(&mut card, tables, depth.place, false)?;
    let null = tables.heap.card_side()?.gpu(host.views().null_slot());
    let size = [u32::try_from(depth.shape.width).ok()?, depth.shape.height];
    Some(Targets {
        image: null,
        depth: depth_slot,
        size,
        layers: 1,
        depth_size: size,
        origin: None,
        camera: None,
        kept: Some(kept),
    })
}
