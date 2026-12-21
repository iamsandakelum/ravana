//! The layouts title textures' copies are kept in with the title's
//! barriers passed through, `RAVANA_TITLE_BARRIERS=2`: each side of a
//! title entry as the PC takes it, the layout a copy is made in, the
//! layout a legacy state stands for, whether a layout holds one of
//! Ravana's own uses of a copy, and whether the title writes in it. Every
//! PC list is a direct list, so a compute queue's layouts stand as the
//! general ones; a layout a copy's flags refuse, a depth texture's
//! unordered access above all, whose shaders write its twin, stands as the
//! common layout.

/// Layout values.
pub const UNDEFINED: u32 = u32::MAX;
/// The common layout.
pub const COMMON: u32 = 0;
/// Generic read.
pub const GENERIC_READ: u32 = 1;
/// Render target.
pub const RENDER_TARGET: u32 = 2;
/// Unordered access.
pub const UNORDERED_ACCESS: u32 = 3;
/// Depth write.
pub const DEPTH_STENCIL_WRITE: u32 = 4;
/// Depth read.
pub const DEPTH_STENCIL_READ: u32 = 5;
/// Shader resource.
pub const SHADER_RESOURCE: u32 = 6;
/// Copy source.
pub const COPY_SOURCE: u32 = 7;
/// Copy destination.
pub const COPY_DEST: u32 = 8;
/// Resolve source.
pub const RESOLVE_SOURCE: u32 = 9;
/// Resolve destination.
pub const RESOLVE_DEST: u32 = 10;
/// Shading rate source.
pub const SHADING_RATE_SOURCE: u32 = 11;
/// The direct queue's generic read.
pub const DIRECT_GENERIC_READ: u32 = 19;
/// The direct queue's unordered access.
pub const DIRECT_UNORDERED_ACCESS: u32 = 20;
/// The direct queue's shader resource.
pub const DIRECT_SHADER_RESOURCE: u32 = 21;
/// The console's layout of a back buffer handed to the display.
pub const DISPLAYED: u32 = 31;

/// A sync of every stage, alone.
const SYNC_ALL: u32 = 0x1;
/// No sync.
const SYNC_NONE: u32 = 0;
/// The copies' sync.
const SYNC_COPY: u32 = 0x200;
/// Any access.
const ACCESS_COMMON: u32 = 0;
/// Shaders' reads.
const ACCESS_SHADER_RESOURCE: u32 = 0x80;
/// Copies' reads.
const ACCESS_COPY_SOURCE: u32 = 0x800;
/// No access.
const ACCESS_NO_ACCESS: u32 = 0x8000_0000;

/// Whether the title's barriers are passed with their textures' layouts,
/// `RAVANA_TITLE_BARRIERS=2`, as asked; [`super::with_layouts`] asks the
/// device too.
pub fn wanted() -> bool {
    super::scopes::level() >= super::scopes::LAYOUTS
}

/// A copy may be a render target.
const ALLOW_TARGET: u32 = 0x1;
/// A copy may be a depth target.
const ALLOW_DEPTH: u32 = 0x2;
/// A copy may be written through unordered views.
const ALLOW_UNORDERED: u32 = 0x4;
/// Shaders may not read a copy.
const DENY_SHADERS: u32 = 0x8;

/// The layout of the PC's direct lists the title's `layout` stands for: a
/// compute or video queue's as the general one, the rest as they are.
pub const fn general(layout: u32) -> u32 {
    match layout {
        24 | 30 => COMMON,
        25 => GENERIC_READ,
        26 => UNORDERED_ACCESS,
        27 => SHADER_RESOURCE,
        28 => COPY_SOURCE,
        29 => COPY_DEST,
        layout => layout,
    }
}

/// Whether a copy of the PC resource flags `flags` may be in `layout`.
pub const fn allowed(layout: u32, flags: u32) -> bool {
    match layout {
        RENDER_TARGET => flags & ALLOW_TARGET != 0,
        UNORDERED_ACCESS | DIRECT_UNORDERED_ACCESS => flags & ALLOW_UNORDERED != 0,
        DEPTH_STENCIL_WRITE | DEPTH_STENCIL_READ => flags & ALLOW_DEPTH != 0,
        SHADER_RESOURCE | DIRECT_SHADER_RESOURCE => flags & DENY_SHADERS == 0,
        _ => true,
    }
}

/// One side of a title texture entry as the PC takes it on a copy of the
/// PC resource flags `flags`, `(layout, access, sync)` of the title's: the
/// displayed back buffer in the common layout with any access; a layout
/// the copy's flags refuse in the common layout with any access and
/// copies ordered too, as a depth texture's unordered access is its
/// twin's, copied in and out there; a read layout taking shaders' reads as
/// generic read, copies' reads with them; else as given, a compute queue's
/// as the general one.
pub const fn side(layout: u32, access: u32, sync: u32, flags: u32) -> (u32, u32, u32) {
    let with_copy = if sync & SYNC_ALL != 0 || sync == SYNC_NONE {
        sync
    } else {
        sync | SYNC_COPY
    };
    let layout = general(layout);
    if layout == DISPLAYED {
        return (COMMON, ACCESS_COMMON, SYNC_ALL);
    }
    if !allowed(layout, flags) {
        return if access == ACCESS_NO_ACCESS {
            (COMMON, access, sync)
        } else {
            (COMMON, ACCESS_COMMON, with_copy)
        };
    }
    match layout {
        SHADER_RESOURCE | GENERIC_READ | DIRECT_GENERIC_READ | DIRECT_SHADER_RESOURCE => {
            let layout = match layout {
                SHADER_RESOURCE => GENERIC_READ,
                DIRECT_SHADER_RESOURCE => DIRECT_GENERIC_READ,
                layout => layout,
            };
            if access != ACCESS_NO_ACCESS && access & ACCESS_SHADER_RESOURCE != 0 {
                (layout, access | ACCESS_COPY_SOURCE, with_copy)
            } else {
                (layout, access, sync)
            }
        }
        _ => (layout, access, sync),
    }
}

/// The layout a copy of the PC resource flags `flags` is made in for the
/// title's creation layout `layout`, none made in the common one.
pub const fn made_in(layout: u32, flags: u32) -> u32 {
    match side(layout, ACCESS_COMMON, SYNC_ALL, flags).0 {
        UNDEFINED => COMMON,
        layout => layout,
    }
}

/// The layout the legacy state `state` stands for, as enhanced barriers
/// have a resource created in it.
pub const fn of_state(state: u32) -> u32 {
    match state {
        0 => COMMON,
        0x4 => RENDER_TARGET,
        0x8 => UNORDERED_ACCESS,
        0x10 => DEPTH_STENCIL_WRITE,
        0x20 => DEPTH_STENCIL_READ,
        0x40 | 0x80 | 0xC0 => SHADER_RESOURCE,
        0x400 => COPY_DEST,
        0x800 => COPY_SOURCE,
        0x1000 => RESOLVE_DEST,
        0x2000 => RESOLVE_SOURCE,
        0x100_0000 => SHADING_RATE_SOURCE,
        state if state & 0x20 != 0 => DIRECT_GENERIC_READ,
        _ => GENERIC_READ,
    }
}

/// The legacy state that stands for `layout`, for what knows a copy by
/// legacy states alone: the reads a read layout allows, the depth read with
/// them in the direct queue's generic read, the common state for a layout
/// no state stands for.
pub const fn state_of(layout: u32) -> u32 {
    match general(layout) {
        GENERIC_READ => 0xC0 | 0x800,
        RENDER_TARGET => 0x4,
        UNORDERED_ACCESS | DIRECT_UNORDERED_ACCESS => 0x8,
        DEPTH_STENCIL_WRITE => 0x10,
        DEPTH_STENCIL_READ => 0x20,
        SHADER_RESOURCE | DIRECT_SHADER_RESOURCE => 0xC0,
        COPY_SOURCE | 22 => 0x800,
        COPY_DEST | 23 => 0x400,
        RESOLVE_SOURCE => 0x2000,
        RESOLVE_DEST => 0x1000,
        SHADING_RATE_SOURCE => 0x100_0000,
        DIRECT_GENERIC_READ => 0x20 | 0xC0 | 0x800,
        _ => 0,
    }
}

/// Whether a copy in `layout` takes `access` of Ravana's own, shaders'
/// reads, copies' reads or writes, without a change of layout.
pub const fn holds(layout: u32, access: u32) -> bool {
    match access {
        0x80 => matches!(layout, 0 | 1 | 6 | 18 | 19 | 21),
        0x800 => matches!(layout, 0 | 1 | 7 | 18 | 19 | 22),
        0x400 => matches!(layout, 0 | 8 | 18 | 23),
        _ => false,
    }
}

/// Whether the title writes a texture in `layout`, a compute queue's among
/// them.
pub const fn written(layout: u32) -> bool {
    matches!(general(layout), 2 | 3 | 4 | 8 | 10 | 20 | 23)
}

/// A barrier's range naming every subresource.
pub const WHOLE: [u32; 6] = [u32::MAX, 0, 0, 0, 0, 0];

/// The subresources a copy of `shape`, levels, slices and planes, has.
pub fn count(shape: [u32; 3]) -> u32 {
    let [levels, slices, planes] = shape;
    levels.saturating_mul(slices).saturating_mul(planes)
}

/// The indices of the subresources of a copy of `shape` that `range`
/// names, a barrier's, levels first, then slices, then planes: none for
/// every one, a range of no levels from `u32::MAX`; one by its index for a
/// range of no levels; else those of its levels, slices and planes, as far
/// as the copy has them.
pub fn named(shape: [u32; 3], range: [u32; 6]) -> Option<Vec<u32>> {
    if range[1] == 0 && range[0] == u32::MAX {
        return None;
    }
    if range[1] == 0 {
        return Some(vec![range[0]]);
    }
    let [levels, slices, planes] = shape;
    let mut named = Vec::new();
    for plane in range[4]..range[4].saturating_add(range[5]).min(planes) {
        for slice in range[2]..range[2].saturating_add(range[3]).min(slices) {
            for level in range[0]..range[0].saturating_add(range[1]).min(levels) {
                named.push(level + slice * levels + plane * levels * slices);
            }
        }
    }
    Some(named)
}

/// A layout for each subresource of a copy: one for all of them, or each
/// by its index while they differ.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Layouts {
    /// The layout of all of them, while they have one.
    all: u32,
    /// Each one's, while they differ.
    each: Vec<u32>,
}

impl Layouts {
    /// Every subresource in `layout`.
    const fn new(layout: u32) -> Self {
        Self {
            all: layout,
            each: Vec::new(),
        }
    }

    /// The subresources of a copy of `shape` that `range` names put in
    /// `layout`, kept apart only while they differ.
    fn set(&mut self, shape: [u32; 3], range: [u32; 6], layout: u32) {
        let Some(named) = named(shape, range) else {
            self.all = layout;
            self.each.clear();
            return;
        };
        if self.each.is_empty() {
            if self.all == layout {
                return;
            }
            self.each = vec![self.all; usize::try_from(count(shape)).unwrap_or(0)];
        }
        for index in named {
            if let Some(place) = usize::try_from(index)
                .ok()
                .and_then(|index| self.each.get_mut(index))
            {
                *place = layout;
            }
        }
        if self.each.iter().all(|&each| each == layout) {
            self.all = layout;
            self.each.clear();
        }
    }

    /// The one layout every subresource of a copy of `shape` that `range`
    /// names has; none where they differ or it names none the copy has.
    fn layout_of(&self, shape: [u32; 3], range: [u32; 6]) -> Option<u32> {
        if self.each.is_empty() {
            return Some(self.all);
        }
        let named =
            named(shape, range).unwrap_or_else(|| (0_u32..).take(self.each.len()).collect());
        let mut layouts = named
            .into_iter()
            .filter_map(|index| usize::try_from(index).ok())
            .filter_map(|index| self.each.get(index).copied());
        let first = layouts.next()?;
        layouts.all(|layout| layout == first).then_some(first)
    }

    /// Whether every one of the `count` subresources has the layout in
    /// `self` that it has in `other`.
    fn same_as(&self, other: &Self, count: u32) -> bool {
        if self.each.is_empty() && other.each.is_empty() {
            return self.all == other.all;
        }
        (0..count.max(1)).all(|index| self.at(index) == other.at(index))
    }

    /// The layout of subresource `index`.
    fn at(&self, index: u32) -> u32 {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.each.get(index))
            .copied()
            .unwrap_or(self.all)
    }

    /// The layouts as barriers' ranges: the whole copy, or each subresource
    /// by its index.
    fn ranges(&self) -> Vec<([u32; 6], u32)> {
        if self.each.is_empty() {
            return vec![(WHOLE, self.all)];
        }
        (0_u32..)
            .zip(&self.each)
            .map(|(index, &layout)| ([index, 0, 0, 0, 0, 0], layout))
            .collect()
    }
}

/// What is kept of the layouts of a laid copy's subresources: where the
/// lists submitted so far leave each on the card; where the title's
/// barriers among them last stated them, while Ravana's own work left
/// some elsewhere, with the use of Ravana's that did; and where the
/// title's barriers recorded so far in any list leave them, submitted or
/// not, which a list's own work takes as where the lists before it leave
/// the copy when the list knows no better.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// Where the lists submitted so far leave them on the card.
    real: Layouts,
    /// Where the title's barriers among those lists last stated them,
    /// while that is not everywhere where they are; none while it is.
    title: Option<Layouts>,
    /// The use of Ravana's own that left them elsewhere than stated.
    by: Option<super::laid::own::Own>,
    /// Where the title's barriers recorded so far leave them.
    heard: Layouts,
    /// Levels, slices and planes.
    shape: [u32; 3],
}

impl Kept {
    /// Every subresource of a copy of `shape`, levels, slices and planes,
    /// in `layout`, as the title made it.
    pub const fn new(layout: u32, shape: [u32; 3]) -> Self {
        Self {
            real: Layouts::new(layout),
            title: None,
            by: None,
            heard: Layouts::new(layout),
            shape,
        }
    }

    /// Levels, slices and planes.
    pub const fn shape(&self) -> [u32; 3] {
        self.shape
    }

    /// A barrier of the title's, submitted, puts the subresources `range`
    /// names in `layout`: there on the card and as the title states.
    pub fn stated(&mut self, range: [u32; 6], layout: u32) {
        self.real.set(self.shape, range, layout);
        if let Some(title) = self.title.as_mut() {
            title.set(self.shape, range, layout);
        }
        self.settle();
    }

    /// Ravana's own work `by`, submitted, puts the subresources `range`
    /// names in `layout` on the card, where the title last stated them
    /// unchanged.
    pub fn moved(&mut self, range: [u32; 6], layout: u32, by: super::laid::own::Own) {
        if self.title.is_none() {
            self.title = Some(self.real.clone());
        }
        self.real.set(self.shape, range, layout);
        self.by = Some(by);
        self.settle();
    }

    /// A lead-in, submitted, takes the subresources `range` names to
    /// `layout` on the card: back where the title last stated them, or
    /// where the title's next barrier naming them states them.
    pub fn returned(&mut self, range: [u32; 6], layout: u32) {
        self.real.set(self.shape, range, layout);
        self.settle();
    }

    /// Forgets where the title last stated the subresources once they are
    /// all there.
    fn settle(&mut self) {
        let subresources = count(self.shape);
        if self
            .title
            .as_ref()
            .is_some_and(|title| title.same_as(&self.real, subresources))
        {
            self.title = None;
            self.by = None;
        }
    }

    /// The one layout every subresource `range` names has on the card;
    /// none where they differ or it names none the copy has.
    pub fn layout_of(&self, range: [u32; 6]) -> Option<u32> {
        self.real.layout_of(self.shape, range)
    }

    /// The one layout the title last stated every subresource `range`
    /// names in; none where they differ or it names none the copy has.
    pub fn title_of(&self, range: [u32; 6]) -> Option<u32> {
        self.title
            .as_ref()
            .unwrap_or(&self.real)
            .layout_of(self.shape, range)
    }

    /// The layouts on the card as barriers' ranges: the whole copy, or each
    /// subresource by its index.
    pub fn ranges(&self) -> Vec<([u32; 6], u32)> {
        self.real.ranges()
    }

    /// The layout on the card of subresource `index`.
    pub fn at(&self, index: u32) -> u32 {
        self.real.at(index)
    }

    /// The layout the title last stated subresource `index` in.
    pub fn title_at(&self, index: u32) -> u32 {
        self.title.as_ref().unwrap_or(&self.real).at(index)
    }

    /// The use of Ravana's own that left subresources elsewhere than the
    /// title last stated them; none while every one is where stated.
    pub const fn left_by(&self) -> Option<super::laid::own::Own> {
        match self.title {
            Some(_) => self.by,
            None => None,
        }
    }

    /// The layout the title last stated subresource `index` in, where the
    /// card has it elsewhere and it is a layout; none where it is there,
    /// or no layout, which any layout stands in for.
    pub fn back(&self, index: u32) -> Option<u32> {
        let title = self.title.as_ref()?.at(index);
        (title != UNDEFINED && title != self.real.at(index)).then_some(title)
    }

    /// Whether a subresource is elsewhere on the card than the layout the
    /// title last stated it in, as [`Kept::back`] has it.
    pub fn astray(&self) -> bool {
        self.title.is_some()
            && (0..count(self.shape).max(1)).any(|index| self.back(index).is_some())
    }

    /// A barrier of the title's, recorded in a list, leaves the
    /// subresources `range` names in `layout`.
    pub fn heard(&mut self, range: [u32; 6], layout: u32) {
        self.heard.set(self.shape, range, layout);
    }

    /// The layout the title's barriers recorded so far leave subresource
    /// `index` in.
    pub fn heard_at(&self, index: u32) -> u32 {
        self.heard.at(index)
    }
}

#[cfg(test)]
mod tests;
