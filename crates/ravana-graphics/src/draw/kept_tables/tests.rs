//! The heap of tables made afresh kept across lists, on the card: a kept
//! table is copied in whole, each entry's rest handed over in its order;
//! one whose answers moved is let go at its next use; once the ring has
//! gone round, the run handed out over a table's slots has taken it out
//! of the map; and no run is handed out over one whose table is being
//! made.

use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT;

use super::{Key, Rest, SLOTS, abandon, compare, copy_into, publish, reserve};
use crate::descriptor::VIEWS;
use crate::descriptor::pc::make_heap;
use crate::host::Host;

/// Makes into `run` on `host` a buffer view of `elements` elements of
/// `buffer`, or a null one, at each of its first `count` slots.
fn buffer_views(
    host: &Host,
    run: super::Run,
    count: u32,
    (buffer, elements): (Option<&ID3D12Resource>, u32),
) {
    let described = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_UINT,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                NumElements: elements,
                ..Default::default()
            },
        },
    };
    for at in 0..count {
        let slot = run.at(host, at).unwrap();
        let device = host.device();
        match buffer {
            Some(buffer) => unsafe {
                device.CreateShaderResourceView(buffer, Some(&raw const described), slot);
            },
            None => unsafe {
                device.CreateShaderResourceView(None, Some(&raw const described), slot);
            },
        }
    }
}

/// Makes into the run reserved for `key` on `host` a null buffer view at
/// each of its slots and keeps the table with the rests of `strides`, the
/// one at `rested` resting on the memory table's answers of now.
fn kept_table(host: &Host, key: Key, strides: &[u32], rested: usize) {
    let run = reserve(host, key).unwrap();
    buffer_views(host, run, u32::try_from(strides.len()).unwrap(), (None, 1));
    let mut rests = Vec::new();
    for (at, &stride) in (0..).zip(strides) {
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

/// Keeps a table of three entries, the second resting on the memory
/// table's answers of now, under a key of its own, and copies it into
/// `into`: each entry's rest is handed over in its order. The answers are
/// moved first, so they stand above 0, which marks a view resting on none
/// and was all a process whose other tests had laid out no title memory
/// yet held. Other tests move the answers whenever they lay title memory
/// out, and a move between the keeping and the copy lets the table go as
/// it should, so that try is left and another made under the next key
/// until one stands undisturbed; the key it stands under is given back.
fn undisturbed_table(host: &Host, into: (&super::PcHeap, u32)) -> Key {
    for attempt in 0..64_u64 {
        let key = ((0x7E57_u64 << 48) | (0x5200 + attempt), 3);
        crate::memory::table::answers_moved();
        let before = crate::memory::table::answers();
        kept_table(host, key, &[7, 9, 11], 1);
        let mut seen = Vec::new();
        let stood = copy_into(host, key, into, |at, rest| seen.push((at, rest.stride)));
        if crate::memory::table::answers() == before {
            assert!(stood);
            assert_eq!(seen, [(0, 7), (1, 9), (2, 11)]);
            return key;
        }
    }
    panic!("the memory table's answers moved under every one of 64 tries");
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
    let resting = undisturbed_table(host, (&pc, first));
    crate::memory::table::answers_moved();
    assert!(!copy_into(host, resting, (&pc, first), |_, _| {}));
    let standing = ((0x7E57_u64 << 48) | 0x5102, 2);
    kept_table(host, standing, &[1, 2], usize::MAX);
    assert!(copy_into(host, standing, (&pc, first), |_, _| {}));
    let round = ((0x7E57_u64 << 48) | 0x5103, 4);
    for _ in 0..=SLOTS / 4 {
        let run = reserve(host, round).unwrap();
        abandon(host, run);
    }
    assert!(!copy_into(host, standing, (&pc, first), |_, _| {}));
    let making = reserve(host, ((0x7E57_u64 << 48) | 0x5104, 3)).unwrap();
    for _ in 0..=SLOTS / 4 {
        let run = reserve(host, round).unwrap();
        assert!(run.first + 4 <= making.first || making.first + 3 <= run.first);
        abandon(host, run);
    }
    abandon(host, making);
}

/// On the card: a kept table of views of a buffer made again the same
/// into a run of its own compares the same and stands; made again with
/// its views over more elements, with an entry its maker cannot keep now
/// or with another stride, it differs and is let go.
#[test]
fn kept_tables_compare_with_the_views_made_again() {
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
    let Some(buffer) =
        crate::memory::factory::make(host, crate::memory::factory::Kind::Shared, 1 << 16)
    else {
        return;
    };
    let key = ((0x7E57_u64 << 48) | 0x5201, 2);
    let rest = |stride| Rest {
        stride,
        held: None,
        answers: 0,
    };
    let keep = || {
        let run = reserve(host, key).unwrap();
        buffer_views(host, run, 2, (Some(&buffer.resource), 1));
        publish(host, run, vec![rest(3), rest(5)]);
    };
    let again = |elements, made: &[Option<Rest>]| {
        let run = reserve(host, key).unwrap();
        buffer_views(host, run, 2, (Some(&buffer.resource), elements));
        let differed = compare(host, run, made);
        abandon(host, run);
        differed
    };
    keep();
    assert!(!again(1, &[Some(rest(3)), Some(rest(5))]));
    assert!(copy_into(host, key, (&pc, first), |_, _| {}));
    assert!(again(2, &[Some(rest(3)), Some(rest(5))]));
    assert!(!copy_into(host, key, (&pc, first), |_, _| {}));
    keep();
    assert!(again(1, &[Some(rest(3)), None]));
    assert!(!copy_into(host, key, (&pc, first), |_, _| {}));
    keep();
    assert!(again(1, &[Some(rest(3)), Some(rest(6))]));
    assert!(!copy_into(host, key, (&pc, first), |_, _| {}));
}
