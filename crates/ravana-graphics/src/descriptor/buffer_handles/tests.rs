//! Which views take a buffer handle and the words a slot naming one holds:
//! shader views of buffers read through a format wherever they lie, and
//! those read raw or as structures whose range is not exact; none for one
//! the fed heap holds whole, constants, unordered views, textures and
//! samplers. The null a handle shows by its view's kind and class; the
//! kind word of a handle named and of a full region; slots named, let go
//! and retired with a registry of numbers alone, copies of bytes named and
//! their stale numbers written again; the memory a span meets; and the
//! nulls the translator reads past the handles laid where the host lays
//! them.

use std::sync::Arc;

use super::{
    Buffers, RAW_NULL, Span, TESTED, Tested, claims, due, null_of, number_in, words_naming,
};
use crate::descriptor::handles::{Class, Handle, Layout, Named, Null, Registry};
use crate::descriptor::pc::{self, Held};
use crate::descriptor::record::{Kind, VIEW_TAG, kind_of, kind_word};
use crate::descriptor::shader_words::{Memory, handled_in, raw, typed};
use crate::descriptor::view::TitleView;

/// A buffer, as a description's or a resource's dimension.
const BUFFER: u32 = 1;

/// D3D12's default component mapping.
const IDENTITY_MAPPING: u32 = 0x1688;

/// The fed heap of the tests' memory.
const FED: (u64, u64) = (0xE000_0000, 0xF000_0000);

/// The tests' memory: the fed heap, which alone reads exactly by address,
/// and one buffer object.
#[derive(Debug)]
struct Fake;

impl Memory for Fake {
    fn exact(&self, at: u64, bytes: u64) -> bool {
        at >= FED.0 && at.saturating_add(bytes.max(1)) <= FED.1
    }

    fn buffer(&self, resource: usize) -> Option<(u64, u64)> {
        (resource == 0x4000).then_some((0x1_0000_0000, 0x10_0000))
    }
}

/// A shader-resource view description of a buffer, the PC's layout:
/// `format`, `count` elements of `stride` bytes from the first, raw where
/// `raw`.
fn srv(format: u32, (count, stride): (u32, u32), raw: bool) -> [u32; 10] {
    [
        format,
        BUFFER,
        IDENTITY_MAPPING,
        0,
        0,
        0,
        count,
        stride,
        u32::from(raw),
        0,
    ]
}

/// A placed view of buffer memory at `address` described by `words`,
/// unordered where `unordered`.
fn placed(unordered: bool, address: u64, words: [u32; 10]) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[0] = BUFFER;
    resource[4] = 0x10_0000;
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

/// Shader views of buffers read through a format take a handle in the fed
/// heap and out of it; those read raw or as structures only out of it, a
/// buffer object's among them; each with the console's descriptor.
/// Constants, unordered views, textures, samplers and views of no buffer
/// take none.
#[test]
fn views_take_handles_where_no_address_reads_them() {
    let typed_fed = placed(false, FED.0 + 0x100, srv(2, (16, 0), false));
    assert_eq!(
        handled_in(&Fake, &typed_fed),
        Some(typed(FED.0 + 0x100, 16, 16, (2, IDENTITY_MAPPING)))
    );
    let typed_out = placed(false, 0x2000_0000, srv(41, (64, 0), false));
    assert!(handled_in(&Fake, &typed_out).is_some());
    let raw_fed = placed(false, FED.0 + 0x200, srv(39, (64, 0), true));
    assert_eq!(handled_in(&Fake, &raw_fed), None);
    let raw_out = placed(false, 0x2000_0000, srv(39, (64, 0), true));
    assert_eq!(handled_in(&Fake, &raw_out), Some(raw(0x2000_0000, 256)));
    let structures_fed = placed(false, FED.0, srv(0, (8, 32), false));
    assert_eq!(handled_in(&Fake, &structures_fed), None);
    let object = TitleView::Resource {
        resource: 0x4000,
        description: Some(srv(0, (8, 32), false)),
    };
    assert!(handled_in(&Fake, &object).is_some());
    for view in [
        TitleView::Constant {
            address: 0x2000_0000,
            size: 256,
        },
        placed(true, 0x2000_0000, srv(41, (64, 0), false)),
        TitleView::Unordered {
            resource: 0x4000,
            counter: 0,
            description: Some(srv(41, (64, 0), false)),
        },
        TitleView::Resource {
            resource: 0x4000,
            description: Some([28, 4, IDENTITY_MAPPING, 0, 0, 1, 0, 0, 0, 0]),
        },
        TitleView::PcSampler([0; 13]),
    ] {
        assert_eq!(handled_in(&Fake, &view), None, "{view:?}");
    }
}

/// A handle shows a raw buffer's null for a view read raw or as
/// structures, and a typed buffer's of its format's class for one read
/// through a format.
#[test]
fn nulls_follow_the_views_kind_and_class() {
    let typed_null = |class| Null {
        unordered: false,
        dimension: BUFFER,
        class,
        raw: false,
    };
    let cases = [
        (srv(39, (64, 0), true), RAW_NULL),
        (srv(0, (8, 32), false), RAW_NULL),
        (srv(41, (64, 0), false), typed_null(Class::Float)),
        (srv(42, (64, 0), false), typed_null(Class::Unsigned)),
        (srv(43, (64, 0), false), typed_null(Class::Signed)),
        (srv(2, (16, 0), false), typed_null(Class::Float)),
    ];
    for (words, null) in cases {
        assert_eq!(
            null_of(&placed(false, 0x2000_0000, words)),
            null,
            "{words:?}"
        );
    }
}

/// A slot naming a handle holds the buffer handle kind with its number,
/// then the descriptor; a slot of a full region the kind of a buffer not
/// exact; only a record's slot of that kind names a number.
#[test]
fn slots_carry_the_number_and_the_descriptor() {
    let descriptor = [0x10, 0x20, 0x30, 0x40];
    let named = Named {
        handle: Handle {
            number: 0x1_2345,
            generation: 9,
        },
        fresh: false,
    };
    let words = words_naming(Some(named), descriptor);
    assert_eq!(kind_of(words[0]), Some((Kind::ByHandle, 0x1_2345)));
    assert_eq!(words[1..], descriptor);
    let refused = words_naming(None, descriptor);
    assert_eq!(refused[0], kind_word(Kind::Inexact, 0));
    let mut slot = [VIEW_TAG, 1, 2, words[0], 0, 0, 0, 0];
    assert_eq!(number_in(&slot), Some(0x1_2345));
    slot[3] = kind_word(Kind::Image, 7);
    assert_eq!(number_in(&slot), None);
    slot[3] = words[0];
    slot[0] = 0;
    assert_eq!(number_in(&slot), None);
}

/// A span meets a range that shares a byte with it, and an empty range at
/// a byte of it.
#[test]
fn spans_meet_the_ranges_they_share() {
    let span = Span {
        generation: 1,
        start: 0x1000,
        end: 0x2000,
    };
    assert!(span.meets(0x1FFF, 1));
    assert!(span.meets(0x0800, 0x0801));
    assert!(span.meets(0x1800, 0));
    assert!(!span.meets(0x2000, 0x100));
    assert!(!span.meets(0x0800, 0x0800));
    assert_eq!(span.bytes(), 0x1000);
}

/// The handles due to be made again are those whose memory a moved range
/// meets, at the generation noted, and every one where the moved ranges
/// are not known.
#[test]
fn moves_pick_the_handles_they_meet() {
    let span = |generation, start: u64| Span {
        generation,
        start,
        end: start + 0x100,
    };
    let spans = std::collections::BTreeMap::from([
        (1, span(3, 0x1000)),
        (2, span(1, 0x2000)),
        (7, span(2, 0x3000)),
    ]);
    let handle = |number, generation| Handle { number, generation };
    assert_eq!(due(&spans, Some(&[(0x2080, 4)])), [handle(2, 1)]);
    assert_eq!(
        due(&spans, Some(&[(0x10FF, 0x2000), (0x9000, 1)])),
        [handle(1, 3), handle(2, 1), handle(7, 2)]
    );
    assert_eq!(due(&spans, Some(&[(0x1100, 0xF00)])), []);
    assert_eq!(due(&spans, Some(&[])), []);
    assert_eq!(due(&spans, None).len(), 3);
}

/// The nulls past the handles the translator reads lie where the host
/// lays them: a raw buffer view's, then a typed one of floats and one of
/// unsigned words.
#[test]
fn the_translators_nulls_are_the_hosts() {
    use ravana_programs::emit::binding::{RAW_BUFFER_NULL, TYPED_BUFFER_NULL};
    assert_eq!(RAW_NULL.number(), RAW_BUFFER_NULL);
    let typed = |class| Null {
        unordered: false,
        dimension: BUFFER,
        class,
        raw: false,
    };
    assert_eq!(typed(Class::Float).number(), TYPED_BUFFER_NULL);
    assert_eq!(typed(Class::Unsigned).number(), TYPED_BUFFER_NULL + 1);
}

/// A registry of `handles` numbers alone and its buffer handles, slots on
/// this thread named with them.
fn named_with(handles: u32) -> (&'static Arc<Registry<Held>>, &'static Buffers) {
    let layout = Layout { base: 0, handles };
    let registry: &'static Arc<Registry<Held>> =
        Box::leak(Box::new(Arc::new(Registry::new(layout, pc::let_go))));
    let buffers = Buffers::of(registry);
    TESTED.set(Tested::With(buffers));
    (registry, buffers)
}

/// The kind word of the slot at `at`.
fn kind_at(at: usize) -> u32 {
    let words = unsafe { std::ptr::with_exposed_provenance::<[u32; 8]>(at).read_unaligned() };
    words[3]
}

/// Two slots written with one buffer's record name one handle, counted
/// twice; a slot rewritten with a view that takes none lets go of it, and
/// the last one retires it, no list being live; a third buffer's record
/// then takes its number at the next generation. In a region of one
/// handle, a second buffer's record finds it taken and keeps the kind of a
/// buffer not exact.
#[test]
fn slots_name_handles_until_they_let_go() {
    let (registry, buffers) = named_with(1);
    let mut slots = vec![[0_u32; 8]; 4];
    let at =
        |slots: &mut Vec<[u32; 8]>, index: usize| slots[index].as_mut_ptr().expose_provenance();
    let descriptor = raw(0x2000_0000, 256);
    let first = at(&mut slots, 0);
    let second = at(&mut slots, 1);
    let third = at(&mut slots, 2);
    let view = placed(false, 0x2000_0000, srv(39, (64, 0), true));
    unsafe { buffers.write(first, (0x10, 0x8000_0001), descriptor, &view) };
    unsafe { buffers.write(second, (0x10, 0x8000_0001), descriptor, &view) };
    let handle = registry.named_by(first).unwrap();
    assert_eq!(registry.named_by(second), Some(handle));
    assert_eq!(registry.count_of(handle.number), 2);
    assert_eq!(
        kind_of(kind_at(first)),
        Some((Kind::ByHandle, handle.number))
    );
    unsafe { buffers.write(third, (0x20, 0x8000_0002), descriptor, &view) };
    assert_eq!(kind_at(third), kind_word(Kind::Inexact, 0));
    assert_eq!(registry.counts().refused, 1);
    unsafe { buffers.write_unnamed(first, (0x30, 0x4000_0003), None) };
    assert_eq!(registry.count_of(handle.number), 1);
    unsafe { buffers.write_unnamed(second, (0x30, 0x4000_0003), None) };
    let counts = registry.counts();
    assert_eq!((counts.live, counts.retired), (0, 1));
    unsafe { buffers.write(third, (0x20, 0x8000_0002), descriptor, &view) };
    let next = registry.named_by(third).unwrap();
    assert_eq!(
        next,
        Handle {
            number: handle.number,
            generation: handle.generation + 1,
        }
    );
    TESTED.set(Tested::Switch);
}

/// A slot copied as bytes names the handle its record's key holds, its
/// kind word written again where it carries another number, as a copy
/// made after the handle it named was retired does; a slot copied from one
/// of another kind lets go of what it named.
#[test]
fn copies_name_their_records_handles() {
    let (registry, buffers) = named_with(4);
    let mut slots = vec![[0_u32; 8]; 3];
    let at =
        |slots: &mut Vec<[u32; 8]>, index: usize| slots[index].as_mut_ptr().expose_provenance();
    let descriptor = raw(0x2000_0000, 256);
    let view = placed(false, 0x2000_0000, srv(39, (64, 0), true));
    let source = at(&mut slots, 0);
    unsafe { buffers.write(source, (0x10, 0x8000_0001), descriptor, &view) };
    let handle = registry.named_by(source).unwrap();
    let copied = slots[0];
    slots[1] = copied;
    slots[1][3] = kind_word(Kind::ByHandle, handle.number + 2);
    let destination = at(&mut slots, 1);
    buffers.copied(destination, 1);
    assert_eq!(registry.named_by(destination), Some(handle));
    assert_eq!(
        kind_of(kind_at(destination)),
        Some((Kind::ByHandle, handle.number))
    );
    assert_eq!(slots[1][4..], descriptor);
    assert_eq!(registry.count_of(handle.number), 2);
    slots[1] = [
        VIEW_TAG,
        0x30,
        0x4000_0003,
        kind_word(Kind::None, 0),
        0,
        0,
        0,
        0,
    ];
    let destination = at(&mut slots, 1);
    buffers.copied(destination, 1);
    assert_eq!(registry.named_by(destination), None);
    assert_eq!(registry.count_of(handle.number), 1);
    unsafe { buffers.let_go_of(source) };
    assert_eq!(registry.named_by(source), None);
    assert_eq!(kind_at(source), kind_word(Kind::None, 0));
    assert_eq!(registry.counts().retired, 1);
    TESTED.set(Tested::Switch);
}

/// A slot naming a buffer handle is left by the image handles only while
/// slots name buffer handles; one naming an image handle never is.
#[test]
fn slots_are_claimed_while_buffer_handles_are_named() {
    let words = [VIEW_TAG, 1, 2, kind_word(Kind::ByHandle, 5), 0, 0, 0, 0];
    TESTED.set(Tested::Off);
    assert!(!claims(&words));
    named_with(2);
    assert!(claims(&words));
    let mut image = words;
    image[3] = kind_word(Kind::Image, 5);
    assert!(!claims(&image));
    TESTED.set(Tested::Switch);
}
