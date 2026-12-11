//! What a PC list was given last of the bind state, so a bind sends only
//! what changed, `RAVANA_BINDS_ONCE`, on unless 0: the descriptor heaps,
//! each bind point's root signature and root arguments, the pipeline, and
//! a draw's vertex and index buffers. The title binds the same heaps, root
//! signature and pipeline draw after draw, and most of its arguments too.
//! Root constants that changed in part are sent from the first changed
//! word to the last. A new root signature at a bind point leaves none of
//! its arguments standing, and new heaps none of either bind point's. Any
//! other recording into the list but a call of the title's, the binds and
//! the fixed-function state may set state of its own, Ravana's passes and
//! indirect executions whose signatures set root arguments among them, so
//! the list counts those recordings and what it was given is forgotten
//! whenever the count moved since the last bind. An indirect execution
//! whose signature holds only the draw or dispatch sets nothing, and with
//! `RAVANA_INDIRECT_KEEPS_BINDS`, on unless 0, it is recorded as a call of
//! the title's, the bind state standing. What a bind sends and leaves
//! unsent is counted until the list closes, and told a frame on the frame
//! costs line and the extended panel.

use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_INDEX_BUFFER_VIEW, D3D12_VERTEX_BUFFER_VIEW, ID3D12DescriptorHeap, ID3D12PipelineState,
    ID3D12RootSignature,
};
use windows::core::Interface;

use crate::pipeline::root::ViewKind;

/// Whether a bind leaves unsent what the PC list holds already:
/// `RAVANA_BINDS_ONCE`, on unless 0.
static BINDS_ONCE: Flag = Flag::new("RAVANA_BINDS_ONCE", Rule::OnUnlessZero);

/// Whether an indirect execution whose signature sets no root arguments
/// leaves what the PC list was given standing:
/// `RAVANA_INDIRECT_KEEPS_BINDS`, on unless 0.
static INDIRECT_KEEPS: Flag = Flag::new("RAVANA_INDIRECT_KEEPS_BINDS", Rule::OnUnlessZero);

/// The binds' sets sent to PC lists and those left unsent, from lists
/// closed since the line last took them.
static BIND_CALLS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether binds leave unsent what the PC list holds already.
pub fn on() -> bool {
    BINDS_ONCE.on()
}

/// Whether an indirect execution whose signature sets no root arguments
/// is recorded as a call of the title's, leaving what the PC list was
/// given standing.
pub fn indirect_keeps() -> bool {
    INDIRECT_KEEPS.on()
}

/// The binds' sets sent to PC lists and those left unsent, from lists
/// closed since the last take.
pub fn calls() -> [u64; 2] {
    BIND_CALLS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// A root argument as a PC list holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Arg {
    /// 32-bit constants from the parameter's first.
    Words(Vec<u32>),
    /// A root view at a card address.
    View(ViewKind, u64),
    /// A descriptor table at a card handle.
    Table(u64),
}

/// What a PC list was given last of the bind state, with the count of the
/// list's other recordings it stands for and the sets sent and unsent.
#[derive(Debug, Default)]
pub struct Sent {
    /// The list's count of other recordings when this was last met.
    at: u64,
    /// The heaps, views then samplers, held so no other takes their
    /// place.
    heaps: Option<[ID3D12DescriptorHeap; 2]>,
    /// Each bind point's root signature, graphics then compute.
    roots: [Option<ID3D12RootSignature>; 2],
    /// The pipeline.
    pipeline: Option<ID3D12PipelineState>,
    /// Each bind point's root arguments by parameter.
    args: [Vec<Option<Arg>>; 2],
    /// The vertex buffers from slot 0, by their fields.
    vertex: Option<Vec<(u64, u32, u32)>>,
    /// The index buffer, by its fields.
    index: Option<(u64, u32, i32)>,
    /// The sets sent and those left unsent.
    counted: [u64; 2],
}

impl Sent {
    /// Meets the list's count of other recordings `touched` at a bind:
    /// what the list was given is forgotten when the count moved.
    pub fn meet(&mut self, touched: u64) {
        if self.at != touched {
            self.forget();
            self.at = touched;
        }
    }

    /// Forgets what the list was given, its counts kept.
    pub fn forget(&mut self) {
        self.heaps = None;
        self.roots = [None, None];
        self.pipeline = None;
        for args in &mut self.args {
            args.clear();
        }
        self.vertex = None;
        self.index = None;
    }

    /// Hands the sets counted to the line's tally, as the list closes.
    pub fn tally(&mut self) {
        for (count, sets) in BIND_CALLS.iter().zip(std::mem::take(&mut self.counted)) {
            if sets > 0 {
                count.fetch_add(sets, Ordering::Relaxed);
            }
        }
    }

    /// Counts a set sent when `sends`, else left unsent; `sends`.
    fn count(&mut self, sends: bool) -> bool {
        self.counted[usize::from(!sends)] += 1;
        sends
    }

    /// Whether the heaps `heaps` must be sent: other than those held,
    /// which leaves neither bind point's arguments standing.
    pub fn heaps(&mut self, heaps: [&ID3D12DescriptorHeap; 2]) -> bool {
        let same = self.heaps.as_ref().is_some_and(|held| {
            held[0].as_raw() == heaps[0].as_raw() && held[1].as_raw() == heaps[1].as_raw()
        });
        if !same {
            self.heaps = Some(heaps.map(Clone::clone));
            for args in &mut self.args {
                args.clear();
            }
        }
        self.count(!same)
    }

    /// Whether the root signature `root` of the compute bind point when
    /// `compute`, else the graphics one, must be sent: other than the one
    /// held, which leaves none of that bind point's arguments standing.
    pub fn root(&mut self, compute: bool, root: &ID3D12RootSignature) -> bool {
        let point = usize::from(compute);
        let same = self.roots[point]
            .as_ref()
            .is_some_and(|held| held.as_raw() == root.as_raw());
        if !same {
            self.roots[point] = Some(root.clone());
            self.args[point].clear();
        }
        self.count(!same)
    }

    /// Whether the pipeline `pipeline` must be sent: other than the one
    /// held.
    pub fn pipeline(&mut self, pipeline: &ID3D12PipelineState) -> bool {
        let same = self
            .pipeline
            .as_ref()
            .is_some_and(|held| held.as_raw() == pipeline.as_raw());
        if !same {
            self.pipeline = Some(pipeline.clone());
        }
        self.count(!same)
    }

    /// The place of root parameter `parameter` of the bind point `compute`
    /// says, made as the parameters grow.
    fn arg(&mut self, compute: bool, parameter: u32) -> &mut Option<Arg> {
        let args = &mut self.args[usize::from(compute)];
        let at = usize::try_from(parameter).unwrap_or(usize::MAX);
        if args.len() <= at {
            args.resize(at.saturating_add(1), None);
        }
        &mut args[at]
    }

    /// Whether `arg` must be sent at parameter `parameter` of the bind
    /// point `compute` says: other than the argument it holds.
    fn sends_arg(&mut self, compute: bool, parameter: u32, arg: Arg) -> bool {
        let held = self.arg(compute, parameter);
        let same = held.as_ref() == Some(&arg);
        if !same {
            *held = Some(arg);
        }
        self.count(!same)
    }

    /// Whether a root view of `kind` at `gpu` must be sent at parameter
    /// `parameter` of the bind point `compute` says.
    pub fn view(&mut self, compute: bool, parameter: u32, kind: ViewKind, gpu: u64) -> bool {
        self.sends_arg(compute, parameter, Arg::View(kind, gpu))
    }

    /// Whether a descriptor table at `gpu` must be sent at parameter
    /// `parameter` of the bind point `compute` says.
    pub fn table(&mut self, compute: bool, parameter: u32, gpu: u64) -> bool {
        self.sends_arg(compute, parameter, Arg::Table(gpu))
    }

    /// What of the constants `words` must be sent at parameter `parameter`
    /// of the bind point `compute` says: none when it holds them all, from
    /// the first word that changed to the last, with that first's place,
    /// when it holds as many, else all of them from the first.
    pub fn words<'a>(
        &mut self,
        compute: bool,
        parameter: u32,
        words: &'a [u32],
    ) -> Option<(u32, &'a [u32])> {
        let held = self.arg(compute, parameter);
        let span = match held {
            Some(Arg::Words(kept)) if kept.len() == words.len() => {
                let first = kept.iter().zip(words).position(|(kept, word)| kept != word);
                first.map(|first| {
                    let last = kept
                        .iter()
                        .zip(words)
                        .rposition(|(kept, word)| kept != word)
                        .unwrap_or(first);
                    kept[first..=last].copy_from_slice(&words[first..=last]);
                    (first, last)
                })
            }
            _ => {
                *held = Some(Arg::Words(words.to_vec()));
                Some((0, words.len().saturating_sub(1)))
            }
        };
        self.count(span.is_some());
        span.map(|(first, last)| {
            let offset = u32::try_from(first).unwrap_or(0);
            (offset, words.get(first..=last).unwrap_or(&[]))
        })
    }

    /// Whether the vertex buffers `views` from slot 0 must be sent: other
    /// than those held.
    pub fn vertex(&mut self, views: &[D3D12_VERTEX_BUFFER_VIEW]) -> bool {
        let fields = |view: &D3D12_VERTEX_BUFFER_VIEW| {
            (view.BufferLocation, view.SizeInBytes, view.StrideInBytes)
        };
        let same = self.vertex.as_ref().is_some_and(|held| {
            held.len() == views.len()
                && held
                    .iter()
                    .zip(views)
                    .all(|(held, view)| *held == fields(view))
        });
        if !same {
            let held = self.vertex.get_or_insert_with(Vec::new);
            held.clear();
            held.extend(views.iter().map(fields));
        }
        self.count(!same)
    }

    /// Whether the index buffer `view` must be sent: other than the one
    /// held.
    pub fn index(&mut self, view: &D3D12_INDEX_BUFFER_VIEW) -> bool {
        let fields = (view.BufferLocation, view.SizeInBytes, view.Format.0);
        let same = self.index == Some(fields);
        if !same {
            self.index = Some(fields);
        }
        self.count(!same)
    }
}

#[cfg(test)]
mod tests;
