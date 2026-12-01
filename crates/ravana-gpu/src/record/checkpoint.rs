//! Checkpoints of traced frames: when a pass, the draws one after another
//! into one render target, ends, the target is copied back from within the
//! list, so a traced frame shows what each pass drew while later passes
//! have not yet drawn over it or over the memory it shares. Only passes
//! into wide targets are copied, a few a frame, and each traced frame
//! copies the passes after those the traced frame before it copied, so
//! captures of a scene, frame after frame, page through all of its passes.

use super::Recorder;
use super::barriers::texture_transition;

/// A render target's sync, access and layout.
const TARGET: (u32, u32, u32) = (0x40, 0x8, 2);

/// A copy source's sync, access and layout.
const SOURCE: (u32, u32, u32) = (0x200, 0x800, 7);

/// A texture compute programs write: its sync, access and layout.
const WRITTEN: (u32, u32, u32) = (0x80, 0x10, 3);

/// Characters of a program's name a checkpoint's file name keeps.
const NAME_CHARS: usize = 72;

/// The typeless format of the twin of a stencil plane.
const STENCIL_TWIN: u32 = 60;

/// A pass of a traced frame: the render target its draws draw into, its
/// view's format, the last pipeline and the program it is named after, and
/// how many pipelines and draws it took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    /// The render target, a console resource as an address.
    resource: u64,
    /// Its view's PC format.
    format: u32,
    /// The first eight bytes of the last pipeline's key.
    pipeline: u64,
    /// The digest of the last pixel program, or of the vertex or mesh
    /// program when there was none.
    program: u128,
    /// Pipelines it switched between.
    pipelines: u32,
    /// Draws so far.
    draws: u32,
}

/// What a draw's pass is told by: a render target, its view's format, and
/// the pipeline.
pub(super) type RunKey = (u64, u32, u64);

impl Recorder {
    /// Before a draw of a traced frame whose pass is `next`, or none when
    /// it draws into no render target: ends the pass going on when the
    /// draw starts another.
    pub(super) fn before_draw(&mut self, next: Option<RunKey>) {
        if self.run.is_some_and(|run| {
            next.is_none_or(|(resource, format, _)| {
                (run.resource, run.format) != (resource, format)
            })
        }) {
            self.end_run();
        }
    }

    /// After a draw of a traced frame of pass `key` with program
    /// `program`: counts it in the pass going on, or starts it.
    pub(super) fn after_draw(&mut self, (resource, format, pipeline): RunKey, program: u128) {
        match &mut self.run {
            Some(run) => {
                run.draws += 1;
                if run.pipeline != pipeline {
                    run.pipeline = pipeline;
                    run.pipelines += 1;
                }
                if program != 0 {
                    run.program = program;
                }
            }
            None => {
                self.run = Some(Run {
                    resource,
                    format,
                    pipeline,
                    program,
                    pipelines: 1,
                    draws: 1,
                });
            }
        }
    }

    /// Ends the pass going on when it draws into console resource
    /// `resource`, before something else uses it.
    pub(super) fn end_run_into(&mut self, resource: u64) {
        if self.run.is_some_and(|run| run.resource == resource) {
            self.end_run();
        }
    }

    /// Ends the pass going on: its render target is copied back from
    /// within the list when the trace takes it.
    pub(super) fn end_run(&mut self) {
        let Some(run) = self.run.take() else {
            return;
        };
        if !crate::pipeline::captured(&run.program.to_be_bytes()) {
            return;
        }
        let console =
            std::ptr::with_exposed_provenance_mut(usize::try_from(run.resource).unwrap_or(0));
        let Some(texture) = (unsafe { crate::residency::current(console) }) else {
            return;
        };
        let width = unsafe { texture.resource().GetDesc() }.Width;
        let Some(step) = crate::trace::checkpoint_room(width) else {
            return;
        };
        let Some(device) = crate::host::host().map(|host| host.device().clone()) else {
            return;
        };
        let how = format!(
            "step{step:03}-{}-{}draws-{}pipelines",
            file_part(run.program),
            run.draws,
            run.pipelines
        );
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

impl Recorder {
    /// After a dispatch of a traced frame by program `program`: each wide
    /// texture in `written`, as console resource, views' PC format and
    /// width, that the dispatch wrote is copied back from within the list
    /// while the trace takes it, so a frame shows what its compute passes
    /// left too: of a depth texture shaders write through twins, the twin
    /// of the plane the views' format is of.
    pub(super) fn checkpoint_written(&mut self, written: &[(u64, u32, u32)], program: u128) {
        if !crate::pipeline::captured(&program.to_be_bytes()) {
            return;
        }
        for &(resource, format, width) in written {
            let console =
                std::ptr::with_exposed_provenance_mut(usize::try_from(resource).unwrap_or(0));
            let Some(texture) = (unsafe { crate::residency::current(console) }) else {
                continue;
            };
            let texture = match texture.made_twin() {
                Some(twins) => {
                    let plane = u32::from(crate::texture::typeless(format) == Some(STENCIL_TWIN));
                    std::sync::Arc::clone(twins.of_plane(plane))
                }
                None => texture,
            };
            let Some(step) = crate::trace::checkpoint_room(u64::from(width)) else {
                continue;
            };
            let Some(device) = crate::host::host().map(|host| host.device().clone()) else {
                return;
            };
            let how = format!("step{step:03}-{}-written", file_part(program));
            let Ok(Some(pending)) =
                crate::capture::Pending::new(&device, texture, resource, format, how)
            else {
                continue;
            };
            let Some(list) = self.list() else {
                return;
            };
            texture_transition(list, pending.texture(), WRITTEN, SOURCE);
            pending.record(list);
            texture_transition(list, pending.texture(), SOURCE, WRITTEN);
            crate::trace::checkpoint(pending);
        }
    }
}

/// Program `program` as a file name may carry it: its name in the game's
/// shader archive, or its digest, with every character but letters,
/// digits, `_` and `-` made `_`.
fn file_part(program: u128) -> String {
    let name = crate::pipeline::program_name(&program.to_be_bytes())
        .map_or_else(|| format!("{program:032x}"), str::to_owned);
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(NAME_CHARS)
        .collect()
}
