//! The primitive-ordered section's tests: which views a pixel program's
//! section makes rasterizer ordered, what its operands read, and a program
//! of the hair cards' kind, its section adding 1 to a texel of a texture for
//! writing its table holds, which the host picks from the view heap by
//! index, under 64 primitives that all cover every pixel: it must end and
//! leave 64 in every texel, on WARP, and on the card only on request, as
//! the card's device hangs there.

use ravana_d3d::{
    DescriptorHeap, GraphicsProgram, RootParameter as Root, RootView, TexelFormat, Texture,
    TextureView,
};

use super::LowerOutput;
use super::card::{SLOT, USER_WORDS, filled, parameter};
use super::pixels::{
    COLUMN, HEIGHT, ROW, WIDTH, covering_with, lowered_stage, pixel_program, pixel_signatures,
    validated_stage,
};
use crate::container::{Container, Tag};
use crate::dxil::tests::signed;
use crate::emit::binding::ROOT_SPACE;
use crate::encode::{LITERAL, exp, int, mimg, smem, sop1, sop2, sopk, sopp, vgpr, vop1, vop2};
use crate::native::{self, Binding, ResourceKind, RootKind};

/// The user-data dword the table's start is in.
const TABLE_WORD: u8 = 6;

/// The root slot of the table.
const TABLE_SLOT: u8 = 2;

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The first of the SGPRs the texture's descriptor is loaded into.
const TEXTURE: u32 = 16;

/// The first of the VGPRs a texel is read into.
const TEXEL: u32 = 8;

/// The VGPR the operand naming the wave that left is read into.
const EXITED: u32 = 12;

/// The VGPR the collision id's packer field is moved into.
const PACKER: u32 = 13;

/// The SGPR the collision id arrives in.
const COLLISION: u32 = 10;

/// The SGPR the packer field is taken into.
const FIELD: u32 = 30;

/// The operand naming the wave that left its section.
const EXITING_WAVE: u32 = 239;

/// `s_setreg_b32`'s immediate starting the section: hardware register 25,
/// the packer, three bits from bit 0.
const PACKER_REGISTER: u16 = 0x1019;

/// The primitives that cover every pixel.
const LAYERS: u32 = 64;

/// The field of the collision id naming the packer: two bits from 28.
const PACKER_FIELD: u32 = 0x0002_001C;

/// How the section sits in a test program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    /// Around the texel's read and write.
    Around,
    /// Before them, ended before the read.
    Before,
    /// None: the start and the end left out.
    None,
}

/// The image instruction `name` of all four channels at the column and
/// row through the texture's descriptor, of a 2D texture.
fn texel_access(name: &str) -> [u32; 2] {
    let [head, tail] = mimg(name, TEXEL, COLUMN, TEXTURE, 0);
    [(head & !(0x7 << 3)) | (1 << 3), tail]
}

/// The words of a pixel program that reads the texel at its column and
/// row through the descriptor of its table's first entry, adds 1,
/// the operand naming the wave that left and the collision id's packer
/// field to its first channel, and writes it back, the section where
/// `section` says; then exports its column.
fn adding_words(section: Section) -> Vec<u32> {
    let mut words = vec![
        sop1("s_mov_b32", ADDRESS, u32::from(TABLE_WORD)),
        sop1("s_mov_b32", ADDRESS + 1, int(0)),
    ];
    words.extend(smem("s_load_dwordx8", TEXTURE, ADDRESS, 0));
    words.extend([
        vop1("v_cvt_u32_f32", COLUMN, vgpr(0)),
        vop1("v_cvt_u32_f32", ROW, vgpr(1)),
        sop2("s_bfe_u32", FIELD, COLLISION, LITERAL),
        PACKER_FIELD,
        vop1("v_mov_b32", PACKER, FIELD),
        vop1("v_mov_b32", EXITED, EXITING_WAVE),
    ]);
    let start = sopk("s_setreg_b32", 4, PACKER_REGISTER);
    let end = sopp("s_sendmsg", 7);
    match section {
        Section::Around => words.push(start),
        Section::Before => words.extend([start, end]),
        Section::None => {}
    }
    words.extend(texel_access("image_load"));
    words.extend([
        vop2("v_add_f32", TEXEL, 0xF2, TEXEL),
        vop2("v_add_nc_u32", TEXEL, vgpr(EXITED), TEXEL),
        vop2("v_add_nc_u32", TEXEL, vgpr(PACKER), TEXEL),
    ]);
    words.extend(texel_access("image_store"));
    if section == Section::Around {
        words.push(end);
    }
    let column = u8::try_from(COLUMN).unwrap();
    words.extend(exp(0, 0xF, [column; 4], true, false));
    words.push(sopp("s_endpgm", 0));
    words
}

/// A pixel program running `words` with a table at user data 6 whose
/// first entry is a texture view for writing.
fn table_pixel_program(words: &[u32]) -> native::Program {
    let mut native = pixel_program(words, false);
    native
        .layout
        .push(parameter(RootKind::Table, TABLE_WORD, 1, TABLE_SLOT));
    native.bindings.push(Binding {
        kind: ResourceKind::Uav,
        root: RootKind::Table,
        table_offset: 0,
        lower_bound: 0,
        stride: 0,
        descriptor_dwords: 8,
        user_data: TABLE_WORD,
        slot: TABLE_SLOT,
    });
    native
}

/// The `SFI0` flags of `output`'s program.
fn features(output: &LowerOutput) -> u64 {
    let container = &output.finished.container;
    let parsed = Container::parse(container).unwrap();
    u64::from_le_bytes(parsed.part(Tag::SFI0).unwrap().try_into().unwrap())
}

/// The `SFI0` flag of rasterizer-ordered views.
const ORDERED_VIEWS: u64 = 0x1000;

/// Spec 12 case 8.1.6: a pixel program whose section holds the read and
/// write of a texel through a view for writing declares rasterizer-ordered
/// views; one whose section ends before them, and one with no section, do
/// not; the operand naming the wave that left and the collision id taken
/// apart read 0 in a program with a section, and refuse it without one.
#[test]
fn ordered_sections_order_their_views() {
    let signatures = pixel_signatures();
    let around = validated_stage(
        &table_pixel_program(&adding_words(Section::Around)),
        &signatures,
    );
    assert_ne!(features(&around) & ORDERED_VIEWS, 0);
    let before = validated_stage(
        &table_pixel_program(&adding_words(Section::Before)),
        &signatures,
    );
    assert_eq!(features(&before) & ORDERED_VIEWS, 0);
    let refusal = lowered_stage(
        &table_pixel_program(&adding_words(Section::None)),
        &signatures,
    )
    .unwrap_err();
    assert!(
        matches!(
            refusal.reason,
            "a special operand" | "a hardware SGPR input"
        ),
        "{refusal:?}"
    );
}

/// Draws `output`'s program `LAYERS` times over the target on `gpu`, after
/// the covering vertex program, with the view heap's slot 0 a texture of
/// four floats a texel, all 0; the texture's first channels after.
fn layered(gpu: &mut ravana_d3d::Gpu, output: &LowerOutput) -> Vec<f32> {
    let vertex = covering_with(&[], Vec::new(), 0);
    let parameters = [
        Root::Constants {
            register: 0,
            count: USER_WORDS,
        },
        Root::View {
            kind: RootView::Uav,
            register: u32::from(SLOT),
            space: ROOT_SPACE,
        },
    ];
    let program = GraphicsProgram::vertex(
        gpu,
        &signed(&vertex.finished.container),
        &signed(&output.finished.container),
        &[],
        &parameters,
        true,
    )
    .unwrap();
    let texels = vec![0_u8; (WIDTH * HEIGHT * 16) as usize];
    let texture = Texture::new(gpu, TexelFormat::Rgba32Float, [WIDTH, HEIGHT, 1], true).unwrap();
    texture.upload(gpu, &texels).unwrap();
    let heap = DescriptorHeap::new(gpu, 1).unwrap();
    heap.texture_view(gpu, 0, &texture, TextureView::Single, true)
        .unwrap();
    let buffer = filled(gpu, &[], 256);
    let constants = [0; USER_WORDS as usize];
    gpu.run(|commands| {
        commands.use_heap(&heap);
        commands.use_graphics(&program);
        commands.graphics_root_constants(0, &constants);
        commands.graphics_root_uav(1, &buffer);
        commands.draw_instances((&buffer, 0, &[]), [3, LAYERS], [WIDTH, HEIGHT]);
    })
    .unwrap();
    texture
        .download(gpu)
        .unwrap()
        .as_chunks::<16>()
        .0
        .iter()
        .map(|texel| f32::from_le_bytes([texel[0], texel[1], texel[2], texel[3]]))
        .collect()
}

/// The test switch that runs the hang test on the card too.
const ON_CARD: &str = "RAVANA_ORDERED_ON_CARD";

/// Decision 6.1.14, the hang test: a program of the hair cards' kind, its
/// section reading and writing a texel of a texture for writing its table
/// holds, which the host picks from the view heap by index, drawn as 64
/// primitives that each cover every pixel, must end and leave 64 in every
/// texel: the host's rasterizer-ordered view orders the primitives' read
/// and write at each pixel. WARP does. The RTX 5070 Laptop did not end on
/// 2026-12-04: the device hung (`DXGI_ERROR_DEVICE_HUNG`) and Windows reset
/// it, while the same program without the ordered view ended (each texel
/// 1, the primitives racing). So the card runs it only when the test
/// switch `RAVANA_ORDERED_ON_CARD` is 1, never in ci, as each run resets
/// the card.
#[test]
fn ordered_sections_end_and_order_on_the_card() {
    let output = validated_stage(
        &table_pixel_program(&adding_words(Section::Around)),
        &pixel_signatures(),
    );
    let layers = f32::from(u16::try_from(LAYERS).unwrap());
    let card = std::env::var(ON_CARD).is_ok_and(|text| text == "1");
    let mut chosen: Vec<ravana_d3d::Gpu> = ravana_d3d::Gpu::warp().into_iter().collect();
    if card {
        chosen.extend(ravana_d3d::Gpu::new());
    }
    for mut gpu in chosen {
        let firsts = layered(&mut gpu, &output);
        for (pixel, first) in firsts.iter().enumerate() {
            assert_eq!(first.to_bits(), layers.to_bits(), "pixel {pixel}");
        }
    }
}
