//! The registers one instruction reads and writes, in the order the
//! translation numbers them: renaming hands out values to writes in list
//! order, and later steps find an instruction's first write by position.
//! Instructions that change no result (scheduling, counters, tracing) are
//! dropped; ones the translation does not take are refused by name.

use super::fields::{EXEC, Field, Fields, M0, NULL, VCC};
use super::{Encoding, Instruction};

/// One register dword the translation tracks: scalar codes 0 to 255 (128
/// and up name parked scalars), then SCC, then the 256 VGPRs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Register(pub u16);

impl Register {
    /// The scalar condition code.
    pub const SCC: Self = Self(256);

    /// How many registers there are.
    pub const COUNT: usize = 513;

    /// The scalar register of code `code`.
    pub const fn scalar(code: u16) -> Self {
        Self(code)
    }

    /// VGPR `register`.
    pub const fn vector(register: u16) -> Self {
        Self(257 + register)
    }

    /// Whether this is a VGPR.
    pub const fn is_vector(self) -> bool {
        self.0 >= 257
    }

    /// The register's index, 0 to 512.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// What an instruction does to registers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Access {
    /// The registers read, each once, in first-read order.
    pub reads: Vec<Register>,
    /// The registers written, in write order.
    pub writes: Vec<Register>,
}

/// Why an instruction's effects cannot be had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    /// The translation does not take it: its opcode's name.
    Refused(&'static str),
    /// The machine code contradicts itself, for this reason.
    Invalid(&'static str),
}

/// The opcodes that change no result: scheduling, counters and tracing.
const DROPPED: [&str; 18] = [
    "s_nop",
    "s_waitcnt",
    "s_waitcnt_vscnt",
    "s_waitcnt_vmcnt",
    "s_waitcnt_expcnt",
    "s_waitcnt_lgkmcnt",
    "s_waitcnt_depctr",
    "s_wait_idle",
    "s_inst_prefetch",
    "s_clause",
    "s_setprio",
    "s_sleep",
    "s_ttracedata",
    "s_ttracedata_imm",
    "s_incperflevel",
    "s_decperflevel",
    "v_nop",
    "v_pipeflush",
];

/// The program control instructions taken besides the conditional branches
/// that read a register and the message sends.
const PROGRAM_CONTROL: [&str; 10] = [
    "s_endpgm",
    "s_endpgm_saved",
    "s_endpgm_ordered_ps_done",
    "s_code_end",
    "s_branch",
    "s_barrier",
    "s_icache_inv",
    "s_wakeup",
    "s_round_mode",
    "s_denorm_mode",
];

/// The second name tokens of the scalar operations that set SCC.
const SETS_SCC: [&str; 29] = [
    "add", "sub", "addc", "subb", "min", "max", "and", "or", "xor", "andn2", "orn2", "nand", "nor",
    "xnor", "lshl", "lshr", "ashr", "bfe", "absdiff", "lshl1", "lshl2", "lshl3", "lshl4", "not",
    "wqm", "bcnt0", "bcnt1", "quadmask", "abs",
];

/// The registers being gathered for one instruction.
#[derive(Debug, Default)]
struct Gather {
    /// The access so far.
    access: Access,
    /// Lane masks take two dwords.
    wave64: bool,
}

impl Gather {
    /// Reads `register`, once.
    fn read(&mut self, register: Register) {
        if !self.access.reads.contains(&register) {
            self.access.reads.push(register);
        }
    }

    /// Writes `register`.
    fn write(&mut self, register: Register) {
        self.access.writes.push(register);
    }

    /// The dwords of a lane mask.
    const fn mask(&self) -> u16 {
        if self.wave64 { 2 } else { 1 }
    }

    /// Reads the lane mask from scalar code `code`.
    fn read_mask(&mut self, code: u8) {
        for dword in 0..self.mask() {
            self.read(Register::scalar(u16::from(code) + dword));
        }
    }

    /// Writes the lane mask at scalar code `code`.
    fn write_mask(&mut self, code: u8) {
        for dword in 0..self.mask() {
            self.write(Register::scalar(u16::from(code) + dword));
        }
    }

    /// Reads what source `field` names: its registers, or the register a
    /// special source stands for.
    fn read_field(&mut self, field: Field) -> Result<(), Unusable> {
        match field {
            Field::Scalar { code, dwords } => {
                for register in scalar_range(code, dwords)? {
                    self.read(register);
                }
            }
            Field::Vector { register, dwords } => {
                for register in vector_range(register, dwords)? {
                    self.read(register);
                }
            }
            Field::Inline(251) => self.read_mask(VCC),
            Field::Inline(252) => self.read_mask(EXEC),
            Field::Inline(253) => self.read(Register::SCC),
            Field::Inline(254) => self.read(Register::scalar(u16::from(M0))),
            _ => {}
        }
        Ok(())
    }

    /// Writes the registers `field` names.
    fn write_field(&mut self, field: Field) -> Result<(), Unusable> {
        match field {
            Field::Scalar { code, dwords } => {
                for register in scalar_range(code, dwords)? {
                    self.write(register);
                }
            }
            Field::Vector { register, dwords } => {
                for register in vector_range(register, dwords)? {
                    self.write(register);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// The scalar registers of `dwords` from `code`; the null register names
/// none.
fn scalar_range(code: u8, dwords: u8) -> Result<Vec<Register>, Unusable> {
    if code == NULL {
        return Ok(Vec::new());
    }
    let limit = if code >= 128 { 256 } else { 128 };
    let end = u16::from(code) + u16::from(dwords);
    if end > limit {
        return Err(Unusable::Invalid("register range out of bounds"));
    }
    Ok((u16::from(code)..end).map(Register::scalar).collect())
}

/// The VGPRs of `dwords` from `register`.
fn vector_range(register: u8, dwords: u8) -> Result<Vec<Register>, Unusable> {
    let end = u16::from(register) + u16::from(dwords);
    if end > 256 {
        return Err(Unusable::Invalid("register range out of bounds"));
    }
    Ok((u16::from(register)..end).map(Register::vector).collect())
}

/// How an M0-relative instruction indexes its VGPRs: the source, the
/// destination, or both.
fn relative(name: &str) -> (bool, bool) {
    match name {
        "v_movrels_b32" => (true, false),
        "v_movreld_b32" => (false, true),
        "v_movrelsd_b32" | "v_movrelsd_2_b32" | "v_swaprel_b32" => (true, true),
        _ => (false, false),
    }
}

/// The VGPRs an indexed operand at `field` names: every one from it up to
/// the program's `vgprs`.
fn indexed(field: Option<Field>, vgprs: u16) -> Result<Vec<Register>, Unusable> {
    let Some(Field::Vector { register, .. }) = field else {
        return Ok(Vec::new());
    };
    let start = u16::from(register);
    if start >= vgprs {
        return Err(Unusable::Invalid(
            "relative VGPR base outside the program's VGPRs",
        ));
    }
    Ok((start..vgprs).map(Register::vector).collect())
}

/// Whether the scalar operation `name` of encoding `encoding` sets SCC.
fn sets_scc(encoding: Encoding, name: &str) -> bool {
    match encoding {
        Encoding::Sopc => true,
        Encoding::Sopk => name.starts_with("s_cmpk_") || name == "s_addk_i32",
        _ => {
            name.contains("saveexec")
                || name.contains("wrexec")
                || name
                    .split('_')
                    .nth(1)
                    .is_some_and(|token| SETS_SCC.contains(&token))
        }
    }
}

/// The registers `instruction`, whose fields are `fields`, reads and
/// writes in a wave of 64 lanes when `wave64`, in a program of `vgprs`
/// VGPRs; `None` when it changes no result and is dropped.
///
/// # Errors
///
/// Returns [`Unusable::Refused`] for an instruction the translation does
/// not take and [`Unusable::Invalid`] for operands the code cannot have.
pub fn effects(
    instruction: &Instruction,
    fields: &Fields,
    wave64: bool,
    vgprs: u16,
) -> Result<Option<Access>, Unusable> {
    let name = instruction.name();
    if DROPPED.contains(&name) || name == "v_clrexcp" {
        return Ok(None);
    }
    let mut gather = Gather {
        wave64,
        ..Gather::default()
    };
    match instruction.encoding {
        Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc | Encoding::Sopk => {
            scalar(&mut gather, instruction.encoding, name, fields)?;
        }
        Encoding::Sopp => {
            if !program_control(&mut gather, name) {
                return Err(Unusable::Refused(name));
            }
        }
        Encoding::Smem => {
            if !scalar_memory(&mut gather, name, fields)? {
                return if matches!(name, "s_gl1_inv" | "s_dcache_inv" | "s_dcache_wb") {
                    Ok(None)
                } else {
                    Err(Unusable::Refused(name))
                };
            }
        }
        Encoding::Vop1 | Encoding::Vop2 | Encoding::Vopc | Encoding::Vop3 | Encoding::Vop3p => {
            vector(&mut gather, name, fields, vgprs)?;
        }
        Encoding::Vintrp => {
            for source in fields.sources() {
                gather.read_field(source)?;
            }
            gather.read(Register::scalar(u16::from(M0)));
            gather.read_mask(EXEC);
            if let Some(destination) = fields.destination {
                gather.write_field(destination)?;
            }
        }
        Encoding::Ds => data_share(&mut gather, name, fields)?,
        Encoding::Mubuf | Encoding::Mtbuf => {
            if !buffer(&mut gather, name, fields)? {
                return Err(Unusable::Refused(name));
            }
        }
        Encoding::Mimg => image(&mut gather, name, fields)?,
        Encoding::Flat | Encoding::Global | Encoding::Scratch => {
            if let Some(memory) = fields.memory {
                for field in memory.address.iter().flatten() {
                    gather.read_field(*field)?;
                }
                if let Some(data) = memory.data {
                    gather.read_field(data)?;
                }
                if let Some(saddr) = memory.saddr {
                    gather.read_field(saddr)?;
                }
            }
            gather.read_mask(EXEC);
            if let Some(destination) = fields.destination {
                gather.write_field(destination)?;
            }
        }
        Encoding::Exp => {
            if let Some(export) = fields.export {
                for register in export.channels.iter().flatten() {
                    gather.read(Register::vector(u16::from(*register)));
                }
            }
            gather.read_mask(EXEC);
        }
    }
    Ok(Some(gather.access))
}

/// A scalar ALU instruction's reads and writes.
fn scalar(
    gather: &mut Gather,
    encoding: Encoding,
    name: &'static str,
    fields: &Fields,
) -> Result<(), Unusable> {
    let refused = name.starts_with("s_movrel")
        || name.starts_with("s_subvector_loop")
        || matches!(name, "s_call_b64" | "s_rfe_b64");
    if refused {
        return Err(Unusable::Refused(name));
    }
    for source in fields.sources() {
        gather.read_field(source)?;
    }
    let read_modify_write = name.starts_with("s_bitset")
        || name.starts_with("s_cmov")
        || matches!(name, "s_addk_i32" | "s_mulk_i32");
    if read_modify_write && let Some(destination) = fields.destination {
        gather.read_field(destination)?;
    }
    let reads_scc = matches!(name, "s_addc_u32" | "s_subb_u32" | "s_cmovk_i32")
        || name.starts_with("s_cselect_")
        || name.starts_with("s_cmov_");
    if reads_scc {
        gather.read(Register::SCC);
    }
    let exec = name.contains("saveexec") || name.contains("wrexec");
    if exec {
        gather.read_mask(EXEC);
    }
    if let Some(destination) = fields.destination {
        gather.write_field(destination)?;
    }
    if exec {
        gather.write_mask(EXEC);
    }
    if sets_scc(encoding, name) {
        gather.write(Register::SCC);
    }
    Ok(())
}

/// A program control instruction's reads; whether it is taken.
fn program_control(gather: &mut Gather, name: &str) -> bool {
    match name {
        "s_cbranch_scc0" | "s_cbranch_scc1" => gather.read(Register::SCC),
        "s_cbranch_vccz" | "s_cbranch_vccnz" => gather.read_mask(VCC),
        "s_cbranch_execz" | "s_cbranch_execnz" => gather.read_mask(EXEC),
        "s_sendmsg" | "s_sendmsghalt" => gather.read(Register::scalar(u16::from(M0))),
        _ => return PROGRAM_CONTROL.contains(&name),
    }
    true
}

/// A scalar memory instruction's reads and writes; whether it is taken.
fn scalar_memory(gather: &mut Gather, name: &str, fields: &Fields) -> Result<bool, Unusable> {
    let Some(memory) = fields.memory else {
        return Ok(false);
    };
    let load = name.starts_with("s_load_") || name.starts_with("s_buffer_load_");
    let store = name.starts_with("s_store_") || name.starts_with("s_buffer_store_");
    let timer = matches!(
        name,
        "s_memtime" | "s_memrealtime" | "s_get_waveid_in_workgroup"
    );
    if !(load || store || timer) {
        return Ok(false);
    }
    if load || store {
        if let Some(base) = memory.rsrc {
            gather.read_field(base)?;
        }
        if let Some(soffset) = memory.soffset {
            gather.read_field(soffset)?;
        }
    }
    if let Some(data) = memory.data {
        if store {
            gather.read_field(data)?;
        } else {
            gather.write_field(data)?;
        }
    }
    Ok(true)
}

/// A vector ALU instruction's reads and writes.
fn vector(gather: &mut Gather, name: &str, fields: &Fields, vgprs: u16) -> Result<(), Unusable> {
    let (source_indexed, destination_indexed) = relative(name);
    for (index, source) in fields.sources().enumerate() {
        if index == 0 && source_indexed {
            for register in indexed(Some(source), vgprs)? {
                gather.read(register);
            }
        } else {
            gather.read_field(source)?;
        }
    }
    if name == "v_swap_b32"
        && let Some(destination) = fields.destination
    {
        gather.read_field(destination)?;
    }
    if name == "v_swaprel_b32" {
        for register in indexed(fields.destination, vgprs)? {
            gather.read(register);
        }
    }
    if name.starts_with("v_div_fmas_") {
        gather.read_mask(VCC);
    }
    if name.starts_with("v_interp_") || source_indexed || destination_indexed {
        gather.read(Register::scalar(u16::from(M0)));
    }
    gather.read_mask(EXEC);
    if name.starts_with("v_cmpx") {
        gather.write_mask(EXEC);
    } else if destination_indexed {
        for register in indexed(fields.destination, vgprs)? {
            gather.write(register);
        }
    } else if let Some(destination) = fields.destination {
        gather.write_field(destination)?;
    }
    if let Some(carry) = fields.carry {
        gather.write_field(carry)?;
    }
    if name == "v_swap_b32"
        && let Some(first) = fields.sources().next()
    {
        gather.write_field(first)?;
    }
    if name == "v_swaprel_b32" {
        for register in indexed(fields.sources().next(), vgprs)? {
            gather.write(register);
        }
    }
    Ok(())
}

/// A local data share instruction's reads and writes.
fn data_share(gather: &mut Gather, name: &str, fields: &Fields) -> Result<(), Unusable> {
    if let Some(memory) = fields.memory {
        for field in memory.address.iter().flatten() {
            gather.read_field(*field)?;
        }
        for field in [memory.data, memory.data1].into_iter().flatten() {
            gather.read_field(field)?;
        }
        let m0 = memory.flags.gds
            || name.starts_with("ds_gws")
            || name.contains("addtid")
            || matches!(name, "ds_ordered_count" | "ds_append" | "ds_consume");
        if m0 {
            gather.read(Register::scalar(u16::from(M0)));
        }
    }
    gather.read_mask(EXEC);
    if let Some(destination) = fields.destination {
        gather.write_field(destination)?;
    }
    Ok(())
}

/// A buffer instruction's reads and writes; whether it is taken.
fn buffer(gather: &mut Gather, name: &str, fields: &Fields) -> Result<bool, Unusable> {
    let Some(memory) = fields.memory else {
        return Ok(false);
    };
    let load = name.contains("_load_");
    let store = name.contains("_store_");
    let atomic = name.contains("_atomic_");
    let invalidate = name.ends_with("_inv");
    if !(load || store || atomic || invalidate) {
        return Ok(false);
    }
    if memory.flags.offen || memory.flags.idxen {
        for field in memory.address.iter().flatten() {
            gather.read_field(*field)?;
        }
    }
    if let Some(rsrc) = memory.rsrc {
        gather.read_field(rsrc)?;
    }
    if let Some(soffset) = memory.soffset {
        gather.read_field(soffset)?;
    }
    if memory.flags.lds {
        gather.read(Register::scalar(u16::from(M0)));
    }
    if (store || atomic)
        && let Some(data) = memory.data
    {
        gather.read_field(data)?;
    }
    gather.read_mask(EXEC);
    if load
        && !memory.flags.lds
        && let Some(data) = memory.data
    {
        gather.write_field(data)?;
    }
    if atomic
        && memory.flags.glc
        && let Some(Field::Vector { register, dwords }) = memory.data
    {
        let returned = if name.contains("cmpswap") {
            dwords / 2
        } else {
            dwords
        };
        gather.write_field(Field::Vector {
            register,
            dwords: returned,
        })?;
    }
    Ok(true)
}

/// An image instruction's reads and writes.
fn image(gather: &mut Gather, name: &str, fields: &Fields) -> Result<(), Unusable> {
    let Some(memory) = fields.memory else {
        return Ok(());
    };
    for field in memory.address.iter().flatten() {
        gather.read_field(*field)?;
    }
    if let Some(rsrc) = memory.rsrc {
        gather.read_field(rsrc)?;
    }
    if let Some(sampler) = memory.sampler {
        gather.read_field(sampler)?;
    }
    let store = name.starts_with("image_store");
    let atomic = name.starts_with("image_atomic");
    if (store || atomic)
        && let Some(data) = memory.data
    {
        gather.read_field(data)?;
    }
    gather.read_mask(EXEC);
    if atomic {
        if memory.flags.glc
            && let Some(Field::Vector { register, dwords }) = memory.data
        {
            let returned = if name.contains("cmpswap") {
                dwords / 2
            } else {
                dwords
            };
            gather.write_field(Field::Vector {
                register,
                dwords: returned,
            })?;
        }
    } else if !store && let Some(data) = memory.data {
        gather.write_field(data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::fields::fields;
    use super::{Register, Unusable, effects};
    use crate::isa;

    /// The effects of the one instruction in `words`.
    fn of(words: &[u32], wave64: bool) -> Result<Option<super::Access>, Unusable> {
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let instruction = isa::instruction(&code, 0).unwrap();
        effects(&instruction, &fields(&instruction, wave64), wave64, 32)
    }

    /// A scalar add reads its sources and writes its destination then SCC.
    #[test]
    fn scalar_add_sets_scc() {
        let access = of(&[0x8002_0100], false).unwrap().unwrap();
        assert_eq!(access.reads, [Register::scalar(0), Register::scalar(1)]);
        assert_eq!(access.writes, [Register::scalar(2), Register::SCC]);
    }

    /// A vector compare in a wave of 64 reads its sources and EXEC, and
    /// writes both dwords of VCC.
    #[test]
    fn vector_compare_writes_vcc() {
        let access = of(&[0x7C02_0101], true).unwrap().unwrap();
        assert_eq!(
            access.reads,
            [
                Register::vector(1),
                Register::vector(0),
                Register::scalar(126),
                Register::scalar(127)
            ]
        );
        assert_eq!(
            access.writes,
            [Register::scalar(106), Register::scalar(107)]
        );
    }

    /// A wait is dropped; an unconditional branch has no effects but stays.
    #[test]
    fn drops_waits() {
        assert_eq!(of(&[0xBF8C_0000], false), Ok(None));
        let branch = of(&[0xBF82_0000], false).unwrap().unwrap();
        assert!(branch.reads.is_empty() && branch.writes.is_empty());
    }
}
