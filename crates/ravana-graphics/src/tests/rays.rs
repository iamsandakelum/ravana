//! Spec 15 3.5.3 on the card: the sizes the host gives the console's
//! structures, where the card answers DXR.

use std::sync::PoisonError;

use super::host::CARD;
use crate::rays::{ALIGNMENT, Geometry, Holds, Shape, host_size};

/// A bottom level of `triangles` indexed triangles, with a place left
/// empty, asked with every console flag set.
fn bottom(triangles: u32) -> Shape {
    let geometry = Geometry::Triangles {
        indices: triangles * 3,
        vertices: triangles * 3,
    };
    Shape {
        flags: 0x7F,
        holds: Holds::Geometries(vec![Some(geometry), None]),
    }
}

/// Where the card answers DXR, a bottom level of 600 triangles, one of
/// 60,000 and a top level of 37 instances are each given a multiple of
/// 256 bytes and no less, the larger level more; a level of triangles and
/// boxes together is given nothing, the formula's to answer.
#[test]
fn the_host_sizes_structures() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(small) = host_size(&bottom(600)) else {
        return;
    };
    let large = host_size(&bottom(60_000)).unwrap();
    let top = host_size(&Shape {
        flags: 0,
        holds: Holds::Instances(37),
    })
    .unwrap();
    for size in [small, large, top] {
        assert!(size >= ALIGNMENT && size % ALIGNMENT == 0, "{size}");
    }
    assert!(large > small, "{small} {large}");
    let mixed = Shape {
        flags: 0,
        holds: Holds::Geometries(vec![
            Some(Geometry::Boxes(4)),
            Some(Geometry::Triangles {
                indices: 0,
                vertices: 3,
            }),
        ]),
    };
    assert_eq!(host_size(&mixed), None);
}
