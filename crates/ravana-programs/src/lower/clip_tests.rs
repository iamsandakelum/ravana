//! Clip and cull distances on WARP and the card: a vertex program's clip
//! distance, its corner's x, clips the pixels of the target's left half,
//! and a cull distance below 0 at every corner culls the triangle, one
//! above 0 culling none.

use super::card::gpus;
use super::pixels::{
    COLUMN, ROW, WIDTH, covering_with, element, pixel_program, pixel_signatures, pixel_words,
    pixels_ran_after, validated_stage,
};
use crate::dxil::signature::{Interpolation, Semantic};
use crate::emit::console_signature::ConsoleElement;
use crate::encode::{exp, int, vgpr, vop1, vop2};

/// The export target of the second position.
const DISTANCES: u32 = 13;

/// The VGPR a drawn pixel's mark is made in.
const MARK: u32 = 6;

/// `PA_CL_VS_OUT_CNTL`'s bit sending the first four distances.
const FIRST_DISTANCES: u32 = 1 << 22;

/// The inline float constants 1.0 and -1.0.
const SIGNS: [u32; 2] = [0xF2, 0xF3];

/// A distance element `name` of `semantic` at row 1, one float.
fn distance(name: &str, semantic: Semantic) -> ConsoleElement {
    let mut console = element(name, semantic, Interpolation::Linear);
    console.element.start = Some((1, 0));
    console.element.columns = 1;
    console
}

/// The marks the pixels of the target store when drawn after a covering
/// triangle whose second position's first channel, from `source`, is the
/// distance `name` of `semantic` that `control` enables, each drawn pixel
/// its column and row plus 1, 0 where none is drawn.
fn marks(source: Vec<u32>, (name, semantic): (&str, Semantic), control: u32) -> Vec<Vec<Vec<u32>>> {
    let after = [source, exp(DISTANCES, 0x1, [5; 4], true, false).to_vec()].concat();
    let vertex = covering_with(&after, vec![distance(name, semantic)], control);
    let body = [
        vop2("v_lshlrev_b32", MARK, int(8), ROW),
        vop2("v_or_b32", MARK, vgpr(MARK), COLUMN),
        vop2("v_add_nc_u32", MARK, int(1), MARK),
    ];
    let native = pixel_program(&pixel_words(&body, &[MARK]), true);
    let pixel = validated_stage(&native, &pixel_signatures());
    gpus()
        .into_iter()
        .map(|mut gpu| pixels_ran_after(&mut gpu, (&vertex, &pixel), 1))
        .collect()
}

/// The mark of the pixel at `index` of the target, row by row.
const fn mark(index: u32) -> u32 {
    1 + ((index % WIDTH) | ((index / WIDTH) << 8))
}

/// A clip distance of each corner's x clips the pixels whose centre lies
/// left of the target's middle, and draws the rest.
#[test]
fn clip_distances_clip_pixels() {
    let source = vec![vop1("v_mov_b32", 5, vgpr(1))];
    for ran in marks(
        source,
        ("SV_ClipDistance", Semantic::ClipDistance),
        1 | FIRST_DISTANCES,
    ) {
        for (index, stored) in (0..).zip(&ran) {
            let drawn = index % WIDTH >= WIDTH / 2;
            assert_eq!(
                stored[0],
                if drawn { mark(index) } else { 0 },
                "pixel {index}"
            );
        }
    }
}

/// A cull distance of -1 at every corner culls the triangle and one of 1
/// culls none.
#[test]
fn cull_distances_cull_triangles() {
    for (sign, drawn) in SIGNS.into_iter().zip([true, false]) {
        let source = vec![vop1("v_mov_b32", 5, sign)];
        let semantic = ("SV_CullDistance", Semantic::CullDistance);
        for ran in marks(source, semantic, 1 << 8 | FIRST_DISTANCES) {
            for (index, stored) in (0..).zip(&ran) {
                assert_eq!(
                    stored[0],
                    if drawn { mark(index) } else { 0 },
                    "pixel {index}"
                );
            }
        }
    }
}
