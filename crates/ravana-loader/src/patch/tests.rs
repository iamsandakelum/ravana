//! Cases 8.3.2, 8.3.3 (the list), 8.3.6, 8.3.7 and 8.3.8 of spec 14: what
//! the changes to a title image are, from bytes alone.

use super::rate::{
    self, RATE_SITES, RateSite, Refusal, SiteKind, frame_us, interval, interval_us, replacement,
};
use super::sites::{self, recognise, site_jump, stub_code};

/// `bytes` as 16 bytes read at a site, the rest `int3`.
fn read_at_site(bytes: &[u8]) -> Vec<u8> {
    let mut read = bytes.to_vec();
    read.resize(16, 0xCC);
    read
}

/// Case 8.3.2: byte `or`s through a base with a long or short
/// displacement, a base and an index, or `r12` are recognised with their
/// lengths; an `rsp` base, an address relative to the next instruction, a
/// register operand and
/// an `and` are not.
#[test]
fn write_sites_are_recognised() {
    let accepted: [(&[u8], usize); 4] = [
        (&[0x41, 0x80, 0x8A, 0x40, 0x01, 0, 0, 0x08], 8),
        (&[0x41, 0x80, 0x4B, 0x27, 0x40], 5),
        (&[0x80, 0x4C, 0x8A, 0x0C, 0x02], 5),
        (&[0x41, 0x80, 0x4C, 0x24, 0x3C, 0x10], 6),
    ];
    for (bytes, length) in accepted {
        let found = recognise(&read_at_site(bytes), true);
        let found = found.unwrap_or_else(|| panic!("{bytes:02x?}"));
        assert_eq!(found.length, length, "{bytes:02x?}");
    }
    let refused: [&[u8]; 4] = [
        &[0x80, 0x4C, 0x24, 0x3C, 0x10],
        &[0x80, 0x0D, 0x44, 0x33, 0x22, 0x11, 0x04],
        &[0x80, 0xCA, 0x04],
        &[0x80, 0x62, 0x0C, 0x04, 0x90],
    ];
    for bytes in refused {
        assert!(
            recognise(&read_at_site(bytes), true).is_none(),
            "{bytes:02x?}"
        );
    }
}

/// Moves of registers and constants and VEX stores are recognised with
/// their lengths; a store too short for a jump, a store of `rsp` or
/// `rcx`, the largest constant, a vector store without AVX2, a scalar VEX
/// store, a VEX store with a second source and one outside map 0F are not.
#[test]
fn moves_and_vector_stores_are_recognised() {
    let accepted: [(&[u8], usize); 5] = [
        (&[0x89, 0x84, 0x8B, 0x00, 0x01, 0x00, 0x00], 7),
        (&[0x48, 0xC7, 0x43, 0x08, 0xFF, 0xFF, 0xFF, 0xFF], 8),
        (&[0xC5, 0xFC, 0x11, 0x43, 0x20], 5),
        (&[0xC5, 0x7E, 0x7F, 0x4F, 0x40], 5),
        (&[0xC4, 0xC1, 0x78, 0x29, 0x46, 0x10], 6),
    ];
    for (bytes, length) in accepted {
        let found = recognise(&read_at_site(bytes), true);
        let found = found.unwrap_or_else(|| panic!("{bytes:02x?}"));
        assert_eq!(found.length, length, "{bytes:02x?}");
    }
    let refused: [&[u8]; 8] = [
        &[0x48, 0x89, 0x43, 0x10],
        &[0x48, 0x89, 0x8B, 0x00, 0x01, 0x00, 0x00],
        &[0x48, 0x89, 0xA3, 0x00, 0x01, 0x00, 0x00],
        &[0xC7, 0x43, 0x10, 0xFF, 0xFF, 0xFF, 0x7F],
        &[0xC5, 0xFA, 0x11, 0x43, 0x20],
        &[0xC5, 0xF4, 0x11, 0x43, 0x20],
        &[0xC4, 0xC2, 0x78, 0x29, 0x46, 0x10],
        &[0x66, 0x89, 0x84, 0x8B, 0x00, 0x01, 0x00, 0x00],
    ];
    for bytes in refused {
        assert!(
            recognise(&read_at_site(bytes), true).is_none(),
            "{bytes:02x?}"
        );
    }
    assert!(recognise(&read_at_site(&[0xC5, 0xFC, 0x11, 0x43, 0x20]), false).is_none());
}

/// A stub ends both its paths with a jump back to the instruction after
/// the site and carries the original instruction on its writing path only;
/// the site becomes a jump to it padded with `nop`s.
#[test]
fn stubs_jump_back_after_the_site() {
    let read = read_at_site(&[0x41, 0x80, 0x4B, 0x27, 0x40]);
    let found = recognise(&read, true).unwrap();
    let (site, at) = (0x7_0000_u64, 0x5_8000_u64);
    let code = stub_code(&found, &read, site, at).unwrap();
    let lands = |end: usize| {
        let field: [u8; 4] = code[end - 4..end].try_into().unwrap();
        let distance = i64::from(i32::from_le_bytes(field));
        i64::try_from(at).unwrap() + i64::try_from(end).unwrap() + distance
    };
    let back = i64::try_from(site).unwrap() + 5;
    assert_eq!(code[code.len() - 5], 0xE9);
    assert_eq!(lands(code.len()), back);
    let original = code.windows(5).position(|window| window == &read[..5]);
    let write_jump = original.unwrap() + 5;
    assert_eq!(code[write_jump], 0xE9);
    assert_eq!(lands(write_jump + 5), back);
    assert_eq!(sites::stub_length(&found, &read), Some(code.len()));
    let jump = site_jump(site, 7, at).unwrap();
    assert_eq!(jump.len(), 7);
    assert_eq!(jump[0], 0xE9);
    assert_eq!(&jump[5..], &[0x90, 0x90]);
    let distance = i32::from_le_bytes(jump[1..5].try_into().unwrap());
    assert_eq!(i64::from(distance), 0x5_8000 - 0x7_0005);
    assert!(site_jump(0, 5, 1 << 40).is_none());
}

/// Case 8.3.3, the list: lines for another image, a repeated offset, a
/// line without an offset and a bad number are skipped; case does not
/// matter,
/// `0x` is optional, and offsets too near the image's end are dropped.
#[test]
fn site_lists_are_read() {
    let at = 0x2468_u64;
    let text = format!(
        "Other.exe {at:x}\nTITLE.EXE 0x{at:x}\ntitle.exe {at:x}\ntitle.exe 7\ntitle.exe\ntitle.exe qq\ntitle.exe ff1\n title.exe   20 \n"
    );
    assert_eq!(sites::sites(&text, "title.exe", 0x1000), vec![7, 0x20]);
    assert_eq!(
        sites::sites(&text, "title.exe", 0x3000),
        vec![at, 7, 0xff1, 0x20]
    );
    assert_eq!(sites::sites(&text, "none.exe", 0x3000), Vec::<u64>::new());
}

/// Case 8.3.6: intervals from 0 to 1000 milliseconds are read, others
/// refused; rates follow the interval, or `RAVANA_TITLE_FPS` when it is
/// set.
#[test]
fn intervals_and_rates() {
    assert_eq!(interval("12.5"), Some(12.5));
    assert_eq!(interval("\t0\n"), Some(0.0));
    for refused in ["-0.5", "slow", "1000.5", "NaN", "inf", ""] {
        assert_eq!(interval(refused), None, "{refused}");
    }
    assert_eq!(rate::rate(12.5, None), Some(80));
    assert_eq!(rate::rate(20.0, None), Some(50));
    assert_eq!(rate::rate(40.0, None), Some(25));
    assert_eq!(rate::rate(6.25, None), Some(160));
    assert_eq!(rate::rate(400.0, None), Some(3));
    assert_eq!(rate::rate(1000.0, None), Some(1));
    assert_eq!(rate::rate(0.0, None), Some(0));
    assert_eq!(rate::rate(0.25, None), Some(1000));
    assert_eq!(rate::rate(12.5, Some("Off")), None);
    assert_eq!(rate::rate(0.0, Some("144")), Some(144));
    assert_eq!(rate::rate(12.5, Some(" 75 ")), Some(75));
    assert_eq!(rate::rate(0.0, Some("many")), None);
    assert_eq!(rate::rate(0.0, Some("1001")), None);
}

/// Case 8.3.7: the frame time and frame interval the title then works
/// out, in single precision and truncated as it does.
#[test]
fn the_titles_arithmetic() {
    assert_eq!(frame_us(50), 20_000);
    assert_eq!(frame_us(45), 22_222);
    assert_eq!(frame_us(1), 1_000_000);
    assert_eq!(frame_us(0), 1_000);
    assert_eq!(frame_us(1_000), 1_000);
    assert_eq!(frame_us(2_000), 1_000);
    assert_eq!(interval_us(24, 60), 33_333);
    assert_eq!(interval_us(24, 120), 33_333);
    assert_eq!(interval_us(15, 60), 66_667);
    assert_eq!(interval_us(12, 60), 66_667);
    assert_eq!(interval_us(35, 120), 25_000);
    assert_eq!(interval_us(40, 60), 16_667);
    assert_eq!(interval_us(50, 120), 16_667);
    assert_eq!(interval_us(90, 120), 8_333);
    assert_eq!(interval_us(90, 60), 16_667);
    assert_eq!(interval_us(1_000, 60), 16_667);
    assert_eq!(interval_us(0, 120), 8_333);
}

/// Case 8.3.8: a setting load becomes `mov eax, rate` and a `nop`; the
/// simulation rate's read `mov eax, rate` and `jmp +13`, carrying 1000 for
/// 0; every site's hash is 64 hex digits and its length at least its
/// replacement's.
#[test]
fn replacements_and_site_records() {
    assert_eq!(
        replacement(SiteKind::SettingLoad, 75),
        [0xB8, 0x4B, 0, 0, 0, 0x90]
    );
    assert_eq!(
        replacement(SiteKind::SimulationRate, 144),
        [0xB8, 0x90, 0, 0, 0, 0xEB, 0x0D]
    );
    assert_eq!(
        replacement(SiteKind::SimulationRate, 0),
        [0xB8, 0xE8, 0x03, 0, 0, 0xEB, 0x0D]
    );
    assert_eq!(replacement(SiteKind::SimulationRate, 1).len() + 13, 20);
    for site in RATE_SITES {
        assert_eq!(site.hash.len(), 64);
        assert!(site.hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(site.length >= replacement(site.kind, 1000).len());
    }
}

/// What a site becomes: its replacement where its bytes hash as recorded;
/// nothing where one byte differs, where it runs past the image, or where
/// it is shorter than its replacement.
#[test]
fn sites_change_only_over_their_own_bytes() {
    let stock: Vec<u8> = (0..56_u8).map(|byte| byte.wrapping_mul(37)).collect();
    let hash: &'static str = blake3::hash(&stock).to_hex().to_string().leak();
    let site = RateSite {
        rva: 0x240,
        kind: SiteKind::SettingLoad,
        length: 56,
        hash,
    };
    assert_eq!(
        rate::change(&site, 0x1000, &stock, 75),
        Ok(vec![0xB8, 0x4B, 0, 0, 0, 0x90])
    );
    let mut other = stock.clone();
    other[33] ^= 0x10;
    assert_eq!(
        rate::change(&site, 0x1000, &other, 75),
        Err(Refusal::Differs)
    );
    assert_eq!(
        rate::change(&site, 0x270, &stock[..0x30], 75),
        Err(Refusal::Outside)
    );
    let short = RateSite { length: 5, ..site };
    assert_eq!(
        rate::change(&short, 0x1000, &stock[..5], 75),
        Err(Refusal::Outside)
    );
}
