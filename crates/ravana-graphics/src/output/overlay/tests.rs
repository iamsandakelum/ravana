//! The panels on WARP and the card: a drawing filled on the overlay's side
//! lands in a back buffer as the presenter copies it, uploaded once and
//! copied again from the card while no newer one is ready; a covered panel
//! is laid over the picture by the card's blender; the place the presenter
//! read is not filled again before the card is past it; and the layer for
//! frame generation holds the panels and is clear elsewhere.

use std::sync::{Arc, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PRESENT,
    D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12DescriptorHeap, ID3D12GraphicsCommandList, ID3D12Resource,
};

use super::blend::Blender;
use super::handoff::handoff;
use super::paint::Picture;
use super::sheets::{self, LAYER_STATE, Output, Placed, Slot};
use super::shown::{Recorded, Shown, fill_layer};
use crate::host::Host;
use crate::output::draw::{self, Target, transition};
use crate::output::draw_tests::{CARD, open_list, pixels, run, texture, warp};

/// The output the tests draw into: 64 by 48 bytes of red, green, blue and
/// alpha.
const OUTPUT: Output = Output {
    width: 64,
    height: 48,
    format: 28,
};

/// A panel of 20 by 10 whose pixel at each column and row tells them
/// apart, with a mark of `mark`.
fn panel(mark: u8) -> Picture {
    let pixels = (0..10_u8)
        .flat_map(|row| (0..20_u8).map(move |column| [column * 12 + 1, row * 24 + 1, mark]))
        .collect();
    Picture {
        width: 20,
        height: 10,
        pixels,
        alpha: Vec::new(),
    }
}

/// A covered panel of three pixels, its colours premultiplied: whole, half
/// and not covered.
fn covered() -> Picture {
    Picture {
        width: 3,
        height: 1,
        pixels: vec![[200, 100, 50], [64, 32, 16], [0, 0, 0]],
        alpha: vec![255, 128, 0],
    }
}

/// A heap holding a render-target view of `target`, and the view.
fn render_view(
    host: &Host,
    target: &ID3D12Resource,
) -> (ID3D12DescriptorHeap, D3D12_CPU_DESCRIPTOR_HANDLE) {
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { host.device().CreateDescriptorHeap(&raw const description) }.unwrap();
    let view = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe { host.device().CreateRenderTargetView(target, None, view) };
    (heap, view)
}

/// The adapters the tests run on: WARP, and the card when there is one.
fn hosts() -> Vec<Host> {
    let mut adapters = vec![warp()];
    if let Some(card) = crate::adapter::chosen() {
        adapters.push(card.adapter);
    }
    adapters
        .iter()
        .map(|adapter| Host::on(Some(adapter)).unwrap())
        .collect()
}

/// Records the presenter's copies of `shown` into a back buffer, records
/// it as a present would, runs it on `host` and reads the buffer back;
/// what was recorded with the pixels.
fn present(host: &Host, shown: &mut Shown) -> (Option<Recorded>, Vec<Vec<[u8; 4]>>) {
    let back = texture(
        host,
        (OUTPUT.width, OUTPUT.height),
        D3D12_RESOURCE_STATE_PRESENT,
        false,
    );
    let (_allocator, list) = open_list(host);
    let into = transition(
        &back,
        D3D12_RESOURCE_STATE_PRESENT,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    unsafe { list.ResourceBarrier(&[into]) };
    let recorded = shown.record_shown(
        &list,
        (&back, D3D12_CPU_DESCRIPTOR_HANDLE::default()),
        OUTPUT,
    );
    let target = Target {
        resource: &back,
        view: D3D12_CPU_DESCRIPTOR_HANDLE::default(),
    };
    draw::finish(&list, target);
    run(host, &list);
    if let Some(recorded) = recorded {
        shown.sent(recorded, host.finished());
    }
    (recorded, pixels(host, &back))
}

/// Spec of the overlay's rule 3 on WARP and the card: a drawing filled at
/// a place of the back buffer lands there exactly as the presenter copies
/// it, uploaded at the first present and only copied from the card at the
/// next; outside it the buffer is as it was; a newer drawing shows at the
/// next present, uploaded once.
#[test]
fn copies_panels_into_the_back_buffer() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    for host in hosts() {
        let (mut writer, reader) = handoff([Slot::default(), Slot::default(), Slot::default()]);
        let mut shown = Shown::with_reader(reader);
        let first = panel(7);
        let placed = [Placed {
            picture: &first,
            at: (5, 9),
        }];
        assert!(sheets::fill(
            writer.place(),
            &host,
            OUTPUT,
            &placed,
            (1, None)
        ));
        writer.publish();
        let (recorded, shown_pixels) = present(&host, &mut shown);
        let recorded = recorded.unwrap();
        assert_eq!(recorded.uploaded, Some(1));
        for (row, line) in (0_u32..).zip(&shown_pixels) {
            for (column, pixel) in (0_u32..).zip(line) {
                let inside = (5..25).contains(&column) && (9..19).contains(&row);
                let expected = if inside {
                    let [red, green, blue] =
                        first.pixels[usize::try_from((row - 9) * 20 + column - 5).unwrap()];
                    [red, green, blue, 255]
                } else {
                    [0, 0, 0, 0]
                };
                assert_eq!(*pixel, expected, "at {column}, {row}");
            }
        }
        let (again, again_pixels) = present(&host, &mut shown);
        assert_eq!(again.unwrap().uploaded, None, "copied from the card");
        assert_eq!(again_pixels, shown_pixels);
        let second = panel(200);
        let placed = [Placed {
            picture: &second,
            at: (5, 9),
        }];
        assert!(sheets::fill(
            writer.place(),
            &host,
            OUTPUT,
            &placed,
            (2, None)
        ));
        writer.publish();
        let (newer, newer_pixels) = present(&host, &mut shown);
        assert_eq!(newer.unwrap().uploaded, Some(2));
        assert_eq!(newer_pixels[9][5], [1, 1, 200, 255]);
    }
}

/// Spec of the overlay's rule 2: the presenter notes the fence value
/// behind the last list that read its place, and that place, handed back
/// to the overlay's side, carries it, so it is filled again only once the
/// card is past it; a drawing for another output is not shown.
#[test]
fn keeps_places_until_the_card_is_past() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(host) = hosts().into_iter().next() else {
        return;
    };
    let (mut writer, reader) = handoff([Slot::default(), Slot::default(), Slot::default()]);
    let mut shown = Shown::with_reader(reader);
    let picture = panel(9);
    let placed = [Placed {
        picture: &picture,
        at: (0, 0),
    }];
    assert!(sheets::fill(
        writer.place(),
        &host,
        OUTPUT,
        &placed,
        (1, None)
    ));
    writer.publish();
    let back = texture(&host, (64, 48), D3D12_RESOURCE_STATE_COPY_DEST, false);
    let target = (&back, D3D12_CPU_DESCRIPTOR_HANDLE::default());
    let (_allocator, list) = open_list(&host);
    let recorded = shown.record_shown(&list, target, OUTPUT).unwrap();
    unsafe { list.Close() }.unwrap();
    shown.sent(recorded, 12_345);
    assert!(sheets::fill(
        writer.place(),
        &host,
        OUTPUT,
        &placed,
        (2, None)
    ));
    writer.publish();
    let (_allocator, list) = open_list(&host);
    assert!(shown.record_shown(&list, target, OUTPUT).is_some());
    unsafe { list.Close() }.unwrap();
    writer.publish();
    assert_eq!(writer.place().read_until, 12_345);
    assert!(sheets::fill(
        writer.place(),
        &host,
        OUTPUT,
        &placed,
        (3, None)
    ));
    writer.publish();
    let other = Output {
        width: 32,
        ..OUTPUT
    };
    let (_allocator, list) = open_list(&host);
    assert!(shown.record_shown(&list, target, other).is_none());
    unsafe { list.Close() }.unwrap();
}

/// Records into `list` the upload of `slot`'s panels from its upload
/// buffer into their textures, which rest as copy sources, or read by
/// pixel shaders for a covered panel.
fn upload(list: &ID3D12GraphicsCommandList, slot: &Slot) {
    let upload = &slot.upload.as_ref().unwrap().resource;
    for sheet in &slot.sheets {
        let resting = if sheet.views.is_some() {
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE
        } else {
            D3D12_RESOURCE_STATE_COPY_SOURCE
        };
        let into = transition(&sheet.texture, resting, D3D12_RESOURCE_STATE_COPY_DEST);
        let out = transition(&sheet.texture, D3D12_RESOURCE_STATE_COPY_DEST, resting);
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: unsafe { std::mem::transmute_copy(&sheet.texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: unsafe { std::mem::transmute_copy(upload) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: sheet.footprint,
            },
        };
        unsafe { list.ResourceBarrier(&[into]) };
        unsafe { list.CopyTextureRegion(&raw const to, 0, 0, 0, &raw const from, None) };
        unsafe { list.ResourceBarrier(&[out]) };
    }
}

/// Spec of the overlay's rule 4 on WARP and the card: the layer for frame
/// generation, cleared whole at its first filling, holds the panel at its
/// place and nothing elsewhere, and rests read by shaders.
#[test]
fn fills_the_layer_for_frame_generation() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    for host in hosts() {
        let picture = panel(55);
        let placed = [Placed {
            picture: &picture,
            at: (30, 20),
        }];
        let layer = sheets::layer(host.device(), OUTPUT).unwrap();
        let mut slot = Slot::default();
        assert!(sheets::fill(&mut slot, &host, OUTPUT, &placed, (1, None)));
        let (_allocator, list) = open_list(&host);
        upload(&list, &slot);
        let copied = fill_layer(&list, &layer, &slot, (OUTPUT, 4));
        assert_eq!(copied, 20 * 10 * 4);
        let readable = transition(&layer.texture, LAYER_STATE, D3D12_RESOURCE_STATE_PRESENT);
        unsafe { list.ResourceBarrier(&[readable]) };
        run(&host, &list);
        let layer_pixels = pixels(&host, &layer.texture);
        for (row, line) in (0_u32..).zip(&layer_pixels) {
            for (column, pixel) in (0_u32..).zip(line) {
                let inside = (30..50).contains(&column) && (20..30).contains(&row);
                if inside {
                    let [red, green, blue] =
                        picture.pixels[usize::try_from((row - 20) * 20 + column - 30).unwrap()];
                    assert_eq!(*pixel, [red, green, blue, 255], "at {column}, {row}");
                } else {
                    assert_eq!(*pixel, [0; 4], "clear at {column}, {row}");
                }
            }
        }
    }
}

/// Rule 3 for the counter's pill on WARP and the card: a covered panel is
/// laid over the back buffer by the blender, a whole pixel as it is, a half
/// covered one over what was there and a clear one leaving it, the buffer
/// as it was outside it; with no program for the output's format it is
/// not filled. Into frame generation's layer it goes as it is, cover and
/// all.
#[test]
fn lays_covered_panels_over_the_picture() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    for host in hosts() {
        let blender = Arc::new(Blender::new(host.device(), OUTPUT.format).unwrap());
        let (mut writer, reader) = handoff([Slot::default(), Slot::default(), Slot::default()]);
        let mut shown = Shown::with_reader(reader);
        let picture = covered();
        let placed = [Placed {
            picture: &picture,
            at: (4, 2),
        }];
        assert!(!sheets::fill(
            writer.place(),
            &host,
            OUTPUT,
            &placed,
            (1, None)
        ));
        assert!(sheets::fill(
            writer.place(),
            &host,
            OUTPUT,
            &placed,
            (1, Some(&blender))
        ));
        writer.publish();
        let back = texture(&host, (64, 48), D3D12_RESOURCE_STATE_PRESENT, true);
        let (_views, view) = render_view(&host, &back);
        let (_allocator, list) = open_list(&host);
        let drawable = transition(
            &back,
            D3D12_RESOURCE_STATE_PRESENT,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        );
        let copied_into = transition(
            &back,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        unsafe { list.ResourceBarrier(&[drawable]) };
        unsafe { list.ClearRenderTargetView(view, &[0.4, 0.4, 0.4, 1.0], None) };
        unsafe { list.ResourceBarrier(&[copied_into]) };
        let recorded = shown.record_shown(&list, (&back, view), OUTPUT).unwrap();
        assert_eq!(recorded.uploaded, Some(1));
        draw::finish(
            &list,
            Target {
                resource: &back,
                view,
            },
        );
        run(&host, &list);
        shown.sent(recorded, host.finished());
        let laid = pixels(&host, &back);
        let near = |got: u8, want: u8| got.abs_diff(want) <= 2;
        assert_eq!(laid[2][4], [200, 100, 50, 255], "whole");
        let half = laid[2][5];
        assert!(
            near(half[0], 115) && near(half[1], 83) && near(half[2], 67) && half[3] == 255,
            "half: {half:?}"
        );
        assert_eq!(laid[2][6], [102, 102, 102, 255], "clear");
        assert_eq!(laid[0][0], [102, 102, 102, 255], "outside");
        let layer = sheets::layer(host.device(), OUTPUT).unwrap();
        let mut slot = Slot::default();
        assert!(sheets::fill(
            &mut slot,
            &host,
            OUTPUT,
            &placed,
            (1, Some(&blender))
        ));
        let (_allocator, list) = open_list(&host);
        upload(&list, &slot);
        assert_eq!(fill_layer(&list, &layer, &slot, (OUTPUT, 4)), 3 * 4);
        let readable = transition(&layer.texture, LAYER_STATE, D3D12_RESOURCE_STATE_PRESENT);
        unsafe { list.ResourceBarrier(&[readable]) };
        run(&host, &list);
        let layered = pixels(&host, &layer.texture);
        assert_eq!(
            layered[2][4..7],
            [[200, 100, 50, 255], [64, 32, 16, 128], [0; 4]]
        );
        assert_eq!(layered[0][0], [0; 4]);
    }
}

/// An output's word reads back as the output, and no word as none.
#[test]
fn outputs_go_in_one_word() {
    let output = Output {
        width: 2560,
        height: 1600,
        format: 87,
    };
    assert_eq!(Output::from_word(output.word()), Some(output));
    assert_eq!(Output::from_word(0), None);
}
