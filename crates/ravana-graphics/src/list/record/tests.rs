//! What a PC list was given of the fixed-function state: a value the same
//! as it holds goes unsent, by its bits, a run the same item for item, and
//! forgetting it sends the next whole; every set counted, sent or unsent.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

use super::{Fixed, rectangle_bits, viewport_bits};

/// A value the same as held goes unsent, by its bits, so a negative zero
/// is another value; forgetting sends the next whole, the counts kept.
#[test]
fn values_held_go_unsent() {
    let mut fixed = Fixed::default();
    let mut calls = [0, 0];
    assert!(Fixed::sends(&mut fixed.stencil, 3, &mut calls));
    assert!(!Fixed::sends(&mut fixed.stencil, 3, &mut calls));
    assert!(Fixed::sends(&mut fixed.stencil, 4, &mut calls));
    let bounds = |least: f32, most: f32| (least.to_bits(), most.to_bits());
    assert!(Fixed::sends(
        &mut fixed.depth_bounds,
        bounds(0.0, 1.0),
        &mut calls
    ));
    assert!(!Fixed::sends(
        &mut fixed.depth_bounds,
        bounds(0.0, 1.0),
        &mut calls
    ));
    assert!(Fixed::sends(
        &mut fixed.depth_bounds,
        bounds(-0.0, 1.0),
        &mut calls
    ));
    assert_eq!(calls, [4, 2]);
    fixed.calls = calls;
    fixed.forget();
    assert_eq!(fixed.stencil, None);
    assert_eq!(fixed.calls, [4, 2]);
}

/// Viewports and scissors held item for item go unsent; one item other,
/// or another count of them, goes.
#[test]
fn runs_held_go_unsent() {
    let mut fixed = Fixed::default();
    let mut calls = [0, 0];
    let viewport = D3D12_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: 1920.0,
        Height: 1080.0,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    let one = [viewport];
    assert!(Fixed::sends_run(
        &mut fixed.viewports,
        &one,
        viewport_bits,
        &mut calls
    ));
    assert!(!Fixed::sends_run(
        &mut fixed.viewports,
        &one,
        viewport_bits,
        &mut calls
    ));
    let wider = [D3D12_VIEWPORT {
        Width: 2560.0,
        ..viewport
    }];
    assert!(Fixed::sends_run(
        &mut fixed.viewports,
        &wider,
        viewport_bits,
        &mut calls
    ));
    let rectangle = RECT {
        left: 0,
        top: 0,
        right: 64,
        bottom: 64,
    };
    assert!(Fixed::sends_run(
        &mut fixed.scissors,
        &[rectangle],
        rectangle_bits,
        &mut calls
    ));
    assert!(!Fixed::sends_run(
        &mut fixed.scissors,
        &[rectangle],
        rectangle_bits,
        &mut calls
    ));
    assert!(Fixed::sends_run(
        &mut fixed.scissors,
        &[rectangle, rectangle],
        rectangle_bits,
        &mut calls
    ));
    assert_eq!(calls, [4, 2]);
}
