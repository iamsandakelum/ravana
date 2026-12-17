//! The alias pool's layout: which members share the title's memory, and
//! where the packing places them; on the card, copies over the same memory
//! reading only what each wrote, and a copy given up left alone.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::keepers::{self, Rules};
use super::{
    APART_TESTED, Apart, Bound, One, Out, PAGE, Refusal, Shares, Sized, Water, allowed,
    apart_where_room, buffer_shape, histories_out, offset_of, pack, packed, packed_float, refuses,
    same, scaled, shares_of,
};
use crate::list::barrier::laid::record;
use crate::list::barrier::layouts::{
    COPY_DEST, COPY_SOURCE, GENERIC_READ, RENDER_TARGET, SHADER_RESOURCE, UNDEFINED,
    UNORDERED_ACCESS, WHOLE,
};
use crate::list::barrier::scopes::{self, LAYOUTS, SCOPES, Scope, TitleGroup, TitleTexture};
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::memory::factory::{Buffer, Kind, make};
use crate::object::S_OK;
use crate::resource::copies::{Ask, PcTexture, copy_of};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::create_at;

/// A mebibyte.
const MIB: u64 = 1 << 20;

/// A run of section `section` in its page `page`, from `from` to `to`
/// bytes into the page.
fn run(section: u64, page: u64, from: u64, to: u64) -> (u64, u64, u64) {
    (section, page * PAGE + from, page * PAGE + to)
}

/// A member of `size` bytes on `alignment` in heap `heap`.
const fn one(size: u64, alignment: u64, heap: usize) -> One {
    One {
        size,
        alignment,
        heap,
    }
}

/// How far members sharing as `shares` says overlap without the limit: as
/// far as they like where they share anything, else not at all.
fn unlimited(shares: &Shares) -> impl Fn(usize, usize) -> u64 + '_ {
    |a, b| allowed(shares, &[], false, (a, b))
}

/// Members share where their runs hold a byte in common: two in one page
/// apart share nothing, one over both shares with each, the same page of
/// another section shares nothing, and a last byte held by two is shared.
#[test]
fn members_share_only_bytes_they_both_hold() {
    let first = [run(1, 0, 0, 4096)];
    let second = [run(1, 0, 4096, 8192)];
    let third = [run(1, 0, 1024, 6000), run(1, 1, 0, PAGE)];
    let fourth = [run(2, 0, 0, PAGE)];
    let fifth = [run(1, 1, PAGE - 1, PAGE)];
    let runs: [&[(u64, u64, u64)]; 5] = [&first, &second, &third, &fourth, &fifth];
    let shares = shares_of(&runs);
    let pairs: Vec<(usize, usize)> = (0..5)
        .flat_map(|a| (a + 1..5).map(move |b| (a, b)))
        .filter(|&(a, b)| shares.get(a, b))
        .collect();
    assert_eq!(pairs, [(0, 2), (1, 2), (2, 4)]);
    assert!(shares.get(2, 0) && shares.get(4, 2));
    assert!(!shares.get(0, 0) && !shares.get(3, 3));
}

/// Largest first, a member lies over those it shares with and past those
/// it does not, on its alignment: the second over the first, the one
/// sharing with neither past both, and the last, sharing only with the
/// second, past the first and the one after it on its 4 MiB.
#[test]
fn members_overlap_only_those_they_share_with() {
    let ones = [
        one(8 * MIB, PAGE, 0),
        one(4 * MIB, PAGE, 0),
        one(2 * MIB, 4 * MIB, 0),
        one(3 * MIB, PAGE, 0),
    ];
    let mut shares = Shares::new(ones.len());
    shares.set(0, 1);
    shares.set(1, 2);
    let (offsets, tops) = pack(&ones, 1, unlimited(&shares));
    assert_eq!(offsets, [0, 0, 12 * MIB, 8 * MIB]);
    assert_eq!(tops, [14 * MIB]);
}

/// Members all over one page lie over each other from the start, the heap
/// as large as the largest of them.
#[test]
fn members_of_one_page_lie_together() {
    let ones = [
        one(MIB, PAGE, 0),
        one(6 * MIB, PAGE, 0),
        one(3 * MIB, PAGE, 0),
    ];
    let runs = [run(7, 3, 0, PAGE)];
    let shown: [&[(u64, u64, u64)]; 3] = [&runs, &runs, &runs];
    let shares = shares_of(&shown);
    let (offsets, tops) = pack(&ones, 1, unlimited(&shares));
    assert_eq!(offsets, [0, 0, 0]);
    assert_eq!(tops, [6 * MIB]);
}

/// Each heap is packed alone: members of different heaps never meet, each
/// heap's top its own, and a heap no member takes stays empty.
#[test]
fn heaps_are_packed_apart() {
    let ones = [
        one(4 * MIB, PAGE, 0),
        one(2 * MIB, PAGE, 2),
        one(MIB, PAGE, 0),
    ];
    let shares = Shares::new(ones.len());
    let (offsets, tops) = pack(&ones, 3, unlimited(&shares));
    assert_eq!(offsets, [0, 0, 4 * MIB]);
    assert_eq!(tops, [5 * MIB, 0, 2 * MIB]);
}

/// However members share, two that do not never overlap in a heap, and
/// each lies on its alignment under its heap's top.
#[test]
fn packing_keeps_unshared_members_apart() {
    let mut seed = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..20 {
        let count = 50 + usize::try_from(next() % 250).unwrap();
        let mut runs: Vec<Vec<(u64, u64, u64)>> = Vec::with_capacity(count);
        let mut ones = Vec::with_capacity(count);
        for _ in 0..count {
            let first = next() % 512;
            let pages = 1 + next() % 64;
            let section = 1 + next() % 2;
            runs.push(
                (first..first + pages)
                    .map(|page| run(section, page, 0, PAGE))
                    .collect(),
            );
            let alignment = if next() % 8 == 0 { 4 * MIB } else { PAGE };
            let heap = usize::try_from(next() % 2).unwrap();
            ones.push(one((1 + next() % 96) * PAGE, alignment, heap));
        }
        let shown: Vec<&[(u64, u64, u64)]> = runs.iter().map(Vec::as_slice).collect();
        let shares = shares_of(&shown);
        let (offsets, tops) = pack(&ones, 2, unlimited(&shares));
        for a in 0..count {
            assert_eq!(offsets[a] % ones[a].alignment, 0);
            assert!(offsets[a] + ones[a].size <= tops[ones[a].heap]);
            for b in a + 1..count {
                let meet = ones[a].heap == ones[b].heap
                    && offsets[a] < offsets[b] + ones[b].size
                    && offsets[b] < offsets[a] + ones[a].size;
                assert!(
                    !meet || shares.get(a, b),
                    "round {round}: members {a} and {b} overlap and share nothing"
                );
            }
        }
    }
}

/// Members count the bytes they share page by page: the first and second
/// share a quarter page, the first and third half a page, the second and
/// third three quarters of a page and a whole page.
#[test]
fn members_count_the_bytes_they_share() {
    let first = [run(1, 0, 0, PAGE / 2)];
    let second = [run(1, 0, PAGE / 4, PAGE), run(1, 1, 0, PAGE)];
    let third = [run(1, 0, 0, PAGE), run(1, 1, 0, PAGE)];
    let runs: [&[(u64, u64, u64)]; 3] = [&first, &second, &third];
    let shares = shares_of(&runs);
    assert_eq!(shares.common(0, 1), PAGE / 4);
    assert_eq!(shares.common(1, 0), PAGE / 4);
    assert_eq!(shares.common(0, 2), PAGE / 2);
    assert_eq!(shares.common(1, 2), PAGE * 3 / 4 + PAGE);
}

/// A member of `size` bytes on the host over as many of the title's, of
/// no part of the water's, apart from none.
const fn bound(bytes: u64, size: u64) -> Bound {
    Bound {
        bytes,
        size,
        water: Water::Other,
        apart: false,
    }
}

/// Two members overlap by their common bytes scaled to each one's host
/// size, the smaller of the two; none where they share nothing, and as
/// far as they like without the limit where they share anything.
#[test]
fn members_may_overlap_by_their_common_bytes_on_the_host() {
    assert_eq!(scaled(MIB, 4 * MIB, 4 * MIB), MIB);
    assert_eq!(scaled(MIB, 2 * MIB, 3 * MIB), 3 * MIB / 2);
    assert_eq!(scaled(8 * MIB, 2 * MIB, 2 * MIB), 2 * MIB);
    let bounds = [
        bound(4 * MIB, 4 * MIB),
        bound(2 * MIB, 3 * MIB),
        bound(MIB, MIB),
    ];
    let mut shares = Shares::new(3);
    shares.add(0, 1, MIB);
    assert_eq!(allowed(&shares, &bounds, true, (0, 1)), MIB);
    assert_eq!(allowed(&shares, &bounds, true, (1, 0)), MIB);
    assert_eq!(allowed(&shares, &bounds, true, (0, 2)), 0);
    assert_eq!(allowed(&shares, &bounds, false, (0, 1)), u64::MAX);
    assert_eq!(allowed(&shares, &bounds, false, (1, 2)), 0);
}

/// With the limit, the second member, sharing a mebibyte with the first,
/// lies over the first's last mebibyte only, where without it it lay over
/// all of it; the third, all of whose memory the first holds, lies over
/// the first from the start, apart from the second it shares nothing
/// with.
#[test]
fn members_overlap_no_further_than_they_share() {
    let ones = [
        one(4 * MIB, PAGE, 0),
        one(4 * MIB, PAGE, 0),
        one(2 * MIB, PAGE, 0),
    ];
    let bounds = ones.map(|one| bound(one.size, one.size));
    let mut shares = Shares::new(3);
    shares.add(0, 1, MIB);
    shares.add(0, 2, 2 * MIB);
    let limited = pack(&ones, 1, |a, b| allowed(&shares, &bounds, true, (a, b)));
    assert_eq!(limited, (vec![0, 3 * MIB, 0], vec![7 * MIB]));
    let without = pack(&ones, 1, unlimited(&shares));
    assert_eq!(without, (vec![0, 0, 4 * MIB], vec![6 * MIB]));
}

/// The packing tells what the limit spared, with it or without it: the
/// heaps were members to overlap as far as they share anything, the pair
/// that would then overlap past its common bytes and its members, largest
/// first.
#[test]
fn the_packing_tells_what_the_limit_spared() {
    let ones = [
        one(4 * MIB, PAGE, 0),
        one(4 * MIB, PAGE, 0),
        one(2 * MIB, PAGE, 0),
    ];
    let bounds = ones.map(|one| bound(one.size, one.size));
    let mut shares = Shares::new(3);
    shares.add(0, 1, MIB);
    shares.add(0, 2, 2 * MIB);
    for (limit, offsets) in [(true, [0, 3 * MIB, 0]), (false, [0, 0, 4 * MIB])] {
        let report = packed(&ones, (&shares, &bounds), 1, limit);
        assert_eq!(report.offsets, offsets);
        assert_eq!(report.unlimited, 6 * MIB);
        assert_eq!(report.pairs_past, 1);
        assert_eq!(report.past, [0, 1]);
        assert_eq!(report.water_apart, 0);
    }
}

/// A 2D texture of `format` with `flags`, as the title describes one.
fn texture_of(format: u32, flags: u32) -> ResourceDescription {
    ResourceDescription {
        dimension: 3,
        width: 512,
        height: 512,
        depth_or_array: 1,
        mips: 1,
        format,
        samples: 1,
        flags,
        ..ResourceDescription::default()
    }
}

/// The water's float storage, written but never drawn to, and the packed
/// float target over part of it lie apart, whatever bytes they share,
/// and are told; where they share all their bytes they lie together. A
/// packed float texture that is not written as an unordered view, and a
/// float one that is drawn to, are neither.
#[test]
fn the_waters_storage_and_target_lie_apart() {
    let storage = Water::of(Some(&texture_of(2, 0x4)));
    let target = Water::of(Some(&texture_of(26, 0x5)));
    assert_eq!((storage, target), (Water::Storage, Water::Target));
    assert_eq!(Water::of(Some(&texture_of(26, 0x1))), Water::Other);
    assert_eq!(Water::of(Some(&texture_of(2, 0x5))), Water::Other);
    assert_eq!(Water::of(None), Water::Other);
    let ones = [one(4 * MIB, PAGE, 0), one(MIB, PAGE, 0)];
    let bounds = [
        Bound {
            bytes: 4 * MIB,
            size: 4 * MIB,
            water: storage,
            apart: false,
        },
        Bound {
            bytes: MIB,
            size: MIB,
            water: target,
            apart: false,
        },
    ];
    let mut shares = Shares::new(2);
    shares.add(0, 1, MIB / 2);
    assert_eq!(allowed(&shares, &bounds, true, (0, 1)), 0);
    let report = packed(&ones, (&shares, &bounds), 1, true);
    assert_eq!(report.offsets, [0, 4 * MIB]);
    assert_eq!(report.water_apart, 1);
    let whole = [
        Bound {
            bytes: MIB,
            size: 4 * MIB,
            water: storage,
            apart: false,
        },
        Bound {
            bytes: MIB,
            size: MIB,
            water: target,
            apart: false,
        },
    ];
    let mut all = Shares::new(2);
    all.add(0, 1, MIB);
    assert_eq!(allowed(&all, &whole, true, (0, 1)), MIB);
}

/// A packed float member shares memory with no other, whatever bytes they
/// share and with the limit or without, where the card has room for the
/// bytes that takes; with too little room, no figures or none apart, the
/// members lie over each other as far as the limit lets them, and the
/// bytes it would have taken are told.
#[test]
fn packed_float_members_lie_apart_where_the_card_has_room() {
    assert!(packed_float(Some(&texture_of(26, 0x1))));
    assert!(packed_float(Some(&texture_of(26, 0x5))));
    assert!(!packed_float(Some(&texture_of(28, 0x1))));
    assert!(!packed_float(None));
    let ones = [one(2 * MIB, PAGE, 0), one(2 * MIB, PAGE, 0)];
    let member = |apart| Bound {
        apart,
        ..bound(2 * MIB, 2 * MIB)
    };
    let mut shares = Shares::new(2);
    shares.add(0, 1, 2 * MIB);
    let bounds = vec![member(false), member(true)];
    assert_eq!(allowed(&shares, &bounds, true, (0, 1)), 0);
    assert_eq!(allowed(&shares, &bounds, false, (1, 0)), 0);
    let (report, apart) = apart_where_room(Some(64 * MIB), &ones, (&shares, bounds.clone()), 1);
    assert_eq!(report.offsets, [0, 2 * MIB]);
    assert_eq!(
        apart,
        Apart {
            members: 1,
            bytes: 2 * MIB,
            refused: false
        }
    );
    for room in [Some(2 * MIB), None] {
        let (crowded, refused) = apart_where_room(room, &ones, (&shares, bounds.clone()), 1);
        assert_eq!(crowded.offsets, [0, 0]);
        assert_eq!(
            refused,
            Apart {
                members: 1,
                bytes: 2 * MIB,
                refused: true
            }
        );
    }
    let together = vec![member(false), member(false)];
    let (plain, none) = apart_where_room(Some(64 * MIB), &ones, (&shares, together), 1);
    assert_eq!(plain.offsets, [0, 0]);
    assert_eq!(none, Apart::default());
}

/// However members share, two placed with the limit overlap by no more
/// than their common bytes allow, each on its alignment under its heap's
/// top.
#[test]
fn packing_holds_every_pair_to_its_common_bytes() {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..20 {
        let count = 50 + usize::try_from(next() % 250).unwrap();
        let mut runs: Vec<Vec<(u64, u64, u64)>> = Vec::with_capacity(count);
        let mut ones = Vec::with_capacity(count);
        let mut bounds = Vec::with_capacity(count);
        for _ in 0..count {
            let first = next() % 128;
            let pages = 1 + next() % 16;
            let section = 1 + next() % 2;
            let start = (next() % 16) * 4096;
            let end = PAGE - (next() % 16) * 4096;
            let shown: Vec<(u64, u64, u64)> = (first..first + pages)
                .map(|page| {
                    let from = if page == first { start } else { 0 };
                    let to = if page + 1 == first + pages && end > from {
                        end
                    } else {
                        PAGE
                    };
                    run(section, page, from, to)
                })
                .collect();
            let bytes: u64 = shown.iter().map(|&(_, from, to)| to - from).sum();
            let size = (bytes * (4 + next() % 5) / 4).next_multiple_of(PAGE);
            let alignment = if next() % 8 == 0 { 4 * MIB } else { PAGE };
            runs.push(shown);
            ones.push(one(size, alignment, usize::try_from(next() % 2).unwrap()));
            bounds.push(bound(bytes, size));
        }
        let shown: Vec<&[(u64, u64, u64)]> = runs.iter().map(Vec::as_slice).collect();
        let shares = shares_of(&shown);
        let (offsets, tops) = pack(&ones, 2, |a, b| allowed(&shares, &bounds, true, (a, b)));
        for a in 0..count {
            assert_eq!(offsets[a] % ones[a].alignment, 0);
            assert!(offsets[a] + ones[a].size <= tops[ones[a].heap]);
            for b in a + 1..count {
                if ones[a].heap != ones[b].heap {
                    continue;
                }
                let meet = (offsets[a] + ones[a].size)
                    .min(offsets[b] + ones[b].size)
                    .saturating_sub(offsets[a].max(offsets[b]));
                let most = allowed(&shares, &bounds, true, (a, b));
                assert!(
                    meet <= most,
                    "round {round}: members {a} and {b} overlap by {meet} bytes, {most} allowed"
                );
            }
        }
    }
}

/// Shapes alike but for their alignment are the same; another width is
/// not.
#[test]
fn shapes_alike_but_for_alignment_are_the_same() {
    let mut shape = buffer_shape(PAGE);
    let mut aligned = shape;
    aligned.Alignment = PAGE;
    assert!(same(&shape, &aligned));
    shape.Width = 2 * PAGE;
    assert!(!same(&shape, &aligned));
}

/// A call's texture entries are asked by resource, those of a call taken
/// as one full barrier not at all.
#[test]
fn calls_tell_the_textures_they_name() {
    let entries = [0x40_usize, 0x80].map(|resource| TitleTexture {
        sync: [0, 0],
        access: [0, 0],
        layout: [UNDEFINED, COPY_DEST],
        resource,
        range: WHOLE,
        flags: 0,
        pad: 0,
    });
    let groups = [TitleGroup {
        kind: 1,
        count: 2,
        records: entries.as_ptr().expose_provenance(),
    }];
    let names = |wanted: usize| unsafe { scopes::names(1, groups.as_ptr(), |at| at == wanted) };
    assert!(names(0x80) && !names(0xC0));
    assert!(!unsafe { scopes::names(1, std::ptr::null(), |_| true) });
}

/// The title's object at `address` of the alias pool: a render target of 64
/// by 32 texels of R8G8B8A8, made in the render-target layout through the
/// device, as the title makes its own.
fn pool_target(address: u64) -> *mut c_void {
    pool_target_of(address, 28)
}

/// The title's object at `address` of the alias pool: a render target of 64
/// by 32 texels of four bytes in `format`, made in the render-target layout
/// through the device, as the title makes its own.
fn pool_target_of(address: u64, format: u32) -> *mut c_void {
    pool_texture(address, format, (0x1, RENDER_TARGET))
}

/// The title's object at `address` of the alias pool: a texture of 64 by
/// 32 texels of four bytes in `format` with the title's resource `flags`,
/// made in `layout` through the device, as the title makes its own.
fn pool_texture(address: u64, format: u32, (flags, layout): (u32, u32)) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 32,
        depth_or_array: 1,
        mips: 1,
        format,
        samples: 1,
        flags,
        ..ResourceDescription::default()
    };
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::without_provenance_mut(8),
            address,
            &raw const description,
            layout,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// A title entry of the whole texture `resource` from `layout[0]` to
/// `layout[1]`, with `sync` and `access`.
const fn entry(
    resource: usize,
    sync: [u32; 2],
    access: [u32; 2],
    layout: [u32; 2],
) -> TitleTexture {
    TitleTexture {
        sync,
        access,
        layout,
        resource,
        range: WHOLE,
        flags: 0,
        pad: 0,
    }
}

/// Records on `list` the title taking `object`, whose copy is `copy`, into
/// use from no layout to copy-dest behind every copy recorded before, the
/// bytes of `upload` copied into it, and its barrier from there to shader
/// resource.
fn write(list: &mut HostList, object: *mut c_void, copy: &PcTexture, upload: &Buffer) {
    write_in(list, (object, 28), copy, upload);
}

/// [`write`] of `object`, a texture of four bytes a texel in `format`.
fn write_in(
    list: &mut HostList,
    (object, format): (*mut c_void, u32),
    copy: &PcTexture,
    upload: &Buffer,
) {
    let resource = object.expose_provenance();
    let copies = Scope {
        sync: [0x200, 0x200],
        access: [0x800, 0x400],
    };
    let into = entry(
        resource,
        [0, 0x200],
        [0x8000_0000, 0x400],
        [UNDEFINED, COPY_DEST],
    );
    unsafe { record(list, &[copies], &[into]) };
    copy_between(
        list,
        first_of(copy.texture()),
        rows_in(&upload.resource, format),
    );
    let read = entry(
        resource,
        [0x200, 0x1],
        [0x400, 0x80],
        [COPY_DEST, SHADER_RESOURCE],
    );
    unsafe { record(list, &[], &[read]) };
}

/// The place of the first level of a 64 by 32 texture of R8G8B8A8 in
/// `buffer`, at a 256-byte pitch.
fn rows_of(buffer: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    rows_in(buffer, 28)
}

/// The place of the first level of a 64 by 32 texture of four bytes a texel
/// in `format` in `buffer`, at a 256-byte pitch.
fn rows_in(buffer: &ID3D12Resource, format: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(format.cast_signed()),
                    Width: 64,
                    Height: 32,
                    Depth: 1,
                    RowPitch: 256,
                },
            },
        },
    }
}

/// The first subresource of `texture`.
fn first_of(texture: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

/// Records on `list` the copy of `from` into `to`, the two let go after.
fn copy_between(
    list: &HostList,
    to: D3D12_TEXTURE_COPY_LOCATION,
    from: D3D12_TEXTURE_COPY_LOCATION,
) {
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const to, 0, 0, 0, &raw const from, None);
    }
    drop(ManuallyDrop::into_inner(to.pResource));
    drop(ManuallyDrop::into_inner(from.pResource));
}

/// Closes `list` and runs it alone on `host`, its laid copies taking the
/// layouts its barriers leave them in.
fn run_alone(host: &crate::host::Host, mut list: HostList) {
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
}

/// An upload buffer on `host` holding `bytes`.
fn upload_of(host: &crate::host::Host, bytes: &[u8]) -> Buffer {
    let upload = make(host, Kind::Upload, 256 * 32).unwrap();
    assert!(ravana_sys::safe::write(upload.cpu, bytes));
    upload
}

/// The bytes of the 64 by 32 texels at a 256-byte pitch `buffer` holds.
fn landed(buffer: &Buffer) -> Vec<u8> {
    let read = std::ptr::with_exposed_provenance::<u8>(buffer.cpu);
    unsafe { std::slice::from_raw_parts(read, 256 * 32) }.to_vec()
}

/// The layout every subresource of the laid copy `copy` is in, as the
/// lists submitted so far leave it.
fn kept_layout(copy: &PcTexture) -> Option<u32> {
    copy.laid()?
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .layout_of(WHOLE)
}

/// Releases the title object at `object`, its last reference.
fn release_last(object: *mut c_void) {
    let release: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { crate::tests::method(object, 0x10) };
    assert_eq!(unsafe { release(object) }, 0);
}

/// On the card at both barrier levels with the pool shared: two targets of
/// the alias pool over the same section pages are placed at one offset, a
/// third over other pages apart, each copy starting in no layout. The first
/// and the third are written; the second, taken into use over the first,
/// is written with stale bytes of the first's in its memory, and the first
/// is left in no layout, refused by Ravana's own readers. In a third list
/// the second and third are read, then the first is taken back into use,
/// written and read: each reads exactly the bytes it was given, the second
/// untouched by anything done to the first before it was taken back; the
/// second is given up in turn, a discard of the first passed with the
/// discard flag keeps its layout, and the debug layer, when it is on, says
/// nothing.
#[test]
fn members_sharing_memory_read_only_what_they_wrote() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    for (round, level) in [SCOPES, LAYOUTS].into_iter().enumerate() {
        scopes::TESTED.store(level, Ordering::Relaxed);
        super::TESTED.set(true);
        let base = 0x7731_0000_0000_usize + round * (64 << 20);
        let section = 0x00A1_0000 + 2 * u64::try_from(round).unwrap();
        ravana_watch::notices::reserved(base, 16 << 20, (0x23, 0x2404));
        for (at, shown) in [(0, section), (4 << 20, section), (8 << 20, section + 1)] {
            ravana_watch::notices::view_mapped(base + at, 1 << 20, shown, 0);
        }
        let addresses = [0, 4 << 20, 8 << 20].map(|at| u64::try_from(base + at).unwrap());
        let objects = addresses.map(pool_target);
        let copies = objects.map(|object| {
            unsafe { copy_of(object.expose_provenance(), Ask::Make) }
                .unwrap()
                .0
        });
        assert!(copies.iter().all(|copy| copy.shared()));
        let offsets = addresses.map(offset_of);
        assert_eq!(offsets[0], offsets[1]);
        assert_ne!(offsets[0], offsets[2]);
        assert!(
            copies
                .iter()
                .all(|copy| kept_layout(copy) == Some(UNDEFINED))
        );
        let patterns = [0x35_u8, 0xC6, 0x5A, 0x93].map(|fill| {
            (0..256 * 32_u32)
                .map(|at| u8::try_from(at % 251).unwrap() ^ fill)
                .collect::<Vec<u8>>()
        });
        let uploads = patterns.each_ref().map(|bytes| upload_of(host, bytes));
        let back = [(); 3].map(|()| make(host, Kind::ReadBack, 256 * 32).unwrap());
        let [first, second, apart] = &copies;
        let mut list = HostList::fresh(host).unwrap();
        write(&mut list, objects[0], first, &uploads[0]);
        write(&mut list, objects[2], apart, &uploads[2]);
        run_alone(host, list);
        let mut list = HostList::fresh(host).unwrap();
        write(&mut list, objects[1], second, &uploads[1]);
        assert!(list.given_up(first));
        run_alone(host, list);
        assert_eq!(kept_layout(first), Some(UNDEFINED));
        assert!(refuses(first, Refusal::ReadBack));
        assert!(!refuses(second, Refusal::ReadBack));
        let mut list = HostList::fresh(host).unwrap();
        copy_between(
            &list,
            rows_of(&back[1].resource),
            first_of(second.texture()),
        );
        copy_between(&list, rows_of(&back[2].resource), first_of(apart.texture()));
        write(&mut list, objects[0], first, &uploads[3]);
        copy_between(&list, rows_of(&back[0].resource), first_of(first.texture()));
        list.discard(first, &[WHOLE]);
        assert_eq!(
            list.laid().last().map(|lay| lay.layout),
            Some([UNDEFINED, GENERIC_READ])
        );
        run_alone(host, list);
        assert_eq!(landed(&back[1]), patterns[1]);
        assert_eq!(landed(&back[2]), patterns[2]);
        assert_eq!(landed(&back[0]), patterns[3]);
        assert_eq!(kept_layout(second), Some(UNDEFINED));
        assert_eq!(kept_layout(first), Some(GENERIC_READ));
        assert_eq!(crate::removal::layer_messages(host.device()), None);
        drop(copies);
        for object in objects {
            release_last(object);
        }
        ravana_watch::notices::unmapping(base, 16 << 20);
        ravana_watch::notices::freed(base, 16 << 20);
    }
    scopes::TESTED.store(0, Ordering::Relaxed);
    super::TESTED.set(false);
}

/// On the card with the pool shared and the title's barriers passed with
/// their layouts: a packed float target and a target of R8G8B8A8 over the
/// same section pages lie apart with `RAVANA_POOL_PACKED_APART`, so the
/// packed float target, written first, keeps its texels after the other is
/// taken into use over it and written, and is never given up; with the
/// switch at 0 they lie at one offset and the packed float target is given
/// up as the other is taken into use, as before. The debug layer, when it
/// is on, says nothing.
#[test]
fn packed_float_targets_keep_their_texels_beside_members_sharing_them() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    for (round, apart) in [(0_usize, true), (1, false)] {
        scopes::TESTED.store(LAYOUTS, Ordering::Relaxed);
        super::TESTED.set(true);
        APART_TESTED.set(Some(apart));
        let base = 0x7751_0000_0000_usize + round * (64 << 20);
        let section = 0x00B1_0000 + 2 * u64::try_from(round).unwrap();
        ravana_watch::notices::reserved(base, 16 << 20, (0x23, 0x2404));
        for at in [0, 4 << 20] {
            ravana_watch::notices::view_mapped(base + at, 1 << 20, section, 0);
        }
        let addresses = [0, 4 << 20].map(|at| u64::try_from(base + at).unwrap());
        let objects = [
            pool_target_of(addresses[0], 26),
            pool_target_of(addresses[1], 28),
        ];
        let copies = objects.map(|object| {
            unsafe { copy_of(object.expose_provenance(), Ask::Make) }
                .unwrap()
                .0
        });
        assert!(copies.iter().all(|copy| copy.shared()));
        let offsets = addresses.map(offset_of);
        assert_eq!(offsets[0] == offsets[1], !apart);
        let patterns = [0x6B_u8, 0xD2].map(|fill| {
            (0..256 * 32_u32)
                .map(|at| u8::try_from(at % 241).unwrap() ^ fill)
                .collect::<Vec<u8>>()
        });
        let uploads = patterns.each_ref().map(|bytes| upload_of(host, bytes));
        let back = make(host, Kind::ReadBack, 256 * 32).unwrap();
        let [scene, other] = &copies;
        let mut list = HostList::fresh(host).unwrap();
        write_in(&mut list, (objects[0], 26), scene, &uploads[0]);
        run_alone(host, list);
        let mut list = HostList::fresh(host).unwrap();
        write(&mut list, objects[1], other, &uploads[1]);
        assert_eq!(list.given_up(scene), !apart);
        run_alone(host, list);
        if apart {
            let list = HostList::fresh(host).unwrap();
            copy_between(
                &list,
                rows_in(&back.resource, 26),
                first_of(scene.texture()),
            );
            run_alone(host, list);
            assert_eq!(landed(&back), patterns[0]);
            assert_eq!(kept_layout(scene), Some(GENERIC_READ));
        } else {
            assert_eq!(kept_layout(scene), Some(UNDEFINED));
        }
        assert_eq!(crate::removal::layer_messages(host.device()), None);
        drop(copies);
        for object in objects {
            release_last(object);
        }
        ravana_watch::notices::unmapping(base, 16 << 20);
        ravana_watch::notices::freed(base, 16 << 20);
    }
    APART_TESTED.set(None);
    scopes::TESTED.store(0, Ordering::Relaxed);
    super::TESTED.set(false);
}

/// The side of the square targets of the test of kept bytes.
const SIDE: u32 = 256;

/// The bytes of a row of those targets, four a texel.
const PITCH: u32 = 4 * SIDE;

/// The title's object at `address` of the alias pool: a render target of
/// [`SIDE`] by [`SIDE`] texels of R8G8B8A8 made through the device, as the
/// title makes its own.
fn pool_square(address: u64) -> *mut c_void {
    pool_square_of(address, (0x1, RENDER_TARGET))
}

/// The title's object at `address` of the alias pool: a texture of
/// [`SIDE`] by [`SIDE`] texels of R8G8B8A8 with the title's resource
/// `flags`, made in `layout` through the device, as the title makes its
/// own.
fn pool_square_of(address: u64, (flags, layout): (u32, u32)) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 3,
        width: u64::from(SIDE),
        height: SIDE,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        flags,
        ..ResourceDescription::default()
    };
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::without_provenance_mut(8),
            address,
            &raw const description,
            layout,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// The place of a square target's first level in `buffer`, rows
/// [`PITCH`] bytes apart.
fn square_rows(buffer: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(28),
                    Width: SIDE,
                    Height: SIDE,
                    Depth: 1,
                    RowPitch: PITCH,
                },
            },
        },
    }
}

/// Records on `list` the title taking `object`, whose copy is `copy`, into
/// use from no layout to copy-dest behind every copy recorded before, its
/// texels copied from `upload`, and its barrier on to shader resource.
fn write_square(list: &mut HostList, object: *mut c_void, copy: &PcTexture, upload: &Buffer) {
    let resource = object.expose_provenance();
    let copies = Scope {
        sync: [0x200, 0x200],
        access: [0x800, 0x400],
    };
    let into = entry(
        resource,
        [0, 0x200],
        [0x8000_0000, 0x400],
        [UNDEFINED, COPY_DEST],
    );
    unsafe { record(list, &[copies], &[into]) };
    copy_between(
        list,
        first_of(copy.texture()),
        square_rows(&upload.resource),
    );
    let read = entry(
        resource,
        [0x200, 0x1],
        [0x400, 0x80],
        [COPY_DEST, SHADER_RESOURCE],
    );
    unsafe { record(list, &[], &[read]) };
}

/// The bytes of the square target's texels `buffer` holds.
fn square_landed(buffer: &Buffer) -> Vec<u8> {
    let read = std::ptr::with_exposed_provenance::<u8>(buffer.cpu);
    let bytes = usize::try_from(PITCH * SIDE).unwrap();
    unsafe { std::slice::from_raw_parts(read, bytes) }.to_vec()
}

/// On the card, with the pool shared: two square targets of the alias pool
/// share one page of the title's memory, the last quarter of the first's
/// and the first quarter of the second's. The first is written; the
/// second is taken into use, giving the first up, and written; the first
/// is taken into use again from no layout with no discard of the title's,
/// as the title reads what it wrote of a member outside the bytes another
/// shares, and read. With the limit the second lies over no more of the
/// first's memory than the page they share, and the first's upper half,
/// well clear of that page, reads back as it was written; without it the
/// second lies over all of the first, which reads back the second's
/// bytes.
#[test]
fn bytes_kept_outside_the_shared_page_read_back_as_written() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    let bytes = usize::try_from(PITCH * SIDE).unwrap();
    let upper = bytes / 2;
    for (round, limit) in [true, false].into_iter().enumerate() {
        scopes::TESTED.store(LAYOUTS, Ordering::Relaxed);
        super::TESTED.set(true);
        super::UNLIMITED.set(!limit);
        let base = 0x7745_0000_0000_usize + round * (64 << 20);
        let section = 0x00B3_0000 + u64::try_from(round).unwrap();
        ravana_watch::notices::reserved(base, 16 << 20, (0x23, 0x2404));
        let quarter = u64::from(PITCH * SIDE) * 3 / 4;
        ravana_watch::notices::view_mapped(base, 1 << 20, section, 0);
        ravana_watch::notices::view_mapped(base + (4 << 20), 1 << 20, section, quarter);
        let addresses = [0, 4 << 20].map(|at| u64::try_from(base + at).unwrap());
        let objects = addresses.map(pool_square);
        let copies = objects.map(|object| {
            unsafe { copy_of(object.expose_provenance(), Ask::Make) }
                .unwrap()
                .0
        });
        assert!(copies.iter().all(|copy| copy.shared()));
        let offsets = addresses.map(offset_of);
        assert_eq!(offsets[0] == offsets[1], !limit);
        let patterns = [0x6B_u8, 0xD2].map(|fill| {
            (0..u32::try_from(bytes).unwrap())
                .map(|at| u8::try_from(at % 253).unwrap() ^ fill)
                .collect::<Vec<u8>>()
        });
        let uploads = patterns.each_ref().map(|written| {
            let upload = make(host, Kind::Upload, u64::try_from(bytes).unwrap()).unwrap();
            assert!(ravana_sys::safe::write(upload.cpu, written));
            upload
        });
        let back = make(host, Kind::ReadBack, u64::try_from(bytes).unwrap()).unwrap();
        let [first, second] = &copies;
        let mut list = HostList::fresh(host).unwrap();
        write_square(&mut list, objects[0], first, &uploads[0]);
        run_alone(host, list);
        let mut list = HostList::fresh(host).unwrap();
        write_square(&mut list, objects[1], second, &uploads[1]);
        assert!(list.given_up(first));
        run_alone(host, list);
        let mut list = HostList::fresh(host).unwrap();
        let again = entry(
            objects[0].expose_provenance(),
            [0, 0x1],
            [0x8000_0000, 0x80],
            [UNDEFINED, SHADER_RESOURCE],
        );
        unsafe { record(&mut list, &[], &[again]) };
        copy_between(
            &list,
            square_rows(&back.resource),
            first_of(first.texture()),
        );
        run_alone(host, list);
        let read = square_landed(&back);
        assert_eq!(
            read[..upper] == patterns[0][..upper],
            limit,
            "round {round}: the first's upper half kept {} with the limit {limit}",
            read[..upper] == patterns[0][..upper]
        );
        drop(copies);
        for object in objects {
            release_last(object);
        }
        ravana_watch::notices::unmapping(base, 16 << 20);
        ravana_watch::notices::freed(base, 16 << 20);
    }
    scopes::TESTED.store(0, Ordering::Relaxed);
    super::TESTED.set(false);
    super::UNLIMITED.set(false);
}

/// The title's entry taking the whole of `object` into use from no layout
/// to `layout` with `access`, behind nothing, with its own discard.
fn discarded_into(object: *mut c_void, layout: u32, access: u32) -> TitleTexture {
    TitleTexture {
        flags: 1,
        ..entry(
            object.expose_provenance(),
            [0, 0x1],
            [0x8000_0000, access],
            [UNDEFINED, layout],
        )
    }
}

/// The title's objects of a pool at `base`, made after its pages are
/// mapped from `section`: two render targets over the same pages, then
/// two textures written only through unordered views over the next
/// section's, with their copies, which lie at one offset pair by pair.
fn pairs_sharing(base: usize, section: u64) -> ([*mut c_void; 4], [Arc<PcTexture>; 4]) {
    ravana_watch::notices::reserved(base, 16 << 20, (0x23, 0x2404));
    for (at, shown) in [
        (0, section),
        (4 << 20, section),
        (8 << 20, section + 1),
        (12 << 20, section + 1),
    ] {
        ravana_watch::notices::view_mapped(base + at, 1 << 20, shown, 0);
    }
    let addresses = [0, 4 << 20, 8 << 20, 12 << 20].map(|at| u64::try_from(base + at).unwrap());
    let objects = [
        pool_texture(addresses[0], 28, (0x1, RENDER_TARGET)),
        pool_texture(addresses[1], 28, (0x1, RENDER_TARGET)),
        pool_texture(addresses[2], 28, (0x4, UNORDERED_ACCESS)),
        pool_texture(addresses[3], 28, (0x4, UNORDERED_ACCESS)),
    ];
    let copies = objects.map(|object| {
        unsafe { copy_of(object.expose_provenance(), Ask::Make) }
            .unwrap()
            .0
    });
    assert!(copies.iter().all(|copy| copy.shared()));
    let offsets = addresses.map(offset_of);
    assert_eq!((offsets[0], offsets[2]), (offsets[1], offsets[3]));
    (objects, copies)
}

/// Runs on `host` the first target of `objects` written from `upload`,
/// then the second taken into use into the render-target layout with a
/// discard, which draws write, and read back into `back`: the texels it
/// shows.
fn drawn_after_a_discard(
    host: &crate::host::Host,
    (objects, copies): (&[*mut c_void; 4], &[Arc<PcTexture>; 4]),
    upload: &Buffer,
    back: &Buffer,
) -> Vec<u8> {
    let mut list = HostList::fresh(host).unwrap();
    write(&mut list, objects[0], &copies[0], upload);
    run_alone(host, list);
    let mut list = HostList::fresh(host).unwrap();
    let drawn = discarded_into(objects[1], RENDER_TARGET, 0x8);
    unsafe { record(&mut list, &[], &[drawn]) };
    let readable = entry(
        objects[1].expose_provenance(),
        [0x40, 0x200],
        [0x8, 0x800],
        [RENDER_TARGET, COPY_SOURCE],
    );
    unsafe { record(&mut list, &[], &[readable]) };
    copy_between(
        &list,
        rows_of(&back.resource),
        first_of(copies[1].texture()),
    );
    run_alone(host, list);
    landed(back)
}

/// On the card with the pool shared and the title's barriers passed with
/// their layouts: two render targets over the same section pages lie at
/// one offset, and so do two textures written only through unordered
/// views over other pages. The first of each pair is written. In one call
/// the title takes the second target into use for its shaders' reads and
/// the second unordered texture for their writes, each from no layout
/// with its own discard; the second unordered texture is then taken to
/// copy-source, and both are read back. With `RAVANA_POOL_ZEROS` the
/// target, cleared, and the unordered texture, given a copy of zeros, read
/// zeros, as the console's discard gives them, each left in the layout the
/// title named; with the switch at 0 both show their first's texels. Then
/// the first target is written again and the second taken into use into
/// the render-target layout with a discard, which draws write: it is given
/// nothing and still shows the first's texels. The debug layer, when it is
/// on, says nothing. The keeper rules are off, as the unordered textures,
/// each the other's partner, would otherwise have memory of their own.
#[test]
fn members_taken_into_use_for_shaders_read_zeros() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    keepers::TESTED.set(Some(Rules::NONE));
    for (round, zeros) in [(0_usize, true), (1, false)] {
        scopes::TESTED.store(LAYOUTS, Ordering::Relaxed);
        super::TESTED.set(true);
        crate::list::barrier::laid::zeros::TESTED.set(Some(zeros));
        let base = 0x7761_0000_0000_usize + round * (64 << 20);
        let section = 0x00C1_0000 + 2 * u64::try_from(round).unwrap();
        let (objects, copies) = pairs_sharing(base, section);
        let patterns = [0x4E_u8, 0xB1].map(|fill| {
            (0..256 * 32_u32)
                .map(|at| u8::try_from(at % 239).unwrap() ^ fill)
                .collect::<Vec<u8>>()
        });
        let uploads = patterns.each_ref().map(|bytes| upload_of(host, bytes));
        let back = [(); 3].map(|()| make(host, Kind::ReadBack, 256 * 32).unwrap());
        let mut list = HostList::fresh(host).unwrap();
        write(&mut list, objects[0], &copies[0], &uploads[0]);
        write(&mut list, objects[2], &copies[2], &uploads[1]);
        run_alone(host, list);
        let mut list = HostList::fresh(host).unwrap();
        let taken = [
            discarded_into(objects[1], SHADER_RESOURCE, 0x80),
            discarded_into(objects[3], UNORDERED_ACCESS, 0x10),
        ];
        unsafe { record(&mut list, &[], &taken) };
        let to_read = entry(
            objects[3].expose_provenance(),
            [0x1, 0x200],
            [0x10, 0x800],
            [UNORDERED_ACCESS, COPY_SOURCE],
        );
        unsafe { record(&mut list, &[], &[to_read]) };
        copy_between(
            &list,
            rows_of(&back[0].resource),
            first_of(copies[1].texture()),
        );
        copy_between(
            &list,
            rows_of(&back[1].resource),
            first_of(copies[3].texture()),
        );
        run_alone(host, list);
        let zero = vec![0_u8; 256 * 32];
        if zeros {
            assert_eq!(landed(&back[0]), zero, "the target taken for reads");
            assert_eq!(
                landed(&back[1]),
                zero,
                "the texture taken for unordered writes"
            );
        } else {
            assert_eq!(landed(&back[0]), patterns[0]);
            assert_eq!(landed(&back[1]), patterns[1]);
        }
        assert_eq!(kept_layout(&copies[1]), Some(GENERIC_READ));
        assert_eq!(kept_layout(&copies[3]), Some(COPY_SOURCE));
        let drawn = drawn_after_a_discard(host, (&objects, &copies), &uploads[0], &back[2]);
        assert_eq!(drawn, patterns[0], "the target taken to be drawn");
        assert_eq!(crate::removal::layer_messages(host.device()), None);
        drop(copies);
        for object in objects {
            release_last(object);
        }
        ravana_watch::notices::unmapping(base, 16 << 20);
        ravana_watch::notices::freed(base, 16 << 20);
    }
    crate::list::barrier::laid::zeros::TESTED.set(None);
    keepers::TESTED.set(None);
    scopes::TESTED.store(0, Ordering::Relaxed);
    super::TESTED.set(false);
}

/// A member at `address` over `pages` whole pages of `section` from page
/// `first`, as many bytes of the title's as on the host, a texture of the
/// title's resource `flags` or, with none, a buffer.
fn member_of(address: u64, (section, first, pages): (u64, u64, u64), flags: Option<u32>) -> Sized {
    let size = pages * PAGE;
    Sized {
        address,
        end: address + size,
        shape: buffer_shape(size),
        one: one(size, PAGE, 0),
        runs: (first..first + pages)
            .map(|page| run(section, page, 0, PAGE))
            .collect(),
        digest: 0,
        texture: flags.map(|flags| texture_of(28, flags)),
    }
}

/// The history rule keeps out of the heaps a texture written through
/// unordered views that shares the title's memory, where the card's room
/// holds its copy: the first member, over the pages a target and a buffer
/// share with it, is kept out and the rest packed without it, the buffer
/// over the target and the third, written through unordered views over
/// pages of its own, past them; the heaps are as large as with it, so
/// keeping it out cost its four mebibytes, and the members laid out count
/// their partners among themselves. With too little room or no figures,
/// told as refused, or the rule off, every member is packed as before.
#[test]
fn histories_are_kept_out_of_the_heaps_where_the_card_has_room() {
    let members = || {
        vec![
            member_of(0x10_0000, (1, 0, 64), Some(0x4)),
            member_of(0x50_0000, (1, 0, 64), Some(0x1)),
            member_of(0x90_0000, (2, 0, 32), Some(0x4)),
            member_of(0xB0_0000, (1, 0, 16), None),
        ]
    };
    let split = histories_out(Rules::ALL, Some(64 * MIB), members(), 1);
    let addresses = |members: &[Sized]| members.iter().map(|one| one.address).collect::<Vec<_>>();
    assert_eq!(addresses(&split.out), [0x10_0000]);
    assert_eq!(addresses(&split.laid), [0x50_0000, 0x90_0000, 0xB0_0000]);
    assert_eq!(split.arranged.packed.offsets, [0, 4 * MIB, 0]);
    assert_eq!(
        split.histories,
        Out {
            members: 1,
            bytes: 4 * MIB,
            cost: 4 * MIB,
            refused: false
        }
    );
    let partners: Vec<u32> = split
        .arranged
        .facts
        .iter()
        .map(|facts| facts.partners)
        .collect();
    assert_eq!(partners, [1, 0, 1]);
    for (rules, room, refused) in [
        (Rules::ALL, Some(4 * MIB), true),
        (Rules::ALL, None, true),
        (Rules::NONE, Some(64 * MIB), false),
    ] {
        let split = histories_out(rules, room, members(), 1);
        assert!(split.out.is_empty());
        assert_eq!(split.laid.len(), 4);
        assert_eq!(split.arranged.packed.offsets, [0, 0, 4 * MIB, 0]);
        assert_eq!(split.histories.refused, refused);
        assert_eq!(split.histories.cost, 0);
    }
}

/// Records on `list` the title taking the square texture `object`, whose
/// copy is `copy`, into use from no layout to copy-dest, its texels copied
/// from `upload`, and its barrier on to shader resource, as
/// [`write_square`] does; a copy the title's barriers do not lay out is
/// moved by the list for the copy, as Ravana's own uses move it.
fn write_moved(list: &mut HostList, object: *mut c_void, copy: &Arc<PcTexture>, upload: &Buffer) {
    let resource = object.expose_provenance();
    let copies = Scope {
        sync: [0x200, 0x200],
        access: [0x800, 0x400],
    };
    let into = entry(
        resource,
        [0, 0x200],
        [0x8000_0000, 0x400],
        [UNDEFINED, COPY_DEST],
    );
    unsafe { record(list, &[copies], &[into]) };
    if copy.laid().is_none() {
        list.want(copy, 0x400);
    }
    copy_between(
        list,
        first_of(copy.texture()),
        square_rows(&upload.resource),
    );
    let read = entry(
        resource,
        [0x200, 0x1],
        [0x400, 0x80],
        [COPY_DEST, SHADER_RESOURCE],
    );
    unsafe { record(list, &[], &[read]) };
}

/// Records on `list` the title taking the square texture `object`, whose
/// copy is `copy`, into use again from no layout to shader resource with no
/// discard of its own, as a history is in the frame after it was written,
/// and the copy's texels copied into `back`; a copy the title's barriers do
/// not lay out is moved by the list for the copy.
fn read_again(list: &mut HostList, object: *mut c_void, copy: &Arc<PcTexture>, back: &Buffer) {
    let again = entry(
        object.expose_provenance(),
        [0, 0x1],
        [0x8000_0000, 0x80],
        [UNDEFINED, SHADER_RESOURCE],
    );
    unsafe { record(list, &[], &[again]) };
    if copy.laid().is_none() {
        list.want(copy, 0x800);
    }
    copy_between(list, square_rows(&back.resource), first_of(copy.texture()));
}

/// On the card with the pool shared, at either barrier level: a square
/// texture written only through unordered views and a square render target
/// over the same section pages, each all of the other's bytes. With
/// `RAVANA_POOL_HISTORIES` the texture, a history, has memory of its own
/// outside the pool's heaps and the target a place in them; the texture is
/// written, the target taken into use and written, which gives nothing up,
/// and the texture taken into use again from no layout with no discard, as
/// a history is in the next frame, and read: it reads exactly the texels it
/// was given. With the switch at 0 the two lie at one offset, the target's
/// taking gives the texture up, and the texture reads other bytes. The
/// debug layer, when it is on, says nothing.
#[test]
fn histories_keep_their_texels_beside_members_sharing_their_memory() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    let bytes = usize::try_from(PITCH * SIDE).unwrap();
    let rounds = [
        (SCOPES, true),
        (SCOPES, false),
        (LAYOUTS, true),
        (LAYOUTS, false),
    ];
    for (round, (level, kept)) in rounds.into_iter().enumerate() {
        scopes::TESTED.store(level, Ordering::Relaxed);
        super::TESTED.set(true);
        keepers::TESTED.set(Some(Rules {
            histories: kept,
            ..Rules::NONE
        }));
        let base = 0x7771_0000_0000_usize + round * (64 << 20);
        let section = 0x00D1_0000 + u64::try_from(round).unwrap();
        ravana_watch::notices::reserved(base, 16 << 20, (0x23, 0x2404));
        for at in [0, 4 << 20] {
            ravana_watch::notices::view_mapped(base + at, 1 << 20, section, 0);
        }
        let addresses = [0, 4 << 20].map(|at| u64::try_from(base + at).unwrap());
        let objects = [
            pool_square_of(addresses[0], (0x4, UNORDERED_ACCESS)),
            pool_square(addresses[1]),
        ];
        let copies = objects.map(|object| {
            unsafe { copy_of(object.expose_provenance(), Ask::Make) }
                .unwrap()
                .0
        });
        assert_eq!(copies[0].shared(), !kept, "round {round}");
        assert!(copies[1].shared(), "round {round}");
        let offsets = addresses.map(offset_of);
        if kept {
            assert_eq!(offsets[0], None, "round {round}");
        } else {
            assert_eq!(offsets[0], offsets[1], "round {round}");
        }
        let patterns = [0x3C_u8, 0xA7].map(|fill| {
            (0..u32::try_from(bytes).unwrap())
                .map(|at| u8::try_from(at % 233).unwrap() ^ fill)
                .collect::<Vec<u8>>()
        });
        let uploads = patterns.each_ref().map(|written| {
            let upload = make(host, Kind::Upload, u64::try_from(bytes).unwrap()).unwrap();
            assert!(ravana_sys::safe::write(upload.cpu, written));
            upload
        });
        let back = make(host, Kind::ReadBack, u64::try_from(bytes).unwrap()).unwrap();
        let [history, other] = &copies;
        let mut list = HostList::fresh(host).unwrap();
        write_moved(&mut list, objects[0], history, &uploads[0]);
        run_alone(host, list);
        let mut list = HostList::fresh(host).unwrap();
        write_square(&mut list, objects[1], other, &uploads[1]);
        assert_eq!(list.given_up(history), !kept, "round {round}");
        run_alone(host, list);
        let mut list = HostList::fresh(host).unwrap();
        read_again(&mut list, objects[0], history, &back);
        run_alone(host, list);
        let kept_texels = square_landed(&back) == patterns[0];
        assert_eq!(
            kept_texels, kept,
            "round {round}: the history kept its texels {kept_texels} with the rule {kept}"
        );
        assert_eq!(crate::removal::layer_messages(host.device()), None);
        drop(copies);
        for object in objects {
            release_last(object);
        }
        ravana_watch::notices::unmapping(base, 16 << 20);
        ravana_watch::notices::freed(base, 16 << 20);
    }
    keepers::TESTED.set(None);
    scopes::TESTED.store(0, Ordering::Relaxed);
    super::TESTED.set(false);
}

/// On the card with the pool shared, whether the copy of the first of two
/// textures over `section`, mapped at `base`, is kept out of the pool's
/// heaps as the title's first barrier naming the texture makes it, with
/// `rules`: the first a square texture of `first`, its title flags and the
/// layout it is made in, over the section from its start; the second a
/// render target over it from `from` bytes in, square or, `small`, of 64
/// by 32 texels, whose copy, made before, lays the pool out and lies in its
/// heaps; `taken` the title's entry for the first.
fn kept_at_first_use(
    host: &crate::host::Host,
    (base, section): (usize, u64),
    (first, (from, small)): ((u32, u32), (u64, bool)),
    taken: impl FnOnce(*mut c_void) -> TitleTexture,
    rules: Rules,
) -> bool {
    keepers::TESTED.set(Some(rules));
    ravana_watch::notices::reserved(base, 16 << 20, (0x23, 0x2404));
    ravana_watch::notices::view_mapped(base, 1 << 20, section, 0);
    ravana_watch::notices::view_mapped(base + (4 << 20), 1 << 20, section, from);
    let addresses = [0, 4 << 20].map(|at| u64::try_from(base + at).unwrap());
    let partner_object = if small {
        pool_target(addresses[1])
    } else {
        pool_square(addresses[1])
    };
    let objects = [pool_square_of(addresses[0], first), partner_object];
    let (partner, _) = unsafe { copy_of(objects[1].expose_provenance(), Ask::Make) }.unwrap();
    assert!(partner.shared());
    let mut list = HostList::fresh(host).unwrap();
    unsafe { record(&mut list, &[], &[taken(objects[0])]) };
    run_alone(host, list);
    let (copy, _) = unsafe { copy_of(objects[0].expose_provenance(), Ask::Peek) }.unwrap();
    let kept = !copy.shared();
    drop((copy, partner));
    for object in objects {
        release_last(object);
    }
    ravana_watch::notices::unmapping(base, 16 << 20);
    ravana_watch::notices::freed(base, 16 << 20);
    keepers::TESTED.set(None);
    kept
}

/// On the card with the pool shared and the title's barriers passed with
/// their layouts, a copy made by the title's first barrier naming its
/// texture: a render target over the same pages as another, taken from no
/// layout into the shader-resource layout with no discard, has memory of
/// its own with `RAVANA_POOL_READ_FIRST` and a place in the heaps with the
/// switch at 0 or with the title's discard on the barrier; a texture
/// written only through unordered views, taken from no layout into
/// unordered access, whose last quarter another target shares, holding
/// more besides, has memory of its own with `RAVANA_POOL_UNORDERED_FIRST`
/// and a place in the heaps with the switch at 0 or where the other target
/// lies wholly in it.
#[test]
fn members_first_read_or_written_unordered_have_memory_of_their_own() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    scopes::TESTED.store(LAYOUTS, Ordering::Relaxed);
    super::TESTED.set(true);
    let read = |discard: bool| {
        move |object: *mut c_void| TitleTexture {
            flags: u32::from(discard),
            ..entry(
                object.expose_provenance(),
                [0, 0x1],
                [0x8000_0000, 0x80],
                [UNDEFINED, SHADER_RESOURCE],
            )
        }
    };
    let unordered = |object: *mut c_void| {
        entry(
            object.expose_provenance(),
            [0, 0x1],
            [0x8000_0000, 0x10],
            [UNDEFINED, UNORDERED_ACCESS],
        )
    };
    let read_first = Rules {
        read_first: true,
        ..Rules::NONE
    };
    let unordered_first = Rules {
        unordered_first: true,
        ..Rules::NONE
    };
    let target = (0x1, RENDER_TARGET);
    let written = (0x4, UNORDERED_ACCESS);
    let quarter = u64::from(PITCH * SIDE) * 3 / 4;
    let place = |round: usize| {
        (
            0x7781_0000_0000_usize + round * (64 << 20),
            0x00E1_0000 + u64::try_from(round).unwrap(),
        )
    };
    let read_rounds = [
        (false, read_first, true),
        (false, Rules::NONE, false),
        (true, read_first, false),
    ];
    for (round, (discard, rules, kept)) in read_rounds.into_iter().enumerate() {
        let taken = read(discard);
        let found = kept_at_first_use(host, place(round), (target, (0, false)), taken, rules);
        assert_eq!(found, kept, "round {round}");
    }
    let unordered_rounds = [
        ((quarter, false), unordered_first, true),
        ((0, true), unordered_first, false),
        ((quarter, false), Rules::NONE, false),
    ];
    for (round, (partner, rules, kept)) in unordered_rounds.into_iter().enumerate() {
        let at = place(read_rounds.len() + round);
        let found = kept_at_first_use(host, at, (written, partner), unordered, rules);
        assert_eq!(found, kept, "round {}", read_rounds.len() + round);
    }
    scopes::TESTED.store(0, Ordering::Relaxed);
    super::TESTED.set(false);
}
