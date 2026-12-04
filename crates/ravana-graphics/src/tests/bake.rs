//! Spec 06 3.19 at its plainest: bake draws known by their shaders or
//! shape, the slots their words name, the records their constants pick,
//! their sources brought up from title memory and the texture passes run
//! ahead of draws, with values of their own.

use super::copy_slots::{pattern, read_back, release, title_texture};
use super::rounds::heap;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::SHADER_READ;
use crate::descriptor::write::{shader_resource, view_at};
use crate::draw::bake::{
    MOST_SOURCES, Shape, bake_pass, bake_pass_runs, bring_up, early_pass, is_bake, record_bytes,
    sources,
};
use crate::draw::heap_pass::{forget_heap, slot_made};
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, copy_of};

/// A shape of four colour targets, the first `first`, without depth.
fn four(first: Option<(u64, u32)>) -> Shape {
    Shape {
        depth: false,
        targets: vec![first, Some((256, 256)), Some((256, 256)), Some((256, 256))],
    }
}

/// A bake shader in any stage makes a bake; by shape, no depth, four
/// colour targets and a square first one of 512 texels or more do, and a
/// depth target, three targets, a first one not square, too small or
/// unknown do not.
#[test]
fn bakes_by_shader_and_shape() {
    let plain = Shape::default();
    assert!(is_bake(["0000000000000000", "fa455c8a3c32577b"], &plain));
    assert!(is_bake(["089d6271be6650ef"], &plain));
    assert!(!is_bake(["0000000000000000"], &plain));
    assert!(is_bake([], &four(Some((2048, 2048)))));
    assert!(is_bake([], &four(Some((512, 512)))));
    assert!(!is_bake([], &four(Some((256, 256)))));
    assert!(!is_bake([], &four(Some((2048, 1024)))));
    assert!(!is_bake([], &four(None)));
    let deep = Shape {
        depth: true,
        ..four(Some((2048, 2048)))
    };
    assert!(!is_bake([], &deep));
    let three = Shape {
        depth: false,
        targets: vec![Some((2048, 2048)); 3],
    };
    assert!(!is_bake([], &three));
}

/// A bake's sources are the words naming a slot that holds a texture
/// view, each once, in the order first met, zero never, at most 1,024.
#[test]
fn sources_from_words() {
    let holds = |word: u32| word % 2 == 1;
    assert_eq!(sources([0, 3, 4, 3, 7, 0, 5], holds), vec![3, 7, 5]);
    let many: Vec<u32> = (1..=5_000).collect();
    let found = sources(many, |_| true);
    assert_eq!(found.len(), MOST_SOURCES);
    assert_eq!(found[MOST_SOURCES - 1], 1_024);
}

/// The records a bake reads: from the first to the end record its
/// constants name at bytes 0x78 and 0x7c, by at most 256 records inside
/// the buffer; else the buffer's first 64 KiB.
#[test]
fn records_by_constants() {
    let mut words = vec![0_u32; 32];
    (words[30], words[31]) = (2, 5);
    assert_eq!(record_bytes(&words, 304, 10_000), (608, 1_520));
    assert_eq!(record_bytes(&words, 304, 1_000), (0, 1_000));
    (words[30], words[31]) = (5, 5);
    assert_eq!(record_bytes(&words, 304, 200_000), (0, 65_536));
    (words[30], words[31]) = (0, 300);
    assert_eq!(record_bytes(&words, 16, 200_000), (0, 65_536));
    assert_eq!(record_bytes(&words[..20], 16, 4_096), (0, 4_096));
    assert_eq!(record_bytes(&words, 0, 4_096), (0, 4_096));
}

/// On the card: a bake's sources are made on the card through the view
/// heap, a texture's slot showing it, and made readable by the list: the
/// texture brought up from title memory by the list's lead-in before the
/// list runs and left in the shader-read states; a slot holding no view
/// shows nothing.
#[test]
fn sources_come_up_from_title_memory() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let rows = pattern(17);
    let (memory, texture) = title_texture(&rows);
    let (made, views) = heap(0, 64, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let slot = title.handle(9).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), slot) };
    let mut list = HostList::fresh(host).unwrap();
    let brought = bring_up(host, &mut list, views.expose_provenance(), &[9, 12]);
    assert_eq!(brought, 2);
    assert!(card.shows(9) && !card.shows(12));
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert_eq!(copy.state(), SHADER_READ);
    assert_eq!(read_back(host, &copy), rows);
    drop(copy);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}

/// A bake's pass runs only with time left: at the frame's first draw, when
/// not exact, or when the texture news changed since a pass last served
/// every due slot.
#[test]
fn bake_passes_run_on_news() {
    assert!(!bake_pass_runs(0, true, true, (1, 1)));
    assert!(bake_pass_runs(5, true, true, (1, 1)));
    assert!(!bake_pass_runs(5, false, true, (1, 1)));
    assert!(bake_pass_runs(5, false, true, (2, 1)));
    assert!(bake_pass_runs(5, false, false, (1, 1)));
}

/// On the card: a texture slot the title wrote into a view heap is queued
/// and shows nothing; the early pass makes it for a draw and asks its
/// texture's upload, which the list's lead-in brings up from title
/// memory; a bake's pass at the frame's first draw then runs and brings
/// the bake's source up.
#[test]
fn passes_bring_queued_textures_up() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let rows = pattern(23);
    let (memory, texture) = title_texture(&rows);
    let (made, views) = heap(0, 32, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let handle = title.handle(6).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    let view = unsafe { view_at(handle) };
    slot_made(title, 6, view.as_ref(), false);
    assert!(!card.shows(6));
    let mut list = HostList::fresh(host).unwrap();
    let heap_address = views.expose_provenance();
    let early = unsafe { early_pass(host, &mut list, heap_address, 12) };
    assert!(early.ran && early.complete && early.bytes > 0);
    assert!(card.shows(6));
    let bake = unsafe { bake_pass(host, &mut list, heap_address, (1_500, true), &[6]) };
    assert!(bake.ran && bake.complete);
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert_eq!(read_back(host, &copy), rows);
    drop(copy);
    forget_heap(title);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}
