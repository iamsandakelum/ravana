//! The heap of tables made afresh kept across lists, on the card: a kept
//! table is copied in whole, each entry's rest handed over in its order;
//! one whose answers moved is let go at its next use; once the ring has
//! gone round, the run handed out over a table's slots has taken it out
//! of the map; and no run is handed out over one whose table is being
//! made.

use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT;

use super::{Key, Rest, SLOTS, abandon, copy_into, publish, reserve};
use crate::descriptor::VIEWS;
use crate::descriptor::pc::make_heap;
use crate::host::Host;

/// Makes into the run reserved for `key` on `host` a null buffer view at
/// each of its slots and keeps the table with the rests of `strides`, the
/// one at `rested` resting on the memory table's answers of now.
fn kept_table(host: &Host, key: Key, strides: &[u32], rested: usize) {
    let run = reserve(host, key).unwrap();
    let null = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_UINT,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                NumElements: 1,
                ..Default::default()
            },
        },
    };
    let mut rests = Vec::new();
    for (at, &stride) in (0..).zip(strides) {
        let slot = run.at(host, at).unwrap();
        unsafe {
            host.device()
                .CreateShaderResourceView(None, Some(&raw const null), slot);
        }
        let answers = if usize::try_from(at).unwrap() == rested {
            crate::memory::table::answers()
        } else {
            0
        };
        rests.push(Rest {
            stride,
            held: None,
            answers,
        });
    }
    publish(host, run, rests);
}

/// On the card: a kept table is copied into a PC heap's slots with each
/// entry's rest handed over in order; after the memory table's answers
/// move, the table resting on them stands no longer; once runs going round
/// the whole ring were handed out and given up, a table kept before is
/// gone; and none of them was handed out over a run whose table was still
/// being made.
#[test]
fn kept_tables_stand_until_their_answers_move_or_their_run_is_taken() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(pc) = make_heap(host, VIEWS, 64) else {
        return;
    };
    let first = pc.take(4).unwrap();
    let resting = ((0x7E57_u64 << 48) | 0x5101, 3);
    kept_table(host, resting, &[7, 9, 11], 1);
    let mut seen = Vec::new();
    assert!(copy_into(host, resting, (&pc, first), |at, rest| seen
        .push((at, rest.stride))));
    assert_eq!(seen, [(0, 7), (1, 9), (2, 11)]);
    crate::memory::table::answers_moved();
    assert!(!copy_into(host, resting, (&pc, first), |_, _| {}));
    let standing = ((0x7E57_u64 << 48) | 0x5102, 2);
    kept_table(host, standing, &[1, 2], usize::MAX);
    assert!(copy_into(host, standing, (&pc, first), |_, _| {}));
    let making = reserve(host, ((0x7E57_u64 << 48) | 0x5104, 3)).unwrap();
    let round = ((0x7E57_u64 << 48) | 0x5103, 4);
    for _ in 0..=SLOTS / 4 {
        let run = reserve(host, round).unwrap();
        assert!(run.first + 4 <= making.first || making.first + 3 <= run.first);
        abandon(host, run);
    }
    abandon(host, making);
    assert!(!copy_into(host, standing, (&pc, first), |_, _| {}));
}
