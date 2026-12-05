//! The textures a kept frame drew: with `RAVANA_CAPTURE_TARGETS` set to
//! anything but 0, every texture copy that a list of a frame
//! `RAVANA_CAPTURE` keeps renders to, holds depth in, writes through
//! unordered access or copies into is noted as the list records, in the
//! order first written, and held, so the title cannot let it go before its
//! frame shows. At that frame's present each is copied back beside the
//! frame, its first level, and saved as
//! `frame-<process>-<frame>-t<order>-f<format>-<width>x<height>.png`,
//! floats scaled by the largest value they hold and depth by its range,
//! so a pass whose output went wrong shows in what it wrote; a line names
//! each with the state and the list it was first wanted in. Copying many textures
//! back stalls the frame it keeps.

use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_STATES, ID3D12Device, ID3D12GraphicsCommandList,
};

use super::Copy;
use crate::resource::copies::PcTexture;

/// Whether kept frames keep the textures they drew too:
/// `RAVANA_CAPTURE_TARGETS`, on when set to anything but 0.
static TARGETS: Flag = Flag::new("RAVANA_CAPTURE_TARGETS", Rule::SetNotZero);

/// The states that write a texture: render target, unordered access,
/// depth write, copy destination and resolve destination.
const WRITES: u32 = 0x4 | 0x8 | 0x10 | 0x400 | 0x1000;

/// The most textures one kept frame keeps.
const MOST: usize = 256;

/// A texture a kept frame wrote: the frame, the copy, the state it was
/// first wanted in and the number of the list that first wanted it so.
type Noted = (u64, Arc<PcTexture>, u32, u64);

/// The textures noted for kept frames not presented yet.
static NOTED: Mutex<Vec<Noted>> = Mutex::new(Vec::new());

/// Whether textures a list wants are noted for the frame being built:
/// the switch is on and `RAVANA_CAPTURE` keeps that frame.
fn noting(frame: u64) -> bool {
    TARGETS.on() && super::wanted(frame)
}

/// Notes `copy`, which list number `list` wants in `state`, when that
/// state writes it and the frame being built is one kept: once a frame, in
/// the order first written, at most 256 a frame.
pub fn note(copy: &Arc<PcTexture>, state: u32, list: u64) {
    if state & WRITES == 0 {
        return;
    }
    let frame = crate::queue::presents() + 1;
    if !noting(frame) {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    let known = noted
        .iter()
        .any(|(at, held, _, _)| *at == frame && Arc::ptr_eq(held, copy));
    let count = noted.iter().filter(|(at, _, _, _)| *at == frame).count();
    if !known && count < MOST {
        noted.push((frame, Arc::clone(copy), state, list));
    }
}

/// Records into `list`, on `device`, copies of the textures noted for
/// frame `number` as it is presented, each left in the state the lists
/// left it in, those noted for earlier frames let go; the copies, each
/// named by its order, format and size.
pub fn record(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, number: u64) -> Vec<Copy> {
    let taken: Vec<Noted> = {
        let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
        let (now, later): (Vec<Noted>, Vec<Noted>) =
            noted.drain(..).partition(|(at, _, _, _)| *at <= number);
        *noted = later;
        now.into_iter()
            .filter(|(at, _, _, _)| *at == number)
            .collect()
    };
    let mut copies = Vec::with_capacity(taken.len());
    for (order, (_, copy, first, writer)) in taken.iter().enumerate() {
        let state = D3D12_RESOURCE_STATES(copy.state().cast_signed());
        let format = copy.format();
        let Some(mut made) = Copy::record(device, list, (copy.texture(), state), format, false)
        else {
            continue;
        };
        let shape = unsafe { copy.texture().GetDesc() };
        made.tag = Some(format!(
            "t{order:03}-f{format}-{}x{}",
            shape.Width, shape.Height
        ));
        tracing::info!(target: "host", frame = number, order, format, width = shape.Width, height = shape.Height, first_state = format_args!("{first:#x}"), list = writer, "a texture the kept frame drew");
        copies.push(made);
    }
    copies
}
