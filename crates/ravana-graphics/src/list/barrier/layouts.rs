//! The layouts title textures' copies are kept in with the title's
//! barriers passed through, `RAVANA_TITLE_BARRIERS=2`: each side of a
//! title entry as the PC takes it, the layout a copy is made in, the
//! layout a legacy state stands for, whether a layout holds one of
//! Ravana's own uses of a copy, and whether the title writes in it.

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

/// One side of a title texture entry as the PC takes it, `(layout, access,
/// sync)` of the title's: the displayed back buffer in the common layout
/// with any access; unordered access of a depth texture with a colour twin
/// in the common layout with any access, copies too; a read layout taking
/// shaders' reads as generic read, copies' reads with them; else as given.
pub const fn side(layout: u32, access: u32, sync: u32, depth_twinned: bool) -> (u32, u32, u32) {
    let with_copy = if sync & SYNC_ALL != 0 || sync == SYNC_NONE {
        sync
    } else {
        sync | SYNC_COPY
    };
    match layout {
        DISPLAYED => (COMMON, ACCESS_COMMON, SYNC_ALL),
        UNORDERED_ACCESS if depth_twinned => {
            if access == ACCESS_NO_ACCESS {
                (COMMON, access, sync)
            } else {
                (COMMON, ACCESS_COMMON, with_copy)
            }
        }
        SHADER_RESOURCE | GENERIC_READ | DIRECT_GENERIC_READ => {
            let layout = if layout == SHADER_RESOURCE {
                GENERIC_READ
            } else {
                layout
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

/// The layout a copy is made in for the title's creation layout `layout`,
/// none made in the common one.
pub const fn made_in(layout: u32, depth_twinned: bool) -> u32 {
    match side(layout, ACCESS_COMMON, SYNC_ALL, depth_twinned).0 {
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

/// Whether the title writes a texture in `layout`.
pub const fn written(layout: u32) -> bool {
    matches!(layout, 2 | 3 | 4 | 8 | 10 | 20 | 23)
}

/// A barrier's range naming every subresource.
pub const WHOLE: [u32; 6] = [u32::MAX, 0, 0, 0, 0, 0];

/// The layout each subresource of a copy has after the lists submitted so
/// far: one for all of them, or each by its index, levels first, then
/// slices, then planes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// The layout of all of them, while they have one.
    all: u32,
    /// Each one's, while they differ.
    each: Vec<u32>,
    /// Levels, slices and planes.
    shape: [u32; 3],
}

impl Kept {
    /// Every subresource of a copy of `shape`, levels, slices and planes,
    /// in `layout`.
    pub const fn new(layout: u32, shape: [u32; 3]) -> Self {
        Self {
            all: layout,
            each: Vec::new(),
            shape,
        }
    }

    /// The subresources `range` names, a barrier's, put in `layout`: every
    /// one for a range of no levels from `u32::MAX`, one by its index for a
    /// range of no levels, else those of its levels, slices and planes.
    pub fn stated(&mut self, range: [u32; 6], layout: u32) {
        let [levels, slices, planes] = self.shape;
        if range[1] == 0 && range[0] == u32::MAX {
            self.all = layout;
            self.each.clear();
            return;
        }
        if self.each.is_empty() {
            if self.all == layout {
                return;
            }
            let count = levels.saturating_mul(slices).saturating_mul(planes);
            self.each = vec![self.all; usize::try_from(count).unwrap_or(0)];
        }
        let mut put = |index: u32| {
            if let Some(place) = usize::try_from(index)
                .ok()
                .and_then(|index| self.each.get_mut(index))
            {
                *place = layout;
            }
        };
        if range[1] == 0 {
            put(range[0]);
        } else {
            for plane in range[4]..range[4].saturating_add(range[5]).min(planes) {
                for slice in range[2]..range[2].saturating_add(range[3]).min(slices) {
                    for level in range[0]..range[0].saturating_add(range[1]).min(levels) {
                        put(level + slice * levels + plane * levels * slices);
                    }
                }
            }
        }
        if self.each.iter().all(|&each| each == layout) {
            self.all = layout;
            self.each.clear();
        }
    }

    /// The layouts as barriers' ranges: the whole copy, or each subresource
    /// by its index.
    pub fn ranges(&self) -> Vec<([u32; 6], u32)> {
        if self.each.is_empty() {
            return vec![(WHOLE, self.all)];
        }
        (0_u32..)
            .zip(&self.each)
            .map(|(index, &layout)| ([index, 0, 0, 0, 0, 0], layout))
            .collect()
    }
}

#[cfg(test)]
mod tests;
