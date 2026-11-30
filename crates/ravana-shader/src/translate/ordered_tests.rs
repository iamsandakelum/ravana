//! Primitive-ordered shading drawn on this PC's graphics card. Layers of
//! squares are drawn one over another; in its ordered section each pixel
//! of each layer checks that the layer before it was the last at that
//! pixel, marks the texel when it was not, and leaves its own number. The
//! console runs the sections at a pixel in the order of the primitives, so
//! every texel ends with the last layer's number and no mark. The same
//! program without its section is the control that shows the check finds
//! layers out of turn when nothing keeps the order.

use ravana_d3d::{Gpu, InputKind, TexelFormat, Texture, TextureView};

use super::image::ORDER_BY_VIEWS;
use super::run::{
    BASE, EXEC, Image, LITERAL, NULL, draw, entry, inline, opcode, smem, sop1, sop2, sopp, v, vop1,
    vop2, vopc,
};
use super::{Translation, translate};
use crate::container::{Container, Tag};
use crate::isa::Encoding;
use crate::native::{Output, PixelInput, Program, Stage, StageIo, Usage, Vertex, VertexInput};
use crate::signature::{Signature, SignatureElement, Signatures};

/// The width and height drawn, in pixels.
const SIZE: u32 = 32;

/// The layers drawn, numbered from 1.
const LAYERS: u32 = 64;

/// The resource heap index of the texture.
const TEXTURE_INDEX: u32 = 3;

/// The view variant of a texture of unsigned integers written to.
const WRITABLE_UINT: u32 = 5;

/// The mark a layer leaves at a pixel where the layer before it was not
/// the last.
const OUT_OF_TURN: u32 = 0x1_0000;

/// The texel bits holding the number of the layer that came last.
const NUMBER: u32 = 0xFFFF;

/// `s_swappc_b64 s[4:5], s[4:5]`: the call of the fetch program.
const FETCH: u32 = 0xBE84_2104;

/// The image dimension field of two-dimensional images.
const DIM_2D: u32 = 1;

/// Bytes of a vertex: a position and four floats, the first its layer's
/// number.
const STRIDE: u32 = 32;

/// A console element `name` with semantic index `index` and system value
/// `system_value`, of floats, at `register`.
fn element(name: &str, index: u32, system_value: u32, register: u32) -> SignatureElement {
    SignatureElement {
        stream: 0,
        name: String::from(name),
        index,
        system_value,
        component: 3,
        register: Some(register),
        mask: 0xF,
        used: 0xF,
        precision: 0,
    }
}

/// The values passed from vertices to pixels: the position and the
/// layer's number.
fn passed() -> Signature {
    Signature {
        elements: vec![
            element("SV_Position", 0, 1, 0),
            element("TEXCOORD", 0, 0, 1),
        ],
    }
}

/// An export of `registers` to `target`, with `done`.
fn export(target: u32, registers: [u32; 4], done: bool) -> [u32; 2] {
    let [x, y, z, w] = registers;
    [
        0xF800_000F | u32::from(done) << 11 | target << 4,
        w << 24 | z << 16 | y << 8 | x,
    ]
}

/// An image instruction `name` of the channels `dmask` from or to `data`,
/// at the texel `v[0:1]` of the two-dimensional image whose descriptor is
/// in `s[8:15]`; coherent with `glc`.
fn image(name: &str, data: u32, dmask: u32, glc: bool) -> [u32; 2] {
    let op = opcode(Encoding::Mimg, name);
    [
        0x3C << 26 | (op & 0x7F) << 18 | u32::from(glc) << 13 | dmask << 8 | DIM_2D << 3 | op >> 7,
        2 << 16 | data << 8,
    ]
}

/// The vertex program passing its fetched position and layer number to
/// the position and parameter 0, translated.
fn layer_vertex() -> Translation {
    let mut words = vec![FETCH];
    words.extend(export(12, [4, 5, 6, 7], true));
    words.extend(export(32, [8, 9, 10, 11], false));
    words.push(sopp("s_endpgm", 0));
    let fetched = |row: u8| VertexInput {
        usage: Usage::Generic,
        row,
        mask: 0xF,
        vgpr: 4 + 4 * row,
    };
    let io = StageIo::Vertex(Vertex {
        inputs: vec![fetched(0), fetched(1)],
        outputs: vec![Output {
            usage: Usage::Generic,
            row: 1,
            parameter: 0,
            half: false,
            packed: false,
        }],
        user_sgprs: 6,
        fetch: true,
        vgpr_components: 0,
        clip_control: 0,
    });
    let signatures = Signatures {
        input: Signature {
            elements: vec![element("POSITION", 0, 0, 0), element("TEXCOORD", 0, 0, 1)],
        },
        output: passed(),
        primitive: Signature::default(),
    };
    let program = Program {
        stage: Stage::Vs,
        wave64: true,
        vgprs: 16,
        sgprs: 16,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io,
        code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
    };
    checked(translate(&program, &signatures).unwrap())
}

/// A pixel program of `words` in waves of 64 when `wave64`, given the
/// pixel's position in `v0` and `v1` and the layer's number as a flat
/// value, and its signatures.
fn pixel_program(words: &[u32], wave64: bool) -> (Program, Signatures) {
    let program = Program {
        stage: Stage::Ps,
        wave64,
        vgprs: 8,
        sgprs: 32,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Pixel {
            inputs: vec![PixelInput {
                usage: Usage::Generic,
                row: 1,
                mask: 0xF,
                attribute: 0,
                flat: true,
                half: false,
                packed: false,
                second_row: 1,
            }],
            input_address: 1 << 8 | 1 << 9,
            shader_control: 0,
            patches: Vec::new(),
        },
        code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
    };
    let signatures = Signatures {
        input: passed(),
        output: Signature {
            elements: vec![element("SV_Target", 0, 64, 0)],
        },
        primitive: Signature::default(),
    };
    (program, signatures)
}

/// The pixel program of `words`, in waves of 64 when `wave64`, translated.
fn pixel(words: &[u32], wave64: bool) -> Translation {
    let (program, signatures) = pixel_program(words, wave64);
    checked(translate(&program, &signatures).unwrap())
}

/// `translation`, once the runtime's validator takes its program.
fn checked(translation: Translation) -> Translation {
    if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
        assert_eq!(verdict, Ok(()));
    }
    translation
}

/// The start of every pixel program: the image descriptor loaded from the
/// game memory `s0` points to.
fn start() -> Vec<u32> {
    let mut words = vec![sop1("s_mov_b32", 2, 0), sop1("s_mov_b32", 3, inline(0))];
    words.extend(smem("s_load_dwordx8", 8, 2, NULL, 0));
    words
}

/// The pixel's position turned into a texel's coordinates in `v0` and
/// `v1`, and the layer's number into `v6`.
fn inputs() -> [u32; 4] {
    [
        vop1("v_cvt_u32_f32", 0, v(0)),
        vop1("v_cvt_u32_f32", 1, v(1)),
        0xC800_0000 | 6 << 18 | 2 << 16 | 2,
        vop1("v_cvt_u32_f32", 6, v(6)),
    ]
}

/// The end of every pixel program: an export and the end.
const END: [u32; 3] = [0xF800_180F, 0x0202_0202, 0xBF81_0000];

/// The pixel program of the layers: the check, in an ordered section
/// entered as the console's compiler enters one when `section`; in waves
/// of 64 when `wave64`.
fn checking_pixel(section: bool, wave64: bool) -> Translation {
    let mut words = start();
    if section {
        words.extend([sop2("s_bfe_u32", 16, 1, LITERAL), 0x0002_001C]);
        words.extend(entry());
    }
    words.extend(inputs());
    words.extend(image("image_load", 2, 0xF, true));
    words.extend([
        vop2("v_and_b32", 3, LITERAL, 2),
        OUT_OF_TURN,
        vop2("v_and_b32", 4, LITERAL, 2),
        NUMBER,
        vop2("v_add_nc_u32", 5, inline(-1), 6),
        vopc("v_cmp_eq_u32", v(4), 5),
        vop1("v_mov_b32", 7, inline(0)),
        vop2("v_cndmask_b32", 7, LITERAL, 7),
        OUT_OF_TURN,
        vop2("v_or_b32", 2, v(3), 7),
        vop2("v_or_b32", 2, v(6), 2),
    ]);
    words.extend(image("image_store", 2, 0xF, true));
    if section {
        words.push(sopp("s_sendmsg", 7));
    }
    words.extend(END);
    pixel(&words, wave64)
}

/// A pixel program in waves of 64 adding 1 at its texel with every lane
/// of its wave turned on.
fn counting_pixel() -> Translation {
    let mut words = start();
    words.extend(inputs());
    words.extend([
        sop1("s_or_saveexec_b64", 30, inline(-1)),
        vop1("v_mov_b32", 2, inline(1)),
    ]);
    words.extend(image("image_atomic_add", 2, 1, false));
    words.push(sop1("s_mov_b64", EXEC, 30));
    words.extend(END);
    pixel(&words, true)
}

/// The vertices of `count` squares over the whole target, each its
/// number's two triangles, in order.
fn vertices(count: u32) -> Vec<u8> {
    let corners = [
        [-1.0, -1.0],
        [1.0, -1.0],
        [-1.0, 1.0],
        [1.0, -1.0],
        [1.0, 1.0],
        [-1.0, 1.0],
    ];
    let mut words: Vec<u32> = Vec::new();
    for number in 1..=count {
        let number = f32::from(u16::try_from(number).unwrap());
        for [x, y] in corners {
            words.extend([x, y, 0.5, 1.0].map(f32::to_bits));
            words.extend([number, 0.0, 0.0, 1.0].map(f32::to_bits));
        }
    }
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// The texels a draw of `count` layers with `pixel` leaves, from a
/// texture of zeros; `None` on a PC without a graphics card.
fn layers(pixel: &Translation, count: u32) -> Option<Vec<u32>> {
    let vertex = layer_vertex();
    let mut gpu = Gpu::new().ok()?;
    let texture = Texture::new(&gpu, TexelFormat::R32Uint, [SIZE, SIZE, 1], true).unwrap();
    let zeros = vec![0_u8; (SIZE * SIZE * 4) as usize];
    texture.upload(&mut gpu, &zeros).unwrap();
    let descriptor = [0, 0, 0, 0, 0, 0, WRITABLE_UINT << 25, TEXTURE_INDEX];
    let images = [Image {
        index: TEXTURE_INDEX,
        texture: &texture,
        view: TextureView::Array,
        writable: true,
    }];
    let layout = ["POSITION", "TEXCOORD"].map(|name| ravana_d3d::VertexInput {
        name: String::from(name),
        index: 0,
        kind: InputKind::Float,
        columns: 4,
    });
    draw(
        &mut gpu,
        [&vertex, pixel],
        &layout,
        (&vertices(count), STRIDE),
        SIZE,
        (&[BASE], &descriptor),
        &images,
    );
    let bytes = texture.download(&mut gpu).unwrap();
    Some(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|texel| u32::from_le_bytes(*texel))
            .collect(),
    )
}

/// How many texels of a draw of the layers with the checking program, in
/// waves of 64 when `wave64`, saw a layer out of turn; `None` on a PC
/// without a graphics card.
fn in_order(wave64: bool) -> Option<usize> {
    let texels = layers(&checking_pixel(true, wave64), LAYERS)?;
    Some(texels.iter().filter(|&&texel| texel != LAYERS).count())
}

/// With its ordered section, every pixel of every layer finds the layer
/// before it last at its pixel: the sections run at each pixel in the
/// order of the primitives, though pixels of several layers share a wave.
/// Run by hand, as it runs ordered views on the card.
#[test]
#[ignore = "runs rasterizer ordered views on the card; run by hand"]
fn ordered_sections_keep_the_order_of_primitives_in_waves_of_32() {
    if let Some(wrong) = in_order(false) {
        assert_eq!(wrong, 0);
    }
}

/// As in waves of 32, in waves of 64 whose lanes the PC carries one to a
/// pixel. Run by hand, as in waves of 32.
#[test]
#[ignore = "runs rasterizer ordered views on the card; run by hand"]
fn ordered_sections_keep_the_order_of_primitives_in_waves_of_64() {
    if let Some(wrong) = in_order(true) {
        assert_eq!(wrong, 0);
    }
}

/// Without its ordered section the same check finds layers out of turn,
/// which shows it can see the order broken.
#[test]
fn the_check_sees_layers_out_of_turn_without_the_section() {
    let Some(texels) = layers(&checking_pixel(false, false), LAYERS) else {
        return;
    };
    let wrong = texels.iter().filter(|&&texel| texel != LAYERS).count();
    assert!(wrong > 0, "no texel saw a layer out of turn");
}

/// A pixel program in waves of 64 that turns on every lane of its wave
/// still runs once for each pixel: the upper half of its waves holds no
/// lanes on the PC.
#[test]
fn waves_of_64_run_each_pixel_once() {
    let Some(texels) = layers(&counting_pixel(), LAYERS) else {
        return;
    };
    assert!(
        texels.iter().all(|&texel| texel == LAYERS),
        "{:?}",
        &texels[..8]
    );
}

/// A pixel program in waves of 64 whose ordered section, after a lane
/// mask made of a comparison in it, runs `words`; translated, or why not.
fn section_with(words: &[u32]) -> Result<Translation, super::Refusal> {
    let mut code = start();
    code.extend([sop2("s_bfe_u32", 16, 1, LITERAL), 0x0002_001C]);
    code.extend(entry());
    code.extend(inputs());
    code.push(vopc("v_cmp_eq_u32", v(6), 6));
    code.extend(words);
    code.push(sopp("s_sendmsg", 7));
    code.extend(END);
    let (program, signatures) = pixel_program(&code, true);
    translate(&program, &signatures)
}

/// The scalar field of `VCC`'s low word.
const VCC_LO: u32 = 106;

/// The features part's flag of rasterizer ordered views.
const ORDERED_VIEWS: u64 = 0x1000;

/// A section makes rasterizer ordered views only while ordering by views
/// is on: game memory read in it, as the console's sections read their
/// descriptors, as much as the images it writes. What it reads goes out
/// with the pixel, so the read stays in the program.
#[test]
fn sections_order_views_only_while_ordering_by_views_is_on() {
    let mut words = smem("s_load_dwordx2", 24, 2, NULL, 0).to_vec();
    words.push(vop1("v_mov_b32", 2, 24));
    let translation = section_with(&words).unwrap();
    let container = Container::parse(&translation.container).unwrap();
    let part = container.part(Tag::SFI0).unwrap();
    let features = u64::from_le_bytes(part[..8].try_into().unwrap());
    assert_eq!(features & ORDERED_VIEWS != 0, ORDER_BY_VIEWS);
}

/// `EXEC` saved in `s[20:21]` and narrowed to the comparison's lanes, then
/// a branch over the `skipped` instructions that lanes take one by one,
/// then `EXEC` restored and `after` run.
fn skipping(skipped: &[u32], after: &[u32]) -> Vec<u32> {
    let mut words = vec![
        sop1("s_and_saveexec_b64", 20, VCC_LO),
        sopp("s_cbranch_execz", u16::try_from(skipped.len()).unwrap()),
    ];
    words.extend(skipped);
    words.push(sop2("s_or_b64", EXEC, EXEC, 20));
    words.extend(after);
    words
}

/// The refusal of a section that does `words`.
fn refusal(words: &[u32]) -> Option<super::Refusal> {
    section_with(words).err()
}

/// A lane mask its lanes made one by one is not counted in a section, as
/// each lane would count only its own bit.
#[test]
fn refuses_lane_masks_counted_in_a_section() {
    assert_eq!(
        refusal(&[sop1("s_bcnt1_i32_b64", 2, VCC_LO)]),
        Some(super::Refusal::Feature(
            "lane masks taken as numbers in a primitive-ordered section"
        ))
    );
}

/// A number written in a block lanes skip one by one in a section, and
/// read after it, is refused: a lane that skipped the block would still
/// hold the number from before, where on the console the wave wrote it
/// for every lane. Read only inside the block, it is taken.
#[test]
fn refuses_numbers_left_by_blocks_lanes_skip_in_a_section() {
    let number = sop1("s_mov_b32", 24, inline(7));
    let read = vop1("v_mov_b32", 7, 24);
    assert_eq!(
        refusal(&skipping(&[number], &[read])),
        Some(super::Refusal::Feature(
            "numbers written in a block lanes skip one by one, read after it, in a primitive-ordered section"
        ))
    );
    assert_eq!(refusal(&skipping(&[number, read], &[])), None);
}

/// A copy of `EXEC` made in a block lanes skip one by one, and read as a
/// lane mask after it, is refused: on the console a skipping lane's bit of
/// it is zero, where that lane keeps its bit from before. Cleared there of
/// `EXEC`, which leaves a skipping lane's bit as it was even after a
/// comparison narrowed `EXEC`, the mask is taken.
#[test]
fn refuses_copies_of_exec_left_by_blocks_lanes_skip_in_a_section() {
    let read = sop2("s_and_b64", EXEC, EXEC, 22);
    let made = sop1("s_mov_b64", 22, VCC_LO);
    assert_eq!(
        refusal(
            &[made]
                .into_iter()
                .chain(skipping(&[sop1("s_mov_b64", 22, EXEC)], &[read]))
                .collect::<Vec<_>>()
        ),
        Some(super::Refusal::Feature(
            "lane masks written in a block lanes skip one by one, read after it, in a primitive-ordered section"
        ))
    );
    let narrowed = vopc("v_cmpx_gt_u32", inline(2), 6);
    let cleared = sop2("s_andn2_b64", 22, 22, EXEC);
    let kept: Vec<u32> = [made]
        .into_iter()
        .chain(skipping(&[narrowed, cleared], &[read]))
        .collect();
    assert_eq!(refusal(&kept), None);
}
