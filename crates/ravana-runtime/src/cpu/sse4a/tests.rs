//! Tests of SSE4a: the fields against values worked by hand from AMD's
//! manual, the decoder on each form and on prefixes, the emulation on a
//! thread context, and trampolines run against the emulation.

use super::{Base, Field, Memory, Sse4a, address, decode, extract, insert, run, trampoline, xmm};
use crate::cpu::testing::{
    FLAGS, Page, STATUS, context_of, epilogue, file, prologue, registers_of,
};

/// Code and what it decodes to.
type Case = (&'static [u8], Option<(Sse4a, u8)>);

/// A quadword with every nibble different.
const VALUE: u64 = 0x0123_4567_89AB_CDEF;

/// Another.
const OTHER: u64 = 0xFEDC_BA98_7654_3215;

/// The code `bytes` padded to the decoder's 16.
fn code(bytes: &[u8]) -> [u8; 16] {
    let mut code = [0x90; 16];
    code[..bytes.len()].copy_from_slice(bytes);
    code
}

/// `EXTRQ` takes the field down to bit 0 as AMD's examples do: length 0
/// is 64, only six bits of each field count, and a field past bit 63 is
/// cut there.
#[test]
fn extracts_fields() {
    assert_eq!(extract(VALUE, 16, 32), 0x4567);
    assert_eq!(extract(VALUE, 16, 16), 0x89AB);
    assert_eq!(extract(VALUE, 4, 8), 0xD);
    assert_eq!(extract(VALUE, 1, 0), 1);
    assert_eq!(extract(VALUE, 0, 0), VALUE);
    assert_eq!(extract(VALUE, 0, 8), VALUE >> 8);
    assert_eq!(extract(OTHER, 8, 60), 0xF);
    assert_eq!(extract(VALUE, 0x50, 0xD0), 0x89AB);
    assert_eq!(extract(VALUE, 63, 1), VALUE >> 1);
}

/// `INSERTQ` puts the source's low bits into the field and keeps the rest,
/// as AMD's examples do; length 0 is 64, and bits past 63 are dropped.
#[test]
fn inserts_fields() {
    assert_eq!(insert(VALUE, OTHER, 16, 32), 0x0123_3215_89AB_CDEF);
    assert_eq!(insert(VALUE, OTHER, 16, 16), 0x0123_4567_3215_CDEF);
    assert_eq!(insert(VALUE, OTHER, 8, 24), 0x0123_4567_15AB_CDEF);
    assert_eq!(insert(VALUE, OTHER, 0, 0), OTHER);
    assert_eq!(insert(VALUE, OTHER, 1, 63), VALUE | 1 << 63);
    assert_eq!(insert(VALUE, OTHER, 8, 60), 0x5123_4567_89AB_CDEF);
    assert_eq!(insert(VALUE, OTHER, 0, 4), 0xEDCB_A987_6543_215F);
    assert_eq!(insert(VALUE, OTHER, 0x48, 0xC0), 0x0123_4567_89AB_CD15);
}

/// Each form decodes, with REX registers and its length; forms the
/// processor refuses do not.
#[test]
fn decodes_each_form() {
    let insert_immediate = |dest, source, length, index| Sse4a::Insert {
        dest,
        source,
        field: Field::Immediate(length, index),
    };
    let cases: [Case; 12] = [
        (
            &[0xF2, 0x0F, 0x78, 0xC1, 0x10, 0x10],
            Some((insert_immediate(0, 1, 16, 16), 6)),
        ),
        (
            &[0xF2, 0x45, 0x0F, 0x78, 0xDC, 0x10, 0x10],
            Some((insert_immediate(11, 12, 16, 16), 7)),
        ),
        (
            &[0xF2, 0x44, 0x0F, 0x78, 0xCF, 0x08, 0x00],
            Some((insert_immediate(9, 7, 8, 0), 7)),
        ),
        (
            &[0x66, 0x0F, 0x78, 0xC2, 0x08, 0x04],
            Some((
                Sse4a::Extract {
                    dest: 2,
                    source: 2,
                    field: Field::Immediate(8, 4),
                },
                6,
            )),
        ),
        (&[0x66, 0x0F, 0x78, 0xCA, 0x08, 0x04], None),
        (&[0x66, 0x0F, 0x78, 0x02, 0x08, 0x04], None),
        (
            &[0x66, 0x41, 0x0F, 0x79, 0xC1],
            Some((
                Sse4a::Extract {
                    dest: 0,
                    source: 9,
                    field: Field::Register,
                },
                5,
            )),
        ),
        (
            &[0xF2, 0x0F, 0x79, 0xCA],
            Some((
                Sse4a::Insert {
                    dest: 1,
                    source: 2,
                    field: Field::Register,
                },
                4,
            )),
        ),
        (&[0xF2, 0x0F, 0x79, 0x0A], None),
        (&[0xF3, 0x0F, 0x78, 0xC1, 0x10, 0x10], None),
        (&[0x0F, 0x78, 0xC1, 0x10, 0x10], None),
        (&[0xF0, 0xF2, 0x0F, 0x78, 0xC1, 0x10, 0x10], None),
    ];
    for (bytes, decoded) in cases {
        assert_eq!(decode(&code(bytes)), decoded, "{bytes:02x?}");
    }
}

/// Prefixes count as on AMD's processors: the last of `F2` and `F3`
/// decides, `66` beside them does not, and a REX prefix before another
/// prefix is ignored, as are address size and segments without memory.
#[test]
fn takes_prefixes_as_the_processor() {
    let insertq = Some((
        Sse4a::Insert {
            dest: 0,
            source: 1,
            field: Field::Immediate(16, 16),
        },
        7,
    ));
    for bytes in [
        [0x66, 0xF2, 0x0F, 0x78, 0xC1, 0x10, 0x10],
        [0xF2, 0x66, 0x0F, 0x78, 0xC1, 0x10, 0x10],
        [0xF3, 0xF2, 0x0F, 0x78, 0xC1, 0x10, 0x10],
        [0x67, 0xF2, 0x0F, 0x78, 0xC1, 0x10, 0x10],
        [0x41, 0xF2, 0x0F, 0x78, 0xC1, 0x10, 0x10],
        [0x65, 0xF2, 0x0F, 0x78, 0xC1, 0x10, 0x10],
    ] {
        assert_eq!(decode(&code(&bytes)), insertq, "{bytes:02x?}");
    }
    for bytes in [
        [0xF2, 0xF3, 0x0F, 0x78, 0xC1, 0x10, 0x10],
        [0xF3, 0x66, 0x0F, 0x78, 0xC1, 0x10, 0x10],
        [0x66, 0xF3, 0x0F, 0x78, 0xC1, 0x10, 0x10],
    ] {
        assert_eq!(decode(&code(&bytes)), None, "{bytes:02x?}");
    }
    assert_eq!(decode(&[0x66; 16]), None);
}

/// Stores decode their memory operands: a base, an index with REX bits and
/// a scale, displacements, the next instruction's address, no base, and
/// 32-bit addresses; register operands and `FS` and `GS` do not decode.
#[test]
fn decodes_stores() {
    let memory = |base, index, scale, displacement, narrow| Memory {
        base,
        index,
        scale,
        displacement,
        narrow,
    };
    let store = |source, bytes, address, length| {
        Some((
            Sse4a::Store {
                source,
                bytes,
                address,
            },
            length,
        ))
    };
    let cases: [Case; 8] = [
        (
            &[0xF2, 0x0F, 0x2B, 0x01],
            store(0, 8, memory(Base::Register(1), None, 0, 0, false), 4),
        ),
        (
            &[0xF3, 0x0F, 0x2B, 0x05, 0x10, 0x00, 0x00, 0x00],
            store(0, 4, memory(Base::Next, None, 0, 16, false), 8),
        ),
        (
            &[0xF3, 0x46, 0x0F, 0x2B, 0x4C, 0x8D, 0xF0],
            store(9, 4, memory(Base::Register(5), Some(9), 2, -16, false), 7),
        ),
        (
            &[0xF2, 0x0F, 0x2B, 0x04, 0x25, 0x00, 0x10, 0x00, 0x00],
            store(0, 8, memory(Base::None, None, 0, 0x1000, false), 9),
        ),
        (
            &[0xF2, 0x41, 0x0F, 0x2B, 0x9C, 0x24, 0x00, 0x01, 0x00, 0x00],
            store(3, 8, memory(Base::Register(12), None, 0, 0x100, false), 10),
        ),
        (
            &[0x67, 0xF2, 0x0F, 0x2B, 0x01],
            store(0, 8, memory(Base::Register(1), None, 0, 0, true), 5),
        ),
        (&[0xF2, 0x0F, 0x2B, 0xC1], None),
        (&[0x64, 0xF2, 0x0F, 0x2B, 0x01], None),
    ];
    for (bytes, decoded) in cases {
        assert_eq!(decode(&code(bytes)), decoded, "{bytes:02x?}");
    }
}

/// The emulation changes the destination's low quadword, clears its high
/// one and leaves every other register; the register forms read their
/// fields from the source.
#[test]
fn runs_on_a_context() {
    let start = file(7, 0);
    let mut fields = start;
    fields[2] = 0xAAAA_AAAA_AAAA_1008;
    fields[5] = 0xBBBB_BBBB_BBBB_0410;
    let cases = [
        (
            Sse4a::Insert {
                dest: 0,
                source: 1,
                field: Field::Immediate(16, 16),
            },
            start,
            0,
            insert(start[0], start[2], 16, 16),
        ),
        (
            Sse4a::Extract {
                dest: 15,
                source: 15,
                field: Field::Immediate(12, 8),
            },
            start,
            15,
            extract(start[30], 12, 8),
        ),
        (
            Sse4a::Extract {
                dest: 4,
                source: 1,
                field: Field::Register,
            },
            fields,
            4,
            extract(fields[8], 8, 16),
        ),
        (
            Sse4a::Insert {
                dest: 9,
                source: 2,
                field: Field::Register,
            },
            fields,
            9,
            insert(fields[18], fields[4], 16, 4),
        ),
        (
            Sse4a::Insert {
                dest: 3,
                source: 3,
                field: Field::Immediate(8, 56),
            },
            start,
            3,
            insert(start[6], start[6], 8, 56),
        ),
    ];
    for (instruction, before, dest, low) in cases {
        let mut context = context_of(&before);
        unsafe { run(instruction, &mut context, 0) };
        let mut after = before;
        after[2 * dest] = low;
        after[2 * dest + 1] = 0;
        assert_eq!(
            registers_of(&context),
            after[..32].to_vec(),
            "{instruction}"
        );
    }
}

/// Stores write the low single or double where the operand points, and
/// nothing else; addresses add the base, the scaled index, the
/// displacement and the next instruction's address.
#[test]
fn stores_on_a_context() {
    let mut memory = [0xEE_u8; 32];
    let base = memory.as_mut_ptr() as u64;
    let mut context = context_of(&file(3, 0));
    context.Rbx = base;
    context.Rsi = 2;
    let (low, _) = xmm(&context, 5);
    let single = Sse4a::Store {
        source: 5,
        bytes: 4,
        address: Memory {
            base: Base::Register(3),
            index: Some(6),
            scale: 1,
            displacement: 4,
            narrow: false,
        },
    };
    unsafe { run(single, &mut context, 0) };
    assert_eq!(memory[8..12], low.to_le_bytes()[..4]);
    assert!(
        memory[..8]
            .iter()
            .chain(&memory[12..])
            .all(|&byte| byte == 0xEE)
    );
    let double = Sse4a::Store {
        source: 5,
        bytes: 8,
        address: Memory {
            base: Base::Next,
            index: None,
            scale: 0,
            displacement: 16,
            narrow: false,
        },
    };
    unsafe { run(double, &mut context, base) };
    assert_eq!(memory[16..24], low.to_le_bytes());
    let narrow = Memory {
        base: Base::Register(3),
        index: None,
        scale: 0,
        displacement: -1,
        narrow: true,
    };
    context.Rbx = 0x1_0000_0000;
    assert_eq!(address(narrow, &context, 0), 0xFFFF_FFFF);
}

/// Trampolines do what the emulation does, for every pair of registers
/// and fields from whole bytes to fields past bit 63, and for the register
/// form of `INSERTQ` the fields its source's high quadword happens to
/// hold, and keep the flags and every other register.
#[test]
fn trampolines_match_the_emulation() {
    let page = Page::new();
    let (entry, back, at) = (0, 0x400, 0x800);
    page.write(back, &epilogue());
    let registers = [0, 1, 2, 7, 8, 12, 15];
    let fields = [
        (16, 16),
        (8, 24),
        (0, 0),
        (1, 63),
        (63, 1),
        (0, 8),
        (8, 60),
        (32, 32),
        (5, 3),
        (0x50, 0xC4),
    ];
    let mut instructions = Vec::new();
    for &dest in &registers {
        for &source in &registers {
            instructions.push(Sse4a::Insert {
                dest,
                source,
                field: Field::Register,
            });
        }
    }
    for &(length, index) in &fields {
        for &dest in &registers {
            instructions.push(Sse4a::Extract {
                dest,
                source: dest,
                field: Field::Immediate(length, index),
            });
            for &source in &registers {
                instructions.push(Sse4a::Insert {
                    dest,
                    source,
                    field: Field::Immediate(length, index),
                });
            }
        }
    }
    for (seed, instruction) in (1..).zip(instructions) {
        let body = trampoline(instruction, page.at(at), page.at(back)).unwrap();
        page.write(at, &body);
        let mut start = prologue();
        let jump = i32::try_from(at - (entry + start.len() + 5)).unwrap();
        start.push(0xE9);
        start.extend(jump.to_le_bytes());
        page.write(entry, &start);
        for flags in [0x8D7, 0x2] {
            let before = file(seed, flags);
            let mut after = before;
            page.call(entry, &mut after);
            let mut context = context_of(&before);
            unsafe { run(instruction, &mut context, 0) };
            assert_eq!(
                after[..32].to_vec(),
                registers_of(&context),
                "{instruction}"
            );
            assert_eq!(after[FLAGS] & STATUS, flags & STATUS, "{instruction}");
            assert_eq!(after[33..], before[33..], "{instruction}");
        }
    }
}

/// The trampoline of `INSERTQ`'s register form reads its field from the
/// source's high quadword as the emulation does, the other bits of the
/// quadword set: a length of 0, which is 64, fields from bit 0 to 63, and
/// fields running past bit 63.
#[test]
fn register_fields_match_the_emulation() {
    let page = Page::new();
    let (entry, back, at) = (0, 0x400, 0x800);
    page.write(back, &epilogue());
    let instruction = Sse4a::Insert {
        dest: 3,
        source: 9,
        field: Field::Register,
    };
    page.write(
        at,
        &trampoline(instruction, page.at(at), page.at(back)).unwrap(),
    );
    let mut start = prologue();
    let jump = i32::try_from(at - (entry + start.len() + 5)).unwrap();
    start.push(0xE9);
    start.extend(jump.to_le_bytes());
    page.write(entry, &start);
    for (seed, (length, index)) in (1..).zip([
        (0, 0),
        (0, 8),
        (1, 63),
        (63, 1),
        (8, 60),
        (16, 16),
        (32, 40),
    ]) {
        let mut before = file(seed, 0x8D7);
        before[19] = 0xFFFF_FFFF_FFFF_C0C0 | length | (index << 8);
        let mut after = before;
        page.call(entry, &mut after);
        let mut context = context_of(&before);
        unsafe { run(instruction, &mut context, 0) };
        assert_eq!(
            after[..32].to_vec(),
            registers_of(&context),
            "{length} {index}"
        );
        let field = [length, index].map(|bits| u8::try_from(bits).unwrap());
        let expected = insert(before[6], before[18], field[0], field[1]);
        assert_eq!([after[6], after[7]], [expected, 0], "{length} {index}");
    }
}

/// `EXTRQ`'s register form and the stores have no trampoline, `INSERTQ`'s
/// register form has one, and a jump out of reach makes none.
#[test]
fn some_forms_have_no_trampoline() {
    let extract = Sse4a::Extract {
        dest: 0,
        source: 1,
        field: Field::Register,
    };
    assert_eq!(trampoline(extract, 0x1000, 0x2000), None);
    let store = Sse4a::Store {
        source: 0,
        bytes: 8,
        address: Memory {
            base: Base::Register(1),
            index: None,
            scale: 0,
            displacement: 0,
            narrow: false,
        },
    };
    assert_eq!(trampoline(store, 0x1000, 0x2000), None);
    let register = Sse4a::Insert {
        dest: 0,
        source: 1,
        field: Field::Register,
    };
    assert!(trampoline(register, 0x1000, 0x2000).is_some_and(|code| code.len() % 16 == 0));
    let immediate = Sse4a::Insert {
        dest: 0,
        source: 1,
        field: Field::Immediate(16, 16),
    };
    assert_eq!(trampoline(immediate, 0x1000, 0x9000_0000_0000), None);
    assert!(trampoline(immediate, 0x1000, 0x2000).is_some_and(|code| code.len() % 16 == 0));
}
