//! The ladder's own parts: the digests of the scene kernels it widens alone
//! when its switch says `scenes`, read from their hexadecimal spelling, and
//! the names its rungs are reported by.

use super::{Rung, SCENE_KERNEL_128, SCENE_KERNELS, WHOLE_WAVE, digest};

/// Spec 12 7.3: a digest's 32 hexadecimal digits give its 16 bytes in
/// order, the first of the ten scene kernels of 64 threads and the one of
/// 128 among them.
#[test]
fn reads_scene_kernel_digests() {
    assert_eq!(
        SCENE_KERNELS[0],
        [
            0x58, 0x1d, 0xab, 0x2c, 0xd8, 0xbc, 0xf2, 0x2e, 0x5c, 0x96, 0x4b, 0x98, 0xe9, 0x03,
            0x48, 0xd1
        ]
    );
    assert_eq!(SCENE_KERNEL_128[..4], [0x50, 0xcf, 0x28, 0x32]);
    assert_eq!(digest(b"00000000000000000000000000000000"), [0; 16]);
    assert_eq!(digest(b"ffffffffffffffffffffffffffffffff"), [0xFF; 16]);
}

/// Every rung is reported by a name of its own.
#[test]
fn names_each_rung_apart() {
    let rungs = [
        Rung::Plain,
        Rung::LoopWide,
        Rung::EarlyOuts,
        Rung::Skips,
        Rung::LocalExact,
        Rung::DeepSkips,
        Rung::Widened,
        Rung::LocalApproximate,
        Rung::AnyMask,
        Rung::MaskWidened,
        Rung::FetchWidened,
        Rung::Threaded,
    ];
    let mut names: Vec<&str> = rungs.iter().map(|rung| rung.name()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), rungs.len());
}

/// The programs widened first for their console wave being their unit of
/// work, or of the passes that show blocks, are digests apart, none of them
/// a scene kernel.
#[test]
fn whole_wave_programs_are_apart_from_the_scene_kernels() {
    let mut digests = WHOLE_WAVE.to_vec();
    digests.sort_unstable();
    digests.dedup();
    assert_eq!(digests.len(), WHOLE_WAVE.len());
    assert!(
        WHOLE_WAVE
            .iter()
            .all(|whole| !SCENE_KERNELS.contains(whole) && *whole != SCENE_KERNEL_128)
    );
    assert_eq!(WHOLE_WAVE[0][..4], [0xdd, 0x60, 0x7f, 0x04]);
}
