//! Checkpoints of traced frames: when a run of draws one pipeline makes
//! into one render target ends, the target is copied back from within the
//! list, so a traced frame shows what each pipeline drew.

use super::Recorder;
use super::barriers::texture_transition;

/// A render target's sync, access and layout.
const TARGET: (u32, u32, u32) = (0x40, 0x8, 2);

/// A copy source's sync, access and layout.
const SOURCE: (u32, u32, u32) = (0x200, 0x800, 7);

/// A run of draws of a traced frame: the render target they draw into,
/// its view's format, the pipeline, and how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    /// The render target, a console resource as an address.
    resource: u64,
    /// Its view's PC format.
    format: u32,
    /// The first eight bytes of the pipeline's key.
    pipeline: u64,
    /// Draws so far.
    draws: u32,
}

/// What tells runs apart: a render target, its view's format and the
/// pipeline.
pub(super) type RunKey = (u64, u32, u64);

impl Recorder {
    /// Before a draw of a traced frame whose run is `next`, or none when it
    /// draws into no render target: ends the run going on when the draw
    /// starts another.
    pub(super) fn before_draw(&mut self, next: Option<RunKey>) {
        if self
            .run
            .is_some_and(|run| Some((run.resource, run.format, run.pipeline)) != next)
        {
            self.end_run();
        }
    }

    /// After a draw of a traced frame of run `key`: counts it in the run
    /// going on, or starts it.
    pub(super) fn after_draw(&mut self, (resource, format, pipeline): RunKey) {
        match &mut self.run {
            Some(run) => run.draws += 1,
            None => {
                self.run = Some(Run {
                    resource,
                    format,
                    pipeline,
                    draws: 1,
                });
            }
        }
    }

    /// Ends the run going on when it draws into console resource
    /// `resource`, before something else uses it.
    pub(super) fn end_run_into(&mut self, resource: u64) {
        if self.run.is_some_and(|run| run.resource == resource) {
            self.end_run();
        }
    }

    /// Ends the run going on: its render target is copied back from within
    /// the list while its frame is traced and has room for another
    /// checkpoint.
    pub(super) fn end_run(&mut self) {
        let Some(run) = self.run.take() else {
            return;
        };
        let Some(step) = crate::trace::checkpoint_room() else {
            return;
        };
        let console =
            std::ptr::with_exposed_provenance_mut(usize::try_from(run.resource).unwrap_or(0));
        let Some(texture) = (unsafe { crate::resource::host_texture(console) }) else {
            return;
        };
        let Some(device) = crate::host::host().map(|host| host.device().clone()) else {
            return;
        };
        let how = format!("step{step}-{:016x}-{}draws", run.pipeline, run.draws);
        let Ok(Some(pending)) =
            crate::capture::Pending::new(&device, texture, run.resource, run.format, how)
        else {
            return;
        };
        let Some(list) = self.list() else {
            return;
        };
        texture_transition(list, pending.texture(), TARGET, SOURCE);
        pending.record(list);
        texture_transition(list, pending.texture(), SOURCE, TARGET);
        crate::trace::checkpoint(pending);
    }
}
