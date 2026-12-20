//! Which views take an image handle and the words a slot naming one holds:
//! shader views of textures, of resource objects or placed, by dimension,
//! class, plane, first level and clamp; none for buffers, unordered views,
//! constants, samplers and views of no resource; the kind word and fields
//! of a handle named, and the kind of none for a full region.

use super::{Image, image_of};
use crate::descriptor::handles::{Class, Handle, Named, Null};
use crate::descriptor::record::{Kind, kind_of, kind_word};
use crate::descriptor::shader_words::ImageFields;
use crate::descriptor::view::TitleView;

/// A shader view's ten words of format `format` and dimension `dimension`,
/// from level `first`, its clamp at word `clamp_at` `clamp`.
fn described(
    format: u32,
    dimension: u32,
    first: u32,
    (clamp_at, clamp): (usize, f32),
) -> [u32; 10] {
    let mut words = [0_u32; 10];
    words[..6].copy_from_slice(&[format, dimension, 0x1688, 0, first, u32::MAX]);
    words[clamp_at] = clamp.to_bits();
    words
}

/// A placed shader view of the texture of format `format` at `address`,
/// described by `words`, unordered or not.
fn placed(unordered: bool, format: u32, words: [u32; 10], address: u64) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[0] = 3;
    resource[8] = format;
    let mut view = [0_u32; 16];
    view[..10].copy_from_slice(&words);
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    TitleView::Placed {
        unordered,
        resource,
        view,
    }
}

/// Shader views of textures take a handle, the null of their dimension and
/// class: a 2D view of a resource object from level 2 clamped at 3.5 has
/// the clamp 1.5 above its first level, a cube array's word 8 its clamp; a
/// multisampled view counts no levels; a placed view of format 0 reads its
/// resource's format; a stencil plane's view reads unsigned words of a
/// plane, a signed format's signed ones.
#[test]
fn texture_shader_views_take_handles() {
    let object = TitleView::Resource {
        resource: 0x4000,
        description: Some(described(28, 4, 2, (7, 3.5))),
    };
    let image = image_of(&object).unwrap();
    assert_eq!(
        image.null,
        Null {
            unordered: false,
            dimension: 4,
            class: Class::Float,
            raw: false,
        }
    );
    assert_eq!((image.fields.first_level, image.fields.clamp), (2, 3 * 128));
    let cubes = image_of(&TitleView::Resource {
        resource: 0x4000,
        description: Some(described(10, 10, 1, (8, 0.5))),
    })
    .unwrap();
    assert_eq!((cubes.fields.dimension, cubes.fields.clamp), (10, 0));
    let samples = image_of(&TitleView::Resource {
        resource: 0x4000,
        description: Some(described(28, 6, 3, (7, 9.0))),
    })
    .unwrap();
    assert_eq!((samples.fields.first_level, samples.fields.clamp), (0, 0));
    let resource_format =
        image_of(&placed(false, 42, described(0, 4, 0, (7, 0.0)), 0x9000)).unwrap();
    assert_eq!(resource_format.null.class, Class::Unsigned);
    let stencil = image_of(&placed(false, 45, described(47, 4, 0, (7, 0.0)), 0x9000)).unwrap();
    assert!(stencil.fields.plane);
    assert_eq!(stencil.null.class, Class::Unsigned);
    let signed = image_of(&placed(false, 0, described(43, 5, 0, (9, 0.0)), 0x9000)).unwrap();
    assert_eq!(
        (signed.null.class, signed.null.dimension),
        (Class::Signed, 5)
    );
}

/// Buffers, unordered views, constants, samplers, views of no resource
/// and views of no texture dimension take none.
#[test]
fn other_views_take_none() {
    let buffer = TitleView::Resource {
        resource: 0x4000,
        description: Some(described(39, 1, 0, (7, 0.0))),
    };
    let none = TitleView::Resource {
        resource: 0,
        description: Some(described(28, 4, 0, (7, 0.0))),
    };
    let unordered = TitleView::Unordered {
        resource: 0x4000,
        counter: 0,
        description: Some(described(28, 4, 0, (7, 0.0))),
    };
    let structure = TitleView::Resource {
        resource: 0x4000,
        description: Some(described(0, 11, 0, (7, 0.0))),
    };
    let mut placed_buffer = placed(false, 0, described(39, 1, 0, (7, 0.0)), 0x9000);
    if let TitleView::Placed { resource, .. } = &mut placed_buffer {
        resource[0] = 1;
    }
    for view in [
        buffer,
        none,
        unordered,
        structure,
        placed_buffer,
        placed(true, 28, described(28, 4, 0, (7, 0.0)), 0x9000),
        TitleView::Constant {
            address: 0xE000_0000,
            size: 256,
        },
        TitleView::PcSampler([0; 13]),
    ] {
        assert_eq!(image_of(&view), None, "{view:?}");
    }
}

/// A slot naming a handle holds the image kind word with its number, its
/// fields with the handle's generation; a slot of a full region the kind
/// of none and zeros.
#[test]
fn slots_carry_the_number_and_the_generation() {
    let image = Image {
        null: Null::PLAIN,
        fields: ImageFields {
            dimension: 4,
            class: 0,
            unordered: false,
            plane: false,
            clamp: 64,
            first_level: 1,
            generation: 0,
        },
    };
    let named = Named {
        handle: Handle {
            number: 0x1_2345,
            generation: 7,
        },
        fresh: true,
    };
    let words = image.shader_words(Some(named));
    assert_eq!(kind_of(words[0]), Some((Kind::Image, 0x1_2345)));
    let fields = ImageFields::of([words[1], words[2], words[3], words[4]]);
    assert_eq!(
        fields,
        ImageFields {
            generation: 7,
            ..image.fields
        }
    );
    assert_eq!(
        image.shader_words(None),
        [kind_word(Kind::None, 0), 0, 0, 0, 0]
    );
}
