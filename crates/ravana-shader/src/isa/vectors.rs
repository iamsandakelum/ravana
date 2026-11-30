//! The vector registers an instruction names, each operand by its size.

use super::text::{
    EXEC_HI, NULL, SCALAR_RESULT, Shared, TIED, data_dwords, element_dwords, encoded,
    image_addresses, shared,
};
use super::{Encoding, Instruction, Op, Ty, bits, byte, half};

/// Vector registers, a bit each.
type Registers = [u128; 2];

/// Every vector register.
const ALL: Registers = [u128::MAX; 2];

/// The most address registers an image instruction takes.
const IMAGE_ADDRESSES: u8 = 16;

/// The vector register source field `field` names, where it names one.
fn vector(field: u16) -> Option<u8> {
    u8::try_from(field.checked_sub(256)?).ok()
}

/// The registers a vector ALU opcode's result spans: none for a lane mask
/// or a scalar.
fn result(op: &Op) -> u8 {
    match op.defs.first() {
        Some(Ty::Mask | Ty::Exec) | None => 0,
        Some(_) if SCALAR_RESULT.contains(&op.name) => 0,
        Some(ty) => ty.dwords(true),
    }
}

impl Instruction {
    /// The vector registers it reads or writes, each operand by its size:
    /// all of them for a move relative to `M0` and an opcode not known.
    pub(crate) fn vector_registers(&self) -> Registers {
        let Some(op) = self.op() else {
            return ALL;
        };
        if op.name.starts_with("v_movrel") || op.name.starts_with("v_swaprel") {
            return ALL;
        }
        let [word, extra, ..] = self.words;
        let spans = match self.encoding {
            Encoding::Vop1 | Encoding::Vop2 | Encoding::Vopc => self.short_registers(op),
            Encoding::Vop3 | Encoding::Vop3p => self.long_registers(op),
            Encoding::Vintrp => {
                let mut spans = vec![(byte(word, 18, 8), 1)];
                if op.name != "v_interp_mov_f32" {
                    spans.push((byte(word, 0, 8), 1));
                }
                spans
            }
            Encoding::Ds => self.shared_registers(op),
            Encoding::Mubuf | Encoding::Mtbuf if op.name.starts_with("buffer_gl") => Vec::new(),
            Encoding::Mubuf | Encoding::Mtbuf => {
                let data = data_dwords(op.name) + u8::from(bits(extra, 23, 1) != 0);
                let addresses = u8::from(bits(word, 13, 1) != 0) + u8::from(bits(word, 12, 1) != 0);
                vec![(byte(extra, 8, 8), data), (byte(extra, 0, 8), addresses)]
            }
            Encoding::Mimg => self.image_registers(op),
            Encoding::Flat | Encoding::Global | Encoding::Scratch => self.flat_registers(op),
            Encoding::Exp => (0..4)
                .filter(|&index| bits(word, index, 1) != 0)
                .map(|index| (byte(extra, 8 * index, 8), 1))
                .collect(),
            _ => Vec::new(),
        };
        let mut set = [0; 2];
        for (first, count) in spans {
            for register in u16::from(first)..(u16::from(first) + u16::from(count)).min(256) {
                set[usize::from(register / 128)] |= 1 << (register % 128);
            }
        }
        set
    }

    /// VOP1, VOP2 and VOPC: the first source, the second and the result,
    /// as first register and count.
    fn short_registers(&self, op: &Op) -> Vec<(u8, u8)> {
        let [word, extra, ..] = self.words;
        let mut uses = encoded(op.uses);
        let first = uses.next().map_or(1, |ty| ty.dwords(true).max(1));
        let second = uses.next().map_or(1, |ty| ty.dwords(true).max(1));
        let field = half(word, 0, 9);
        let mut spans = Vec::with_capacity(3);
        if matches!(field, 233 | 234 | 249 | 250) {
            spans.push((byte(extra, 0, 8), first));
        } else if let Some(register) = vector(field) {
            spans.push((register, first));
        }
        if self.encoding != Encoding::Vop1 {
            spans.push((byte(word, 9, 8), second));
        }
        if self.encoding != Encoding::Vopc {
            spans.push((byte(word, 17, 8), result(op)));
        }
        spans
    }

    /// VOP3 and VOP3P: the result and each source, as first register and
    /// count.
    fn long_registers(&self, op: &Op) -> Vec<(u8, u8)> {
        let [word, extra, ..] = self.words;
        let count = encoded(op.uses)
            .count()
            .saturating_sub(usize::from(TIED.contains(&op.name)));
        let sources = (0_u32..)
            .zip(encoded(op.uses).take(count))
            .filter_map(|(index, ty)| {
                vector(half(extra, 9 * index, 9)).map(|register| (register, ty.dwords(true)))
            });
        std::iter::once((byte(word, 0, 8), result(op)))
            .chain(sources)
            .collect()
    }

    /// DS: what it returns, its address and its data, as first register
    /// and count.
    fn shared_registers(&self, op: &Op) -> Vec<(u8, u8)> {
        let extra = self.words[1];
        let Shared {
            element,
            paired,
            returns,
            alone,
            data,
        } = shared(op.name);
        let mut spans = Vec::with_capacity(4);
        if returns {
            spans.push((
                byte(extra, 24, 8),
                if paired { 2 * element } else { element },
            ));
        }
        if !alone {
            spans.push((byte(extra, 0, 8), 1));
        }
        for index in 0..u32::from(data) {
            spans.push((byte(extra, 8 + 8 * index, 8), element));
        }
        spans
    }

    /// MIMG: its data and its addresses, each listed one where the
    /// instruction lists them, as first register and count; the most an
    /// opcode may take where its form is not worked out.
    fn image_registers(&self, op: &Op) -> Vec<(u8, u8)> {
        let [word, extra, ..] = self.words;
        let name = op.name;
        let feedback = bits(word, 16, 1) != 0 || bits(word, 17, 1) != 0;
        let components = if name.contains("gather4") || name.contains("bvh") {
            4
        } else {
            u8::try_from(bits(word, 8, 4).count_ones())
                .unwrap_or(4)
                .max(1)
        };
        let data = if bits(extra, 31, 1) != 0 {
            components.div_ceil(2)
        } else {
            components
        } + u8::from(feedback);
        let count = image_addresses(name, bits(word, 3, 3)).unwrap_or(IMAGE_ADDRESSES);
        let more = bits(word, 1, 2) as usize;
        let mut spans = vec![(byte(extra, 8, 8), data)];
        if more == 0 {
            spans.push((byte(extra, 0, 8), count));
        } else {
            let listed = std::iter::once(byte(extra, 0, 8)).chain(
                self.words[2..2 + more]
                    .iter()
                    .flat_map(|listed| listed.to_le_bytes()),
            );
            spans.extend(
                listed
                    .take(usize::from(count))
                    .map(|register| (register, 1)),
            );
        }
        spans
    }

    /// FLAT, GLOBAL and SCRATCH: what it returns, its address and its
    /// data, as first register and count.
    fn flat_registers(&self, op: &Op) -> Vec<(u8, u8)> {
        let [word, extra, ..] = self.words;
        let name = op.name;
        let atomic = name.contains("atomic");
        let data = data_dwords(name);
        let mut spans = Vec::with_capacity(3);
        if name.contains("load") || (atomic && bits(word, 16, 1) != 0) {
            let width = if atomic { element_dwords(name) } else { data };
            spans.push((byte(extra, 24, 8), width));
        }
        let base = byte(extra, 16, 7);
        let off = base == NULL || base == EXEC_HI;
        match (self.encoding, off) {
            (Encoding::Flat, _) | (Encoding::Global, true) => spans.push((byte(extra, 0, 8), 2)),
            (Encoding::Scratch, false) => {}
            _ => spans.push((byte(extra, 0, 8), 1)),
        }
        if name.contains("store") || atomic {
            spans.push((byte(extra, 8, 8), data));
        }
        spans
    }
}

#[cfg(test)]
mod tests {
    use super::super::decode;

    /// The registers of the first instruction `words` decode to.
    fn named(words: &[u32]) -> Vec<u16> {
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let registers = decode(&code).unwrap()[0].vector_registers();
        (0..256_u16)
            .filter(|&register| registers[usize::from(register / 128)] >> (register % 128) & 1 != 0)
            .collect()
    }

    /// Each operand spans what its type takes, no more.
    #[test]
    fn names_operands_by_size() {
        assert_eq!(named(&[0x0834_110d]), [8, 13, 26]);
        assert_eq!(named(&[0xd564_0002, 0x0002_0504]), [2, 3, 4, 5]);
        assert_eq!(named(&[0xd761_0064, 0x0001_0006]), [100]);
        assert_eq!(named(&[0xd760_0008, 0x0001_4102]), [2]);
        assert_eq!(named(&[0xd8dc_0100, 0x1300_0016]), [19, 20, 22]);
        assert_eq!(named(&[0xe0c8_0000, 0x1602_0100]), [1]);
        assert_eq!(named(&[0x7e02_0280]), [1]);
    }
}
