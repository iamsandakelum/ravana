//! Dispatches past 65,535 groups along X, the most a card takes along an
//! axis, folded into rows the card runs. A compute program that reads its
//! group's number takes a host word, the groups asked for along X, and
//! works the title's number out of the card's: the dispatch runs as many
//! rows as hold the groups asked for at 65,535 a row, each the groups asked
//! for over the rows rounded up, the rows of each Y one after another, and
//! the few groups of the last row past the groups asked for leave at once.
//! A direct dispatch is folded here. An indirect one is folded by the clamp,
//! past the widest dispatch the card runs, which writes each record with
//! its word first for a command signature that sets the word before the
//! dispatch; a record not folded carries 0.

use std::sync::atomic::{AtomicBool, Ordering};

use ravana_programs::emit::binding::{HostWord, WordKind};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_SIGNATURE_DESC, D3D12_INDIRECT_ARGUMENT_DESC, D3D12_INDIRECT_ARGUMENT_DESC_0,
    D3D12_INDIRECT_ARGUMENT_DESC_0_1, D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
    D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ID3D12CommandSignature, ID3D12Device,
    ID3D12RootSignature,
};

use super::dispatch::cut_groups;
use crate::pipeline::host_build::HostPipeline;

/// The most groups a card runs along an axis, the most of a row.
pub const ROW: u32 = 65_535;

/// The bytes of a record the clamp writes for a folded dispatch: its word,
/// then the groups along X, Y and Z.
pub const RECORD_BYTES: u32 = 16;

/// The kind of a batched clamp's job whose dispatch is folded past the
/// widest the card runs, none D3D12 numbers.
pub const FOLDED: u32 = 3;

/// Whether a refused signature was said.
static REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// The rows a dispatch of `x` groups along X folds into and the groups
/// of each: as many rows as hold them at 65,535 a row, and the groups over
/// the rows, rounded up.
pub const fn rows(x: u32) -> (u32, u32) {
    let rows = if x == 0 { 1 } else { x.div_ceil(ROW) };
    (rows, x.div_ceil(rows))
}

/// Where the program of `made` takes the word of a folded dispatch: its
/// user data's root parameter and the word's place among its dwords; none
/// for a pipeline whose program takes none.
pub fn word_place(made: &HostPipeline) -> Option<(u32, u32)> {
    if !made.compute {
        return None;
    }
    let stage = made.stages.first()?;
    let (parameter, dwords) = stage.roots.user?;
    stage
        .translation
        .program
        .user_words
        .iter()
        .find(|word| word.kind == WordKind::Host(HostWord::DispatchFold))
        .map(|word| word.index)
        .filter(|&index| index < dwords)
        .map(|index| (parameter, index))
}

/// The groups a direct dispatch of `asked` groups runs and the word its
/// program takes: folded into rows where the program `takes` the word, X
/// passes 65,535 and the rows fit along Y, the word the groups asked for
/// along X; else 0, X kept as asked up to `widest`, the widest dispatch the
/// card runs, as the spec passes a dispatch's groups through, and each
/// other axis, and X past `widest`, cut at 65,535.
pub fn direct(asked: [u32; 3], takes: bool, widest: u32) -> ([u32; 3], u32) {
    let [x, y, z] = asked;
    if takes && x > ROW && z <= ROW {
        let (rows, length) = rows(x);
        if let Some(height) = y.checked_mul(rows).filter(|&height| height <= ROW) {
            return ([length, height, z], x);
        }
    }
    let [cut_x, cut_y, cut_z] = cut_groups(asked).0;
    let x = if x <= widest { x } else { cut_x };
    ([x, cut_y, cut_z], 0)
}

/// The command signature of `made`'s folded dispatches, setting the word
/// at `place`, its user data's root parameter and the word's place there,
/// then dispatching, a record of 16 bytes: made at its first use and kept
/// with the pipeline; none, said once, when the device refuses it.
pub fn signature<'a>(
    device: &ID3D12Device,
    made: &'a HostPipeline,
    place: (u32, u32),
) -> Option<&'a ID3D12CommandSignature> {
    made.folded
        .get_or_init(|| make(device, &made.root, place))
        .as_ref()
}

/// A new command signature setting the root constant at `place` of
/// `root`'s parameters, its parameter and dword, then dispatching, a
/// record of 16 bytes, on `device`; none, said once, when refused.
fn make(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    (parameter, dword): (u32, u32),
) -> Option<ID3D12CommandSignature> {
    let arguments = [
        D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
            Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 {
                    RootParameterIndex: parameter,
                    DestOffsetIn32BitValues: dword,
                    Num32BitValuesToSet: 1,
                },
            },
        },
        D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
            ..Default::default()
        },
    ];
    let description = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: RECORD_BYTES,
        NumArgumentDescs: 2,
        pArgumentDescs: arguments.as_ptr(),
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    let made =
        unsafe { device.CreateCommandSignature(&raw const description, root, &raw mut signature) };
    match (made, signature) {
        (Ok(()), Some(signature)) => Some(signature),
        (made, _) => {
            if !REFUSED_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", parameter, dword, error = ?made.err(), "the command signature of folded dispatches is refused: their indirect executions are dropped");
            }
            None
        }
    }
}

#[cfg(test)]
mod tests;
