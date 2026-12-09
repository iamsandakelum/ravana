//! The drain: once a submission, on the submitting thread, the ops the
//! tokens queued are recorded into one list on the graphics queue that goes
//! ahead of the submission's lists, each upload into its texture, made now
//! if nothing made it before, each card copy of the levels a change keeps,
//! and every texture touched left in the shader-read states it rests in.
//! The textures shown from then on are noted sent under the submission's
//! value once it has one; the slots of tokens whose texture is ahead of
//! every reader are made again before a later submission's lists run.

use std::collections::HashSet;
use std::mem::ManuallyDrop;
use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12CommandList, ID3D12GraphicsCommandList,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::super::copies::{self, PcTexture};
use super::super::pool;
use super::super::sizes::Placed;
use super::{Count, Figures, Layer, Levels, Op, layer};
use crate::host::Host;
use crate::list::host::HostList;

/// The states token textures rest in between drains: pixel and non-pixel
/// shader resource.
pub const RESTING: u32 = 0x40 | 0x80;

/// The copy-dest state.
const COPY_DEST: u32 = 0x400;

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// What a submission's drain sent for the tokens: its list, closed, and the
/// textures tokens show from it on.
#[derive(Debug)]
pub struct Drained {
    /// The layer whose ops it sent.
    layer: &'static Layer,
    /// The list.
    list: HostList,
    /// The tokens and the textures they show from it on.
    shows: Vec<(u64, Arc<Levels>)>,
    /// Whether they were noted sent under a submission's value.
    noted: bool,
}

impl Drained {
    /// Its list, to go ahead of the submission's lists.
    pub fn command_list(&self) -> Option<ID3D12CommandList> {
        self.list.command_list()
    }

    /// Its submission was given `value`: its list notes it for its reset,
    /// the textures it sends are noted sent under it, and a token's texture
    /// waiting behind its entry is the entry from now on.
    pub fn sent_under(&mut self, value: u64) {
        self.list.sent_under(value);
        self.note(value);
    }

    /// Notes what it sends sent under `value`, once.
    fn note(&mut self, value: u64) {
        if std::mem::replace(&mut self.noted, true) {
            return;
        }
        for (token, levels) in &self.shows {
            self.layer.sent(*token, levels, value);
        }
    }

    /// Its submission has run on `host`: what it sent is noted sent if its
    /// submission was waited for with no value given, and its list goes back
    /// to the pool with the upload memory it held.
    pub fn landed(mut self, host: &Host) {
        self.note(host.finished().max(1));
        self.list.recycle();
    }
}

/// What the store is trimmed by on `host`: the card's memory in use, its
/// budget and the line copies are kept under, the room in the blocks
/// textures are cut from, the submissions put on the queue and finished,
/// and the frame; none when Windows gives no figures for the card's memory.
fn figures(host: &Host) -> Option<Figures> {
    let memory = host.adapter().and_then(crate::video::video_memory)?;
    Some(Figures {
        used: memory.used,
        budget: memory.budget,
        line: if memory.budget == 0 {
            0
        } else {
            crate::resource::room::card_line(memory.budget)
        },
        free: pool::card_room(),
        started: crate::host::signalled(),
        finished: host.finished(),
        frame: crate::queue::presents(),
    })
}

/// Records the ops the run's tokens queued into one list on `host`, closed,
/// to go ahead of a submission's lists, as [`send_from`] does.
pub fn send(host: &Host) -> Option<Drained> {
    send_from(layer(), host)
}

/// Records the ops `tokens` queued into one list on `host`, closed, to go
/// ahead of a submission's lists, the buffers that waited for upload memory
/// detiled again first; none when no op waits, and the ops put back for the
/// next drain, every texture's tracked state as before, when the list
/// cannot be made or closed.
pub fn send_from(tokens: &'static Layer, host: &Host) -> Option<Drained> {
    tokens.trim_with(crate::queue::presents(), || figures(host));
    tokens.retry();
    if !tokens.has_ops() {
        return None;
    }
    let ops = tokens.take();
    let Ok(mut list) = HostList::fresh(host) else {
        tokens.put_back(ops);
        return None;
    };
    list.time_work(
        host,
        crate::output::card_times::Program::Own("token drains"),
    );
    let touched = record(tokens, host, list.list(), &ops);
    if list.close().is_err() {
        for (texture, state) in touched.into_iter().rev() {
            texture.swap_state(state);
        }
        tokens.put_back(ops);
        return None;
    }
    for (texture, _) in &touched {
        copies::note_filled_on_card(texture);
    }
    tokens.counts.add(Count::Drains, 1);
    let mut shows = Vec::new();
    for op in ops {
        match op {
            Op::Upload { into, staging, .. } => {
                list.keep_alive(staging);
                list.keep_alive(into);
            }
            Op::Copy { from, into, .. } => {
                list.keep_alive(from);
                list.keep_alive(into);
            }
            Op::Shows { token, levels } => shows.push((token, levels)),
        }
    }
    Some(Drained {
        layer: tokens,
        list,
        shows,
        noted: false,
    })
}

/// Records `ops` of `tokens` into `list` on `host`: each upload's footprints copied
/// into its texture, made now if nothing made it before, and each card
/// copy's subresources, every texture moved to the state each copy takes
/// it in, a texture cut from a block of the card's memory given the
/// aliasing barrier its first use takes, and all left resting in the
/// shader-read states. The textures touched, each with its tracked state
/// before the list, in the order first touched.
fn record(
    tokens: &Layer,
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    ops: &[Op],
) -> Vec<(Arc<PcTexture>, u32)> {
    let mut touched = Vec::new();
    for op in ops {
        match op {
            Op::Upload {
                into,
                staging,
                copies,
            } => {
                let (Some(texture), Some(buffer)) = (made(tokens, host, into), staging.buffer())
                else {
                    continue;
                };
                into_state(list, texture, COPY_DEST, &mut touched);
                for (index, placed) in copies {
                    copy_footprint(list, texture.texture(), *index, &buffer.resource, placed);
                }
                tokens
                    .counts
                    .add(Count::Uploads, u64::try_from(copies.len()).unwrap_or(0));
            }
            Op::Copy { from, into, pairs } => {
                let (Some(source), Some(target)) = (from.made(), made(tokens, host, into)) else {
                    continue;
                };
                into_state(list, source, COPY_SOURCE, &mut touched);
                into_state(list, target, COPY_DEST, &mut touched);
                for &(from, to) in pairs {
                    copy_subresource(list, (source.texture(), from), (target.texture(), to));
                }
            }
            Op::Shows { .. } => {}
        }
    }
    for (texture, _) in &touched {
        let now = texture.swap_state(RESTING);
        if now != RESTING {
            copies::transition(list, texture.texture(), now, RESTING);
        }
    }
    touched
}

/// The texture of `levels` on `host`: the one made already, by the worker
/// that detiled its levels or an earlier op; else made now, counted as the
/// drain's; none when the host had no memory for it.
fn made<'a>(tokens: &Layer, host: &Host, levels: &'a Levels) -> Option<&'a Arc<PcTexture>> {
    if let Some(texture) = levels.made() {
        return Some(texture);
    }
    let texture = levels.texture(host)?;
    tokens.counts.add(Count::MadeByDrain, 1);
    Some(texture)
}

/// Moves `texture` in `list` to `state` from the state the list left it in,
/// noting it among the `touched` with its tracked state before the list
/// the first time, when a first use cut from a block of the card's memory
/// also takes the aliasing barrier.
fn into_state(
    list: &ID3D12GraphicsCommandList,
    texture: &Arc<PcTexture>,
    state: u32,
    touched: &mut Vec<(Arc<PcTexture>, u32)>,
) {
    if !touched.iter().any(|(seen, _)| Arc::ptr_eq(seen, texture)) {
        touched.push((Arc::clone(texture), texture.state()));
        if !texture.filled() && pool::in_card_block(texture.texture()) {
            pool::begin_use(list, texture.texture());
        }
    }
    let now = texture.swap_state(state);
    if now != state {
        copies::transition(list, texture.texture(), now, state);
    }
}

/// Where subresource `index` of `texture` lies, for a copy.
fn subresource_at(texture: &ID3D12Resource, index: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    }
}

/// Where the footprint `placed` of `buffer` lies, for a copy.
fn footprint_at(buffer: &ID3D12Resource, placed: &Placed) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: placed.offset,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(placed.format.cast_signed()),
                    Width: placed.width,
                    Height: placed.height,
                    Depth: placed.depth,
                    RowPitch: placed.pitch,
                },
            },
        },
    }
}

/// Records into `list` the copy of `source` into `target`, letting both go
/// after.
fn copy_between(
    list: &ID3D12GraphicsCommandList,
    target: D3D12_TEXTURE_COPY_LOCATION,
    source: D3D12_TEXTURE_COPY_LOCATION,
) {
    unsafe { list.CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None) };
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
}

/// Records into `list` the copy of the footprint `placed` of `buffer` into
/// subresource `index` of `texture`.
fn copy_footprint(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    index: u32,
    buffer: &ID3D12Resource,
    placed: &Placed,
) {
    copy_between(
        list,
        subresource_at(texture, index),
        footprint_at(buffer, placed),
    );
}

/// Records into `list` the copy of subresource `index` of `texture` into
/// the footprint `placed` of `buffer`.
pub(super) fn copy_out(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    index: u32,
    buffer: &ID3D12Resource,
    placed: &Placed,
) {
    copy_between(
        list,
        footprint_at(buffer, placed),
        subresource_at(texture, index),
    );
}

/// Records into `list` the copy of subresource `from` of `source` into
/// subresource `to` of `target`.
fn copy_subresource(
    list: &ID3D12GraphicsCommandList,
    (source, from): (&ID3D12Resource, u32),
    (target, to): (&ID3D12Resource, u32),
) {
    copy_between(
        list,
        subresource_at(target, to),
        subresource_at(source, from),
    );
}

/// Makes again on `host`, before a submission's lists run, the slots of the
/// run's tokens whose texture is now ahead of every list that can read
/// them: those that waited with nothing to show, through the waits, and
/// those showing a texture shown before it.
pub fn settle(host: &Host) {
    let tokens = layer();
    let due = tokens.due(host.finished());
    if due.is_empty() {
        return;
    }
    let mut before: HashSet<usize> = HashSet::new();
    for (token, shown) in due {
        if let Ok(waiting) = usize::try_from(token) {
            crate::descriptor::waits::made(waiting);
        }
        before.extend(
            shown
                .iter()
                .filter_map(|showing| showing.levels.made())
                .map(|texture| Arc::as_ptr(texture).addr()),
        );
    }
    if before.is_empty() {
        return;
    }
    tokens
        .counts
        .add(Count::Remade, u64::try_from(before.len()).unwrap_or(0));
    crate::descriptor::pc::remake_holding(host, |copy| before.contains(&Arc::as_ptr(copy).addr()));
}
