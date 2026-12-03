use super::{Kind, Operation, Register, Store, Thread, decode};

/// Registers of a made-up thread: register `n` holds `0x1000 * (n + 1)`
/// plus `n`, vector register `n` holds bytes `16n + i`.
struct Made;

impl Thread for Made {
    /// `0x1000 * (n + 1) + n`.
    fn register(&self, number: u8) -> u64 {
        0x1000 * (u64::from(number) + 1) + u64::from(number)
    }

    /// Bytes `16n` to `16n + 15`.
    fn vector(&self, number: u8) -> u128 {
        let bytes: [u8; 16] = std::array::from_fn(|at| {
            number
                .wrapping_mul(16)
                .wrapping_add(u8::try_from(at).unwrap())
        });
        u128::from_le_bytes(bytes)
    }

    /// Bytes `0x80 + 16n` onwards.
    fn vector_high(&self, number: u8) -> u128 {
        let bytes: [u8; 16] = std::array::from_fn(|at| {
            0x80_u8
                .wrapping_add(number.wrapping_mul(16))
                .wrapping_add(u8::try_from(at).unwrap())
        });
        u128::from_le_bytes(bytes)
    }
}

/// The instruction's address in these tests.
const AT: usize = 0x7000_0000;

/// Decodes `code` at [`AT`] with [`Made`].
fn decoded(code: &[u8]) -> Option<Store> {
    decode(code, AT, &Made)
}

/// The bytes of a put of `value` as `size` bytes.
fn put(value: u64, size: usize) -> Operation {
    let mut bytes = [0_u8; 32];
    bytes[..size].copy_from_slice(&value.to_le_bytes()[..size]);
    Operation::Put(bytes)
}

/// Register `n`'s made-up value.
fn reg(number: u8) -> u64 {
    Made.register(number)
}

/// Moves from registers at every size, with byte registers high and low,
/// and every addressing form: base, base and displacement, SIB with scale
/// and index, no base with disp32, RIP-relative, and REX extensions.
#[test]
fn moves_from_registers() {
    let store = decoded(&[0x89, 0x11]).unwrap();
    assert_eq!(
        store,
        Store {
            target: usize::try_from(reg(1)).unwrap(),
            size: 4,
            length: 2,
            operation: put(reg(2), 4),
            locked: false,
        }
    );
    let wide = decoded(&[0x48, 0x89, 0x41, 0x08]).unwrap();
    assert_eq!(wide.target, usize::try_from(reg(1) + 8).unwrap());
    assert_eq!((wide.size, wide.length), (8, 4));
    assert_eq!(wide.operation, put(reg(0), 8));
    let half = decoded(&[0x66, 0x89, 0x01]).unwrap();
    assert_eq!((half.size, half.operation), (2, put(reg(0), 2)));
    let high = decoded(&[0x88, 0x21]).unwrap();
    assert_eq!(high.operation, put(reg(0) >> 8 & 0xFF, 1));
    let low = decoded(&[0x40, 0x88, 0x21]).unwrap();
    assert_eq!(low.operation, put(reg(4) & 0xFF, 1));
    let sib = decoded(&[0x89, 0x44, 0x8B, 0x10]).unwrap();
    assert_eq!(
        sib.target,
        usize::try_from(reg(3) + reg(1) * 4 + 0x10).unwrap()
    );
    let extended = decoded(&[0x47, 0x89, 0x44, 0x8B, 0xF0]).unwrap();
    assert_eq!(
        extended.target,
        usize::try_from((reg(11) + reg(9) * 4).wrapping_sub(0x10)).unwrap()
    );
    assert_eq!(extended.operation, put(reg(8), 4));
    let absolute = decoded(&[0x89, 0x04, 0x25, 0x00, 0x10, 0x00, 0x00]).unwrap();
    assert_eq!((absolute.target, absolute.length), (0x1000, 7));
    let relative = decoded(&[0x89, 0x05, 0x10, 0x00, 0x00, 0x00]).unwrap();
    assert_eq!(relative.target, AT + 6 + 0x10);
    let far = decoded(&[0x89, 0x81, 0x00, 0x01, 0x00, 0x00]).unwrap();
    assert_eq!(far.target, usize::try_from(reg(1) + 0x100).unwrap());
    let indexed_none = decoded(&[0x89, 0x04, 0x21]).unwrap();
    assert_eq!(indexed_none.target, usize::try_from(reg(1)).unwrap());
    let r12_index = decoded(&[0x4A, 0x89, 0x04, 0x21]).unwrap();
    assert_eq!(r12_index.target, usize::try_from(reg(1) + reg(12)).unwrap());
    let r13_base = decoded(&[0x41, 0x89, 0x45, 0x00]).unwrap();
    assert_eq!(r13_base.target, usize::try_from(reg(13)).unwrap());
    assert!(decoded(&[0x89, 0xC1]).is_none());
}

/// Moves of immediates: bytes, words, dwords and sign-extended qwords;
/// other digits and a lock prefix are refused.
#[test]
fn moves_of_immediates() {
    let byte = decoded(&[0xC6, 0x01, 0x7F]).unwrap();
    assert_eq!(
        (byte.size, byte.length, byte.operation),
        (1, 3, put(0x7F, 1))
    );
    let word = decoded(&[0x66, 0xC7, 0x01, 0x34, 0x12]).unwrap();
    assert_eq!(
        (word.size, word.length, word.operation),
        (2, 5, put(0x1234, 2))
    );
    let dword = decoded(&[0xC7, 0x41, 0x04, 0x78, 0x56, 0x34, 0x12]).unwrap();
    assert_eq!((dword.size, dword.operation), (4, put(0x1234_5678, 4)));
    let qword = decoded(&[0x48, 0xC7, 0x01, 0xFE, 0xFF, 0xFF, 0xFF]).unwrap();
    assert_eq!((qword.size, qword.operation), (8, put(u64::MAX - 1, 8)));
    let relative = decoded(&[0xC7, 0x05, 0x10, 0, 0, 0, 1, 0, 0, 0]).unwrap();
    assert_eq!(relative.target, AT + 10 + 0x10);
    assert!(decoded(&[0xC7, 0x09, 1, 0, 0, 0]).is_none());
    assert!(decoded(&[0xF0, 0x89, 0x01]).is_none());
    assert!(decoded(&[0xF3, 0x89, 0x01]).is_none());
}

/// Arithmetic from registers and with immediates, increments and
/// decrements keeping the carry, and locked forms.
#[test]
fn arithmetic() {
    let cases: [(&[u8], Kind, u64, usize); 9] = [
        (&[0x01, 0x11], Kind::Add, reg(2) & 0xFFFF_FFFF, 4),
        (&[0x08, 0x11], Kind::Or, reg(2) & 0xFF, 1),
        (&[0x21, 0x11], Kind::And, reg(2) & 0xFFFF_FFFF, 4),
        (&[0x48, 0x29, 0x11], Kind::Sub, reg(2), 8),
        (&[0x30, 0x31], Kind::Xor, reg(2) >> 8 & 0xFF, 1),
        (&[0x80, 0x09, 0x04], Kind::Or, 4, 1),
        (&[0x81, 0x21, 0xF0, 0xFF, 0x00, 0x00], Kind::And, 0xFFF0, 4),
        (&[0x48, 0x83, 0x29, 0xFF], Kind::Sub, u64::MAX, 8),
        (&[0x66, 0x83, 0x31, 0x80], Kind::Xor, 0xFF80, 2),
    ];
    for (code, kind, value, size) in cases {
        let store = decoded(code).unwrap();
        assert_eq!(store.size, size, "{code:02x?}");
        assert_eq!(store.length, code.len(), "{code:02x?}");
        assert_eq!(
            store.operation,
            Operation::Arithmetic {
                kind,
                value,
                keep_carry: false
            },
            "{code:02x?}"
        );
        assert!(!store.locked);
    }
    let inc = decoded(&[0xFE, 0x01]).unwrap();
    assert_eq!(
        (inc.size, inc.operation),
        (
            1,
            Operation::Arithmetic {
                kind: Kind::Add,
                value: 1,
                keep_carry: true
            }
        )
    );
    let dec = decoded(&[0xF0, 0xFF, 0x09]).unwrap();
    assert!(dec.locked);
    assert_eq!(
        (dec.size, dec.operation),
        (
            4,
            Operation::Arithmetic {
                kind: Kind::Sub,
                value: 1,
                keep_carry: true
            }
        )
    );
    assert!(decoded(&[0x80, 0x11, 1]).is_none());
    assert!(decoded(&[0xFF, 0x11]).is_none());
}

/// Exchanges are always locked; exchange-adds and compare-exchanges carry
/// their lock prefix; non-temporal stores take a general register.
#[test]
fn exchanges() {
    let exchange = decoded(&[0x87, 0x11]).unwrap();
    assert!(exchange.locked);
    assert_eq!(
        exchange.operation,
        Operation::Exchange(Register {
            number: 2,
            high: false
        })
    );
    let byte = decoded(&[0x86, 0x21]).unwrap();
    assert_eq!(
        (byte.size, byte.operation),
        (
            1,
            Operation::Exchange(Register {
                number: 0,
                high: true
            })
        )
    );
    let add = decoded(&[0xF0, 0x48, 0x0F, 0xC1, 0x11]).unwrap();
    assert!(add.locked);
    assert_eq!(
        (add.size, add.operation),
        (
            8,
            Operation::ExchangeAdd(Register {
                number: 2,
                high: false
            })
        )
    );
    let compare = decoded(&[0xF0, 0x0F, 0xB1, 0x11]).unwrap();
    assert!(compare.locked);
    assert_eq!(
        compare.operation,
        Operation::CompareExchange(Register {
            number: 2,
            high: false
        })
    );
    let unlocked = decoded(&[0x0F, 0xB0, 0x11]).unwrap();
    assert!(!unlocked.locked && unlocked.size == 1);
    let movnti = decoded(&[0x48, 0x0F, 0xC3, 0x11]).unwrap();
    assert_eq!((movnti.size, movnti.operation), (8, put(reg(2), 8)));
    assert!(decoded(&[0x66, 0x0F, 0xC3, 0x11]).is_none());
}

/// The vector bytes of register `number` as a put of `size` bytes, from
/// its high quadword when `high`, with its upper half for 32 bytes.
fn vector_put(number: u8, size: usize, high: bool) -> Operation {
    let mut bytes = [0_u8; 32];
    bytes[..16].copy_from_slice(&Made.vector(number).to_le_bytes());
    bytes[16..].copy_from_slice(&Made.vector_high(number).to_le_bytes());
    if high {
        bytes.copy_within(8..16, 0);
    }
    bytes[size..].fill(0);
    Operation::Put(bytes)
}

/// SSE stores of 4, 8 and 16 bytes and the high quadword, in their legacy
/// encodings, with REX.R reaching the upper registers.
#[test]
fn sse_stores() {
    let cases: [(&[u8], usize, u8, bool); 11] = [
        (&[0x0F, 0x11, 0x01], 16, 0, false),
        (&[0x66, 0x0F, 0x11, 0x09], 16, 1, false),
        (&[0x0F, 0x29, 0x11], 16, 2, false),
        (&[0x66, 0x0F, 0x7F, 0x19], 16, 3, false),
        (&[0xF3, 0x0F, 0x7F, 0x21], 16, 4, false),
        (&[0x66, 0x0F, 0xE7, 0x29], 16, 5, false),
        (&[0xF3, 0x0F, 0x11, 0x31], 4, 6, false),
        (&[0xF2, 0x0F, 0x11, 0x39], 8, 7, false),
        (&[0x0F, 0x13, 0x01], 8, 0, false),
        (&[0x0F, 0x17, 0x09], 8, 1, true),
        (&[0x66, 0x44, 0x0F, 0xD6, 0x01], 8, 8, false),
    ];
    for (code, size, register, high) in cases {
        let store = decoded(code).unwrap();
        assert_eq!(store.size, size, "{code:02x?}");
        assert_eq!(store.length, code.len(), "{code:02x?}");
        assert_eq!(
            store.operation,
            vector_put(register, size, high),
            "{code:02x?}"
        );
        assert_eq!(store.target, usize::try_from(reg(1)).unwrap());
    }
    let dword = decoded(&[0x66, 0x0F, 0x7E, 0x11]).unwrap();
    assert_eq!((dword.size, dword.operation), (4, vector_put(2, 4, false)));
    let qword = decoded(&[0x66, 0x48, 0x0F, 0x7E, 0x11]).unwrap();
    assert_eq!((qword.size, qword.operation), (8, vector_put(2, 8, false)));
    assert!(decoded(&[0x0F, 0x7F, 0x01]).is_none());
    assert!(decoded(&[0xF3, 0x0F, 0x29, 0x01]).is_none());
    assert!(decoded(&[0xF0, 0x0F, 0x11, 0x01]).is_none());
}

/// VEX stores in two- and three-byte forms, 16 and 32 bytes, the upper
/// registers and RIP-relative targets; other maps, a used `vvvv` and
/// legacy prefixes are refused.
#[test]
fn vex_stores() {
    let narrow = decoded(&[0xC5, 0xF8, 0x11, 0x01]).unwrap();
    assert_eq!(
        (narrow.size, narrow.operation),
        (16, vector_put(0, 16, false))
    );
    let wide = decoded(&[0xC5, 0xFC, 0x11, 0x09]).unwrap();
    assert_eq!((wide.size, wide.operation), (32, vector_put(1, 32, false)));
    let three = decoded(&[0xC4, 0x41, 0x7D, 0x7F, 0x03]).unwrap();
    assert_eq!(three.size, 32);
    assert_eq!(three.operation, vector_put(8, 32, false));
    assert_eq!(three.target, usize::try_from(reg(11)).unwrap());
    let relative = decoded(&[0xC5, 0xFE, 0x7F, 0x05, 0x20, 0, 0, 0]).unwrap();
    assert_eq!((relative.target, relative.size), (AT + 8 + 0x20, 32));
    let single = decoded(&[0xC5, 0xFA, 0x11, 0x01]).unwrap();
    assert_eq!(single.size, 4);
    let movq = decoded(&[0xC4, 0xE1, 0xF9, 0x7E, 0x11]).unwrap();
    assert_eq!((movq.size, movq.operation), (8, vector_put(2, 8, false)));
    assert!(decoded(&[0xC4, 0xE2, 0x7D, 0x7F, 0x01]).is_none());
    assert!(decoded(&[0xC5, 0xF0, 0x11, 0x01]).is_none());
    assert!(decoded(&[0x66, 0xC5, 0xF8, 0x11, 0x01]).is_none());
    assert!(decoded(&[0xC5, 0xF8, 0x11, 0xC1]).is_none());
}

/// Segment prefixes that change nothing are passed over; FS and GS are
/// refused; nothing longer than 15 bytes is read.
#[test]
fn prefixes() {
    let plain = decoded(&[0x3E, 0x89, 0x11]).unwrap();
    assert_eq!(plain.length, 3);
    assert!(decoded(&[0x65, 0x89, 0x11]).is_none());
    assert!(decoded(&[0x64, 0x89, 0x11]).is_none());
    let mut long = vec![0x2E; 14];
    long.extend_from_slice(&[0x89, 0x11]);
    assert!(decoded(&long).is_none());
    assert!(decoded(&[]).is_none());
    assert!(decoded(&[0x89]).is_none());
}
