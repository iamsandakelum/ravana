//! A video's ring of buffers, spec 07 3.8: an upload waits for a later
//! submission's staging window only when it is the first of a texture
//! that is not a video plane. A copy that holds a picture, or a plane the
//! processor writes a video's frames into, is uploaded in its own
//! submission, so no draw shows an older picture, and a plane's view never
//! stands in; bytes the write log cannot answer for are looked at once a
//! frame, a video's uploaded unread.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::copy_slots::release;
use super::rounds::heap;
use super::standin::On;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::rebuild_slot;
use crate::descriptor::standin::{hold_counts, holding};
use crate::descriptor::write::shader_resource;
use crate::list::handoff::{Run, Side, may_wait};
use crate::list::host::HostList;
use crate::object::{Object, S_OK};
use crate::resource::copies::{Look, Unwatched, Upload, ask_upload, ask_upload_now};
use crate::resource::formats::{self, ResourceDescription};
use crate::resource::objects::create_at;

/// A 64 by 16 texture of one level and one slice in `format` and
/// `layout`.
fn texture(format: u32, layout: u32) -> ResourceDescription {
    ResourceDescription {
        dimension: 3,
        width: 64,
        height: 16,
        depth_or_array: 1,
        mips: 1,
        format,
        samples: 1,
        layout,
        ..ResourceDescription::default()
    }
}

/// A linear `R8_UNORM` plane, as a video's frames come.
fn plane() -> ResourceDescription {
    texture(61, 1)
}

/// A tiled RGBA8 texture.
fn square() -> ResourceDescription {
    texture(28, 0x105)
}

/// A texture of `description` placed in title memory of its own: that
/// memory, which outlives it, and its object.
fn placed(description: &ResourceDescription) -> (Vec<u8>, *mut c_void) {
    let bytes = formats::layout(description).unwrap().size;
    let title = vec![0_u8; usize::try_from(bytes).unwrap() + (64 << 10)];
    let base = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            base as u64,
            &raw const *description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    (title, out)
}

/// Only a linear 2D `R8_UNORM` texture of one level, one slice and one
/// sample is a video plane.
#[test]
fn planes_are_linear_bytes() {
    assert!(plane().is_plane());
    assert!(!square().is_plane());
    assert!(!texture(61, 0x105).is_plane());
    assert!(!ResourceDescription { mips: 2, ..plane() }.is_plane());
    assert!(
        !ResourceDescription {
            depth_or_array: 2,
            ..plane()
        }
        .is_plane()
    );
    assert!(
        !ResourceDescription {
            dimension: 4,
            ..plane()
        }
        .is_plane()
    );
}

/// Spec 07 3.8 step 11's look at bytes the write log cannot answer for:
/// at every asking, twice in a frame too; four changes in a row make them
/// a video's, changing unread for the next 30 frames, and one more change
/// found then keeps them so; a digest that finds them the same ends a run
/// of changes. Guarded textures take turns every 8 frames by the 64 KiB
/// their memory starts in.
#[test]
fn videos_change_unread() {
    use crate::resource::copies::turn;
    let mut video = Unwatched::new();
    assert_eq!(video.look(1), Look::Digest);
    assert_eq!(video.look(1), Look::Digest);
    video.found(1, true);
    for frame in 2..=4 {
        assert_eq!(video.look(frame), Look::Digest);
        video.found(frame, true);
    }
    for frame in 5..=34 {
        assert_eq!(video.look(frame), Look::Changing);
    }
    assert_eq!(video.look(35), Look::Digest);
    video.found(35, true);
    assert_eq!(video.look(36), Look::Changing);
    let mut still = Unwatched::new();
    for frame in 1..=3 {
        assert_eq!(still.look(frame), Look::Digest);
        still.found(frame, true);
    }
    assert_eq!(still.look(4), Look::Digest);
    still.found(4, false);
    for frame in 5..=8 {
        assert_eq!(still.look(frame), Look::Digest);
        still.found(frame, true);
    }
    assert_eq!(still.look(9), Look::Changing);
    assert!(turn(8, 0) && turn(7, 1 << 16) && turn(15, 0x10_0000 + (1 << 16)));
    assert!(!turn(9, 0) && !turn(8, 1 << 16));
    assert_eq!((0..64).filter(|&frame| turn(frame, 0x7_0000)).count(), 8);
}

/// On the card: a draw's first upload of a tiled texture never waits for
/// the staging window, the texture pass's may, and the first of a video
/// plane may not, nor one asked to go now. Once a submission has given the
/// copies their pictures, a later upload of either may not wait.
#[test]
fn uploads_never_leave_an_older_picture() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (square_memory, square) = placed(&square());
    let (plane_memory, plane) = placed(&plane());
    let mut asking = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut asking, square.expose_provenance()) });
    assert!(unsafe { ask_upload(&mut asking, plane.expose_provenance()) });
    let first = asking.uploads().to_vec();
    assert_eq!(first.len(), 2);
    assert!(!may_wait(&first[0]) && !may_wait(&first[1]));
    let passed = |upload: &Upload| Upload {
        kept: false,
        ..upload.clone()
    };
    assert!(may_wait(&passed(&first[0])));
    assert!(!may_wait(&passed(&first[1])));
    let mut now = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload_now(&mut now, square.expose_provenance()) });
    assert!(!may_wait(&now.uploads()[0]));
    drop(now);
    assert!(asking.close().is_ok());
    Run {
        sides: vec![Side {
            host: asking,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    assert!(first.iter().all(|upload| upload.copy.filled()));
    let mut again = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut again, square.expose_provenance()) });
    assert!(unsafe { ask_upload(&mut again, plane.expose_provenance()) });
    assert!(again.uploads().iter().all(|upload| !may_wait(upload)));
    drop((again, first));
    assert_eq!((release(square), release(plane)), (0, 0));
    drop((square_memory, plane_memory));
}

/// On the card, with the waits for copies on: a view of a video plane the
/// texture pass makes before its first upload has run shows the plane's
/// copy, as that upload goes in its list's own submission, while a tiled
/// texture's slot is held on what it showed until its copy is on the card.
#[test]
fn planes_are_never_held() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _on = On::new();
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (plane_memory, plane) = placed(&plane());
    let (square_memory, square) = placed(&square());
    for (slot, texture) in [(4, plane), (5, square)] {
        let handle = title.handle(slot).unwrap();
        unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    }
    let [begun, ..] = hold_counts();
    holding(false, || rebuild_slot(host, &card, title, 4, true));
    assert_eq!(hold_counts()[0], begun);
    assert!(card.held_texture(4).is_some());
    holding(false, || rebuild_slot(host, &card, title, 5, true));
    assert_eq!(hold_counts()[0], begun + 1);
    assert!(card.held_texture(5).is_none());
    drop(card);
    assert_eq!((release(views), release(plane), release(square)), (0, 0, 0));
    drop((plane_memory, square_memory));
}
