//! AMD's FidelityFX API: the descriptions laid out as SDK 2.4.0's, the
//! game's upscale dispatch copied whole with only its list, textures and
//! next part changed, the formats and states as AMD's DX12 header and the
//! upscalers' table pair them; and where `ravana get fsr` fetched AMD's
//! files and the card runs them, three FSR upscalings recorded on the card
//! with no error from AMD's runtime and the device still there.

use std::mem::offset_of;

use windows::Win32::Graphics::Direct3D12::{D3D12_COMMAND_LIST_TYPE_DIRECT, ID3D12Device};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_BC1_UNORM, DXGI_FORMAT_D24_UNORM_S8_UINT, DXGI_FORMAT_D32_FLOAT,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R16G16_FLOAT,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32_TYPELESS,
};
use windows::core::Interface;

use super::{
    ConfigureFrames, Description, DispatchFrames, FORMATS, FRAMES_VERSION, GetVersions,
    GlobalDebug, Header, JitterPhases, MakeFrames, MakeSwapChain, MakeUpscaler, PacingTuning,
    PrepareFrames, ProviderVersion, Resource, STATES, SWAP_CHAIN_VERSION, SwapChainKeyValue,
    UPSCALE, UPSCALE_BYTES, UPSCALER_VERSION, UpscaleCall, VersionPart, api_state, no_resource,
    surface_format,
};
use crate::upscale::plan;
use crate::upscale::tests::{run_and_wait, stand_in};

/// In an upscale dispatch: the jitter.
const JITTER: usize = 0x168;

/// The motion vectors' scale.
const MOTION: usize = 0x170;

/// The render size.
const RENDER: usize = 0x178;

/// The output size.
const OUTPUT: usize = 0x180;

/// The frame's time in milliseconds.
const FRAME_MS: usize = 0x190;

/// The exposure the colour was drawn with.
const EXPOSURE: usize = 0x194;

/// Whether the history starts again.
const RESET: usize = 0x198;

/// The near plane, then the far plane and the vertical field of view.
const NEAR: usize = 0x19C;

/// View space units to metres.
const METRES: usize = 0x1A8;

/// The descriptions are laid out as SDK 2.4.0's: their sizes and the
/// places of the fields the game's dispatch and Ravana's creations hold,
/// and the upscaler API's version 4.1.2.
#[test]
fn descriptions_lay_out_as_the_sdk() {
    assert_eq!(size_of::<Header>(), 16);
    assert_eq!(size_of::<Description>(), 32);
    assert_eq!(size_of::<Resource>(), 48);
    assert_eq!(offset_of!(Resource, description), 8);
    assert_eq!(offset_of!(Resource, state), 40);
    assert_eq!(size_of::<MakeUpscaler>(), 48);
    assert_eq!(offset_of!(MakeUpscaler, flags), 16);
    assert_eq!(offset_of!(MakeUpscaler, render), 20);
    assert_eq!(offset_of!(MakeUpscaler, output), 28);
    assert_eq!(offset_of!(MakeUpscaler, message), 40);
    assert_eq!(size_of::<VersionPart>(), 24);
    assert_eq!(size_of::<JitterPhases>(), 32);
    assert_eq!(offset_of!(JitterPhases, phases), 24);
    assert_eq!(size_of::<GetVersions>(), 56);
    assert_eq!(size_of::<ProviderVersion>(), 32);
    assert_eq!(size_of::<GlobalDebug>(), 40);
    assert_eq!(size_of::<UpscaleCall>(), UPSCALE_BYTES);
    assert_eq!(UPSCALER_VERSION, 0x0100_1002);
}

/// Frame generation's and its swap chain's descriptions are laid out as
/// SDK 2.4.0's, and their versions are 4.0.2 and 4.0.0.
#[test]
fn frame_generation_lays_out_as_the_sdk() {
    assert_eq!(size_of::<MakeFrames>(), 40);
    assert_eq!(offset_of!(MakeFrames, format), 36);
    assert_eq!(size_of::<MakeSwapChain>(), 64);
    assert_eq!(offset_of!(MakeSwapChain, queue), 56);
    assert_eq!(size_of::<ConfigureFrames>(), 144);
    assert_eq!(offset_of!(ConfigureFrames, enabled), 56);
    assert_eq!(offset_of!(ConfigureFrames, hudless), 64);
    assert_eq!(offset_of!(ConfigureFrames, flags), 112);
    assert_eq!(offset_of!(ConfigureFrames, rect), 120);
    assert_eq!(offset_of!(ConfigureFrames, frame), 136);
    assert_eq!(size_of::<PrepareFrames>(), 232);
    assert_eq!(offset_of!(PrepareFrames, list), 32);
    assert_eq!(offset_of!(PrepareFrames, frame_ms), 64);
    assert_eq!(offset_of!(PrepareFrames, reset), 68);
    assert_eq!(offset_of!(PrepareFrames, near), 72);
    assert_eq!(offset_of!(PrepareFrames, depth), 88);
    assert_eq!(offset_of!(PrepareFrames, motion), 136);
    assert_eq!(offset_of!(PrepareFrames, position), 184);
    assert_eq!(size_of::<DispatchFrames>(), 312);
    assert_eq!(offset_of!(DispatchFrames, colour), 24);
    assert_eq!(offset_of!(DispatchFrames, outputs), 72);
    assert_eq!(offset_of!(DispatchFrames, generated), 264);
    assert_eq!(offset_of!(DispatchFrames, transfer), 272);
    assert_eq!(offset_of!(DispatchFrames, rect), 284);
    assert_eq!(offset_of!(DispatchFrames, frame), 304);
    assert_eq!(size_of::<SwapChainKeyValue>(), 40);
    assert_eq!(size_of::<PacingTuning>(), 20);
    assert_eq!(FRAMES_VERSION, 0x0100_0002);
    assert_eq!(SWAP_CHAIN_VERSION, 0x0100_0000);
}

/// The game's dispatch copied keeps every byte but its next part's
/// address, which is cleared; the list and the seven textures set take
/// their places, every other byte as the game wrote it.
#[test]
fn the_game_s_dispatch_is_copied_whole() {
    let game: Vec<u64> = (0..UPSCALE_BYTES / 8)
        .map(|index| u64::try_from(index).unwrap() * 0x0101_0101_0101_0101 + 1)
        .collect();
    let mut call = unsafe { UpscaleCall::of_game(game.as_ptr()) };
    let before: Vec<u8> = game.iter().flat_map(|word| word.to_le_bytes()).collect();
    let copied = call.bytes();
    assert_eq!(copied[..8], before[..8]);
    assert_eq!(copied[8..16], [0; 8]);
    assert_eq!(copied[16..], before[16..]);
    call.set_list(std::ptr::with_exposed_provenance_mut(0x1234_5678));
    let texture = Resource {
        object: std::ptr::with_exposed_provenance_mut(0xABCD),
        description: Description {
            kind: 2,
            format: 4,
            width: 1505,
            height: 847,
            depth: 1,
            mips: 1,
            flags: 0,
            usage: 0,
        },
        state: 0xC,
    };
    for index in 0..7 {
        call.set_texture(index, texture);
    }
    let after = call.bytes();
    assert_eq!(after[0x10..0x18], 0x1234_5678_u64.to_le_bytes());
    for index in 0..7 {
        let at = 0x18 + index * 48;
        assert_eq!(after[at..at + 8], 0xABCD_u64.to_le_bytes());
        assert_eq!(after[at + 12..at + 16], 4_u32.to_le_bytes());
        assert_eq!(after[at + 40..at + 44], 0xC_u32.to_le_bytes());
    }
    assert_eq!(after[0x168..], before[0x168..]);
    assert_eq!(call.sharpening().0, before[0x188] != 0);
}

/// A copied dispatch's history started again sets its reset byte at
/// 0x198 to 1 and no other byte, and reads back as starting again.
#[test]
fn a_copied_dispatch_starts_its_history_again() {
    let game = vec![0_u64; UPSCALE_BYTES / 8];
    let mut call = unsafe { UpscaleCall::of_game(game.as_ptr()) };
    assert!(!call.reset());
    call.set_reset();
    assert!(call.reset());
    let after = call.bytes();
    assert_eq!(after[0x198], 1);
    assert!(
        after
            .iter()
            .enumerate()
            .all(|(at, &byte)| at == 0x198 || byte == 0)
    );
}

/// DXGI's formats read as AMD's DX12 header pairs them, a depth format as
/// the colour its depth reads as and one the header leaves out as unknown,
/// each format once.
#[test]
fn formats_read_as_amd_pairs_them() {
    assert_eq!(surface_format(DXGI_FORMAT_R16G16B16A16_FLOAT), 4);
    assert_eq!(surface_format(DXGI_FORMAT_R11G11B10_FLOAT), 16);
    assert_eq!(surface_format(DXGI_FORMAT_R8G8B8A8_UNORM), 10);
    assert_eq!(surface_format(DXGI_FORMAT_R16G16_FLOAT), 18);
    assert_eq!(surface_format(DXGI_FORMAT_D32_FLOAT), 28);
    assert_eq!(surface_format(DXGI_FORMAT_D24_UNORM_S8_UINT), 8);
    assert_eq!(surface_format(DXGI_FORMAT_R32_TYPELESS), 37);
    assert_eq!(surface_format(DXGI_FORMAT_BC1_UNORM), 0);
    for (index, (format, _)) in FORMATS.iter().enumerate() {
        assert!(
            FORMATS[index + 1..]
                .iter()
                .all(|(other, _)| other != format),
            "{format:?} twice"
        );
    }
}

/// Each state Ravana puts a copy in reads as the API's, the common state
/// for one it does not name, and back again as the upscalers' table means
/// them, save the present state, which means the common one.
#[test]
fn states_read_as_the_api_s() {
    assert_eq!(api_state(0), 1);
    assert_eq!(api_state(0xC0), 0xC);
    assert_eq!(api_state(0x8), 0x2);
    assert_eq!(api_state(0x1234), 1);
    for &(card, api) in &STATES {
        assert_eq!(plan::meant_state(api), Some(card), "{api:#x}");
    }
    assert_eq!(plan::meant_state(0x80), Some(0));
    assert_eq!(no_resource().object, std::ptr::null_mut());
    assert_eq!(no_resource().state, 1);
}

/// AMD's files where `ravana get fsr` puts them under this PC's user's
/// home; none when they are not there.
pub(crate) fn fetched() -> Option<std::path::PathBuf> {
    let home = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Ravana");
    let folder = super::folder(&home);
    folder
        .join("amd_fidelityfx_loader_dx12.dll")
        .is_file()
        .then_some(folder)
}

/// A device on the card Ravana chooses.
pub(crate) fn device() -> ID3D12Device {
    let card = crate::adapter::chosen().unwrap();
    let mut device: Option<ID3D12Device> = None;
    unsafe {
        windows::Win32::Graphics::Direct3D12::D3D12CreateDevice(
            &card.adapter,
            windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0,
            &raw mut device,
        )
    }
    .unwrap();
    device.unwrap()
}

/// An upscale dispatch of frame `frame` from the 1505x847 `inputs`, colour,
/// depth and motion vectors read by shaders, into the 2560x1440 `output`
/// in unordered access, recorded into `list`.
fn upscaling(
    list: *mut std::ffi::c_void,
    inputs: [&windows::Win32::Graphics::Direct3D12::ID3D12Resource; 3],
    output: &windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    frame: u32,
) -> UpscaleCall {
    let mut call = UpscaleCall {
        words: [0; UPSCALE_BYTES / 8],
    };
    call.words[0] = UPSCALE;
    call.set_list(list);
    for (index, input) in inputs.into_iter().enumerate() {
        call.set_texture(index, super::resource(input, 0xC0));
    }
    for index in 3..6 {
        call.set_texture(index, no_resource());
    }
    call.set_texture(6, super::resource(output, 0x8));
    let jitter = [
        0.25 - 0.5 * f32::from(u8::try_from(frame % 2).unwrap()),
        0.125,
    ];
    call.put(JITTER, jitter);
    call.put(MOTION, [1505.0_f32, 847.0]);
    call.put(RENDER, [1505_u32, 847]);
    call.put(OUTPUT, [2560_u32, 1440]);
    call.put(FRAME_MS, 33.3_f32);
    call.put(EXPOSURE, 1.0_f32);
    call.put(RESET, u8::from(frame == 0));
    call.put(NEAR, [0.1_f32, 1000.0, 0.9]);
    call.put(METRES, 1.0_f32);
    call
}

/// The whole path of [`fsr_child`], which [`fsr_upscales_where_it_can`]
/// runs in a process of its own.
const FSR_CHILD: &str = "upscale::ffx::tests::fsr_child";

/// Where AMD's files are fetched, [`fsr_child`] in a process of its own:
/// AMD's runtime loads its libraries into the whole process and works the
/// device there, so the card tests running beside it in the shared process
/// could be ended by it. It passes.
#[test]
fn fsr_upscales_where_it_can() {
    if fetched().is_some() {
        crate::tests::in_own_process(FSR_CHILD);
    }
}

/// Run by [`fsr_upscales_where_it_can`] alone, where AMD's files are
/// fetched and the card runs FSR: the loader starts, offers upscalers on
/// the card, makes one from 1505x847 to 2560x1440 for high dynamic range
/// colour, inverted depth and its own exposure, whose jitter sequence runs
/// 8 times the scale squared, records three upscalings into one list, run
/// on the card and waited for, with no error from AMD's runtime and the
/// device still there, and lets it go. Elsewhere, and in any other run,
/// nothing runs.
#[test]
fn fsr_child() {
    if !crate::tests::own_process(FSR_CHILD) {
        return;
    }
    let Some(folder) = fetched() else {
        return;
    };
    super::start(&folder).unwrap();
    let api = super::api().unwrap();
    let device = device();
    let offered = super::versions(api, &device, super::MAKE_UPSCALER);
    assert!(!offered.is_empty(), "AMD offers no upscaler on the card");
    let flags = plan::HDR | plan::INVERTED_DEPTH | plan::OWN_EXPOSURE;
    let sizes = ([1505, 847], [2560, 1440]);
    let mut context = super::make_upscaler(api, &device, flags, sizes, None).unwrap();
    assert!(super::provider(api, &mut context).is_some());
    let versions = super::offered(api, &device, super::MAKE_UPSCALER);
    let (id, name) = versions.last().cloned().unwrap();
    let mut pinned = super::make_upscaler(api, &device, flags, sizes, Some(id)).unwrap();
    assert_eq!(
        super::provider(api, &mut pinned).as_deref(),
        Some(name.as_str())
    );
    assert_eq!(super::destroy(api, &mut pinned), super::OK);
    let phases = super::jitter_phases(api, &mut context, 1505, 2560).unwrap();
    assert!((23..=24).contains(&phases), "{phases}");
    let render = [1505, 847];
    let colour = stand_in(&device, render, 10, 0, 0xC0);
    let depth = stand_in(&device, render, 41, 0, 0xC0);
    let motion = stand_in(&device, render, 34, 0, 0xC0);
    let output = stand_in(&device, [2560, 1440], 10, 0x4, 0x8);
    let allocator: windows::Win32::Graphics::Direct3D12::ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .unwrap();
    let _ = super::errors_since();
    for frame in 0..3 {
        let mut call = upscaling(list.as_raw(), [&colour, &depth, &motion], &output, frame);
        assert_eq!(super::dispatch(api, &mut context, &mut call), super::OK);
    }
    run_and_wait(&device, &list);
    assert_eq!(super::errors_since(), 0);
    assert_eq!(super::destroy(api, &mut context), super::OK);
}

/// A pin names the version it asks for: the upscaler's by the version, or
/// the version and a dot and more, so 3 and 3.1 find 3.1.6 and 4.10 none;
/// frame generation's by any part of its name; a pin of `default`, an empty
/// one and none name no version.
#[test]
fn pins_name_their_versions() {
    let offered: Vec<(u64, String)> = [(41, "4.1.2"), (40, "4.0.2"), (31, "3.1.6"), (23, "2.3.4")]
        .into_iter()
        .map(|(id, name)| (id, name.to_owned()))
        .collect();
    let id = |text: Option<&str>, starting: bool| {
        super::pinned(&offered, text, starting).map(|(id, _)| id)
    };
    assert_eq!(id(Some("3"), true), Some(31));
    assert_eq!(id(Some(" 3.1 "), true), Some(31));
    assert_eq!(id(Some("4.1.2"), true), Some(41));
    assert_eq!(id(Some("4.10"), true), None);
    assert_eq!(id(Some("3.1"), false), Some(31));
    assert_eq!(id(Some("4.0"), false), Some(40));
    assert_eq!(id(Some("Default"), false), None);
    assert_eq!(id(Some(""), true), None);
    assert_eq!(id(None, true), None);
}

/// On an AMD card an upscaler is made with the version a pin names first,
/// then the newest FSR 4 the card and the files offer, then the newest 3.1,
/// each once; a card offered no FSR 4 goes to 3.1 at once, and nothing is
/// tried where nothing is offered.
#[test]
fn upscalers_take_fsr_4_then_3_1() {
    let offered = |names: &[&str]| -> Vec<(u64, String)> {
        (0_u64..)
            .zip(names)
            .map(|(id, name)| (id, (*name).to_owned()))
            .collect()
    };
    let names = |order: Vec<(u64, String)>| -> Vec<String> {
        order.into_iter().map(|(_, name)| name).collect()
    };
    let rdna = offered(&["4.1.2", "4.0.3", "3.1.5", "3.1.4"]);
    assert_eq!(
        names(super::upscaler_order(&rdna, None)),
        ["4.1.2", "3.1.5"]
    );
    assert_eq!(
        names(super::upscaler_order(&rdna, Some("3.1.4"))),
        ["3.1.4", "4.1.2", "3.1.5"]
    );
    assert_eq!(
        names(super::upscaler_order(&rdna, Some("4.1"))),
        ["4.1.2", "3.1.5"]
    );
    let other = offered(&["3.1.5", "3.1.4"]);
    assert_eq!(names(super::upscaler_order(&other, None)), ["3.1.5"]);
    assert_eq!(names(super::upscaler_order(&other, Some("4"))), ["3.1.5"]);
    let none: [(u64, String); 0] = [];
    assert_eq!(super::upscaler_order(&[], None), none);
}

/// The exposure switches: the upscaler's own exposure turned on or off in
/// the game's creation flags, or left as the game asked; the exposure an
/// upscaling is told only a positive, finite number.
#[test]
fn exposure_switches_read() {
    use crate::upscale::fsr::{exposure_flags, pre_exposure};
    let game = 0b1001;
    assert_eq!(exposure_flags(game, Some("1")), game | super::AUTO_EXPOSURE);
    assert_eq!(
        exposure_flags(game | super::AUTO_EXPOSURE, Some(" off ")),
        game
    );
    assert_eq!(exposure_flags(game, None), game);
    assert_eq!(exposure_flags(game, Some("maybe")), game);
    assert_eq!(pre_exposure(Some(" 0.25 ")), Some(0.25));
    for refused in ["0", "-1", "inf", "NaN", "dark"] {
        assert_eq!(pre_exposure(Some(refused)), None, "{refused}");
    }
    assert_eq!(pre_exposure(None), None);
}
