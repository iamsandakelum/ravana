//! The presenter's side of the panels: what one present records once the
//! game's picture is in the back buffer. It takes the newest drawing when
//! one was handed over, uploads it to its textures on the card once, and
//! copies each opaque panel from there into the back buffer and lays each
//! covered one over it with the drawing's program; while frame generation
//! runs it also keeps the panels in their layer, cleared where they were
//! before, so the frames generation makes show them sharp. It makes
//! nothing, waits for nothing and allocates nothing; with no panel showing
//! it reads one flag and records nothing.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BOX, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATES, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12GraphicsCommandList, ID3D12Resource,
};

use super::handoff::Reader;
use super::sheets::{LAYER_STATE, Layer, MOST_SHEETS, Output, Sheet, Slot};
use crate::output::draw::transition;

/// What the presenter keeps for the panels.
#[derive(Debug, Default)]
pub(crate) struct Shown {
    /// Its end of the handoff, once taken.
    reader: Option<Reader<Slot>>,
    /// The output last told to the overlay's thread, as a word.
    output: u64,
    /// The layer frame generation lays over its frames, while it runs.
    layer: Option<Layer>,
    /// Whether the last present recorded the panels.
    recorded: bool,
}

/// What a present recorded for the panels, for when its list is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Recorded {
    /// The drawing uploaded to the card, when it was.
    pub(super) uploaded: Option<u64>,
    /// The drawing copied into the layer, when it was.
    pub(super) layered: Option<u64>,
    /// The processor's time recording took.
    pub(super) spent: Duration,
    /// The bytes the card copies for it.
    pub(super) bytes: u64,
}

/// The location of `resource`'s first subresource; it holds no reference
/// of its own to the resource.
fn subresource(resource: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

/// The location of `sheet`'s texels in `upload`; it holds no reference of
/// its own to the buffer.
fn placed(upload: &ID3D12Resource, sheet: &Sheet) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(upload) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: sheet.footprint,
        },
    }
}

/// Records into `list` the copy of `sheet`'s panel from its texture into
/// `target` at the sheet's place.
fn copy_out(list: &ID3D12GraphicsCommandList, sheet: &Sheet, target: &ID3D12Resource) {
    let (to, from) = (subresource(target), subresource(&sheet.texture));
    let area = D3D12_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: sheet.size.0,
        bottom: sheet.size.1,
        back: 1,
    };
    unsafe {
        list.CopyTextureRegion(
            &raw const to,
            sheet.at.0,
            sheet.at.1,
            0,
            &raw const from,
            Some(&raw const area),
        );
    }
}

/// The bytes of a texel of `format`'s back buffers.
fn texel_bytes(format: u32) -> u64 {
    super::texels::Texel::of(format).map_or(4, |texel| u64::from(texel.bytes()))
}

/// The bytes the card moves for `sheet`'s panel once, its texels `texel`
/// bytes each but a covered panel's four.
fn sheet_bytes(sheet: &Sheet, texel: u64) -> u64 {
    let texel = if sheet.views.is_some() { 4 } else { texel };
    u64::from(sheet.size.0) * u64::from(sheet.size.1) * texel
}

/// The state `sheet`'s texture rests in: read by pixel shaders for a
/// covered panel, a copy source for an opaque one.
const fn resting(sheet: &Sheet) -> D3D12_RESOURCE_STATES {
    if sheet.views.is_some() {
        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE
    } else {
        D3D12_RESOURCE_STATE_COPY_SOURCE
    }
}

/// Records into `list` `slot`'s covered panels laid over `back`, a copy
/// destination whose render-target view is `view`, of `output`: the
/// buffer drawn into for them, then a copy destination again. Nothing
/// without one or without the program.
fn lay_covered(
    list: &ID3D12GraphicsCommandList,
    slot: &Slot,
    (back, view): (&ID3D12Resource, D3D12_CPU_DESCRIPTOR_HANDLE),
    output: Output,
) {
    let Some(blender) = slot.blender.as_ref() else {
        return;
    };
    if slot.sheets.iter().all(|sheet| sheet.views.is_none()) {
        return;
    }
    let drawable = transition(
        back,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    );
    let copied_into = transition(
        back,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    unsafe { list.ResourceBarrier(&[drawable]) };
    for sheet in &slot.sheets {
        blender.lay(list, sheet, view, output, true);
    }
    unsafe { list.ResourceBarrier(&[copied_into]) };
}

/// Whether every panel of `slot` lies inside `output`.
fn fits(slot: &Slot, output: Output) -> bool {
    slot.sheets.iter().all(|sheet| {
        sheet.at.0.saturating_add(sheet.size.0) <= output.width
            && sheet.at.1.saturating_add(sheet.size.1) <= output.height
    })
}

impl Shown {
    /// The presenter's side over `reader`, for the tests.
    #[cfg(test)]
    pub(super) fn with_reader(reader: Reader<Slot>) -> Self {
        Self {
            reader: Some(reader),
            ..Self::default()
        }
    }

    /// Records into `list` the panels over `back`, a copy destination of
    /// `output` whose render-target view is `view`, once the game's picture
    /// is in it: none, after one flag read, while no panel shows, or while
    /// no drawing for this output is ready.
    pub(crate) fn record(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        back: (&ID3D12Resource, D3D12_CPU_DESCRIPTOR_HANDLE),
        output: Output,
    ) -> Option<Recorded> {
        if !super::showing() {
            return None;
        }
        let started = Instant::now();
        let recorded = self.record_shown(list, back, output);
        self.recorded = recorded.is_some();
        if recorded.is_none() {
            super::note_spent(started.elapsed(), 0, false);
        }
        recorded.map(|recorded| Recorded {
            spent: started.elapsed(),
            ..recorded
        })
    }

    /// [`record`](Self::record) once a panel shows.
    pub(super) fn record_shown(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        (back, view): (&ID3D12Resource, D3D12_CPU_DESCRIPTOR_HANDLE),
        output: Output,
    ) -> Option<Recorded> {
        let word = output.word();
        if word != self.output {
            self.output = word;
            super::tell_output(word);
        }
        if self.reader.is_none() {
            self.reader = super::take_reader();
        }
        let generating = crate::upscale::generation::running();
        let reader = self.reader.as_mut()?;
        let (slot, _) = reader.take();
        if slot.number == 0 || slot.output != output || !fits(slot, output) {
            return None;
        }
        let texel = texel_bytes(output.format);
        let mut bytes = 0_u64;
        let uploaded = (slot.uploaded != slot.number).then_some(slot.number);
        if uploaded.is_some() {
            let upload = &slot.upload.as_ref()?.resource;
            for sheet in &slot.sheets {
                let into = transition(
                    &sheet.texture,
                    resting(sheet),
                    D3D12_RESOURCE_STATE_COPY_DEST,
                );
                let back_again = transition(
                    &sheet.texture,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    resting(sheet),
                );
                let (to, from) = (subresource(&sheet.texture), placed(upload, sheet));
                unsafe { list.ResourceBarrier(&[into]) };
                unsafe { list.CopyTextureRegion(&raw const to, 0, 0, 0, &raw const from, None) };
                unsafe { list.ResourceBarrier(&[back_again]) };
                bytes += sheet_bytes(sheet, texel);
            }
        }
        for sheet in slot.sheets.iter().filter(|sheet| sheet.views.is_none()) {
            copy_out(list, sheet, back);
        }
        lay_covered(list, slot, (back, view), output);
        bytes += slot
            .sheets
            .iter()
            .map(|sheet| sheet_bytes(sheet, texel))
            .sum::<u64>();
        let layered = if generating {
            keep_layer(&mut self.layer, slot, output);
            self.layer
                .as_ref()
                .filter(|layer| layer.holds != slot.number)
                .map(|layer| {
                    bytes += fill_layer(list, layer, slot, (output, texel));
                    slot.number
                })
        } else {
            if let Some(gone) = self.layer.take() {
                slot.retired.push(gone);
            }
            None
        };
        Some(Recorded {
            uploaded,
            layered,
            spent: Duration::ZERO,
            bytes,
        })
    }

    /// The list `recorded` was recorded into was sent, the submit fence
    /// reaching `value` once the card is past it: the drawing's place is
    /// read until then, its upload and the layer's filling hold.
    pub(crate) fn sent(&mut self, recorded: Recorded, value: u64) {
        let started = Instant::now();
        let Some(reader) = self.reader.as_mut() else {
            return;
        };
        let slot = reader.place();
        slot.read_until = value;
        if let Some(number) = recorded.uploaded {
            slot.uploaded = number;
        }
        if let (Some(number), Some(layer)) = (recorded.layered, self.layer.as_mut()) {
            layer.cleared = true;
            layer.holds = number;
            layer.boxed = slot.sheets.len().min(MOST_SHEETS);
            for (place, sheet) in layer.boxes.iter_mut().zip(&slot.sheets) {
                *place = [
                    sheet.at.0,
                    sheet.at.1,
                    sheet.at.0 + sheet.size.0,
                    sheet.at.1 + sheet.size.1,
                ];
            }
        }
        super::note_spent(
            recorded.spent + started.elapsed(),
            recorded.bytes,
            recorded.uploaded.is_some(),
        );
    }

    /// The layer to tag as the interface frame generation lays over its
    /// frames, with the state it rests in: while it holds the panels the
    /// last present recorded.
    pub(crate) fn layer(&self) -> Option<(&ID3D12Resource, u32)> {
        if !super::showing() || !self.recorded {
            return None;
        }
        let layer = self.layer.as_ref().filter(|layer| layer.holds != 0)?;
        Some((&layer.texture, u32::try_from(LAYER_STATE.0).unwrap_or(0)))
    }
}

/// Keeps `kept` a layer for `output`: one for another output goes back
/// through `slot`, one `slot` offers for this output is taken, and with
/// none the overlay's thread is asked for one.
fn keep_layer(kept: &mut Option<Layer>, slot: &mut Slot, output: Output) {
    if kept.as_ref().is_some_and(|layer| layer.output == output) {
        return;
    }
    if let Some(gone) = kept.take() {
        slot.retired.push(gone);
    }
    if slot
        .layer
        .as_ref()
        .is_some_and(|layer| layer.output == output)
    {
        *kept = slot.layer.take();
    } else {
        super::want_layer();
    }
}

/// Records into `list` the panels of `slot`, of `output`, put into
/// `layer`: the layer drawable, cleared whole the first time and where its
/// panels were since, the covered panels put in with their covers by the
/// drawing's program, then a copy destination for the opaque panels, then
/// read by shaders again. The bytes the card moves, texels of the opaque
/// panels `texel` bytes each.
pub(super) fn fill_layer(
    list: &ID3D12GraphicsCommandList,
    layer: &Layer,
    slot: &Slot,
    (output, texel): (Output, u64),
) -> u64 {
    let drawable = transition(
        &layer.texture,
        LAYER_STATE,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    );
    let copied_into = transition(
        &layer.texture,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let readable = transition(&layer.texture, D3D12_RESOURCE_STATE_COPY_DEST, LAYER_STATE);
    unsafe { list.ResourceBarrier(&[drawable]) };
    let clear = [0.0_f32; 4];
    if layer.cleared {
        let mut rects = [RECT::default(); MOST_SHEETS];
        for (rect, place) in rects.iter_mut().zip(&layer.boxes[..layer.boxed]) {
            let side = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
            *rect = RECT {
                left: side(place[0]),
                top: side(place[1]),
                right: side(place[2]),
                bottom: side(place[3]),
            };
        }
        if layer.boxed > 0 {
            unsafe {
                list.ClearRenderTargetView(layer.view(), &clear, Some(&rects[..layer.boxed]));
            };
        }
    } else {
        unsafe { list.ClearRenderTargetView(layer.view(), &clear, None) };
    }
    if let Some(blender) = slot.blender.as_ref() {
        for sheet in slot.sheets.iter().filter(|sheet| sheet.views.is_some()) {
            blender.lay(list, sheet, layer.view(), output, false);
        }
    }
    unsafe { list.ResourceBarrier(&[copied_into]) };
    for sheet in slot.sheets.iter().filter(|sheet| sheet.views.is_none()) {
        copy_out(list, sheet, &layer.texture);
    }
    unsafe { list.ResourceBarrier(&[readable]) };
    slot.sheets
        .iter()
        .map(|sheet| sheet_bytes(sheet, texel))
        .sum()
}
