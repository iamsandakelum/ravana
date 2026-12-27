//! Render targets and the depth target on the PC list, spec 06 3.5 step
//! 13, bound when the title sets them: each slot's record made into a PC
//! view on its texture's copy, the copy wanted in the view's state, which
//! also keeps it alive in the list. A slot with no record, or a view the
//! copy's format refuses, is left out, the slots after it moving down a
//! place, as the spec does. The views' ring slots are free again once the
//! call returns, as the PC reads processor descriptors as it records. The
//! draws then take the targets bound back to the states they render in,
//! [`TargetStates`], as a draw's reads may have moved them since.

use std::sync::Arc;

use crate::descriptor::pc::SHADER_READ;
use crate::descriptor::record::{DEPTH_TAG, TARGET_TAG};
use crate::descriptor::write::target_record;
use crate::host::Host;
use crate::list::host::HostList;
use crate::resource::copies::PcTexture;
use crate::resource::targets::{DEPTH_READ, DEPTH_WRITE, RENDER_TARGET, Target, target_view};

/// The render targets and the depth target a list bound last, and how far
/// its draws took them back to the states they render in, spec 06 3.5. A
/// draw's reads may move a bound target's copy to a shader-read state, and
/// rendering to or testing a surface in another state is undefined: so the
/// first draw after the targets were bound or the title waited takes the
/// render targets back to rendering, and every draw takes the depth target
/// to the state it is tested in, read by shaders too while the draw samples
/// the read-only depth it tests.
#[derive(Debug, Default)]
pub struct TargetStates {
    /// The render targets' copies.
    colours: Vec<Arc<PcTexture>>,
    /// The depth target's copy and the state its view asks.
    depth: Option<(Arc<PcTexture>, u32)>,
    /// Whether the render targets are in rendering since they were bound
    /// or the title last waited.
    synced: bool,
    /// Whether a draw is being bound.
    drawing: bool,
    /// Whether the draw being bound samples the read-only depth it tests.
    sampled: bool,
}

impl TargetStates {
    /// The copies of the targets bound last: the render targets', then the
    /// depth target's.
    pub(crate) fn copies(&self) -> Vec<Arc<PcTexture>> {
        self.colours
            .iter()
            .cloned()
            .chain(self.depth.iter().map(|(copy, _)| Arc::clone(copy)))
            .collect()
    }

    /// The one render target bound, with no other and no depth target;
    /// none otherwise.
    pub(crate) fn sole_colour(&self) -> Option<Arc<PcTexture>> {
        match (self.colours.as_slice(), &self.depth) {
            ([colour], None) => Some(Arc::clone(colour)),
            _ => None,
        }
    }

    /// The one render target bound, with no other, whether a depth target
    /// is bound beside it or not; none otherwise.
    pub(crate) fn only_colour(&self) -> Option<Arc<PcTexture>> {
        match self.colours.as_slice() {
            [colour] => Some(Arc::clone(colour)),
            _ => None,
        }
    }

    /// Whether a draw bound now writes `copy`: it is a render target bound,
    /// or the depth target bound for writing.
    pub(crate) fn renders_to(&self, copy: &PcTexture) -> bool {
        self.colours
            .iter()
            .any(|colour| std::ptr::eq(Arc::as_ptr(colour), copy))
            || self.depth.as_ref().is_some_and(|(depth, state)| {
                *state & DEPTH_WRITE != 0 && std::ptr::eq(Arc::as_ptr(depth), copy)
            })
    }

    /// How many render targets are bound, and whether a depth target is.
    pub(crate) fn bound_counts(&self) -> (usize, bool) {
        (self.colours.len(), self.depth.is_some())
    }

    /// The targets just bound: `colours`, wanted in rendering, and
    /// `depth`, wanted in the state its view asks.
    pub(crate) fn bound(
        &mut self,
        colours: Vec<Arc<PcTexture>>,
        depth: Option<(Arc<PcTexture>, u32)>,
    ) {
        self.colours = colours;
        self.depth = depth;
        self.synced = true;
    }

    /// The title waited, by a barrier, a pipeline sync or an indirect
    /// draw: the next draw takes the render targets back to rendering.
    pub fn waited(&mut self) {
        self.synced = false;
    }

    /// A draw is about to be bound: its reads are looked at for the depth
    /// it tests.
    pub fn begin(&mut self) {
        self.drawing = true;
        self.sampled = false;
    }

    /// The state the draw being bound reads `copy` in: depth-read with
    /// shader reads where it is the depth target bound read-only, noted as
    /// sampled; else shader reads.
    pub fn read_state(&mut self, copy: &Arc<PcTexture>) -> u32 {
        let tested = self.drawing
            && self
                .depth
                .as_ref()
                .is_some_and(|(depth, state)| *state == DEPTH_READ && Arc::ptr_eq(depth, copy));
        if tested {
            self.sampled = true;
            DEPTH_READ | SHADER_READ
        } else {
            SHADER_READ
        }
    }

    /// The copies the draw just bound takes back and the states it takes
    /// them to: the render targets to rendering unless synced, and the
    /// depth target to the state its view asks, with shader reads where
    /// the draw sampled it read-only.
    fn take_back(&mut self) -> Vec<(Arc<PcTexture>, u32)> {
        let mut wanted = Vec::new();
        if !self.synced {
            wanted.extend(
                self.colours
                    .iter()
                    .map(|copy| (Arc::clone(copy), RENDER_TARGET)),
            );
            self.synced = true;
        }
        if let Some((depth, state)) = &self.depth {
            let state = if *state == DEPTH_READ && self.sampled {
                DEPTH_READ | SHADER_READ
            } else {
                *state
            };
            wanted.push((Arc::clone(depth), state));
        }
        self.drawing = false;
        self.sampled = false;
        wanted
    }
}

/// Takes the targets `list` bound back to the states the draw just bound
/// renders in, as [`TargetStates`] says, the draw noted as writing them.
pub fn take_back(list: &mut HostList) {
    for (copy, state) in list.targets.take_back() {
        list.want(&copy, state);
    }
    list.drawn();
}

/// Binds on `list`, of `host`'s device, the render targets at the title's
/// target slots `handles` and the depth target at `depth`, 0 for none,
/// noted for the draws to take back.
///
/// # Safety
///
/// Each handle and `depth` are 0 or a title target slot's 40 readable
/// bytes, whose resource is 0, a live object or memory that is no object
/// of Ravana's.
pub unsafe fn bind_targets(host: &Host, list: &mut HostList, handles: &[usize], depth: usize) {
    let mut views = Vec::with_capacity(handles.len());
    let mut colours = Vec::with_capacity(handles.len());
    for &handle in handles {
        let Some(record) = (unsafe { target_record(handle, TARGET_TAG) }) else {
            continue;
        };
        let Some(target) = (unsafe { target_view(host, &record) }) else {
            continue;
        };
        if let Some(copy) = &target.copy {
            list.want(copy, target.state);
            colours.push(Arc::clone(copy));
        }
        views.push(target.at);
    }
    let depth = unsafe { target_record(depth, DEPTH_TAG) }
        .and_then(|record| unsafe { target_view(host, &record) });
    let mut tested = None;
    if let Some(Target {
        copy: Some(copy),
        state,
        ..
    }) = &depth
    {
        list.want(copy, *state);
        tested = Some((Arc::clone(copy), *state));
    }
    crate::output::capture::targets::op(list.number(), || targets_line(&colours, tested.as_ref()));
    list.targets.bound(colours, tested);
    let count = u32::try_from(views.len()).unwrap_or(0);
    let colours = (!views.is_empty()).then_some(views.as_ptr());
    let depth = depth.as_ref().map(|target| &raw const target.at);
    unsafe {
        list.state_list()
            .OMSetRenderTargets(count, colours, false, depth);
    }
}

/// The kept frame's line for targets bound: each colour target's title
/// address and format, and the depth target's with the state it is held
/// in, so a draw is found in the texture it renders to.
fn targets_line(colours: &[Arc<PcTexture>], depth: Option<&(Arc<PcTexture>, u32)>) -> String {
    let colours: Vec<String> = colours
        .iter()
        .map(|copy| format!("{:#x} f{}", copy.title_address(), copy.format()))
        .collect();
    let depth = depth.map_or_else(
        || "none".to_owned(),
        |(copy, state)| {
            format!(
                "{:#x} f{} in state {state:#x}",
                copy.title_address(),
                copy.format()
            )
        },
    );
    format!("targets colours [{}] depth {depth}", colours.join(" "))
}
