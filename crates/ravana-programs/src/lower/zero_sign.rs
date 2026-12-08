//! The sign of zero: which values of a console program can show whether a
//! zero they hold is +0 or -0. A use sees it where its result depends on
//! it beyond the result's own zero: a store, an export, an integer view of
//! the bits, a reciprocal, a class test, or any instruction not known
//! here. A use carries it where the result is the operand's zero again or
//! may be: products, sums, multiply-adds, moves, choices, joins, maxima and
//! minima, roots, roundings, sines and scalings; the operand's sign is then
//! seen where the result's is. A use is blind to it where ±0 give the same
//! result: an operand taken by its magnitude, a compare other than a class
//! test, a conversion to an integer, an exponential, a logarithm, a cosine,
//! a sample's coordinates, and the factors of a legacy product or
//! multiply-add, which make +0 of a zero factor whatever its sign. The
//! integer operands of carrying instructions, an exponent, a lane and a
//! lane mask, are seen, and so are a sample's descriptors. A VGPR's old
//! word, which the program form reads where an instruction writes the
//! register, is carried into what it writes where the write keeps it in
//! the lanes or bits it does not write, and is an operand of the
//! accumulating forms. A value whose sign of zero no use sees, through any
//! number of carries, may be made with the sign of zero of the host's
//! operation.

use super::attempt::Attempt;
use crate::front::ir::{Def, Op, Program, Site, Value};
use crate::hash::FastSet;
use crate::isa::effects::Register;
use crate::isa::fields::Field;

/// The operations whose result carries their operands' sign of zero.
const CARRIES: [&str; 31] = [
    "v_mul_f32",
    "v_add_f32",
    "v_sub_f32",
    "v_subrev_f32",
    "v_fma_f32",
    "v_fmac_f32",
    "v_fmaak_f32",
    "v_fmamk_f32",
    "v_mad_f32",
    "v_mac_f32",
    "v_madak_f32",
    "v_madmk_f32",
    "v_mov_b32",
    "v_cndmask_b32",
    "v_max_f32",
    "v_min_f32",
    "v_max3_f32",
    "v_min3_f32",
    "v_med3_f32",
    "v_sqrt_f32",
    "v_floor_f32",
    "v_ceil_f32",
    "v_trunc_f32",
    "v_rndne_f32",
    "v_fract_f32",
    "v_sin_f32",
    "v_ldexp_f32",
    "v_readfirstlane_b32",
    "v_readlane_b32",
    "s_mov_b32",
    "s_cselect_b32",
];

/// The operations blind to their operands' sign of zero.
const BLIND: [&str; 8] = [
    "v_mul_legacy_f32",
    "v_cvt_i32_f32",
    "v_cvt_u32_f32",
    "v_cvt_flr_i32_f32",
    "v_cvt_rpi_i32_f32",
    "v_exp_f32",
    "v_log_f32",
    "v_cos_f32",
];

/// The legacy multiply-adds: blind to their factors' sign of zero, the
/// product +0 of a zero factor, and carrying the addend's.
const LEGACY_ADDS: [&str; 2] = ["v_fma_legacy_f32", "v_fmac_legacy_f32"];

/// The accumulating forms, whose destination is an operand too.
const ACCUMULATES: [&str; 3] = ["v_mac_f32", "v_fmac_f32", "v_fmac_legacy_f32"];

/// The integer sources of carrying operations, by place, whose bits they
/// read: an exponent, a lane and a lane mask.
const BITS_READ: [(&str, usize); 3] = [
    ("v_ldexp_f32", 1),
    ("v_readlane_b32", 1),
    ("v_cndmask_b32", 2),
];

/// How an instruction uses an operand's sign of zero, weakest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Use {
    /// Its result does not depend on it.
    Blind,
    /// Its result carries it: seen where the result's is.
    Carries,
    /// Its result shows it.
    Sees,
}

/// How `op` uses its operands' sign of zero: blind for a float compare
/// other than a class test and for a sample's coordinates as well as the
/// named blind operations; carrying for the named carrying ones and the
/// legacy multiply-adds; seeing for anything else, integer compares of a
/// float's bits and sub-dword forms included.
fn use_of(op: &Op) -> Use {
    let name = op.machine.name();
    if op.fields.modifiers.sdwa.is_some() {
        return Use::Sees;
    }
    let float_compare = name.starts_with("v_cmp")
        && (name.ends_with("_f32") || name.ends_with("_f16"))
        && !name.contains("class");
    if BLIND.contains(&name)
        || float_compare
        || name.starts_with("image_sample")
        || name.starts_with("image_gather")
    {
        return Use::Blind;
    }
    if CARRIES.contains(&name) || LEGACY_ADDS.contains(&name) {
        return Use::Carries;
    }
    Use::Sees
}

/// How `op` uses its source `field` at place `index`, its whole use being
/// `whole`: blind where it takes the source by its magnitude or as a
/// legacy factor; seeing for a carrying operation's integer source and a
/// sample's descriptors; as the whole use otherwise.
fn source_use(op: &Op, index: usize, field: Field, whole: Use) -> Use {
    let name = op.machine.name();
    let by_magnitude = (op.fields.modifiers.abs >> index) & 1 == 1;
    if by_magnitude || (LEGACY_ADDS.contains(&name) && index < 2) {
        Use::Blind
    } else if (whole == Use::Carries && BITS_READ.contains(&(name, index)))
        || (name.starts_with("image_") && matches!(field, Field::Scalar { .. }))
    {
        Use::Sees
    } else {
        whole
    }
}

/// The registers the source `field` names.
fn registers(field: Field) -> Vec<Register> {
    match field {
        Field::Scalar { code, dwords } => (0..u16::from(dwords))
            .map(|dword| Register::scalar(u16::from(code) + dword))
            .collect(),
        Field::Vector { register, dwords } => (0..u16::from(dwords))
            .map(|dword| Register::vector(u16::from(register) + dword))
            .collect(),
        _ => Vec::new(),
    }
}

/// Notes in `uses` that `register` is used as `how`, keeping the
/// strongest use of each register.
fn note(uses: &mut Vec<(Register, Use)>, register: Register, how: Use) {
    match uses.iter_mut().find(|(known, _)| *known == register) {
        Some((_, known)) => *known = (*known).max(how),
        None => uses.push((register, how)),
    }
}

/// The values `op`, at `site`, reads: those whose sign of zero it may
/// show, and those its results carry it from. A register a source names
/// is used as the source says, the strongest use where several name it;
/// a VGPR it writes holds its old word, an operand of an accumulating
/// form, carried where `keeps_old` says the write keeps it; any other
/// register read, a mask or a condition, is seen.
fn reads_by_use(
    op: &Op,
    site: Site,
    keeps_old: &impl Fn(Site, &Op) -> bool,
) -> (Vec<Value>, Vec<Value>) {
    let whole = use_of(op);
    let mut uses = Vec::new();
    for (index, source) in op.fields.sources.iter().enumerate() {
        if let Some(field) = *source {
            let how = source_use(op, index, field, whole);
            for register in registers(field) {
                note(&mut uses, register, how);
            }
        }
    }
    let accumulates = ACCUMULATES.contains(&op.machine.name());
    let kept = keeps_old(site, op);
    for &(register, _) in &op.writes {
        if register.is_vector() {
            let how = match (accumulates, kept) {
                (true, _) => whole,
                (false, true) => Use::Carries,
                (false, false) => Use::Blind,
            };
            note(&mut uses, register, how);
        }
    }
    let mut seen = Vec::new();
    let mut carried = Vec::new();
    for &(register, value) in &op.reads {
        let how = uses
            .iter()
            .find(|(known, _)| *known == register)
            .map_or(Use::Sees, |&(_, how)| how);
        match how {
            Use::Sees => seen.push(value),
            Use::Carries => carried.push(value),
            Use::Blind => {}
        }
    }
    (seen, carried)
}

/// The values of `ir`, whose values `defs` defines, that some use can show
/// the sign of zero of: every value a use sees, and every value a carrying
/// use or a join makes one of from; `keeps_old` says which writes keep a
/// VGPR's old word in the lanes or bits they do not write.
pub(super) fn live_zero_signs(
    ir: &Program,
    defs: &[Def],
    keeps_old: impl Fn(Site, &Op) -> bool,
) -> FastSet<Value> {
    let mut pending = Vec::new();
    for (block, ops) in ir.blocks.iter().enumerate() {
        for (index, op) in ops.ops.iter().enumerate() {
            let site = Site { block, op: index };
            pending.extend(reads_by_use(op, site, &keeps_old).0);
        }
    }
    let mut live = FastSet::default();
    while let Some(value) = pending.pop() {
        if !live.insert(value) {
            continue;
        }
        match defs.get(value.0 as usize) {
            Some(&Def::Phi { block, index }) => {
                pending.extend(ir.blocks[block].phis[index].arguments.iter().copied());
            }
            Some(&Def::Op { site, .. }) => {
                let op = &ir.blocks[site.block].ops[site.op];
                pending.extend(reads_by_use(op, site, &keeps_old).1);
            }
            _ => {}
        }
    }
    live
}

impl Attempt<'_> {
    /// Whether no use can show the sign of zero of what `op` writes first.
    pub(super) fn zero_sign_dead(&self, op: &Op) -> bool {
        let live = self.zero_signs.get_or_init(|| {
            live_zero_signs(self.ir, &self.defs, |site, op| self.keeps_old(site, op))
        });
        op.writes
            .first()
            .is_some_and(|&(_, value)| !live.contains(&value))
    }
}

#[cfg(test)]
mod tests;
