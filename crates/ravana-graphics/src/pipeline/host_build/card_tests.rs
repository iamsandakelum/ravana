//! Spec 09 cases 15, 16, 18 and 19 on WARP and the card: a mesh pipeline
//! and a depth-bounds pipeline made twice through one library are loaded
//! the second time, and from the file a save writes in a library opened
//! after it; a library file the driver refuses starts an empty library; a
//! pipeline whose root signature holds static samplers goes around the
//! library. Every other pipeline made is kept, however quickly it was
//! made, and saves keep their intervals, spec 09 3.15.4 and 3.15.5. A host
//! pipeline's own hash worked out without making it is the one it is made
//! under. A quad-mask variant of a pipeline drawing depth alone takes
//! Ravana's mask stage and is made under a name of its own. A pipeline is
//! made from a shader whose container has left memory, read back from
//! where the book holds it. The programs come from the PC's shader
//! compiler; without one the tests check nothing.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, PoisonError};

use ravana_programs::cache::Cache;
use ravana_programs::dxil::container::Kind;
use ravana_programs::emit::binding::{HostWord, WordKind};
use ravana_programs::emit::program::Finished;
use ravana_programs::emit::quad_mask::position_row;
use ravana_programs::emit::samplers::StaticSampler;
use ravana_programs::emit::translate::HostProgram;
use ravana_programs::picked::Stores;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};
use windows::core::BOOL;

use super::{Assembly, HostPipeline, Shape, assemble, assembly_key, meshes};
use crate::host::Host;
use crate::pipeline::library::{Counts, Library};
use crate::pipeline::record::Record;
use crate::pipeline::state::GraphicsState;
use crate::pipeline::translation::{Translation, mask_stage};
use crate::pipeline::{Shader, book, intern};

/// A mesh program drawing one triangle over the whole target.
const MESH: &str = r#"
struct Corner { float4 position : SV_Position; };
[outputtopology("triangle")]
[numthreads(1, 1, 1)]
void main(out vertices Corner corners[3], out indices uint3 triangles[1]) {
    SetMeshOutputCounts(3, 1);
    corners[0].position = float4(-1, -1, 0.5, 1);
    corners[1].position = float4(-1, 3, 0.5, 1);
    corners[2].position = float4(3, -1, 0.5, 1);
    triangles[0] = uint3(0, 1, 2);
}
"#;

/// A vertex program drawing one triangle over the whole target.
const VERTEX: &str = r"
float4 main(uint id : SV_VertexID) : SV_Position {
    float2 corner = float2((id << 1) & 2, id & 2);
    return float4(corner * float2(2, -2) + float2(-1, 1), 0.5, 1);
}
";

/// A pixel program writing white.
const PIXEL: &str = r"
float4 main() : SV_Target { return float4(1, 1, 1, 1); }
";

/// A compute program that writes nothing.
const COMPUTE: &str = r"
[numthreads(1, 1, 1)]
void main() {}
";

/// The program `source` compiled for `profile` by the PC's shader
/// compiler; none without one.
pub(crate) fn compiled(source: &str, profile: &str) -> Option<Vec<u8>> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let compiler = ravana_d3d::pc_compiler()?;
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder =
        std::env::temp_dir().join(format!("ravana-host-build-{}-{number}", std::process::id()));
    std::fs::create_dir_all(&folder).ok()?;
    let input = folder.join("program.hlsl");
    let output = folder.join("program.dxil");
    std::fs::write(&input, source).ok()?;
    let ran = Command::new(compiler)
        .args(["-T", profile, "-E", "main", "-Fo"])
        .arg(&output)
        .arg(&input)
        .output()
        .ok()?;
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    let program = std::fs::read(&output).ok();
    let _ = std::fs::remove_dir_all(&folder);
    program
}

/// The translation a program of `kind` whose PC container is `container`
/// would have, with `samplers` static samplers it does not read.
fn translation(kind: Kind, container: Vec<u8>, samplers: usize) -> Arc<Translation> {
    Arc::new(Translation::held_whole(
        program(kind, container, samplers),
        Stores::default(),
        [0; 3],
        Vec::new(),
    ))
}

/// A program of `kind` whose PC container is `container`, with `samplers`
/// static samplers it does not read.
fn program(kind: Kind, container: Vec<u8>, samplers: usize) -> HostProgram {
    let sampler = StaticSampler::decode([0, 0, 0x0110_0000, 0], false);
    HostProgram {
        kind,
        finished: Finished {
            container,
            user_dwords: 0,
            samplers: u32::try_from(samplers).unwrap_or(0),
            comparisons: 0,
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            structures: Vec::new(),
            copies: Vec::new(),
            wave_size: None,
            inexact: Vec::new(),
            ordered: Vec::new(),
        },
        user_words: Vec::new(),
        sampler_words: Vec::new(),
        static_samplers: vec![sampler; samplers],
        views: Vec::new(),
        structures: Vec::new(),
        lift: None,
        listed: Vec::new(),
        list_reads: Some(Vec::new()),
        record_reads: Vec::new(),
        image_reads: Vec::new(),
        effects: None,
    }
}

/// Hosts on WARP and on the card when there is one.
fn hosts() -> Vec<Host> {
    let factory: Option<IDXGIFactory4> =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok();
    let warp: Option<IDXGIAdapter1> =
        factory.and_then(|factory| unsafe { factory.EnumWarpAdapter() }.ok());
    let card = crate::adapter::chosen().map(|card| card.adapter);
    [warp, card]
        .into_iter()
        .flatten()
        .filter_map(|adapter| Host::on(Some(&adapter)).ok())
        .collect()
}

/// A library of `host` in `folder`.
fn library(host: &Host, folder: &std::path::Path) -> Library {
    Library::open(host.device(), folder, false).unwrap()
}

/// A folder of this test's own under the system's temporary folder.
fn folder(label: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "ravana-pipelines-{label}-{}-{number}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    path
}

/// The pipeline `assembly` makes on `host` through `library`.
fn made(assembly: &Assembly<'_>, host: &Host, library: &Library) -> HostPipeline {
    assemble(assembly, host.device(), host.depth_bounds(), Some(library)).unwrap()
}

/// What `library` did, its file's bytes left out.
fn counted(library: &Library) -> (u64, u64, u64) {
    let Counts {
        loaded,
        made,
        added,
        bytes: _,
    } = library.counts();
    (loaded, made, added)
}

/// Spec 09 cases 15 and 19: a mesh pipeline made twice comes from the
/// library the second time, and from the saved file in a library opened
/// after it, whose folder held a file the driver refused.
#[test]
fn mesh_pipelines_come_from_the_library() {
    let (Some(mesh), Some(pixel)) = (compiled(MESH, "ms_6_6"), compiled(PIXEL, "ps_6_6")) else {
        return;
    };
    let mut state = GraphicsState {
        target_count: 1,
        targets: [28, 0, 0, 0, 0, 0, 0, 0],
        topology: 3,
        ..GraphicsState::default()
    };
    state.depth.DepthEnable = BOOL(0);
    let assembly = Assembly::of(
        Shape::Mesh,
        vec![
            (
                intern("mesh", &[0x51; 32]),
                translation(Kind::Mesh, mesh, 0),
            ),
            (
                intern("pixel", &[0x52; 32]),
                translation(Kind::Pixel, pixel, 0),
            ),
        ],
        Some(&state),
    );
    let hosts = hosts();
    assert!(!hosts.is_empty());
    for host in hosts.iter().filter(|host| meshes(host.device())) {
        let place = folder("mesh");
        std::fs::create_dir_all(&place).unwrap();
        std::fs::write(place.join("1.bin"), [7_u8; 64]).unwrap();
        let first = library(host, &place);
        let made_first = made(&assembly, host, &first);
        assert!(made_first.mesh && !made_first.compute);
        assert_eq!(
            assembly_key(&assembly, host.device(), host.depth_bounds()),
            Ok(made_first.key.clone())
        );
        assert_eq!(counted(&first), (0, 1, 1));
        let _ = made(&assembly, host, &first);
        assert_eq!(counted(&first), (1, 1, 1));
        assert!(first.save(true));
        drop(first);
        assert!(place.join("2.bin").is_file());
        let second = library(host, &place);
        let _ = made(&assembly, host, &second);
        assert_eq!(counted(&second), (1, 0, 0));
        drop(second);
        let _ = std::fs::remove_dir_all(&place);
    }
}

/// Spec 09 case 16: a pipeline testing depth bounds made twice comes from
/// the library the second time.
#[test]
fn depth_bounds_pipelines_come_from_the_library() {
    let (Some(vertex), Some(pixel)) = (compiled(VERTEX, "vs_6_6"), compiled(PIXEL, "ps_6_6"))
    else {
        return;
    };
    let mut state = GraphicsState {
        target_count: 1,
        targets: [61, 0, 0, 0, 0, 0, 0, 0],
        topology: 3,
        depth_format: 40,
        ..GraphicsState::default()
    };
    state.depth.DepthEnable = BOOL(0);
    state.depth.DepthBoundsTestEnable = BOOL(1);
    let assembly = Assembly::of(
        Shape::Vertex,
        vec![
            (
                intern("vertex", &[0x61; 32]),
                translation(Kind::Vertex, vertex, 0),
            ),
            (
                intern("pixel", &[0x62; 32]),
                translation(Kind::Pixel, pixel, 0),
            ),
        ],
        Some(&state),
    );
    let hosts = hosts();
    assert!(!hosts.is_empty());
    for host in hosts {
        let place = folder("bounds");
        let kept = library(&host, &place);
        let first = made(&assembly, &host, &kept);
        assert!(!first.mesh && !first.compute && first.inputs.is_empty());
        assert_eq!(
            assembly_key(&assembly, host.device(), host.depth_bounds()),
            Ok(first.key.clone())
        );
        let _ = made(&assembly, &host, &kept);
        assert_eq!(counted(&kept), (1, 1, 1));
        drop(kept);
        let _ = std::fs::remove_dir_all(&place);
    }
}

/// Spec 09 3.15.3 to 3.15.5: two pipelines made in well under 100 ms are
/// both kept; a save goes ahead at its first try and writes nothing again
/// within its interval however much was added, while the save at a run's
/// end writes at once and then has nothing left to write; a worker's first
/// save for busy times only starts its clock; a library opened after loads
/// both.
#[test]
fn every_pipeline_is_kept_and_saves_wait() {
    let (Some(vertex), Some(pixel)) = (compiled(VERTEX, "vs_6_6"), compiled(PIXEL, "ps_6_6"))
    else {
        return;
    };
    let state = |format: u32| {
        let mut state = GraphicsState {
            target_count: 1,
            targets: [format, 0, 0, 0, 0, 0, 0, 0],
            topology: 3,
            ..GraphicsState::default()
        };
        state.depth.DepthEnable = BOOL(0);
        state
    };
    let (first, second) = (state(28), state(10));
    let stages = || {
        vec![
            (
                intern("vertex", &[0x81; 32]),
                translation(Kind::Vertex, vertex.clone(), 0),
            ),
            (
                intern("pixel", &[0x82; 32]),
                translation(Kind::Pixel, pixel.clone(), 0),
            ),
        ]
    };
    let assembly = |state| Assembly::of(Shape::Vertex, stages(), Some(state));
    let hosts = hosts();
    assert!(!hosts.is_empty());
    for host in hosts {
        let place = folder("saves");
        let kept = library(&host, &place);
        let _ = made(&assembly(&first), &host, &kept);
        assert_eq!(counted(&kept), (0, 1, 1));
        assert!(!kept.save_while_queued());
        assert!(kept.save(false));
        let _ = made(&assembly(&second), &host, &kept);
        assert_eq!(counted(&kept), (0, 2, 2));
        assert!(!kept.save(false));
        assert!(!kept.save_while_queued());
        assert!(kept.save(true));
        assert!(!kept.save(true));
        drop(kept);
        let again = library(&host, &place);
        let _ = made(&assembly(&first), &host, &again);
        let _ = made(&assembly(&second), &host, &again);
        assert_eq!(counted(&again), (2, 0, 0));
        drop(again);
        let _ = std::fs::remove_dir_all(&place);
    }
}

/// T8 F2's compaction: a library made again keeps only what is made while
/// it is: of two pipelines kept, the one made again is loaded from the
/// library kept before and kept in the new one, whose save holds it alone,
/// so a library opened after loads it and makes the other afresh; one
/// loaded twice is kept once.
#[test]
fn a_library_made_again_keeps_only_what_is_made() {
    let (Some(vertex), Some(pixel)) = (compiled(VERTEX, "vs_6_6"), compiled(PIXEL, "ps_6_6"))
    else {
        return;
    };
    let state = |format: u32| {
        let mut state = GraphicsState {
            target_count: 1,
            targets: [format, 0, 0, 0, 0, 0, 0, 0],
            topology: 3,
            ..GraphicsState::default()
        };
        state.depth.DepthEnable = BOOL(0);
        state
    };
    let (first, second) = (state(28), state(10));
    let stages = || {
        vec![
            (
                intern("vertex", &[0x91; 32]),
                translation(Kind::Vertex, vertex.clone(), 0),
            ),
            (
                intern("pixel", &[0x92; 32]),
                translation(Kind::Pixel, pixel.clone(), 0),
            ),
        ]
    };
    let assembly = |state| Assembly::of(Shape::Vertex, stages(), Some(state));
    let hosts = hosts();
    assert!(!hosts.is_empty());
    for host in hosts {
        let place = folder("again");
        let kept = library(&host, &place);
        let _ = made(&assembly(&first), &host, &kept);
        let _ = made(&assembly(&second), &host, &kept);
        assert_eq!(counted(&kept), (0, 2, 2));
        assert!(kept.save(true));
        drop(kept);
        let again = Library::open(host.device(), &place, true).unwrap();
        let _ = made(&assembly(&first), &host, &again);
        assert_eq!(counted(&again), (1, 0, 1));
        let _ = made(&assembly(&first), &host, &again);
        assert_eq!(counted(&again), (2, 0, 1));
        assert!(again.save(true));
        drop(again);
        let after = library(&host, &place);
        let _ = made(&assembly(&first), &host, &after);
        assert_eq!(counted(&after), (1, 0, 0));
        let _ = made(&assembly(&second), &host, &after);
        assert_eq!(counted(&after), (1, 1, 1));
        drop(after);
        let _ = std::fs::remove_dir_all(&place);
    }
}

/// Spec 09 case 18: a pipeline whose root signature holds static samplers
/// is made each time and never kept.
#[test]
fn static_samplers_go_around_the_library() {
    let (Some(vertex), Some(pixel)) = (compiled(VERTEX, "vs_6_6"), compiled(PIXEL, "ps_6_6"))
    else {
        return;
    };
    let mut state = GraphicsState {
        target_count: 1,
        targets: [28, 0, 0, 0, 0, 0, 0, 0],
        topology: 3,
        ..GraphicsState::default()
    };
    state.depth.DepthEnable = BOOL(0);
    let assembly = Assembly::of(
        Shape::Vertex,
        vec![
            (
                intern("vertex", &[0x71; 32]),
                translation(Kind::Vertex, vertex, 0),
            ),
            (
                intern("pixel", &[0x72; 32]),
                translation(Kind::Pixel, pixel, 2),
            ),
        ],
        Some(&state),
    );
    let hosts = hosts();
    assert!(!hosts.is_empty());
    for host in hosts {
        let place = folder("samplers");
        let kept = library(&host, &place);
        let _ = made(&assembly, &host, &kept);
        let _ = made(&assembly, &host, &kept);
        assert_eq!(counted(&kept), (0, 2, 0));
        drop(kept);
        let _ = std::fs::remove_dir_all(&place);
    }
}

/// A quad-mask variant of a pipeline drawing depth alone takes Ravana's
/// mask stage for the row its vertex program writes its position in, 0
/// here, with every sample written: on WARP and the card it is made as the
/// plain pipeline is, under a name of its own, its pixel stage reading the
/// quad-mask word, and the host's zero word too where the run's pixel
/// programs hide their rows from the driver.
#[test]
fn quad_mask_variants_take_the_mask_stage() {
    let Some(vertex) = compiled(VERTEX, "vs_6_6") else {
        return;
    };
    assert_eq!(position_row(&vertex), Some(0));
    let mut plain_state = GraphicsState {
        topology: 3,
        depth_format: 40,
        ..GraphicsState::default()
    };
    plain_state.sample_mask = 1;
    let masked_state = GraphicsState {
        sample_mask: u32::MAX,
        ..plain_state.clone()
    };
    let first = (
        intern("vertex", &[0x91; 32]),
        translation(Kind::Vertex, vertex, 0),
    );
    let stage = mask_stage(0);
    let stage_made = crate::pipeline::translation::of(&stage).clone().unwrap();
    let plain = Assembly::of(Shape::Vertex, vec![first.clone()], Some(&plain_state));
    let masked = Assembly::of(
        Shape::Vertex,
        vec![first, (Arc::clone(&stage), stage_made)],
        Some(&masked_state),
    );
    let hosts = hosts();
    assert!(!hosts.is_empty());
    for host in hosts {
        let place = folder("masked");
        let kept = library(&host, &place);
        let plain_made = made(&plain, &host, &kept);
        let masked_made = made(&masked, &host, &kept);
        assert_ne!(plain_made.key, masked_made.key);
        assert_eq!(masked_made.stages.len(), 2);
        let words = &masked_made.stages[1].translation.program.user_words;
        assert_eq!(words[0].kind, WordKind::Host(HostWord::QuadMask));
        let hides = crate::pipeline::translation::translator()
            .is_some_and(crate::pipeline::translation::Translator::hides_pixel_rows);
        assert_eq!(words.len(), if hides { 2 } else { 1 });
        if hides {
            assert_eq!(words[1].kind, WordKind::Host(HostWord::Zero));
        }
        drop(kept);
        let _ = std::fs::remove_dir_all(&place);
    }
}

/// A pipeline is made from a shader whose container has left memory: the
/// container is read back from where the book holds it, the translation
/// kept in the cache under it is taken from the bytes read back, the
/// pipeline is made from that, and the container stays out of memory.
#[test]
fn a_pipeline_is_made_from_a_container_let_go() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (Some(_), Some(code), Some(translator), Some(root)) = (
        crate::host::host(),
        compiled(COMPUTE, "cs_6_0"),
        crate::pipeline::translation::translator(),
        crate::pipeline::translation::cache_root(),
    ) else {
        return;
    };
    let container: Vec<u8> = b"a container its translation is kept for, let go "
        .iter()
        .copied()
        .chain(std::process::id().to_le_bytes())
        .collect();
    let program = program(Kind::Compute, code, 0);
    Cache::open(&root, translator.fingerprint())
        .unwrap()
        .store(&container, &Ok(program))
        .unwrap();
    let shader = Arc::new(Shader::new(
        "compute",
        String::from("1e7900c0a1a10ad5"),
        &container,
    ));
    let place = folder("let-go");
    std::fs::create_dir_all(&place).unwrap();
    let file = place.join(book::SHADERS);
    std::fs::write(&file, &container).unwrap();
    book::lies_at(
        &file,
        shader.hash,
        0,
        u32::try_from(container.len()).unwrap(),
    );
    assert!(shader.let_go());
    let record = Record::new(vec![Arc::clone(&shader)], None);
    let made = super::make(&record);
    assert!(made.is_ok(), "{:?}", made.err());
    assert!(!shader.holds());
    assert!(crate::pipeline::translation::of(&shader).is_ok());
    let _ = std::fs::remove_dir_all(&place);
}
