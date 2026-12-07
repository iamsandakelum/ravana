//! Tests of NVIDIA Aftermath's crash dumps: the declarations against the
//! SDK's headers, the files' names and places, the wait for a dump, the
//! report's line, and nothing loaded without the switch. No test makes the
//! card fault, which no test can do safely: a run that loses the card with
//! `RAVANA_AFTERMATH` set is the check, and the test that loads NVIDIA's
//! own library is run by hand.

use std::mem::{align_of, offset_of, size_of};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ravana_sys::clock::Local;

use super::abi::{self, DeviceInfo, PageFaultInfo, ResourceInfo, ShaderInfo, Truth};
use super::words::{ACCESSES, CLIENTS, ENGINES, FAULTS, STAGES, STATES, line};
use super::{
    BOUNDS, Bounds, FETCHED, Fault, LIBRARY, Settled, Written, dump_name, failed, folder_of,
    library_path, said, tables_name, wait,
};

/// A fresh folder of the test `name` in the PC's temporary folder.
fn scratch(name: &str) -> PathBuf {
    let folder =
        std::env::temp_dir().join(format!("ravana-aftermath-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// A resource as the decoder gives one: `name`, destroyed or not, `size`
/// bytes at `address`.
fn resource(name: &str, destroyed: bool, size: u64, address: u64) -> ResourceInfo {
    let mut resource = ResourceInfo {
        address,
        size,
        destroyed: Truth(u32::from(destroyed)),
        ..ResourceInfo::default()
    };
    resource.name[..name.len()].copy_from_slice(name.as_bytes());
    resource
}

/// The structures are laid out as the SDK's headers lay them out at
/// eight-byte packing: every enumeration 32 bits, every boolean four
/// bytes, a resource's record 240 bytes with its name at 48.
#[test]
fn declares_the_headers_layouts() {
    assert_eq!(size_of::<Truth>(), 4);
    assert_eq!(size_of::<DeviceInfo>(), 12);
    assert_eq!(offset_of!(DeviceInfo, engine_reset), 8);
    assert_eq!(size_of::<PageFaultInfo>(), 32);
    assert_eq!(offset_of!(PageFaultInfo, fault), 8);
    assert_eq!(offset_of!(PageFaultInfo, client), 20);
    assert_eq!(offset_of!(PageFaultInfo, resources), 24);
    assert_eq!(size_of::<ResourceInfo>(), 240);
    assert_eq!(align_of::<ResourceInfo>(), 8);
    assert_eq!(offset_of!(ResourceInfo, format), 32);
    assert_eq!(offset_of!(ResourceInfo, resource), 40);
    assert_eq!(offset_of!(ResourceInfo, name), 48);
    assert_eq!(offset_of!(ResourceInfo, buffer_heap), 176);
    assert_eq!(offset_of!(ResourceInfo, destroyed), 192);
    assert_eq!(offset_of!(ResourceInfo, residency), 196);
    assert_eq!(offset_of!(ResourceInfo, ticks), 200);
    assert_eq!(offset_of!(ResourceInfo, created), 208);
    assert_eq!(offset_of!(ResourceInfo, evicted_at), 232);
    assert_eq!(size_of::<ShaderInfo>(), 24);
    assert_eq!(offset_of!(ShaderInfo, internal), 16);
    assert_eq!(offset_of!(ShaderInfo, kind), 20);
    assert_eq!(size_of::<abi::Identifier>(), 16);
    assert!(Truth(1).holds() && Truth(0x0101).holds() && !Truth(0x0100).holds());
}

/// The numbers are the headers': version 2.27, the results and their
/// failure bit, the flags asked for, the dump's states; each table of
/// words has a word for every member of its enumeration; the library's
/// functions are named once each.
#[test]
fn declares_the_headers_numbers() {
    assert_eq!(abi::API, 0x21B);
    assert!(!failed(abi::SUCCESS) && !failed(abi::NOT_AVAILABLE));
    assert!(failed(abi::FAIL) && failed(abi::FAIL_DISABLED));
    assert_eq!(abi::FAIL_DISABLED, 0xBAD0_0016);
    assert_eq!(abi::FAIL_ADAPTER, 0xBAD0_0003);
    assert_eq!(
        (abi::WATCH_DX, abi::DEFER_DEBUG_INFO),
        (0x1, 0x1),
        "watched Direct3D, debug information deferred"
    );
    assert_eq!(abi::RESOURCE_TRACKING | abi::SHADER_DEBUG_INFO, 0xA);
    assert_eq!(abi::ALL_INFO & !abi::SHADER_MAPPING_INFO, 0x3EFF);
    assert_eq!(
        [
            abi::NOT_STARTED,
            abi::COLLECTING,
            abi::COLLECTING_FAILED,
            abi::HANDING_OVER,
            abi::FINISHED,
            abi::STATUS_UNKNOWN
        ],
        [0, 1, 2, 3, 4, 5]
    );
    assert_eq!(STATES.len(), abi::DEVICE_STATES);
    assert_eq!(
        STATES[usize::try_from(abi::PAGE_FAULT).unwrap()],
        "a page fault"
    );
    assert_eq!(FAULTS.len(), abi::FAULT_TYPES);
    assert_eq!(ACCESSES.len(), abi::ACCESS_TYPES);
    assert_eq!(ENGINES[4], "a copy engine");
    assert_eq!(CLIENTS[9], "a texture processing cluster");
    assert_eq!(
        (STAGES[5], STAGES[6], STAGES[15]),
        ("pixel", "compute", "amplification")
    );
    let mut names = abi::EXPORTS.to_vec();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), abi::EXPORTS.len());
    assert!(
        abi::EXPORTS
            .iter()
            .all(|name| name.starts_with("GFSDK_Aftermath_"))
    );
    assert_eq!(
        said(abi::FAIL_ADAPTER),
        "not an NVIDIA card (result 0xbad00003)"
    );
    assert_eq!(said(0xBAD0_0005), "result 0xbad00005");
}

/// A dump is named by the process and the local moment, its decode and
/// the shaders' line tables beside it by the dump's stem and the tables'
/// identifier; the folder of the switch lies in Ravana's home unless it is
/// whole, and the library comes from the folder named or from the extras
/// `ravana get aftermath` fills.
#[test]
fn names_the_files_and_folders() {
    let at = Local {
        year: 2026,
        month: 12,
        day: 7,
        hour: 1,
        minute: 42,
        second: 33,
    };
    let dump = dump_name(4_120, Some(at));
    assert_eq!(dump, "ravana-4120-20261207_014233.nv-gpudmp");
    assert_eq!(
        Path::new(&dump).with_extension("json"),
        Path::new("ravana-4120-20261207_014233.json")
    );
    assert_eq!(dump_name(7, None), "ravana-7-00000000_000000.nv-gpudmp");
    assert_eq!(
        tables_name([0x1, 0x00ab_cdef]),
        "shader-0000000000000001-0000000000abcdef.nvdbg"
    );
    let home = Path::new(r"C:\Ravana home");
    assert_eq!(
        folder_of(Some(r"D:\dumps"), home),
        Some(PathBuf::from(r"D:\dumps"))
    );
    assert_eq!(folder_of(Some(" dumps "), home), Some(home.join("dumps")));
    assert_eq!(folder_of(Some("  "), home), None);
    assert_eq!(folder_of(None, home), None);
    assert_eq!(
        library_path(Some(r"D:\tools"), home),
        Path::new(r"D:\tools").join(LIBRARY)
    );
    assert_eq!(
        library_path(Some(" "), home),
        home.join(r"data\redist")
            .join(FETCHED)
            .join("GFSDK_Aftermath_Lib.x64.dll")
    );
    assert_eq!(FETCHED, "nvidia-aftermath-2026.3.0");
}

/// The wait ends when the dump is handed over, when the driver could not
/// collect it, when the driver names no fault in its notice, when the dump
/// is not whole in its collection's time, when its state is not said, and
/// for a driver that cannot say once a dump came; the waits the run uses
/// are 10 s and 30 s.
#[test]
fn waits_for_the_dump() {
    let quick = Bounds {
        notice: Duration::from_millis(20),
        collection: Duration::from_millis(20),
        poll: Duration::from_millis(1),
    };
    let scripted = |states: Vec<u32>| {
        let mut next = states.into_iter();
        let mut last = abi::NOT_STARTED;
        move || {
            last = next.next().unwrap_or(last);
            Ok::<u32, String>(last)
        }
    };
    let never = || false;
    let states = vec![
        abi::NOT_STARTED,
        abi::NOT_STARTED,
        abi::COLLECTING,
        abi::HANDING_OVER,
        abi::FINISHED,
    ];
    assert_eq!(wait(scripted(states), never, quick), Settled::Finished);
    assert_eq!(
        wait(
            scripted(vec![abi::COLLECTING, abi::COLLECTING_FAILED]),
            never,
            quick
        ),
        Settled::Failed
    );
    assert_eq!(wait(scripted(vec![]), never, quick), Settled::Unseen);
    assert_eq!(
        wait(scripted(vec![abi::COLLECTING]), never, quick),
        Settled::Unfinished(abi::COLLECTING)
    );
    assert_eq!(
        wait(|| Err(String::from("refused")), never, quick),
        Settled::Unsaid(String::from("refused"))
    );
    assert_eq!(
        wait(scripted(vec![abi::STATUS_UNKNOWN]), || true, quick),
        Settled::Finished
    );
    assert_eq!(
        wait(scripted(vec![abi::STATUS_UNKNOWN]), never, quick),
        Settled::Unseen
    );
    assert_eq!(
        (BOUNDS.notice.as_secs(), BOUNDS.collection.as_secs()),
        (10, 30)
    );
}

/// The report's line names the dump's files and the fault: its kind, the
/// address, the resources there by name, alive or destroyed, and the
/// shaders at work by the driver's hash, three of each and the rest
/// counted; without a dump it says why none came.
#[test]
fn tells_the_fault_in_one_line() {
    let fault = Fault {
        state: Some(abi::PAGE_FAULT),
        page: Some(PageFaultInfo {
            address: 0x3a1f_0040,
            fault: 1,
            access: 1,
            engine: 1,
            client: 9,
            resources: 2,
        }),
        resources: vec![
            resource("title buffer 0x1f0000", true, 65_536, 0x3a1f_0000),
            resource("", false, 4_096, 0x3a20_0000),
        ],
        shaders: vec![
            ShaderInfo {
                hash: 0x1a2b_3c4d_5e6f_7081,
                kind: 6,
                ..ShaderInfo::default()
            },
            ShaderInfo {
                hash: 0x0f,
                kind: 5,
                internal: Truth(1),
                ..ShaderInfo::default()
            },
        ],
    };
    let written = Written {
        dump: Ok(PathBuf::from(
            r"D:\dumps\ravana-4120-20261207_014233.nv-gpudmp",
        )),
        json: Some(PathBuf::from(r"D:\dumps\ravana-4120-20261207_014233.json")),
        fault: Ok(fault),
    };
    assert_eq!(
        line(&Settled::Finished, Some(&written), 2),
        "the card driver's dump (NVIDIA Aftermath) in D:\\dumps: \
         ravana-4120-20261207_014233.nv-gpudmp, its .json and 2 shaders' .nvdbg; \
         a page fault: an address translation error on a read at card address 0x3a1f0040 \
         by a texture processing cluster of the graphics engine, \
         in \"title buffer 0x1f0000\" (destroyed, 64.0 KiB at 0x3a1f0000), \
         an unnamed resource (alive, 4.0 KiB at 0x3a200000); \
         shaders at work: compute 0x1a2b3c4d5e6f7081, pixel 0x000000000000000f (the driver's)"
    );
    let hung = Written {
        json: None,
        fault: Ok(Fault {
            state: Some(1),
            shaders: vec![ShaderInfo::default(); 5],
            ..Fault::default()
        }),
        ..written.clone()
    };
    assert!(
        line(&Settled::Finished, Some(&hung), 1).ends_with(
            "_014233.nv-gpudmp and 1 shader's .nvdbg; the card's work ran past its time; \
             shaders at work: shader 0x0000000000000000, shader 0x0000000000000000, \
             shader 0x0000000000000000 and 2 more"
        ),
        "{}",
        line(&Settled::Finished, Some(&hung), 1)
    );
    assert_eq!(
        line(&Settled::Unseen, None, 0),
        "the card driver wrote no dump: it named no fault of the card within 10 s"
    );
    assert_eq!(
        line(&Settled::Failed, None, 0),
        "the card driver could not collect its dump of the fault"
    );
    assert_eq!(
        line(&Settled::Unwatched, None, 0),
        "the card driver wrote no dump: the card is not an NVIDIA card, whose driver alone writes them"
    );
    let unwritten = Written {
        dump: Err(String::from("access denied")),
        json: None,
        fault: Err(String::from("result 0xbad00004")),
    };
    assert_eq!(
        line(&Settled::Finished, Some(&unwritten), 0),
        "the card driver's dump could not be written: access denied; not decoded: result 0xbad00004"
    );
}

/// With the switch unset nothing is loaded: no library in the process,
/// crash dumps not turned on, the device asked for nothing, no wait at a
/// loss and no line in the report.
#[test]
fn loads_nothing_when_off() {
    if super::wanted() {
        return;
    }
    let home = scratch("off");
    super::enable(&home, None);
    assert!(super::ON.get().is_none());
    assert!(super::ENABLED.get().is_none());
    assert!(super::told().is_none());
    let started = std::time::Instant::now();
    super::settle();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(std::fs::read_dir(&home).unwrap().next().is_none());
    let _ = std::fs::remove_dir_all(&home);
    let name: Vec<u16> = LIBRARY.encode_utf16().chain([0]).collect();
    let loaded = unsafe {
        windows::Win32::System::LibraryLoader::GetModuleHandleW(windows::core::PCWSTR(
            name.as_ptr(),
        ))
    };
    assert!(loaded.is_err());
}

/// The whole path of [`library_child`], which [`takes_nvidias_library`]
/// runs in a process of its own.
const LIBRARY_CHILD: &str = "aftermath::tests::library_child";

/// [`library_child`] in a process of its own, as NVIDIA's library turns
/// crash dumps on for the whole process; run by hand, on an NVIDIA card:
/// `cargo test -p ravana-graphics takes_nvidias_library -- --ignored`. It
/// passes.
#[test]
#[ignore = "loads NVIDIA's library and turns its crash dumps on for the whole process"]
fn takes_nvidias_library() {
    crate::tests::in_own_process(LIBRARY_CHILD);
}

/// Run by [`takes_nvidias_library`] alone: NVIDIA's own library, from the
/// folder `RAVANA_AFTERMATH_PATH` names, turns crash dumps on, and the
/// card's device takes resource tracking and the shaders' debug
/// information; a resource named after is told the tracking, and no fault
/// is seen. In any other run nothing runs.
#[test]
fn library_child() {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
        D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COMMON,
        D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12CreateDevice, ID3D12Device, ID3D12Resource,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

    if !crate::tests::own_process(LIBRARY_CHILD) {
        return;
    }
    let folder = std::env::var("RAVANA_AFTERMATH_PATH").expect("RAVANA_AFTERMATH_PATH");
    let dumps = scratch("library");
    let library =
        super::turn_on(dumps.join("dumps"), &Path::new(&folder).join(LIBRARY), None).unwrap();
    let _ = super::ON.set(library);
    let mut device: Option<ID3D12Device> = None;
    unsafe {
        D3D12CreateDevice(
            None::<&windows::core::IUnknown>,
            D3D_FEATURE_LEVEL_12_0,
            &raw mut device,
        )
    }
    .unwrap();
    let device = device.unwrap();
    super::initialize(&device);
    assert!(super::INITIALISED.load(std::sync::atomic::Ordering::Acquire));
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: 65_536,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut buffer,
        )
    }
    .unwrap();
    let buffer = buffer.unwrap();
    let wide: Vec<u16> = "a buffer of the test".encode_utf16().chain([0]).collect();
    unsafe { buffer.SetName(windows::core::PCWSTR(wide.as_ptr())) }.unwrap();
    let on = super::ON.get().unwrap();
    assert_eq!(
        unsafe { (on.update)(windows::core::Interface::as_raw(&buffer)) },
        abi::SUCCESS
    );
    let mut state = abi::STATUS_UNKNOWN;
    assert_eq!(unsafe { (on.status)(&raw mut state) }, abi::SUCCESS);
    assert_eq!(state, abi::NOT_STARTED);
}
