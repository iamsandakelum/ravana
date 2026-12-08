//! The sign of zero of legacy products in small programs: one a float
//! compare alone reads, one a reciprocal reads through a sum, one a
//! reciprocal reads by its magnitude, one only a factor of another legacy
//! product, and that product, an integer operation reads; one whose bits
//! an exponent takes; and products a later write of their register keeps
//! in the lanes it skips, or writes over whole.

use super::live_zero_signs;
use crate::encode::{built, int, sopp, vgpr, vop1, vop2, vop3, vopc};
use crate::front::ir::{Program, Site, Value};

/// The bit of a long-encoded instruction's first word that takes its first
/// source by its magnitude.
const ABS_FIRST: u32 = 1 << 8;

/// The value the `nth` instruction named `name` of `program` writes first.
fn written(program: &Program, name: &str, nth: usize) -> Value {
    program
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .filter(|op| op.machine.name() == name)
        .nth(nth)
        .unwrap()
        .writes[0]
        .1
}

/// The program of the five legacy products.
fn products() -> Program {
    let [rcp_head, rcp_tail] = vop3("v_rcp_f32", 8, vgpr(7), 0);
    built(
        &[
            vop2("v_mul_legacy_f32", 1, vgpr(2), 3),
            vopc("v_cmp_gt_f32", int(0), 1),
            vop2("v_mul_legacy_f32", 4, vgpr(2), 3),
            vop2("v_add_f32", 5, vgpr(4), 2),
            vop1("v_rcp_f32", 6, vgpr(5)),
            vop2("v_mul_legacy_f32", 7, vgpr(2), 3),
            rcp_head | ABS_FIRST,
            rcp_tail,
            vop2("v_mul_legacy_f32", 9, vgpr(2), 3),
            vop2("v_mul_legacy_f32", 10, vgpr(9), 2),
            vop2("v_and_b32", 11, vgpr(10), 10),
            sopp("s_endpgm", 0),
        ],
        false,
        16,
    )
}

/// A product a float compare alone reads, one taken by its magnitude and
/// one only a factor of a legacy product have no sign of zero any use can
/// show; one a reciprocal reads through a sum, and one an integer
/// operation reads, have.
#[test]
fn only_seeing_uses_keep_a_products_sign_of_zero() {
    let program = products();
    let live = live_zero_signs(&program, &program.defs(), |_, _| false);
    let product = |nth| live.contains(&written(&program, "v_mul_legacy_f32", nth));
    assert_eq!(
        [product(0), product(1), product(2), product(3), product(4)],
        [false, true, false, false, true]
    );
}

/// A product whose bits a scaling takes as its exponent has a sign of zero
/// a use shows, though nothing reads the scaled value.
#[test]
fn an_exponents_bits_show_a_products_sign_of_zero() {
    let [head, tail] = vop3("v_ldexp_f32", 4, vgpr(5), vgpr(1));
    let program = built(
        &[
            vop2("v_mul_legacy_f32", 1, vgpr(2), 3),
            head,
            tail,
            sopp("s_endpgm", 0),
        ],
        false,
        16,
    );
    let live = live_zero_signs(&program, &program.defs(), |_, _| false);
    assert!(live.contains(&written(&program, "v_mul_legacy_f32", 0)));
}

/// A product another legacy product, or an integer operation, writes over
/// in its register, what is written then read by an integer operation:
/// where the write keeps the register's old word in the lanes it skips,
/// the first product's sign of zero shows there; where it writes the
/// register whole, it shows nowhere.
#[test]
fn kept_old_words_carry_a_products_sign_of_zero() {
    for over in [
        vop2("v_mul_legacy_f32", 1, vgpr(4), 5),
        vop2("v_and_b32", 1, int(1), 4),
    ] {
        let program = built(
            &[
                vop2("v_mul_legacy_f32", 1, vgpr(2), 3),
                over,
                vop2("v_and_b32", 6, int(1), 1),
                sopp("s_endpgm", 0),
            ],
            false,
            16,
        );
        let defs = program.defs();
        let first = written(&program, "v_mul_legacy_f32", 0);
        let skipped = Site { block: 0, op: 1 };
        let kept = live_zero_signs(&program, &defs, |site, _| site == skipped);
        let whole = live_zero_signs(&program, &defs, |_, _| false);
        assert!(kept.contains(&first), "{over:08x}");
        assert!(!whole.contains(&first), "{over:08x}");
    }
}
