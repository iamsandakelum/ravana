//! The tests of textures read through their records, lowered tidied and
//! untidied, run on WARP and on the card: a table's textures for reading
//! take the view of the image handle their records name, whatever the
//! entries' views hold, and read what their lists and title slots read
//! where the records name no view, are unmarked or lie past the image:
//! loads of a 2D texture and of a 2D array, a size query, a point sample
//! and a gather each give what the plain translation gives through the
//! entries' views. A record naming a view of another kind, a handle past
//! the region or a kind none knows reads the null of the texture's
//! dimension, zeros through a null view. In a waterfall each lane reads its
//! own record; a descriptor read as numbers takes the sizes of its
//! record's view; a pixel program's samples and level queries take records
//! alike; and a translation names what it reads through records and leaves
//! what they do not read as it was.

use ravana_d3d::{TexelFormat, TextureView};

use super::card::{
    Entry, HeapView, Held, LANES, LOADED, STORED, TABLE_SLOT, gpus, lane_program, lanes_ran_imaged,
    lowered_with, table_program, validated_with,
};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::stage_tests::{TARGET, element, pixel_input, pixel_reading, pixel_signatures};
use super::{LowerInput, LowerOutput, Refusal, lower_program};
use crate::dxil::signature::Semantic;
use crate::dxil::tests::signed;
use crate::emit::binding::{
    BY_ADDRESS, HostWord, IMAGE_KIND, IMAGE_SLOT, LISTS_SLOT, NO_KIND, WordKind, texture_null,
};
use crate::emit::switches::Optimisation;
use crate::encode::{
    LITERAL, exp, int, mimg, mubuf, smem, smem_offset, sop1, sopp, vgpr, vintrp, vop1, vop2, vopc,
};
use crate::native::{self, ResourceKind, RootKind, Stage};
use crate::prepare::prepare;

/// The image's slot the table's records start at.
const RECORD_SLOT: u32 = 4;

/// The heap slot the view of the table's first entry lies at, the others'
/// after it, as the entries' lists and title slots give them.
const VIEWS_AT: u32 = 8;

/// The heap slot of image handle 0.
const BASE: u32 = 16;

/// The image handles of the tests' region.
const HANDLES: u32 = 8;

/// The heap slot of the first null, past the handles.
const NULLS: u32 = BASE + HANDLES;

/// The tag of a record.
const TAG: u32 = u32::from_le_bytes(*b"Rv:v");

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The first SGPR the entries' descriptors are loaded into, eight each.
const DESCRIPTORS: u32 = 16;

/// The first SGPR of the immediate sampler.
const SAMPLER: u32 = 96;

/// The first of the VGPRs a lane's texel is addressed in: x, y, then a
/// slice, and a level.
const AT: u32 = 30;

/// The first of the VGPRs a lane's texel centre is made in, as floats.
const UV: u32 = 34;

/// The VGPRs the programs have.
const VGPRS: u16 = 48;

/// The width and height of the textures.
const SIDE: u32 = 8;

/// The dimension of a 1D texture.
const ROW: u32 = 0;

/// The dimension of a 2D texture.
const FLAT: u32 = 1;

/// The dimension of a 3D texture.
const VOLUME: u32 = 2;

/// The dimension of a cube.
const CUBE: u32 = 3;

/// The dimension of a 2D array.
const ARRAY: u32 = 5;

/// The inline constant 0.5.
const INLINE_HALF: u32 = 240;

/// The words of an immediate sampler of point filters that clamps on
/// every axis and reads levels 0 to 15.
const POINT: [u32; 4] = [0x3092, 0x00F0_0000, 0x0400_0000, 0];

/// The mark of the 2D texture the tests read.
const FLAT_MARK: u32 = 1;

/// The mark of the 2D array the tests read.
const ARRAY_MARK: u32 = 2;

/// The mark of a texture a test must not read.
const DECOY: u32 = 9;

/// The float of the small integer `value`.
fn small(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap())
}

/// Channel `channel` of texel (x, y) of layer `layer` of the texture
/// marked `mark`: a thousand a mark, x plus 8y plus 64 a layer, and a
/// quarter a channel.
fn value(mark: u32, [x, y, layer]: [u32; 3], channel: u32) -> f32 {
    small(1000 * mark + x + SIDE * y + SIDE * SIDE * layer) + small(channel) * 0.25
}

/// The texels of the texture marked `mark`, `side` by `side` texels a
/// layer and `layers` layers, four floats a texel.
fn texels(mark: u32, side: u32, layers: u32) -> Vec<u8> {
    (0..layers)
        .flat_map(|layer| (0..side).flat_map(move |y| (0..side).map(move |x| [x, y, layer])))
        .flat_map(|at| (0..4).map(move |channel| value(mark, at, channel)))
        .flat_map(f32::to_le_bytes)
        .collect()
}

/// The texels of a row `width` texels wide of the texture marked `mark`,
/// four floats a texel.
fn row_texels(mark: u32, width: u32) -> Vec<u8> {
    (0..width)
        .flat_map(|x| (0..4).map(move |channel| value(mark, [x, 0, 0], channel)))
        .flat_map(f32::to_le_bytes)
        .collect()
}

/// A view for reading at heap slot `slot` of the one texel of one float
/// `texel` holds.
const fn one_texel(slot: u32, texel: &[u8]) -> HeapView<'_> {
    HeapView {
        slot,
        writable: false,
        held: Held::Texture(TexelFormat::R32Float, [1, 1, 1], TextureView::Single, texel),
    }
}

/// A view for reading at heap slot `slot` of `texels`, `side` by `side`
/// texels a layer and `layers` layers, as `view` sees them.
const fn texture(
    slot: u32,
    (side, layers, view): (u32, u32, TextureView),
    texels: &[u8],
) -> HeapView<'_> {
    HeapView {
        slot,
        writable: false,
        held: Held::Texture(TexelFormat::Rgba32Float, [side, side, layers], view, texels),
    }
}

/// The slot of a record of kind word `kind`, its image fields 0.
const fn record(kind: u32) -> [u32; 8] {
    [TAG, 0, 0, kind, 0, 0, 0, 0]
}

/// The image of a view heap holding a record of each of `kinds` from the
/// table's slot on.
fn image(kinds: &[u32]) -> Vec<u32> {
    let mut dwords = vec![0; 8 * RECORD_SLOT as usize];
    for &kind in kinds {
        dwords.extend_from_slice(&record(kind));
    }
    dwords.resize(dwords.len() + 64, 0);
    dwords
}

/// The tests' host: textures read through their records, the region's
/// handles from [`BASE`], tables read through lists where `lists`.
fn facts(lists: bool) -> HostFacts {
    HostFacts {
        image_records: true,
        handle_base: BASE,
        handles: HANDLES,
        table_lists: lists,
        ..HostFacts::default()
    }
}

/// The tests' host without records.
fn plain(lists: bool) -> HostFacts {
    HostFacts {
        table_lists: lists,
        ..HostFacts::default()
    }
}

/// The switches with handles made once where `once`, else in each block.
fn once(once: bool) -> LowerSwitches {
    LowerSwitches {
        handles_once: once,
        ..LowerSwitches::default()
    }
}

/// A compute program of one wave running `words` through a table of
/// `count` image entries of eight dwords for reading, the n-th at the
/// table's dword 8n.
fn imaging(words: &[u32], count: u32) -> native::Program {
    let entries: Vec<Entry> = (0..count)
        .map(|entry| (ResourceKind::Srv, 8 * entry, 0))
        .collect();
    let mut native = table_program(words, &entries, false);
    for binding in &mut native.bindings {
        if binding.root == RootKind::Table {
            binding.descriptor_dwords = 8;
        }
    }
    native.vgprs = VGPRS;
    native
}

/// The words loading the eight-dword descriptors of the table's first
/// `count` entries into s16 on.
fn loaded(count: u32) -> Vec<u32> {
    let mut words = vec![
        sop1("s_mov_b32", ADDRESS, 6),
        sop1("s_mov_b32", ADDRESS + 1, int(0)),
    ];
    for entry in 0..count {
        words.extend(smem(
            "s_load_dwordx8",
            DESCRIPTORS + 8 * entry,
            ADDRESS,
            32 * entry,
        ));
    }
    words
}

/// The image instruction `name` of data VGPR `data` at address VGPR
/// `address` through entry `entry`'s descriptor and the immediate sampler,
/// of dimension `dim`, the channels `dmask` names.
fn image_op(name: &str, [data, address, entry]: [u32; 3], [dim, dmask]: [u32; 2]) -> Vec<u32> {
    let [head, tail] = mimg(name, data, address, DESCRIPTORS + 8 * entry, SAMPLER);
    vec![
        (head & !(0x7 << 3) & !(0xF << 8)) | (dim << 3) | (dmask << 8),
        tail,
    ]
}

/// The words setting the four SGPRs from [`SAMPLER`] to the sampler
/// `words`.
fn immediate(words: [u32; 4]) -> Vec<u32> {
    (SAMPLER..)
        .zip(words)
        .flat_map(|(register, word)| [sop1("s_mov_b32", register, LITERAL), word])
        .collect()
}

/// The words making in `register` the centre of texel n of a level
/// [`SIDE`] wide, (n + 0.5) / 8, n the integer in VGPR `from`.
fn centre(register: u32, from: u32) -> Vec<u32> {
    vec![
        vop1("v_cvt_f32_u32", register, vgpr(from)),
        vop2("v_add_f32", register, INLINE_HALF, register),
        vop2("v_mul_f32", register, LITERAL, register),
        (1.0 / small(SIDE)).to_bits(),
    ]
}

/// The lanes' dwords: the lane, its x, its y and its slice.
fn lanes() -> Vec<[u32; 4]> {
    (0..LANES)
        .map(|lane| [lane, lane & 7, lane >> 3, lane & 1])
        .collect()
}

/// The user data `output` reads, as the tests' host gives each word: the
/// table's place among the heap's views in s6 and its list at place 0,
/// its records at [`RECORD_SLOT`] of an image of `slots` slots.
fn user_data(output: &LowerOutput, slots: u32) -> Vec<u32> {
    let mut data = vec![0; 16];
    data[6] = VIEWS_AT * 32;
    for word in &output.user_data {
        let value = match word.kind {
            WordKind::Host(HostWord::TableRecords) => RECORD_SLOT * 32,
            WordKind::Host(HostWord::ImageSlots) => slots,
            WordKind::Host(HostWord::TableList) => 0,
            _ => continue,
        };
        data[usize::try_from(word.index).unwrap()] = value;
    }
    data
}

/// The dwords each lane stores, `blocks` blocks, after one group of
/// `output` runs on `gpu` with the heap holding `views` and the image
/// `image` of `slots` slots, each table read through its list, naming the
/// entries' title slots, where the program reads one.
fn ran(
    gpu: &mut ravana_d3d::Gpu,
    output: &LowerOutput,
    (views, image, slots): (&[HeapView<'_>], &[u32], u32),
    blocks: usize,
) -> Vec<Vec<u32>> {
    let lists: Vec<u32> = (0..8).map(|entry| VIEWS_AT + entry).collect();
    let listed = output.finished.root_srvs.contains(&LISTS_SLOT);
    lanes_ran_imaged(
        gpu,
        output,
        &user_data(output, slots),
        (&lanes(), blocks),
        (views, listed.then_some(&lists[..]), image),
    )
}

/// The program loading a lane's texel of entry 0's 2D texture and of
/// entry 1's 2D array at the lane's slice, asking the array's size at
/// level 0, and sampling at level 0 and gathering the red channels at the
/// lane's texel centre of the 2D texture through the point sampler, each
/// stored in a block of its own.
fn reading() -> native::Program {
    let body = [
        loaded(2),
        immediate(POINT),
        vec![
            vop1("v_mov_b32", AT, vgpr(LOADED + 1)),
            vop1("v_mov_b32", AT + 1, vgpr(LOADED + 2)),
            vop1("v_mov_b32", AT + 2, vgpr(LOADED + 3)),
            vop1("v_mov_b32", AT + 3, int(0)),
        ],
        centre(UV, LOADED + 1),
        centre(UV + 1, LOADED + 2),
        image_op("image_load", [STORED, AT, 0], [FLAT, 0xF]),
        image_op("image_load", [STORED + 4, AT, 1], [ARRAY, 0xF]),
        image_op("image_get_resinfo", [STORED + 8, AT + 3, 1], [ARRAY, 0xF]),
        image_op("image_sample_lz", [STORED + 12, UV, 0], [FLAT, 0xF]),
        image_op("image_gather4_lz", [STORED + 16, UV, 0], [FLAT, 0x1]),
    ]
    .concat();
    let stored: Vec<u32> = (0..5).map(|block| STORED + 4 * block).collect();
    imaging(&lane_program(&body, &stored, None), 2)
}

/// What a lane of [`reading`] loads and samples where entry 0 holds the
/// 2D texture and entry 1 the 2D array: the loads' texels, the array's
/// size and the sample's texel; the gather's block left out.
fn read_as_made(lane: u32) -> Vec<u32> {
    let [x, y, slice] = [lane & 7, lane >> 3, lane & 1];
    let flat = (0..4).map(|channel| value(FLAT_MARK, [x, y, 0], channel).to_bits());
    let layer = (0..4).map(|channel| value(ARRAY_MARK, [x, y, slice], channel).to_bits());
    let sampled = (0..4).map(|channel| value(FLAT_MARK, [x, y, 0], channel).to_bits());
    flat.chain(layer)
        .chain([SIDE, SIDE, 2, 1])
        .chain(sampled)
        .collect()
}

/// Loads, a size query, a sample and a gather of textures read through
/// their records give what the plain translation gives through the
/// entries' views, those reading the 2D texture and the array's texels:
/// through the image handles their records name, whatever the entries'
/// lists and title slots hold; and through those where the records name no
/// view, are unmarked or lie past the image's slots, whatever the handles'
/// slots hold. Tables read through lists or at their title slots, handles
/// made once or in each block, on WARP and on the card.
#[test]
fn textures_read_through_their_records_as_through_their_views() {
    let native = reading();
    let flat = texels(FLAT_MARK, SIDE, 1);
    let layered = texels(ARRAY_MARK, SIDE, 2);
    let decoy_flat = texels(DECOY, SIDE, 1);
    let decoy_layered = texels(DECOY, SIDE, 2);
    let single = (SIDE, 1, TextureView::Single);
    let array = (SIDE, 2, TextureView::Array);
    let viewed = [
        texture(VIEWS_AT, single, &flat),
        texture(VIEWS_AT + 1, array, &layered),
        texture(BASE + 3, single, &decoy_flat),
        texture(BASE + 5, array, &decoy_layered),
    ];
    let handled = [
        texture(VIEWS_AT, single, &decoy_flat),
        texture(VIEWS_AT + 1, array, &decoy_layered),
        texture(BASE + 3, single, &flat),
        texture(BASE + 5, array, &layered),
    ];
    let named = image(&[IMAGE_KIND | 3, IMAGE_KIND | 5]);
    let unnamed = image(&[NO_KIND, NO_KIND]);
    let unmarked = image(&[0, 0]);
    let cases = [
        ("named handles", &named, 64, &handled),
        ("no view named", &unnamed, 64, &viewed),
        ("unmarked", &unmarked, 64, &viewed),
        ("past the image", &named, RECORD_SLOT, &viewed),
    ];
    let mut gpus = gpus();
    for lists in [false, true] {
        let before = validated_with(&native, plain(lists), LowerSwitches::default());
        for made_once in [true, false] {
            let output = validated_with(&native, facts(lists), once(made_once));
            assert_eq!(output.image_reads, [(TABLE_SLOT, 0), (TABLE_SLOT, 1)]);
            for gpu in &mut gpus {
                let wanted = ran(gpu, &before, (&viewed, &named, 64), 5);
                for (got, lane) in wanted.iter().zip(0_u32..) {
                    assert_eq!(got[..16], read_as_made(lane), "plain, lane {lane}");
                }
                for (case, image, slots, views) in &cases {
                    let got = ran(gpu, &output, (&views[..], image, *slots), 5);
                    assert_eq!(got, wanted, "{case}, lists {lists}, once {made_once}");
                }
            }
        }
    }
}

/// The marks of the nulls the null test fills: each texture dimension it
/// reads, with the classes beside its float one, at the place the host
/// lays them, `100 + place` each, a 2D texture's float null a view of
/// nothing.
fn null_views(markers: &[Vec<u8>]) -> Vec<HeapView<'_>> {
    let dimensions = [
        (1, (1, 1, TextureView::Row)),
        (7, (1, 1, TextureView::Array)),
        (4, (1, 1, TextureView::Volume)),
        (5, (2, 6, TextureView::Cube)),
        (2, (1, 1, TextureView::Single)),
    ];
    let mut views = Vec::new();
    for (kind, shape) in dimensions {
        for class in 0..3 {
            let place = texture_null(kind, class);
            let slot = NULLS + place;
            if kind == 2 && class == 0 {
                views.push(HeapView {
                    slot,
                    writable: false,
                    held: Held::Nothing,
                });
                continue;
            }
            let marked = &markers[usize::try_from(place).unwrap()];
            views.push(texture(slot, shape, marked));
        }
    }
    views
}

/// A record naming a buffer's view, a handle past the region or a kind
/// none knows reads the null of each texture's dimension past the
/// handles, whatever the entries' views hold: a 2D texture's view of
/// nothing loads zeros and has no size; the nulls of a 2D array, a volume,
/// a 1D texture and a cube are read at their own places, each marked by
/// its place, the cube by its size.
#[test]
fn records_naming_no_handle_read_the_null_of_their_dimension() {
    let body = [
        loaded(5),
        vec![
            vop1("v_mov_b32", AT, int(0)),
            vop1("v_mov_b32", AT + 1, int(0)),
            vop1("v_mov_b32", AT + 2, int(0)),
        ],
        image_op("image_load", [STORED, AT, 0], [FLAT, 0xF]),
        image_op("image_load", [STORED + 4, AT, 1], [ARRAY, 0xF]),
        image_op("image_load", [STORED + 8, AT, 2], [VOLUME, 0xF]),
        image_op("image_load", [STORED + 12, AT, 3], [ROW, 0xF]),
        image_op("image_get_resinfo", [STORED + 16, AT, 0], [FLAT, 0xF]),
        image_op("image_get_resinfo", [STORED + 20, AT, 4], [CUBE, 0xF]),
    ]
    .concat();
    let stored: Vec<u32> = (0..6).map(|block| STORED + 4 * block).collect();
    let native = imaging(&lane_program(&body, &stored, None), 5);
    let markers: Vec<Vec<u8>> = (0..27)
        .map(|place| {
            let side = if (21..24).contains(&place) { 2 } else { 1 };
            let layers = if (21..24).contains(&place) { 6 } else { 1 };
            (0..side * side * layers)
                .flat_map(|_| (0..4).map(move |channel| small(100 + place) + small(channel) * 0.25))
                .flat_map(f32::to_le_bytes)
                .collect()
        })
        .collect();
    let decoys = [
        texels(DECOY, SIDE, 1),
        texels(DECOY, SIDE, 2),
        texels(DECOY, SIDE, SIDE),
        row_texels(DECOY, SIDE),
        texels(DECOY, 3, 6),
    ];
    let mut views = null_views(&markers);
    views.extend([
        texture(VIEWS_AT, (SIDE, 1, TextureView::Single), &decoys[0]),
        texture(VIEWS_AT + 1, (SIDE, 2, TextureView::Array), &decoys[1]),
        texture(VIEWS_AT + 2, (SIDE, SIDE, TextureView::Volume), &decoys[2]),
        texture(VIEWS_AT + 3, (SIDE, 1, TextureView::Row), &decoys[3]),
        texture(VIEWS_AT + 4, (3, 6, TextureView::Cube), &decoys[4]),
    ]);
    let marked = |place: u32| {
        (0..4).map(move |channel| (small(100 + place) + small(channel) * 0.25).to_bits())
    };
    let wanted: Vec<u32> = [0; 4]
        .into_iter()
        .chain(marked(texture_null(7, 0)))
        .chain(marked(texture_null(4, 0)))
        .chain(marked(texture_null(1, 0)))
        .chain([0, 0, 1, 0])
        .chain([2, 2, 1, 1])
        .collect();
    let kinds = [
        BY_ADDRESS,
        IMAGE_KIND | HANDLES,
        IMAGE_KIND | 0xF_FFFF,
        0x5290_0000,
    ];
    let mut gpus = gpus();
    for lists in [false, true] {
        let output = validated_with(&native, facts(lists), LowerSwitches::default());
        for gpu in &mut gpus {
            for kind in kinds {
                let got = ran(gpu, &output, (&views, &image(&[kind; 5]), 64), 6);
                for (lane, stored) in got.iter().enumerate() {
                    assert_eq!(
                        *stored, wanted,
                        "kind {kind:#x}, lists {lists}, lane {lane}"
                    );
                }
            }
        }
    }
}

/// The console compiler's waterfall over each lane's table entry, 0 for
/// an even lane and 1 for an odd one, a texel loaded in each pass: each
/// lane reads its own record, entry 0's naming the handle of a texture of
/// 1.0 and entry 1's no view, read through its title slot's texture of
/// 2.0, the two kinds in one wave; the entries, read at a place each lane
/// computes, are named among none.
#[test]
fn a_waterfall_reads_each_lanes_own_record() {
    const OFFSET: u32 = 18;
    const PICKED: u32 = 64;
    const REMAINING: u32 = 66;
    const SAVED: u32 = 68;
    const PASS: u32 = 72;
    let pass = [
        vec![
            vop1("v_readfirstlane_b32", PICKED, vgpr(OFFSET)),
            sop1("s_mov_b32", REMAINING, 126),
            vopc("v_cmpx_eq_u32", PICKED, OFFSET),
        ],
        smem_offset("s_load_dwordx8", PASS, ADDRESS, 0, PICKED).to_vec(),
        {
            let [head, tail] = mimg("image_load", STORED, AT, PASS, 0);
            vec![
                (head & !(0x7 << 3) & !(0xF << 8)) | (FLAT << 3) | (1 << 8),
                tail,
            ]
        },
        vec![sop1("s_andn2_wrexec_b32", REMAINING, REMAINING)],
    ]
    .concat();
    let back = -i16::try_from(pass.len() + 1).unwrap();
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
            vop2("v_and_b32", OFFSET, int(1), LOADED),
            vop2("v_lshlrev_b32", OFFSET, int(5), OFFSET),
            vop1("v_mov_b32", AT, int(0)),
            vop1("v_mov_b32", AT + 1, int(0)),
            sop1("s_mov_b32", SAVED, 126),
        ],
        pass,
        vec![
            sopp("s_cbranch_execnz", back),
            sop1("s_mov_b32", 126, SAVED),
        ],
        (STORED + 1..STORED + 4)
            .map(|register| vop1("v_mov_b32", register, int(0)))
            .collect(),
    ]
    .concat();
    let native = imaging(&lane_program(&body, &[STORED], None), 2);
    let [one, two, five] = [1.0_f32, 2.0, 5.0].map(f32::to_le_bytes);
    let views = [
        one_texel(VIEWS_AT, &five),
        one_texel(VIEWS_AT + 1, &two),
        one_texel(BASE + 2, &one),
        one_texel(BASE + 3, &five),
    ];
    let image = image(&[IMAGE_KIND | 2, NO_KIND]);
    for made_once in [true, false] {
        let output = validated_with(&native, facts(true), once(made_once));
        assert_eq!(output.image_reads, []);
        assert!(output.finished.root_srvs.contains(&IMAGE_SLOT));
        for mut gpu in gpus() {
            let got = ran(&mut gpu, &output, (&views, &image, 64), 1);
            for (stored, lane) in got.iter().zip(0_u32..) {
                let value = if lane & 1 == 0 { 1.0_f32 } else { 2.0 };
                assert_eq!(
                    *stored,
                    [value.to_bits(), 0, 0, 0],
                    "once {made_once}, lane {lane}"
                );
            }
        }
    }
}

/// A 2D texture's descriptor read as numbers, its dwords 1 to 4, beside a
/// load through it, takes the sizes of the view its record names, as the
/// plain translation takes those of the entry's view: an 8 by 8 texture's
/// where its title slot holds a 4 by 4 one; a record naming a buffer's view
/// reads the null's, all 0, and loads zeros.
#[test]
fn descriptors_read_as_numbers_take_their_records_views() {
    let body = [
        loaded(1),
        vec![
            vop1("v_mov_b32", AT, vgpr(LOADED + 1)),
            vop1("v_mov_b32", AT + 1, vgpr(LOADED + 2)),
        ],
        image_op("image_load", [STORED, AT, 0], [FLAT, 0xF]),
        (0..4)
            .map(|dword| vop1("v_mov_b32", STORED + 4 + dword, DESCRIPTORS + 1 + dword))
            .collect(),
    ]
    .concat();
    let native = imaging(&lane_program(&body, &[STORED, STORED + 4], None), 1);
    let flat = texels(FLAT_MARK, SIDE, 1);
    let small_decoy = texels(DECOY, 4, 1);
    let viewed = [texture(VIEWS_AT, (SIDE, 1, TextureView::Single), &flat)];
    let handled = [
        texture(VIEWS_AT, (4, 1, TextureView::Single), &small_decoy),
        texture(BASE + 1, (SIDE, 1, TextureView::Single), &flat),
        HeapView {
            slot: NULLS + texture_null(2, 0),
            writable: false,
            held: Held::Nothing,
        },
    ];
    let before = validated_with(&native, plain(false), LowerSwitches::default());
    let output = validated_with(&native, facts(false), LowerSwitches::default());
    for mut gpu in gpus() {
        let wanted = ran(&mut gpu, &before, (&viewed, &image(&[NO_KIND]), 64), 2);
        let got = ran(
            &mut gpu,
            &output,
            (&handled, &image(&[IMAGE_KIND | 1]), 64),
            2,
        );
        assert_eq!(got, wanted);
        for (stored, lane) in got.iter().zip(0_u32..) {
            let texel = (0..4).map(|channel| value(FLAT_MARK, [lane & 7, lane >> 3, 0], channel));
            let words: Vec<u32> = texel.map(f32::to_bits).collect();
            assert_eq!(stored[..4], words, "lane {lane}");
            assert_eq!(
                stored[4..],
                [0xE000_0000, 0x1_C001, 0x9000_0FAC, 0],
                "lane {lane}"
            );
        }
        let nulls = ran(&mut gpu, &output, (&handled, &image(&[BY_ADDRESS]), 64), 2);
        for (stored, lane) in nulls.iter().zip(0_u32..) {
            assert_eq!(*stored, [0; 8], "lane {lane}");
        }
    }
}

/// The SGPRs a pixel program loads its texture's descriptor into.
const PIXEL_TEXTURE: u32 = 16;

/// The SGPRs of a pixel program's immediate sampler.
const PIXEL_SAMPLER: u32 = 40;

/// The sampling instruction `name` of a pixel program's 2D texture, data
/// VGPR `data` at address VGPR `address`, the channels `dmask` names.
fn sampled(name: &str, data: u32, address: u32, dmask: u32) -> Vec<u32> {
    let [head, tail] = mimg(name, data, address, PIXEL_TEXTURE, PIXEL_SAMPLER);
    vec![
        (head & !(0x7 << 3) & !(0xF << 8)) | (FLAT << 3) | (dmask << 8),
        tail,
    ]
}

/// A pixel program sampling the 2D texture of its table's first entry,
/// an image descriptor of eight dwords, through an immediate linear
/// sampler at interpolated coordinates: at the quad's level, with a bias,
/// compared, and asking the level clamped and not; writing render target
/// 0.
fn pixel_sampling() -> native::Program {
    let mut words = vec![sop1("s_mov_b32", 12, 6), sop1("s_mov_b32", 13, int(0))];
    words.extend(smem("s_load_dwordx8", PIXEL_TEXTURE, 12, 0));
    let linear = [0x3092, 0x00F0_0000, 0x0450_0000, 0];
    words.extend(
        (PIXEL_SAMPLER..)
            .zip(linear)
            .flat_map(|(register, word)| [sop1("s_mov_b32", register, LITERAL), word]),
    );
    words.extend([
        vintrp("v_interp_p1_f32", 2, 0, 0, 0),
        vintrp("v_interp_p2_f32", 2, 1, 0, 0),
        vintrp("v_interp_mov_f32", 3, 2, 1, 1),
        vop1("v_mov_b32", 12, LITERAL),
        1.0_f32.to_bits(),
        vop1("v_mov_b32", 13, vgpr(2)),
        vop1("v_mov_b32", 14, vgpr(3)),
        vop1("v_mov_b32", 16, LITERAL),
        0.5_f32.to_bits(),
        vop1("v_mov_b32", 17, vgpr(2)),
        vop1("v_mov_b32", 18, vgpr(3)),
    ]);
    let words = [
        words,
        sampled("image_sample", 4, 2, 0xF),
        sampled("image_sample_b", 8, 12, 0xF),
        sampled("image_sample_c", 15, 16, 0x1),
        sampled("image_get_lod", 19, 2, 0x3),
        exp(TARGET, 0xF, [4, 8, 15, 19], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let mut program = table_program(&words, &[(ResourceKind::Srv, 0, 0)], false);
    for binding in &mut program.bindings {
        if binding.root == RootKind::Table {
            binding.descriptor_dwords = 8;
        }
    }
    let shaped = pixel_reading(
        &[],
        vec![
            pixel_input(0, 1, false, false),
            pixel_input(1, 2, false, false),
        ],
    );
    program.stage = Stage::Ps;
    program.vgprs = 24;
    program.io = shaped.io;
    program
}

/// `native`, a pixel program reading two rows, lowered for `host`, tidied
/// or not.
fn pixel_lowered(
    native: &native::Program,
    host: HostFacts,
    untidied: bool,
) -> Result<LowerOutput, Refusal> {
    let prepared = prepare(native).unwrap();
    let mut second = element("TEXCOORD", Semantic::Arbitrary, 2, 4);
    second.element.index = 1;
    let signatures = pixel_signatures(vec![element("TEXCOORD", Semantic::Arbitrary, 1, 4), second]);
    let mut switches = LowerSwitches::default();
    if untidied {
        switches.optimisation = Optimisation::parse(Some("0"));
    }
    lower_program(&LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures: &signatures,
        host,
        switches,
        modes: LowerModes::default(),
    })
}

/// A pixel program's samples at the quad's level, with a bias and
/// compared, and its level queries take their texture's view from its
/// record: tidied and untidied, on an NVIDIA card and on an AMD one, whose
/// uniform index is the wave's first lane's, the validator takes it, it
/// reads the image and names its entry.
#[test]
fn pixel_samples_and_level_queries_take_their_records() {
    let native = pixel_sampling();
    for amd in [false, true] {
        let host = HostFacts {
            amd,
            nvidia: !amd,
            ..facts(true)
        };
        for untidied in [false, true] {
            let output = pixel_lowered(&native, host, untidied).unwrap();
            assert_eq!(
                signed(&output.finished.container),
                output.finished.container
            );
            assert!(output.finished.root_srvs.contains(&IMAGE_SLOT));
            assert_eq!(output.image_reads, [(TABLE_SLOT, 0)], "amd {amd}");
        }
    }
}

/// A translation reading textures through records declares the image,
/// reads each table's place in it and the image's slots, and names the
/// entries it reads so, none among those of buffers; read through lists,
/// it names their words too, for the entries' views. An entry whose view
/// is read raw besides, outside a record, is not named. With records off,
/// or with no handles, it reads none of it, names nothing, and is the
/// plain translation byte for byte.
#[test]
fn names_and_binds_what_image_records_read() {
    let body = [
        loaded(3),
        vec![
            vop1("v_mov_b32", AT, vgpr(LOADED + 1)),
            vop1("v_mov_b32", AT + 1, vgpr(LOADED + 2)),
            vop1("v_mov_b32", AT + 2, vgpr(LOADED + 3)),
        ],
        image_op("image_load", [STORED, AT, 0], [FLAT, 0xF]),
        image_op("image_load", [STORED + 4, AT, 1], [ARRAY, 0xF]),
        image_op("image_load", [STORED + 8, AT, 2], [FLAT, 0xF]),
        mubuf(
            "buffer_load_dword",
            STORED + 12,
            AT,
            DESCRIPTORS + 16,
            int(0),
            0,
        )
        .to_vec(),
    ]
    .concat();
    let stored: Vec<u32> = (0..4).map(|block| STORED + 4 * block).collect();
    let native = imaging(&lane_program(&body, &stored, None), 3);
    let kinds = |output: &LowerOutput| -> Vec<WordKind> {
        let mut kinds: Vec<WordKind> = output.user_data.iter().map(|word| word.kind).collect();
        kinds.sort();
        kinds.dedup();
        kinds
    };
    let host = |word| WordKind::Host(word);
    for lists in [false, true] {
        let output = validated_with(&native, facts(lists), LowerSwitches::default());
        assert!(output.finished.root_srvs.contains(&IMAGE_SLOT));
        assert_eq!(output.image_reads, [(TABLE_SLOT, 0), (TABLE_SLOT, 1)]);
        assert_eq!(output.record_reads, []);
        let read = kinds(&output);
        for word in [HostWord::TableRecords, HostWord::ImageSlots] {
            assert!(read.contains(&host(word)), "{word:?}");
        }
        if lists {
            assert_eq!(
                output.list_reads,
                [(TABLE_SLOT, 0), (TABLE_SLOT, 1), (TABLE_SLOT, 2)]
            );
        }
        let before = lowered_with(&native, false, plain(lists), LowerSwitches::default()).unwrap();
        for unrecorded in [
            HostFacts {
                image_records: false,
                ..facts(lists)
            },
            HostFacts {
                handles: 0,
                ..facts(lists)
            },
        ] {
            let after = lowered_with(&native, false, unrecorded, LowerSwitches::default()).unwrap();
            assert!(!after.finished.root_srvs.contains(&IMAGE_SLOT));
            assert_eq!(after.image_reads, []);
            assert_eq!(after, before, "lists {lists}");
        }
    }
}

/// A program whose textures records do not read, through views for
/// writing, image descriptors its bindings declare of four dwords, or
/// picked from the view heap, is translated with records as without, byte
/// for byte.
#[test]
fn what_image_records_do_not_read_is_translated_as_before() {
    let body = [
        loaded(2),
        vec![
            vop1("v_mov_b32", AT, vgpr(LOADED + 1)),
            vop1("v_mov_b32", AT + 1, vgpr(LOADED + 2)),
        ],
        image_op("image_load", [STORED, AT, 0], [FLAT, 0xF]),
        image_op("image_store", [STORED, AT, 1], [FLAT, 0xF]),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let entries: [Entry; 2] = [(ResourceKind::Srv, 0, 0), (ResourceKind::Uav, 8, 0)];
    let four = table_program(&words, &entries, false);
    let writable: [Entry; 2] = [(ResourceKind::Uav, 0, 0), (ResourceKind::Uav, 8, 0)];
    let mut eight = table_program(&words, &writable, false);
    for binding in &mut eight.bindings {
        if binding.root == RootKind::Table {
            binding.descriptor_dwords = 8;
        }
    }
    let heap = table_program(&words, &[], true);
    for native in [four, eight, heap] {
        for lists in [false, true] {
            let before =
                lowered_with(&native, false, plain(lists), LowerSwitches::default()).unwrap();
            let after =
                lowered_with(&native, false, facts(lists), LowerSwitches::default()).unwrap();
            assert_eq!(after, before, "lists {lists}");
        }
    }
}

/// The programs [`measures_the_games_programs`] takes, the first so many
/// of the archive's.
const SAMPLE: usize = 2000;

/// The handles a game run's region holds unless `RAVANA_HANDLE_SLOTS`
/// says otherwise.
const RUN_HANDLES: u32 = 32_768;

/// The places of a region's nulls.
const RUN_NULLS: u32 = 64;

/// The forms [`measures_the_games_programs`] translates in, by name.
const FORMS: [&str; 4] = ["plain", "images", "buffers", "both"];

/// The translations of one program in each of the measured forms, each
/// the fastest of two, and the time each took.
type Made = Vec<(
    Result<crate::emit::translate::HostProgram, String>,
    std::time::Duration,
)>;

/// The forms the game's programs are measured in, as a capped card's
/// runtime translates them: plain; with textures read through their
/// records, the region of handles laid out as a game run lays it out; with
/// buffers read through theirs, the fed heap first and split pages; and
/// with both.
fn measured_forms() -> [crate::emit::translate::Options; 4] {
    let mut plain = crate::replace::card::card_options();
    plain.host.lists_by_address = plain.host.table_lists;
    let end = crate::emit::binding::events_slot(plain.host.null_slot);
    let mut images = plain;
    images.host.image_records = true;
    images.host.handle_base = end - RUN_NULLS - RUN_HANDLES;
    images.host.handles = RUN_HANDLES;
    let mut buffers = plain;
    buffers.host.buffer_records = true;
    buffers.host.split_first = crate::emit::binding::split_first(16_384);
    buffers.host.fed_path = true;
    let mut both = buffers;
    both.host.image_records = true;
    both.host.handle_base = images.host.handle_base;
    both.host.handles = RUN_HANDLES;
    [plain, images, buffers, both]
}

/// The first [`SAMPLE`] distinct programs of the game's `archive`, each
/// translated in each of `forms`, the fastest of two runs timed.
fn translated_forms(archive: &[u8], forms: &[crate::emit::translate::Options]) -> Vec<Made> {
    use std::time::Instant;
    let mut seen = std::collections::BTreeSet::new();
    let mut made = Vec::new();
    for record in crate::archive::records(archive) {
        let Ok(container) = record.unpack() else {
            continue;
        };
        if !seen.insert(crate::lift::key(&container)) {
            continue;
        }
        let translated = |options| {
            let began = Instant::now();
            let result = crate::emit::translate::translate(&container, options)
                .map_err(|error| error.to_string());
            (result, began.elapsed())
        };
        let mut each: Made = forms.iter().map(translated).collect();
        for (place, options) in forms.iter().enumerate() {
            let again = translated(options);
            each[place].1 = each[place].1.min(again.1);
        }
        made.push(each);
        if made.len() == SAMPLE {
            break;
        }
    }
    made
}

/// What the measurement counts of the translations in each form.
#[derive(Debug, Default)]
struct Measured {
    /// The programs refused in the form that the plain form takes.
    new_refusals: [usize; 4],
    /// The translations of the forms with textures read through records
    /// the validator refuses.
    invalid: [usize; 4],
    /// The programs every form takes.
    taken: usize,
    /// Their bytes in each form.
    bytes: [u64; 4],
    /// Their time in each form.
    time: [std::time::Duration; 4],
    /// Those of them whose texture records the images form reads.
    reading: usize,
    /// Those programs' bytes in each form.
    reading_bytes: [u64; 4],
    /// Those programs' time in each form.
    reading_time: [std::time::Duration; 4],
}

/// What `made` holds, counted.
fn measured(made: &[Made]) -> Measured {
    let mut counted = Measured::default();
    for each in made {
        let programs: Vec<_> = each
            .iter()
            .map(|(result, _)| result.as_ref().ok())
            .collect();
        for place in 1..4 {
            if programs[0].is_some() && programs[place].is_none() {
                counted.new_refusals[place] += 1;
            }
        }
        let programs: Vec<_> = programs.into_iter().flatten().collect();
        if programs.len() < 4 {
            continue;
        }
        counted.taken += 1;
        let reads = programs[1].finished.root_srvs.contains(&IMAGE_SLOT);
        counted.reading += usize::from(reads);
        for (place, program) in programs.iter().enumerate() {
            let checked = place == 1 || place == 3;
            let valid = matches!(
                ravana_d3d::sign_dxil(&program.finished.container),
                Some(Ok(_))
            );
            if checked && !valid {
                counted.invalid[place] += 1;
            }
            let size = program.finished.container.len() as u64;
            counted.bytes[place] += size;
            counted.time[place] += each[place].1;
            if reads {
                counted.reading_bytes[place] += size;
                counted.reading_time[place] += each[place].1;
            }
        }
    }
    counted
}

/// The first [`SAMPLE`] programs the game's archive ships translated as a
/// capped card's runtime translates them, in each of the
/// [`measured_forms`], each the fastest of two runs: none refused with
/// records that the plain form takes, every translation reading textures
/// through records taken by the validator, and the programs, those reading
/// textures through records, their bytes and the time spent, printed.
/// Skipped without `RAVANA_GAME_DIR`.
#[test]
#[ignore = "a measurement, printed: run with --ignored --nocapture and RAVANA_GAME_DIR"]
#[expect(clippy::print_stdout, reason = "a measurement prints what it found")]
fn measures_the_games_programs() {
    let Some(archive) = crate::pack::tests::game_archive() else {
        return;
    };
    let made = translated_forms(&archive, &measured_forms());
    let counted = measured(&made);
    println!(
        "{} programs, {} taken in every form; {} read textures through records",
        made.len(),
        counted.taken,
        counted.reading
    );
    for (place, name) in FORMS.iter().enumerate() {
        println!(
            "{name}: bytes {}, time {:?}; of those reading textures through records bytes {}, time {:?}; refused where plain is taken {}, invalid {}",
            counted.bytes[place],
            counted.time[place],
            counted.reading_bytes[place],
            counted.reading_time[place],
            counted.new_refusals[place],
            counted.invalid[place]
        );
    }
    assert_eq!(counted.new_refusals, [0; 4]);
    assert_eq!(counted.invalid, [0; 4]);
}
