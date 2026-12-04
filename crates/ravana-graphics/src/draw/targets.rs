//! Render targets and the depth target on the PC list, spec 06 3.5 step
//! 13, bound when the title sets them: each slot's record made into a PC
//! view on its texture's copy, the copy wanted in the view's state, which
//! also keeps it alive in the list. A slot with no record, or a view the
//! copy's format refuses, is left out, the slots after it moving down a
//! place, as the spec does. The views' ring slots are free again once the
//! call returns, as the PC reads processor descriptors as it records.

use crate::descriptor::record::{DEPTH_TAG, TARGET_TAG};
use crate::descriptor::write::target_record;
use crate::host::Host;
use crate::list::host::HostList;
use crate::resource::targets::{Target, target_view};

/// Binds on `list`, of `host`'s device, the render targets at the title's
/// target slots `handles` and the depth target at `depth`, 0 for none.
///
/// # Safety
///
/// Each handle and `depth` are 0 or a title target slot's 40 readable
/// bytes, whose resource is 0, a live object or memory that is no object
/// of Ravana's.
pub unsafe fn bind_targets(host: &Host, list: &mut HostList, handles: &[usize], depth: usize) {
    let mut views = Vec::with_capacity(handles.len());
    for &handle in handles {
        let Some(record) = (unsafe { target_record(handle, TARGET_TAG) }) else {
            continue;
        };
        let Some(target) = (unsafe { target_view(host, &record) }) else {
            continue;
        };
        if let Some(copy) = &target.copy {
            list.want(copy, target.state);
        }
        views.push(target.at);
    }
    let depth = unsafe { target_record(depth, DEPTH_TAG) }
        .and_then(|record| unsafe { target_view(host, &record) });
    if let Some(Target {
        copy: Some(copy),
        state,
        ..
    }) = &depth
    {
        list.want(copy, *state);
    }
    let count = u32::try_from(views.len()).unwrap_or(0);
    let colours = (!views.is_empty()).then_some(views.as_ptr());
    let depth = depth.as_ref().map(|target| &raw const target.at);
    unsafe { list.list().OMSetRenderTargets(count, colours, false, depth) };
}
