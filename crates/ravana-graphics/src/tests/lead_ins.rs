//! A submission's lead-ins joined where the order lets them, on WARP or
//! the card, with values of their own.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_VIEWPORT, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::copy_slots::{pattern, title_texture};
use super::method;
use crate::list::handoff::{
    Run, STATE_LEAD_INS_TESTED, Side, WHOLE_TESTED, last_again, last_lead_ins, last_state_only,
};
use crate::list::host::HostList;
use crate::memory::factory::{Kind, make};
use crate::resource::copies::{Ask, PcTexture, ask_upload, copy_of};

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// The copy-dest state.
const COPY_DEST: u32 = 0x400;

/// The bytes of a row of the test's textures, 64 texels of four bytes.
const PITCH: u32 = 256;

/// The rows of the test's textures.
const ROWS: u32 = 16;

/// Records on `list` the copy of the first level of `copy`, taken in
/// copy-source, into the read-back buffer `back`.
fn copy_out(list: &mut HostList, copy: &Arc<PcTexture>, back: &ID3D12Resource) {
    list.want(copy, COPY_SOURCE);
    let target = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(back.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(28),
                    Width: PITCH / 4,
                    Height: ROWS,
                    Depth: 1,
                    RowPitch: PITCH,
                },
            },
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(copy.texture().clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None);
    }
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
    list.note_work();
}

/// Records on `list` the copy of `from`, taken in copy-source, over `to`,
/// taken in copy-dest.
fn copy_over(list: &mut HostList, from: &Arc<PcTexture>, to: &Arc<PcTexture>) {
    list.want(from, COPY_SOURCE);
    list.want(to, COPY_DEST);
    unsafe { list.list().CopyResource(to.texture(), from.texture()) };
    list.note_work();
}

/// Lets go of the title object at `object`; the references left.
fn release(object: *mut c_void) -> u32 {
    let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(object, 0x10) };
    unsafe { call(object) }
}

/// On WARP or the card, a submission of four lists: the first reads one
/// texture, the second another, the third copies the second over the first
/// and the fourth reads the first again. The first two lists' lead-ins,
/// each uploading a texture no list before it names and moving it to
/// copy-source, go into one list in front of the submission; the third's
/// and the fourth's move a texture a list before them names, so each stays
/// in front of its own list: three lead-in lists for four lists, two
/// joined. The first list reads its texture's rows, the second the
/// other's, and the fourth the rows copied over.
#[test]
fn a_submission_shares_the_lead_ins_its_order_lets_it() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::list::flights::force(false);
    let (first_rows, second_rows) = (pattern(3), pattern(90));
    let (first_memory, first) = title_texture(&first_rows);
    let (second_memory, second) = title_texture(&second_rows);
    let bytes = u64::from(PITCH * ROWS);
    let backs = [0; 3].map(|_| make(host, Kind::ReadBack, bytes).unwrap());
    let mut lists: Vec<HostList> = (0..4).map(|_| HostList::fresh(host).unwrap()).collect();
    assert!(unsafe { ask_upload(&mut lists[0], first.expose_provenance()) });
    assert!(unsafe { ask_upload(&mut lists[1], second.expose_provenance()) });
    let copy = |resource: *mut c_void| {
        unsafe { copy_of(resource.expose_provenance(), Ask::Peek) }
            .map(|(copy, _)| copy)
            .unwrap()
    };
    let (one, two) = (copy(first), copy(second));
    copy_out(&mut lists[0], &one, &backs[0].resource);
    copy_out(&mut lists[1], &two, &backs[1].resource);
    copy_over(&mut lists[2], &two, &one);
    copy_out(&mut lists[3], &one, &backs[2].resource);
    let sides = lists
        .into_iter()
        .map(|mut list| {
            assert!(list.close().is_ok());
            Side {
                host: list,
                uploads: Vec::new(),
            }
        })
        .collect();
    Run {
        sides,
        order: vec![0, 1, 2, 3],
    }
    .run(host);
    assert_eq!(last_lead_ins(), (3, 4, 2));
    let read = |at: usize| {
        let from = std::ptr::with_exposed_provenance::<u8>(backs[at].cpu);
        unsafe { std::slice::from_raw_parts(from, usize::try_from(bytes).unwrap()) }.to_vec()
    };
    assert_eq!(read(0), first_rows);
    assert_eq!(read(1), second_rows);
    assert_eq!(read(2), second_rows);
    drop((one, two));
    assert_eq!((release(first), release(second)), (0, 0));
    drop((first_memory, second_memory));
}

/// The lead-ins of a submission of two parts on `host`, joined across them
/// as `whole` says: the first part's lists read a texture each, the second
/// part's first list a third texture and its second the first again; the
/// lead-in lists made, the lists that might have had one and those joined,
/// and the rows each list read.
fn two_parts(host: &crate::host::Host, whole: bool) -> ((usize, usize, usize), Vec<Vec<u8>>) {
    let rows = [pattern(5), pattern(60), pattern(120)];
    let titles = rows.clone().map(|rows| title_texture(&rows));
    let bytes = u64::from(PITCH * ROWS);
    let backs = [0; 4].map(|_| make(host, Kind::ReadBack, bytes).unwrap());
    let mut lists: Vec<HostList> = (0..4).map(|_| HostList::fresh(host).unwrap()).collect();
    for (list, (_, texture)) in lists.iter_mut().zip(&titles) {
        assert!(unsafe { ask_upload(list, texture.expose_provenance()) });
    }
    let copies = titles.each_ref().map(|(_, texture)| {
        unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }
            .map(|(copy, _)| copy)
            .unwrap()
    });
    for (at, which) in [0, 1, 2, 0].into_iter().enumerate() {
        copy_out(&mut lists[at], &copies[which], &backs[at].resource);
    }
    let sides = lists
        .into_iter()
        .map(|mut list| {
            assert!(list.close().is_ok());
            Side {
                host: list,
                uploads: Vec::new(),
            }
        })
        .collect();
    WHOLE_TESTED.set(Some(whole));
    Run {
        sides,
        order: vec![0, 1, 2, 3],
    }
    .run_parts(host, &[2]);
    WHOLE_TESTED.set(None);
    let made = last_lead_ins();
    let read = backs
        .iter()
        .map(|back| {
            let from = std::ptr::with_exposed_provenance::<u8>(back.cpu);
            unsafe { std::slice::from_raw_parts(from, usize::try_from(bytes).unwrap()) }.to_vec()
        })
        .collect();
    drop(copies);
    for (memory, texture) in titles {
        assert_eq!(release(texture), 0);
        drop(memory);
    }
    (made, read)
}

/// On WARP or the card, a submission of two parts, its first part's lists
/// reading a texture each, its second's first list a third texture and
/// its second the first again: with the lead-ins joined across the parts,
/// the three lists' uploads go into one lead-in list in front of the whole
/// submission, as no list before them names their textures, where one
/// went in front of each part before; either way every list reads its
/// texture's rows.
#[test]
fn lead_ins_join_across_a_submissions_parts() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::list::flights::force(false);
    let expected = [pattern(5), pattern(60), pattern(120), pattern(5)].to_vec();
    let (whole, read_whole) = two_parts(host, true);
    let (apart, read_apart) = two_parts(host, false);
    assert_eq!(whole, (1, 4, 3));
    assert_eq!(apart, (2, 4, 3));
    assert_eq!(read_whole, expected);
    assert_eq!(read_apart, expected);
}

/// On WARP or the card, a submission of three lists, the second given
/// nothing but state: it stays out of the queue call, as it would do
/// nothing on the card, and the first and the third read their texture's
/// rows.
#[test]
fn lists_of_state_alone_stay_out_of_the_queue_call() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::list::flights::force(false);
    let rows = pattern(7);
    let (memory, texture) = title_texture(&rows);
    let bytes = u64::from(PITCH * ROWS);
    let backs = [0; 2].map(|_| make(host, Kind::ReadBack, bytes).unwrap());
    let mut lists: Vec<HostList> = (0..3).map(|_| HostList::fresh(host).unwrap()).collect();
    assert!(unsafe { ask_upload(&mut lists[0], texture.expose_provenance()) });
    let copy = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }
        .map(|(copy, _)| copy)
        .unwrap();
    copy_out(&mut lists[0], &copy, &backs[0].resource);
    let viewport = D3D12_VIEWPORT {
        Width: 64.0,
        Height: 16.0,
        MaxDepth: 1.0,
        ..Default::default()
    };
    unsafe { lists[1].state_list().RSSetViewports(&[viewport]) };
    copy_out(&mut lists[2], &copy, &backs[1].resource);
    let sides = lists
        .into_iter()
        .map(|mut list| {
            assert!(list.close().is_ok());
            Side {
                host: list,
                uploads: Vec::new(),
            }
        })
        .collect();
    Run {
        sides,
        order: vec![0, 1, 2],
    }
    .run(host);
    assert_eq!(last_state_only(), 1);
    for back in &backs {
        let from = std::ptr::with_exposed_provenance::<u8>(back.cpu);
        let read = unsafe { std::slice::from_raw_parts(from, usize::try_from(bytes).unwrap()) };
        assert_eq!(read, rows.as_slice());
    }
    drop(copy);
    assert_eq!(release(texture), 0);
    drop(memory);
}

/// On WARP or the GPU, a lead-in that cannot join the shared lead-in starts
/// a new shared list, and the next lead-in joins it. List 1 reads two
/// textures. List 2 copies a third texture over the first. List 3 copies
/// the third texture over the second. List 4 reads the second. The
/// lead-ins of lists 2 and 4 move textures that earlier lists use, so each
/// starts a new shared list. The lead-in of list 3 joins the list that
/// list 2 started, because list 2 does not use the second texture. That
/// makes three lead-in lists for four lists, where there were four. The
/// read-backs hold the expected rows.
#[test]
fn a_lead_in_that_cannot_join_begins_one_the_next_may_join() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::list::flights::force(false);
    let rows = [pattern(11), pattern(40), pattern(77)];
    let titles = rows.clone().map(|rows| title_texture(&rows));
    let bytes = u64::from(PITCH * ROWS);
    let backs = [0; 3].map(|_| make(host, Kind::ReadBack, bytes).unwrap());
    let mut lists: Vec<HostList> = (0..4).map(|_| HostList::fresh(host).unwrap()).collect();
    for (at, which) in [(0, 0), (0, 1), (1, 2)] {
        assert!(unsafe { ask_upload(&mut lists[at], titles[which].1.expose_provenance()) });
    }
    let [one, two, three] = titles.each_ref().map(|(_, texture)| {
        unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }
            .map(|(copy, _)| copy)
            .unwrap()
    });
    copy_out(&mut lists[0], &one, &backs[0].resource);
    copy_out(&mut lists[0], &two, &backs[1].resource);
    copy_over(&mut lists[1], &three, &one);
    copy_over(&mut lists[2], &three, &two);
    copy_out(&mut lists[3], &two, &backs[2].resource);
    let sides = lists
        .into_iter()
        .map(|mut list| {
            assert!(list.close().is_ok());
            Side {
                host: list,
                uploads: Vec::new(),
            }
        })
        .collect();
    Run {
        sides,
        order: vec![0, 1, 2, 3],
    }
    .run(host);
    assert_eq!((last_lead_ins(), last_again()), ((3, 4, 2), 2));
    let read = |at: usize| {
        let from = std::ptr::with_exposed_provenance::<u8>(backs[at].cpu);
        unsafe { std::slice::from_raw_parts(from, usize::try_from(bytes).unwrap()) }.to_vec()
    };
    assert_eq!(read(0), rows[0]);
    assert_eq!(read(1), rows[1]);
    assert_eq!(read(2), rows[2]);
    drop((one, two, three));
    for (memory, texture) in titles {
        assert_eq!(release(texture), 0);
        drop(memory);
    }
}

/// What a submission's lead-ins came to: the lead-in lists made, the lists
/// that might have had one and those joined, those that started a new
/// shared list, the lists of state left out of the queue call, the state
/// the texture they name is known in after, and the rows each read-back
/// holds.
type Came = ((usize, usize, usize), usize, usize, u32, [Vec<u8>; 2]);

/// The lead-ins of a submission of three lists on `host`, the lead-ins of
/// lists of state alone left out with them as `out` says: the first and the
/// third read a texture of `rows` of their own into a read-back each, and
/// the second, given nothing but state, takes it as a copy's destination,
/// by a transition of the title's own where `titled` says: what they came
/// to.
fn state_between(host: &crate::host::Host, rows: &[u8], (out, titled): (bool, bool)) -> Came {
    let (memory, title) = title_texture(rows);
    let bytes = u64::from(PITCH * ROWS);
    let backs = [0; 2].map(|_| make(host, Kind::ReadBack, bytes).unwrap());
    let mut lists: Vec<HostList> = (0..3).map(|_| HostList::fresh(host).unwrap()).collect();
    assert!(unsafe { ask_upload(&mut lists[0], title.expose_provenance()) });
    let copy = unsafe { copy_of(title.expose_provenance(), Ask::Peek) }
        .map(|(copy, _)| copy)
        .unwrap();
    copy_out(&mut lists[0], &copy, &backs[0].resource);
    lists[1].title_moves(titled);
    lists[1].want(&copy, COPY_DEST);
    lists[1].title_moves(false);
    copy_out(&mut lists[2], &copy, &backs[1].resource);
    let sides = lists
        .into_iter()
        .map(|mut list| {
            assert!(list.close().is_ok());
            Side {
                host: list,
                uploads: Vec::new(),
            }
        })
        .collect();
    STATE_LEAD_INS_TESTED.set(Some(out));
    Run {
        sides,
        order: vec![0, 1, 2],
    }
    .run(host);
    STATE_LEAD_INS_TESTED.set(None);
    let read = backs.each_ref().map(|back| {
        let from = std::ptr::with_exposed_provenance::<u8>(back.cpu);
        unsafe { std::slice::from_raw_parts(from, usize::try_from(bytes).unwrap()) }.to_vec()
    });
    let state = copy.state();
    drop(copy);
    assert_eq!(release(title), 0);
    drop(memory);
    (
        last_lead_ins(),
        last_again(),
        last_state_only(),
        state,
        read,
    )
}

/// On WARP or the card, a submission of three lists, the second given
/// nothing but state that takes the texture the others read as a copy's
/// destination: with lists of state alone left out with their lead-ins
/// (`RAVANA_STATE_LEAD_INS_OUT`), the first list's lead-in alone goes in a
/// lead-in list, as the list of state never runs and the texture stays in
/// copy-source; without, its lead-in moves the texture to copy-dest and
/// the third list's moves it back, each in a new shared list, as a list
/// before each names the texture: three lead-in lists. Either way the list
/// of state is left out of the queue call, both read-backs hold the
/// texture's rows and the texture is known in copy-source at the end.
#[test]
fn lists_of_state_alone_move_no_copy() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::list::flights::force(false);
    let rows = pattern(19);
    let (made, again, left_out, state, read) = state_between(host, &rows, (true, false));
    assert_eq!((made, again, left_out), ((1, 3, 1), 0, 1));
    assert_eq!(state, COPY_SOURCE);
    assert_eq!(read, [rows.clone(), rows.clone()]);
    let (made, again, left_out, state, read) = state_between(host, &rows, (false, false));
    assert_eq!((made, again, left_out), ((3, 3, 1), 2, 1));
    assert_eq!(state, COPY_SOURCE);
    assert_eq!(read, [rows.clone(), rows]);
}

/// On WARP or the card, the submission of [`lists_of_state_alone_move_no_copy`]
/// with the second list's state a transition of the title's own: with
/// lists of state alone left out with their lead-ins
/// (`RAVANA_STATE_LEAD_INS_OUT`), the list of state still keeps its lead-in,
/// which alone makes the title's transition, so the three lead-in lists
/// are made as without the switch; the list of state is left out of the
/// queue call, both read-backs hold the texture's rows and the texture is
/// known in copy-source at the end.
#[test]
fn lists_of_the_titles_transitions_keep_their_lead_ins() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::list::flights::force(false);
    let rows = pattern(23);
    let (made, again, left_out, state, read) = state_between(host, &rows, (true, true));
    assert_eq!((made, again, left_out), ((3, 3, 1), 2, 1));
    assert_eq!(state, COPY_SOURCE);
    assert_eq!(read, [rows.clone(), rows]);
}

/// The textures of the lead-ins bench.
const BENCH_TEXTURES: u8 = 32;

/// The copies each list of the lead-ins bench names.
const BENCH_NAMED: usize = 8;

/// Bench, on the card, of a submission's lead-ins on the submitting thread
/// with lists of state alone among its lists: thirteen lists, each naming
/// eight textures of 32 the lists before it name too, every fifth given
/// nothing but state that takes them as a copy's destination and the rest
/// reading them as a copy's source; rounds with the lead-ins of lists of
/// state alone left out (`RAVANA_STATE_LEAD_INS_OUT`) taking turns with
/// rounds without. Prints the lead-ins' time at the half and the 90th
/// percentile and the lead-in lists made, each way.
#[test]
#[ignore = "bench: cargo test --release -p ravana-graphics state_lead_ins_cost -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn state_lead_ins_cost() {
    use crate::output::costs::{Part, take_own};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::list::flights::force(false);
    let titles: Vec<(Vec<u8>, *mut c_void)> = (0..BENCH_TEXTURES)
        .map(|seed| title_texture(&pattern(seed)))
        .collect();
    let mut first = HostList::fresh(host).unwrap();
    for (_, title) in &titles {
        assert!(unsafe { ask_upload(&mut first, title.expose_provenance()) });
    }
    let copies: Vec<Arc<PcTexture>> = titles
        .iter()
        .map(|(_, title)| {
            unsafe { copy_of(title.expose_provenance(), Ask::Peek) }
                .map(|(copy, _)| copy)
                .unwrap()
        })
        .collect();
    let _ = first.list();
    assert!(first.close().is_ok());
    Run {
        sides: vec![Side {
            host: first,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    let mut micros: [Vec<u64>; 2] = Default::default();
    let mut made = [0; 2];
    for round in 0..200 {
        let out = round % 2 == 1;
        let sides = (0..13)
            .map(|index| {
                let mut list = HostList::fresh(host).unwrap();
                let state = if index % 5 == 2 {
                    COPY_DEST
                } else {
                    COPY_SOURCE
                };
                for named in 0..BENCH_NAMED {
                    list.want(&copies[(2 * index + named) % copies.len()], state);
                }
                if state == COPY_SOURCE {
                    let _ = list.list();
                }
                assert!(list.close().is_ok());
                Side {
                    host: list,
                    uploads: Vec::new(),
                }
            })
            .collect();
        STATE_LEAD_INS_TESTED.set(Some(out));
        let _ = take_own();
        Run {
            sides,
            order: (0..13).collect(),
        }
        .run(host);
        micros[usize::from(out)].push(take_own().parts[Part::LeadIns as usize]);
        made[usize::from(out)] = last_lead_ins().0;
    }
    STATE_LEAD_INS_TESTED.set(None);
    for (way, (times, made)) in ["kept", "left out"].iter().zip(micros.iter_mut().zip(made)) {
        times.sort_unstable();
        let at = |share: usize| times[(times.len() - 1) * share / 100];
        println!(
            "lead-ins of lists of state alone {way}: {} us at the half, {} at the 90th, {made} lead-in lists",
            at(50),
            at(90)
        );
    }
    drop(copies);
    for (memory, title) in titles {
        assert_eq!(release(title), 0);
        drop(memory);
    }
}
