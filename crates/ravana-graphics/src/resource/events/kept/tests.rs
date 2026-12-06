//! The reference's rules for which slots keep what they show while the
//! registry's texture for their new view waits.

use super::{keeps, same_but_place, same_texture};

/// The resource words of a 2D texture of `width` by `height` texels and
/// `levels` levels in eight-bit RGBA, in the console's 4 KiB swizzle.
fn key(width: u32, height: u32, levels: u32) -> [u32; 14] {
    let mut words = [0_u32; 14];
    words[..12].copy_from_slice(&[
        3,
        0,
        0,
        0,
        width,
        0,
        height,
        1 | levels << 16,
        28,
        1,
        0,
        0x105,
    ]);
    words
}

/// The words of a 2D view in `format` from level `first` at `address`.
fn view(format: u32, first: u32, address: u64) -> [u32; 16] {
    let mut words = [0_u32; 16];
    words[..6].copy_from_slice(&[format, 4, 0x1688, 0, first, u32::MAX]);
    words[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    words[11] = u32::try_from(address >> 32).unwrap();
    words
}

/// The same description viewed from the same level elsewhere, or made again
/// at its address, is the same texture but for its place; another first
/// level, format or description is not.
#[test]
fn same_but_place_by_description_and_level() {
    let shown = view(28, 2, 0x1_0000_0000);
    assert!(same_but_place(
        &key(256, 256, 9),
        &shown,
        &key(256, 256, 9),
        &view(28, 2, 0x2_0000_0000)
    ));
    assert!(same_but_place(
        &key(256, 256, 9),
        &shown,
        &key(256, 256, 9),
        &shown
    ));
    assert!(!same_but_place(
        &key(256, 256, 9),
        &shown,
        &key(256, 256, 9),
        &view(28, 1, 0x2_0000_0000)
    ));
    assert!(!same_but_place(
        &key(256, 256, 9),
        &shown,
        &key(256, 256, 9),
        &view(29, 2, 0x2_0000_0000)
    ));
    assert!(!same_but_place(
        &key(256, 256, 9),
        &shown,
        &key(128, 128, 8),
        &view(28, 2, 0x2_0000_0000)
    ));
}

/// The same description from another first level, or one size a power of
/// two of the other with that many more levels, is the same texture; the
/// same level of the same description is not, nor sizes not so related, nor
/// another format.
#[test]
fn same_texture_by_levels_and_residency() {
    let shown = view(28, 0, 0x1_0000_0000);
    assert!(same_texture(
        &key(1024, 1024, 11),
        &shown,
        &key(1024, 1024, 11),
        &view(28, 2, 0x1_0000_0000)
    ));
    assert!(!same_texture(
        &key(1024, 1024, 11),
        &shown,
        &key(1024, 1024, 11),
        &shown
    ));
    assert!(same_texture(
        &key(1024, 1024, 11),
        &shown,
        &key(512, 512, 10),
        &view(28, 0, 0x3_0000_0000)
    ));
    assert!(same_texture(
        &key(256, 128, 9),
        &shown,
        &key(1024, 512, 11),
        &view(28, 0, 0x3_0000_0000)
    ));
    assert!(!same_texture(
        &key(1024, 1024, 11),
        &shown,
        &key(300, 300, 9),
        &view(28, 0, 0x3_0000_0000)
    ));
    assert!(!same_texture(
        &key(1024, 1024, 11),
        &shown,
        &key(512, 512, 10),
        &view(29, 0, 0x3_0000_0000)
    ));
}

/// A slot keeps what it shows for either rule, and not for another texture.
#[test]
fn keeps_by_either_rule() {
    let shown = view(28, 1, 0x1_0000_0000);
    assert!(keeps(
        &key(512, 512, 10),
        &shown,
        &key(512, 512, 10),
        &view(28, 1, 0x5_0000_0000)
    ));
    assert!(keeps(
        &key(512, 512, 10),
        &shown,
        &key(256, 256, 9),
        &view(28, 0, 0x5_0000_0000)
    ));
    assert!(!keeps(
        &key(512, 512, 10),
        &shown,
        &key(512, 256, 10),
        &view(28, 1, 0x5_0000_0000)
    ));
}
