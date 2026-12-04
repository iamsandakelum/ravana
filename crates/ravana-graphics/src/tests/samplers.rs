//! Spec 09 3.14 on the card: the list's samplers made in its order, each
//! kept alone, new ones written to it once.

use std::sync::PoisonError;

use crate::pipeline::samplers::{FILE, Words, keeper, line, sync};

/// A sampler's words with `lod` as its coarsest level, so each test's own.
fn sampler(lod: f32) -> Words {
    [0x15, 3, 3, 1, 0, 16, 4, 2, 0, lod.to_bits()]
}

/// A sampler is kept alone in a root signature of its own; a list's
/// sampler and a new one are made, the new one written after it, and made
/// samplers are not made or written again.
#[test]
fn makes_the_lists_samplers_on_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let device = host.device();
    assert!(keeper(device, &sampler(4.25)).is_some());
    let folder = std::env::temp_dir().join(format!("ravana-samplers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join(FILE),
        format!(
            "{}
",
            line(&sampler(5.25))
        ),
    )
    .unwrap();
    assert_eq!(sync(device, Some(&folder), &[sampler(6.25)]), 2);
    assert_eq!(
        std::fs::read_to_string(folder.join(FILE)).unwrap(),
        format!(
            "{}
{}
",
            line(&sampler(5.25)),
            line(&sampler(6.25))
        )
    );
    assert_eq!(
        sync(device, Some(&folder), &[sampler(6.25), sampler(5.25)]),
        0
    );
    let _ = std::fs::remove_dir_all(&folder);
}
