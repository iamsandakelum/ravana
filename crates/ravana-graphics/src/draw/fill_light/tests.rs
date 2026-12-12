//! Spec 09 3.19's fill light, its decisions: its switches read, its
//! programs known by name, what it gives after each program, the
//! reflections' layers, the counts of what came after each program, where
//! it finds its image and depth and whether they suit, its passes' groups
//! and constants, and the model of one bounce of the game's own light.

use ravana_programs::native::{Binding, ResourceKind, RootKind};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_DIMENSION_TEXTURE3D,
};

use super::find::{
    Depth, GATHERED, Hit, Place, Shape, depth_32, depth_like, kept_shape, largest_depth,
    light_place, raw_bytes, reflections_depth, shown_address, stencil_plane, suits, twice,
};
use super::passes::{
    GAME_LENS, GRID_BYTES, KEPT_FRAMES, KeptDepths, Lens, MODE_ABOVE, MODE_ALPHA, MODE_CAMERA,
    MODE_CONES, MODE_COVER, MODE_FAR, MODE_HELD, MODE_HOLD_SETTLE, MODE_KEPT, MODE_OPEN,
    MODE_ORIGIN, MODE_ROOFS, MODE_ROOM, MODE_SEEN, MODE_SHADE, MODE_SKY, MODE_SMOOTH, MODE_STEADY,
    MODE_THIN, Passes, Rays, Step, TILE_BYTES, constants, kept_bytes, lens_from, rows_half_height,
    steps, trimmed,
};
use super::{ALPHA_LAYER_RAYS, SHADE_UNSET, filled_by, read_shade, rows_described};
use super::{
    Amount, FLOOR_MOST, Gloss, Known, Left, Marks, OPAQUE_LAYER, PARTICLES_UNSET, Program,
    Reflected, Settings, Targets, counted, haze_ceiling, layer, layer_names, looks,
    particles_ceiling, plan, program_among, read_amount, read_creases, read_floor, read_haze,
    read_reflected, under_fallback,
};
use crate::descriptor::view::TitleView;
use crate::list::state::Root;
use crate::pipeline::left_out::{Named, fnv1a};

/// `name` as the fill light knows a program.
fn named(name: &[u8]) -> Named {
    Named {
        length: name.len(),
        hash: fnv1a(name),
    }
}

/// Names of test programs standing for the title's.
fn known() -> Known {
    Known {
        gather: named(b"CS_Probe_Gather_"),
        diffuse: named(b"CS_Probe_Diffuse_Mix"),
        emitted: named(b"CS_Surface_Glow"),
        haze: named(b"CS_Fog_Light_Add"),
        reflections: named(b"CS_RayMiss_"),
        pre_pass: named(b"CS_Mirror_Prepare_Solid"),
        particles: named(b"CS_Glass_Light_Blur"),
    }
}

/// Settings asking for `amount` and `reflected`, the haze held under 1.5
/// times the light around as `RAVANA_AMBIENT_AIR=1.5` asks, the rest as the
/// launcher leaves them.
fn asking(amount: Amount, reflected: Option<Reflected>) -> Settings {
    Settings {
        amount,
        reflected,
        haze: 1.5,
        particles: 0.0,
        creases: [1.0, 0.6],
        floor: 0.0,
        own_only: false,
        alpha_too: true,
        gloss: Gloss::UNSET,
        sky_seen: true,
        game_cones: true,
        sky_far: true,
        sky_steady: true,
        cover: true,
        hold_settle: true,
        gather: true,
        smooth: true,
        thin: true,
        open: true,
        split: true,
        roofs: true,
    }
}

/// A 2D texture's shape of `format`, `width` by `height`.
fn flat(format: u32, width: u64, height: u32) -> Shape {
    Shape {
        dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D.0,
        width,
        height,
        layers: 1,
        format,
    }
}

/// Spec 09 case 29: the amount reads a share, `constant:` and a level, or
/// off for nothing, zero, below zero and what is no finite number.
#[test]
fn reads_the_amount() {
    assert_eq!(read_amount(""), Amount::Off);
    assert_eq!(read_amount("off"), Amount::Off);
    assert_eq!(read_amount("0"), Amount::Off);
    assert_eq!(read_amount("-0.3"), Amount::Off);
    assert_eq!(read_amount(" 1.25 "), Amount::Estimate(1.25));
    assert_eq!(read_amount("constant: 0.35"), Amount::Even(0.35));
    assert_eq!(read_amount("constant:inf"), Amount::Off);
    assert_eq!(read_amount("constant:"), Amount::Off);
}

/// Spec 09 case 30: reflections take a share above zero and a sky cut to 0
/// to 1, 0 when it is missing or no number; no share asks nothing.
#[test]
fn reads_the_reflections() {
    assert_eq!(read_reflected(""), None);
    assert_eq!(read_reflected("0"), None);
    assert_eq!(read_reflected("half"), None);
    assert_eq!(
        read_reflected("2"),
        Some(Reflected {
            share: 2.0,
            sky: 0.0
        })
    );
    assert_eq!(
        read_reflected(" 0.7 , 0.4 "),
        Some(Reflected {
            share: 0.7,
            sky: 0.4
        })
    );
    assert_eq!(read_reflected("0.7,9").map(|asked| asked.sky), Some(1.0));
    assert_eq!(read_reflected("0.7,-1").map(|asked| asked.sky), Some(0.0));
    assert_eq!(read_reflected("0.7,some").map(|asked| asked.sky), Some(0.0));
}

/// The haze takes a ceiling above zero or none, none where the switch is
/// unset; the creases keep 1 and 0.6 metres where a part is missing or no
/// number.
#[test]
fn reads_haze_and_creases() {
    assert!(haze_ceiling(None).abs() < f32::EPSILON);
    assert!((haze_ceiling(Some("1.5")) - 1.5).abs() < f32::EPSILON);
    assert!((read_haze("2.5") - 2.5).abs() < f32::EPSILON);
    assert!(read_haze("-1").abs() < f32::EPSILON);
    assert!(read_haze("nan").abs() < f32::EPSILON);
    assert_eq!(read_creases(""), [1.0, 0.6]);
    assert_eq!(read_creases("1.5"), [1.5, 0.6]);
    assert_eq!(read_creases("0, 2"), [0.0, 2.0]);
    assert_eq!(read_creases("strong,0.9"), [1.0, 0.9]);
}

/// The particles' light is held under twice the room's level where the
/// switch is unset, under the multiple it gives, and left as the game lit
/// it for `0`, anything at or below zero and what is no number.
#[test]
fn reads_the_particles_ceiling() {
    assert!((particles_ceiling(None) - PARTICLES_UNSET).abs() < f32::EPSILON);
    assert!((PARTICLES_UNSET - 2.0).abs() < f32::EPSILON);
    assert!((particles_ceiling(Some(" 3.5 ")) - 3.5).abs() < f32::EPSILON);
    for off in ["0", "-1", "off", "", "inf"] {
        assert!(particles_ceiling(Some(off)).abs() < f32::EPSILON, "{off}");
    }
}

/// Spec 09 case 31: programs are known by the first name a container holds
/// in the order the diffuse resolve, the keeper, the haze pass and the
/// reflections' pre-pass, whose name begins its variants' names; the
/// reflections' name counts only followed by eight hex digits and `_`, not
/// inside a longer name nor cut short by the container's end.
#[test]
fn knows_programs_by_name() {
    let known = known();
    let of = |container: &[u8]| program_among(container, &known);
    assert_eq!(
        of(b"..CS_Probe_Diffuse_Mix_0a1b2c3d_Main.."),
        Some(Program::Diffuse)
    );
    assert_eq!(
        of(b"CS_Surface_Glow\0CS_Probe_Diffuse_Mix"),
        Some(Program::Diffuse)
    );
    assert_eq!(of(b"..CS_Surface_Glow_77aa.."), Some(Program::Emitted));
    assert_eq!(of(b"CS_Fog_Light_Add"), Some(Program::Haze));
    assert_eq!(
        of(b"..CS_Mirror_Prepare_Solid_Screen_1a2b3c4d_Main.."),
        Some(Program::PrePass)
    );
    assert_eq!(
        of(b"..CS_Mirror_Prepare_Solid_1a2b3c4d_Main.."),
        Some(Program::PrePass)
    );
    assert_eq!(of(b"..CS_Mirror_Prepare_Glass_1a2b3c4d_.."), None);
    assert_eq!(
        of(b"..CS_Glass_Light_Blur_5e6f7a8b_Main.."),
        Some(Program::Particles)
    );
    assert_eq!(
        of(b"..CS_RayMiss_9f8e7d6c_Main.."),
        Some(Program::Reflections)
    );
    assert_eq!(of(b"..CS_RayMiss_Cloud_9f8e7d6c_Main.."), None);
    assert_eq!(of(b"..CS_Other_RayMiss_9f8e7d6c_.."), None);
    assert_eq!(of(b"..CS_RayMiss_9f8e7d6c"), None);
    assert_eq!(of(b"..CS_RayMiss_9f8e7d6x_.."), None);
    assert_eq!(of(b"CS_Probe_Diffuse"), None);
    assert_eq!(
        of(b"..CS_Probe_Gather_0_1_1_0_a1d0fa7d_Main.."),
        Some(Program::Gather)
    );
    assert_eq!(of(b"..CS_Probe_Gather_1_1_1_1_.."), Some(Program::Gather));
    assert_eq!(of(b"..CS_Probe_Gather_Alpha_0_1_1_0_.."), None);
    assert_eq!(of(b"..CS_Probe_Gather_0_1_1x0_.."), None);
    assert_eq!(of(b"..CS_Probe_Gather_0_1_1_0"), None);
    assert_eq!(
        of(b"CS_Probe_Gather_0_0_0_0_\0CS_Probe_Diffuse_Mix"),
        Some(Program::Diffuse)
    );
}

/// The gather's name as the title's containers hold it is known by its
/// length and hash, and a gather's containers are told from the resolve's.
#[test]
fn knows_the_gather() {
    assert_eq!(super::TITLE.gather, named(b"CS_FinalGather_"));
    assert_eq!(
        super::program(b"..CS_FinalGather_0_1_1_0_a1d0fa7d_Wrapped.."),
        Some(Program::Gather)
    );
    assert_eq!(
        super::program(b"..CS_ScreenProbes_TemporalResolve_ReflectiveCaustics_a911b49c.."),
        Some(Program::Diffuse)
    );
    assert_eq!(super::program(b"..CS_FinalGather_Debug.."), None);
}

/// Spec 09 case 32: names hash by FNV-1a 64 from its offset basis.
#[test]
fn names_hash_by_fnv1a() {
    assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(fnv1a(b"CS_Surface_Glow"), 0xb746_d88b_d1e9_3801);
    assert_eq!(known().haze.hash, 0xc072_f1d6_97b9_6147);
}

/// After the reflections their share and sky, after the keeper a sample
/// even when only reflections ask, after the rest the amount; nothing is
/// given unasked, no estimate before a frame's light is sampled, and the
/// haze is left without a ceiling or under an even light.
#[test]
fn plans_what_each_program_gets() {
    let mirrors = Some(Reflected {
        share: 0.9,
        sky: 0.25,
    });
    let estimate = asking(Amount::Estimate(0.6), mirrors);
    assert_eq!(plan(Program::Diffuse, &estimate, true), Ok((0.6, 0.0)));
    assert_eq!(plan(Program::Reflections, &estimate, true), Ok((0.9, 0.25)));
    assert_eq!(plan(Program::Emitted, &estimate, false), Ok((0.6, 0.0)));
    assert_eq!(plan(Program::Diffuse, &estimate, false), Err(Left::Early));
    assert_eq!(
        plan(Program::Reflections, &estimate, false),
        Err(Left::Early)
    );
    assert_eq!(plan(Program::Haze, &estimate, true), Ok((0.6, 0.0)));
    let only_mirrors = asking(Amount::Off, mirrors);
    assert_eq!(plan(Program::Emitted, &only_mirrors, true), Ok((0.0, 0.0)));
    assert_eq!(
        plan(Program::Diffuse, &only_mirrors, true),
        Err(Left::Unasked)
    );
    assert_eq!(plan(Program::Haze, &only_mirrors, true), Err(Left::Unasked));
    let even = asking(Amount::Even(0.3), None);
    assert_eq!(plan(Program::Diffuse, &even, false), Ok((0.0, 0.3)));
    assert_eq!(plan(Program::Haze, &even, true), Err(Left::Haze));
    assert_eq!(plan(Program::Reflections, &even, true), Err(Left::Unasked));
    let no_haze = Settings {
        haze: 0.0,
        ..estimate
    };
    assert_eq!(plan(Program::Haze, &no_haze, true), Err(Left::Haze));
    let unset = Settings {
        haze: haze_ceiling(None),
        ..estimate
    };
    assert_eq!(plan(Program::Haze, &unset, true), Err(Left::Haze));
    let nothing = asking(Amount::Off, None);
    assert!(!nothing.asked() && estimate.asked() && only_mirrors.asked());
    assert_eq!(plan(Program::Emitted, &nothing, true), Err(Left::Unasked));
    assert_eq!(plan(Program::PrePass, &only_mirrors, false), Ok((0.0, 0.0)));
    assert_eq!(
        plan(Program::Particles, &estimate, true),
        Err(Left::Unasked)
    );
    assert_eq!(plan(Program::PrePass, &estimate, true), Ok((0.0, 0.0)));
    assert_eq!(
        plan(Program::PrePass, &asking(Amount::Estimate(0.6), None), true),
        Err(Left::Unasked)
    );
}

/// The particles' ceiling runs beside light for dark areas or reflections
/// and asks for nothing on its own: with dark areas off and no reflections
/// asked the fill light does nothing, the keeper samples nothing and the
/// particles' light is left, a floor asked for or not; beside reflections
/// alone or the estimate it is held once a frame's light is sampled.
#[test]
fn the_particles_ceiling_asks_for_nothing_alone() {
    let mirrors = Some(Reflected {
        share: 1.0,
        sky: 0.0,
    });
    let only_particles = Settings {
        particles: 2.0,
        ..asking(Amount::Off, None)
    };
    assert!(!only_particles.asked());
    for program in Program::ALL {
        assert_eq!(
            plan(program, &only_particles, true),
            Err(Left::Unasked),
            "{program:?}"
        );
    }
    let with_floor = Settings {
        floor: 0.2,
        ..only_particles
    };
    assert!(with_floor.asked());
    assert_eq!(
        plan(Program::Particles, &with_floor, true),
        Err(Left::Unasked)
    );
    assert_eq!(
        plan(Program::Emitted, &with_floor, true),
        Err(Left::Unasked)
    );
    for beside in [
        Settings {
            particles: 2.0,
            ..asking(Amount::Off, mirrors)
        },
        Settings {
            particles: 2.0,
            ..asking(Amount::Estimate(0.8), None)
        },
    ] {
        assert!(beside.asked());
        assert!(plan(Program::Emitted, &beside, false).is_ok());
        assert_eq!(plan(Program::Particles, &beside, true), Ok((2.0, 0.0)));
        assert_eq!(plan(Program::Particles, &beside, false), Err(Left::Early));
    }
}

/// With light for dark areas asked and reflections left to the game, as
/// `RAVANA_AMBIENT_SPECULAR=0` leaves them, the reflections' and their
/// pre-pass's tables are not looked in, so no depth of theirs is sought or
/// said, nor the haze's without a ceiling; the reflections asked for are
/// looked in before a frame's light is sampled too, so what they lack is
/// told, and so are the programs given light.
#[test]
fn programs_nothing_is_asked_of_are_not_looked_in() {
    let mirrors = Some(Reflected {
        share: 1.0,
        sky: 0.0,
    });
    let unmirrored = asking(Amount::Estimate(0.8), None);
    for program in [Program::Reflections, Program::PrePass] {
        assert!(
            !looks(plan(program, &unmirrored, true)),
            "{program:?} looked in"
        );
    }
    let no_haze = Settings {
        haze: 0.0,
        ..unmirrored
    };
    assert!(!looks(plan(Program::Haze, &no_haze, true)));
    for program in [Program::Diffuse, Program::Emitted] {
        assert!(looks(plan(program, &unmirrored, true)), "{program:?}");
    }
    let mirrored = asking(Amount::Estimate(0.8), mirrors);
    assert!(looks(plan(Program::Reflections, &mirrored, false)));
    assert!(looks(plan(Program::Reflections, &mirrored, true)));
}

/// The floor reads a finite level above zero, no higher than the most,
/// else none; with a floor the resolve is lifted to it with no estimate
/// while none is asked or no frame's light is sampled, the estimate's
/// share once one is; the other programs are planned as without; and the
/// floor is kept only while the title's structures are not built on the
/// host.
#[test]
fn plans_the_floor() {
    assert!((read_floor(" 0.25 ") - 0.25).abs() < 1e-6);
    assert!((read_floor("9") - FLOOR_MOST).abs() < 1e-6);
    for none in ["", "0", "-1", "off", "nan", "inf"] {
        assert!(read_floor(none).abs() < 1e-6, "{none}");
    }
    let floor_only = Settings {
        floor: 0.2,
        ..asking(Amount::Off, None)
    };
    assert!(floor_only.asked());
    assert_eq!(plan(Program::Diffuse, &floor_only, false), Ok((0.0, 0.0)));
    assert_eq!(plan(Program::Diffuse, &floor_only, true), Ok((0.0, 0.0)));
    assert_eq!(
        plan(Program::Emitted, &floor_only, true),
        Err(Left::Unasked)
    );
    assert_eq!(plan(Program::Haze, &floor_only, true), Err(Left::Unasked));
    let under_estimate = Settings {
        floor: 0.2,
        ..asking(Amount::Estimate(0.8), None)
    };
    assert_eq!(
        plan(Program::Diffuse, &under_estimate, false),
        Ok((0.0, 0.0))
    );
    assert_eq!(
        plan(Program::Diffuse, &under_estimate, true),
        Ok((0.8, 0.0))
    );
    assert_eq!(
        plan(Program::Haze, &under_estimate, false),
        Err(Left::Early)
    );
    let built = floor_only.under(true);
    assert!(built.floor.abs() < 1e-6);
    assert!(!built.asked());
    assert!((floor_only.under(false).floor - 0.2).abs() < 1e-6);
}

/// A reflections' dispatch is of the layer its first root constants'
/// first word says, `u32::MAX` without; the opaque layer is followed, the
/// alpha layer unless left out, and others never.
#[test]
fn reflections_by_layer() {
    let constants = Binding {
        kind: ResourceKind::Cbv,
        root: RootKind::Constants,
        table_offset: 0,
        lower_bound: 0,
        stride: 0,
        descriptor_dwords: 0,
        user_data: 0,
        slot: 2,
    };
    let roots = [
        Root::Table(0x1000),
        Root::None,
        Root::Constants(vec![1, 77]),
    ];
    assert_eq!(layer(&roots, &[constants]), 1);
    assert_eq!(layer(&roots[..2], &[constants]), u32::MAX);
    assert_eq!(layer(&roots, &[]), u32::MAX);
    let all = asking(Amount::Off, None);
    let opaque_only = Settings {
        alpha_too: false,
        ..all
    };
    assert!(all.follows_layer(0) && all.follows_layer(1) && !all.follows_layer(2));
    assert!(opaque_only.follows_layer(0) && !opaque_only.follows_layer(1));
    assert_eq!(layer_names(0b0011), "opaque, alpha");
    assert_eq!(layer_names(0b1100), "water, other");
    assert_eq!(layer_names(0), "none");
}

/// Each program has its own place in the counts, and the line of what
/// came after each tells every program's dispatches followed and
/// dispatches left, in that order, and of the diffuse resolve's those fed
/// a lifted gather.
#[test]
fn counts_each_program() {
    for (at, program) in Program::ALL.into_iter().enumerate() {
        assert_eq!(program.index(), at);
    }
    let counts = [
        [64, 0, 0],
        [128, 0, 0],
        [1, 1, 62],
        [63, 2, 0],
        [126, 0, 0],
        [0, 5, 0],
        [64, 0, 0],
    ];
    assert_eq!(
        counted(&counts),
        "Emitted 64, 0; Gather 128, 0; Diffuse 1, 1, 62 fed; PrePass 63, 2; Reflections 126, 0; Haze 0, 5; Particles 64, 0"
    );
}

/// Marks keep at most their number, the oldest let go first; a value
/// noted twice is kept once, and one taken is forgotten.
#[test]
fn marks_keep_the_newest() {
    let mut marks = Marks::new(3);
    for value in [1, 2, 2, 3, 4] {
        marks.note(value);
    }
    assert!(!marks.has(1) && marks.has(2) && marks.has(4));
    assert!(marks.take(3));
    assert!(!marks.take(3));
    marks.note(5);
    marks.note(6);
    assert!(!marks.has(2) && marks.has(4) && marks.has(5) && marks.has(6));
}

/// The gather is lifted as the resolve is while its switch asks, its
/// settings losing the settled hold and the steady share, which the
/// resolve's own history stands for; unasked with the switch off, and the
/// resolve's settings as they are.
#[test]
fn the_gather_is_lifted_while_asked() {
    let estimate = asking(Amount::Estimate(0.8), None);
    assert_eq!(plan(Program::Gather, &estimate, true), Ok((0.8, 0.0)));
    assert_eq!(plan(Program::Gather, &estimate, false), Err(Left::Early));
    let off = Settings {
        gather: false,
        ..estimate
    };
    assert_eq!(plan(Program::Gather, &off, true), Err(Left::Unasked));
    assert_eq!(plan(Program::Diffuse, &off, true), Ok((0.8, 0.0)));
    let floored = Settings {
        floor: 0.2,
        ..asking(Amount::Off, None)
    };
    assert_eq!(plan(Program::Gather, &floored, false), Ok((0.0, 0.0)));
    let gathered = estimate.for_program(Program::Gather);
    assert!(!gathered.hold_settle && !gathered.sky_steady);
    assert_eq!(gathered.amount, estimate.amount);
    assert_eq!(estimate.for_program(Program::Diffuse), estimate);
    assert!(Program::Gather.lifts() && Program::Diffuse.lifts() && !Program::Emitted.lifts());
}

/// Images sit at each program's place; a depth is 2D of 32 bits or 24
/// with stencil, twice an image's size a texel either way.
#[test]
fn places_and_depths() {
    assert_eq!(
        light_place(Program::Diffuse).map(|place| (place.slot, place.dword)),
        Some((1, 176))
    );
    assert_eq!(
        light_place(Program::Gather).map(|place| (place.slot, place.dword)),
        Some((1, 120))
    );
    assert_eq!((GATHERED.slot, GATHERED.dword), (1, 120));
    assert_eq!(
        light_place(Program::Reflections).map(|place| place.dword),
        Some(104)
    );
    assert_eq!(light_place(Program::PrePass), None);
    assert_eq!(
        light_place(Program::Particles).map(|place| (place.slot, place.dword)),
        Some((1, 24))
    );
    assert!(depth_like(&flat(19, 8, 8)) && depth_like(&flat(45, 8, 8)));
    assert!(!depth_like(&flat(41, 8, 8)));
    let volume = Shape {
        dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D.0,
        ..flat(40, 8, 8)
    };
    assert!(!depth_like(&volume));
    assert!(depth_32(39) && depth_32(20) && !depth_32(44));
    let half = flat(26, 960, 540);
    assert!(twice(&flat(39, 1920, 1080), &half));
    assert!(twice(&flat(39, 1921, 1079), &half));
    assert!(!twice(&flat(39, 1922, 1080), &half));
}

/// The resolve's image is the diffuse light's format at the depth's size,
/// the others' R11G11B10, the haze pass's and the particles' light's alone
/// a volume; the reflections' depth is 32 bits from their image's size to
/// four times its width, the depth kept from the pre-pass among them.
#[test]
fn judges_images_and_depths() {
    let light = flat(42, 1920, 1080);
    let depth = flat(40, 1920, 1080);
    assert!(suits(Program::Diffuse, &light, &depth));
    assert!(!suits(Program::Diffuse, &flat(26, 1920, 1080), &depth));
    assert!(!suits(Program::Diffuse, &light, &flat(40, 960, 540)));
    let packed = flat(26, 960, 540);
    assert!(suits(Program::Emitted, &packed, &packed));
    assert!(!suits(Program::Haze, &packed, &packed));
    let haze = Shape {
        dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D.0,
        layers: 64,
        ..flat(26, 160, 90)
    };
    assert!(suits(Program::Haze, &haze, &haze));
    let carried = Shape {
        dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D.0,
        layers: 64,
        ..flat(26, 32, 16)
    };
    assert!(suits(Program::Particles, &carried, &carried));
    assert!(!suits(Program::Particles, &packed, &packed));
    assert!(suits(
        Program::Reflections,
        &packed,
        &kept_shape([960, 540])
    ));
    assert!(suits(Program::Reflections, &packed, &flat(19, 1920, 1080)));
    assert!(suits(Program::Reflections, &packed, &flat(41, 960, 540)));
    assert!(!suits(Program::Reflections, &packed, &flat(44, 1920, 1080)));
    assert!(!suits(Program::Reflections, &packed, &flat(40, 3842, 2160)));
    let buffer = Shape {
        dimension: D3D12_RESOURCE_DIMENSION_BUFFER.0,
        ..flat(0, 4096, 1)
    };
    assert!(!suits(Program::Emitted, &buffer, &buffer));
}

/// A view at `place` of `shape`, as the tables give it.
fn hit((slot, dword): (u8, u32), shape: Shape) -> Hit {
    Hit {
        place: Place { slot, dword },
        shape,
    }
}

/// The reflections' depth where the opening's rooms give the miss program
/// a texture of one texel at its place, as the capture of the plaza shows
/// at the frame table's dword 1000 beside the rays' own linear depth at
/// half the size: the depth their pre-pass read, kept at the picture's
/// size, before the frame table's view of the main depth, which is looked
/// for only where nothing kept suits; with none kept, or one kept at
/// another size, the frame table's view as before; the same whether the
/// kept depth is asked for before the views the program is given or after
/// them.
#[test]
fn reflections_take_the_kept_depth_before_the_frame_table() {
    let image = flat(26, 480, 270);
    let texel = hit((0, 1000), flat(28, 1, 1));
    let own = [texel, hit((1, 96), flat(41, 480, 270))];
    let main = hit((0, 752), flat(19, 960, 540));
    let kept = Depth::Kept {
        address: 0x5000,
        shape: kept_shape([960, 540]),
    };
    let elsewhere = Depth::Kept {
        address: 0x5000,
        shape: kept_shape([1280, 720]),
    };
    for first in [true, false] {
        let looked = std::cell::Cell::new(0);
        let frame_table = || {
            looked.set(looked.get() + 1);
            Some(main)
        };
        assert_eq!(
            reflections_depth(&image, (Some(texel), own), (Some(kept), first), frame_table),
            Some(kept)
        );
        assert_eq!(looked.get(), 0);
        assert_eq!(
            reflections_depth(&image, (Some(texel), own), (None, first), frame_table),
            Some(Depth::View(main))
        );
        assert_eq!(
            reflections_depth(
                &image,
                (Some(texel), own),
                (Some(elsewhere), first),
                frame_table
            ),
            Some(Depth::View(main))
        );
        assert_eq!(looked.get(), 2);
        assert_eq!(
            reflections_depth(&image, (None, []), (None, first), || None),
            None
        );
    }
}

/// The house the story starts in: its miss program is given, at the
/// frame table's dword 1000, a 32-bit depth of the picture's size that
/// shows no surface on its floors, glass or tables. The depth their
/// pre-pass read, kept at the picture's size, comes before it and before
/// a 32-bit depth of that size among the program's own views; a depth
/// kept at another size, or none, leaves them that view and then their
/// own as before. With the kept depth asked for after their own views,
/// both come before it, as they did.
#[test]
fn reflections_take_the_kept_depth_before_the_view_they_are_given() {
    let image = flat(26, 480, 270);
    let given = hit((0, 1000), flat(39, 960, 540));
    let declared = hit((1, 88), flat(40, 960, 540));
    let texel = hit((0, 1000), flat(28, 1, 1));
    let own = [given, hit((1, 96), flat(41, 480, 270))];
    let kept = Depth::Kept {
        address: 0x5000,
        shape: kept_shape([960, 540]),
    };
    let elsewhere = Depth::Kept {
        address: 0x5000,
        shape: kept_shape([1280, 720]),
    };
    let unlooked = || -> Option<Hit> { panic!("the frame table is looked in") };
    assert_eq!(
        reflections_depth(&image, (Some(given), own), (Some(kept), true), unlooked),
        Some(kept)
    );
    assert_eq!(
        reflections_depth(
            &image,
            (Some(texel), [texel, declared]),
            (Some(kept), true),
            unlooked
        ),
        Some(kept)
    );
    assert_eq!(
        reflections_depth(
            &image,
            (Some(given), own),
            (Some(elsewhere), true),
            unlooked
        ),
        Some(Depth::View(given))
    );
    assert_eq!(
        reflections_depth(&image, (Some(given), own), (None, true), unlooked),
        Some(Depth::View(given))
    );
    assert_eq!(
        reflections_depth(
            &image,
            (Some(texel), [texel, declared]),
            (None, true),
            unlooked
        ),
        Some(Depth::View(declared))
    );
    assert_eq!(
        reflections_depth(&image, (Some(given), own), (Some(kept), false), unlooked),
        Some(Depth::View(given))
    );
    assert_eq!(
        reflections_depth(
            &image,
            (Some(texel), [texel, declared]),
            (Some(kept), false),
            unlooked
        ),
        Some(Depth::View(declared))
    );
}

/// The pre-pass's depth is the largest 32-bit depth among its views: the
/// main depth at the frame table's dword 752 over the depth with stencil
/// at half its size, the texture of one texel and a 32-bit float of the
/// picture's size; the first where two are as large; none where it reads
/// no depth.
#[test]
fn the_pre_pass_depth_is_the_largest() {
    let half = hit((1, 56), flat(20, 480, 270));
    let main = hit((0, 752), flat(19, 960, 540));
    let views = [
        half,
        hit((0, 1000), flat(28, 1, 1)),
        main,
        hit((0, 808), flat(41, 960, 540)),
    ];
    assert_eq!(largest_depth(views), Some(main));
    let twin = hit((0, 760), flat(39, 960, 540));
    assert_eq!(largest_depth([main, twin]), Some(main));
    assert_eq!(largest_depth([twin, main]), Some(twin));
    assert_eq!(largest_depth([hit((0, 808), flat(41, 960, 540))]), None);
}

/// A depth kept is the reflections' only once its pass is recorded: a
/// buffer made for a size counts as nothing kept, and a new size's buffer
/// leaves the one kept before as it was until its own pass; each size has
/// its own buffer, never another's rows; a depth kept stays the
/// reflections' for two frames begun after its own and no longer; an empty
/// size or a buffer the card cannot make gives none.
#[test]
fn a_kept_depth_counts_once_its_pass_is_recorded() {
    let buffers = std::cell::Cell::new(0_u64);
    let make = |bytes: u64| {
        buffers.set(buffers.get() + 1);
        Some((0x1_0000 * buffers.get(), bytes))
    };
    let mut book = KeptDepths::<u64>::new();
    let small = [960, 540];
    let first = book.buffer(small, make);
    assert_eq!(first, Some(0x1_0000));
    assert_eq!(book.fresh(10), None);
    book.keep(small, 10);
    assert_eq!(book.fresh(10), Some((0x1_0000, small)));
    assert_eq!(book.fresh(9), Some((0x1_0000, small)));
    assert_eq!(book.fresh(10 + KEPT_FRAMES), Some((0x1_0000, small)));
    assert_eq!(book.fresh(11 + KEPT_FRAMES), None);
    let large = [1280, 720];
    assert_eq!(book.buffer(large, make), Some(0x2_0000));
    assert_eq!(book.fresh(11), Some((0x1_0000, small)));
    assert_eq!(book.buffer(small, make), Some(0x1_0000));
    assert_eq!(buffers.get(), 2);
    book.keep([640, 360], 11);
    assert_eq!(book.fresh(11), Some((0x1_0000, small)));
    book.keep(large, 11);
    assert_eq!(book.fresh(11), Some((0x2_0000, large)));
    assert_eq!(book.buffer([0, 540], make), None);
    assert_eq!(book.buffer([640, 360], |_| None), None);
    assert_eq!(buffers.get(), 2);
    assert_eq!(kept_bytes(small), 960 * 540 * 4);
}

/// A shader view reads only a stencil plane in a stencil format or as a
/// 2D view of plane 1, placed ones too; unordered views and placed
/// buffers never.
#[test]
fn knows_stencil_planes() {
    let view = |format: u32, plane: u32| TitleView::Resource {
        resource: 0x40,
        description: Some([format, 4, 0x1688, 0, 0, 1, plane, 0, 0, 0]),
    };
    assert!(stencil_plane(&view(47, 0)));
    assert!(stencil_plane(&view(22, 0)));
    assert!(stencil_plane(&view(120, 0)));
    assert!(stencil_plane(&view(41, 1)));
    assert!(!stencil_plane(&view(41, 0)));
    assert!(!stencil_plane(&TitleView::Resource {
        resource: 0x40,
        description: None
    }));
    assert!(!stencil_plane(&TitleView::Unordered {
        resource: 0x40,
        counter: 0,
        description: Some([47, 4, 0, 0, 0, 0, 0, 0, 0, 0]),
    }));
    let placed = |dimension: u32| TitleView::Placed {
        unordered: false,
        resource: [dimension, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        view: [22, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    };
    assert!(stencil_plane(&placed(3)));
    assert!(!stencil_plane(&placed(1)));
}

/// A placed view shows the texture at the title address its words 10 and
/// 11 hold, as the resolve's view of the gather's light does, and none at
/// no address; a constant view shows no texture.
#[test]
fn placed_views_show_their_address() {
    let placed = |low: u32, high: u32| {
        let mut view = [0_u32; 16];
        view[0] = 67;
        view[10] = low;
        view[11] = high;
        TitleView::Placed {
            unordered: false,
            resource: [3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            view,
        }
    };
    assert_eq!(
        shown_address(&placed(0x7cbd_0000, 0x19)),
        Some(0x19_7cbd_0000)
    );
    assert_eq!(shown_address(&placed(0, 0)), None);
    let constant = TitleView::Constant {
        address: 0x1000,
        size: 256,
    };
    assert_eq!(shown_address(&constant), None);
}

/// The keeper samples and settles; the haze is capped over its volume two
/// slices a group; the resolve lifts behind the grid, at once under an
/// even light; the reflections fill behind the grid; tiles and grid take
/// their fixed groups.
#[test]
fn passes_and_groups() {
    let targets = Targets {
        image: 1,
        depth: 2,
        size: [1281, 719],
        layers: 33,
        depth_size: [1281, 719],
        origin: None,
        camera: None,
        kept: None,
    };
    assert_eq!(
        steps(Program::Emitted, &targets, (false, Rays::Estimate)),
        [(Step::Sample, [8, 9, 1]), (Step::Settle, [1, 1, 1])]
    );
    assert_eq!(
        steps(Program::Haze, &targets, (false, Rays::Estimate)),
        [(Step::Haze, [161, 90, 17])]
    );
    assert_eq!(
        steps(Program::Diffuse, &targets, (false, Rays::Estimate)),
        [
            (Step::Locate, [8, 9, 1]),
            (Step::Spread, [5, 45, 1]),
            (Step::Steady, [5, 45, 1]),
            (Step::Lift, [161, 90, 1])
        ]
    );
    assert_eq!(
        steps(Program::Diffuse, &targets, (true, Rays::Estimate)),
        [(Step::Lift, [161, 90, 1])]
    );
    let gather = steps(Program::Gather, &targets, (false, Rays::Estimate));
    assert_eq!(
        gather,
        [
            (Step::Locate, [8, 9, 1]),
            (Step::Spread, [5, 45, 1]),
            (Step::Lift, [161, 90, 1])
        ]
    );
    assert_eq!(
        trimmed(gather.clone(), (false, true)),
        [
            (Step::Locate, [8, 9, 1]),
            (Step::Split, [10, 90, 1]),
            (Step::Cover, [5, 45, 1]),
            (Step::Lift, [161, 90, 1])
        ]
    );
    assert_eq!(
        trimmed(gather.clone(), (true, true)),
        [(Step::Lift, [161, 90, 1])]
    );
    assert_eq!(trimmed(gather.clone(), (false, false)), gather);
    assert_eq!(
        steps(Program::Gather, &targets, (true, Rays::Estimate)),
        [(Step::Lift, [161, 90, 1])]
    );
    assert_eq!(
        steps(Program::Reflections, &targets, (false, Rays::Estimate))[2],
        (Step::Reflect, [161, 90, 1])
    );
    let picture = Targets {
        depth_size: [1472, 832],
        kept: Some(5),
        ..targets
    };
    assert_eq!(
        steps(Program::PrePass, &picture, (false, Rays::OpaqueRoom)),
        [(Step::Keep, [184, 104, 1])]
    );
    let carried = Targets {
        size: [32, 16],
        layers: 64,
        depth_size: [32, 16],
        ..targets
    };
    assert_eq!(
        steps(Program::Particles, &carried, (false, Rays::Estimate)),
        [(Step::Particles, [4, 2, 32])]
    );
    assert_eq!((TILE_BYTES, GRID_BYTES), (1_081_440, 1_152_000));
    assert_eq!(kept_bytes([1472, 832]), 4_898_816);
}

/// A camera reads from a near plane above zero and a vertical field of
/// view between a hundredth of a radian and a half turn, the passes taking
/// the tangent of half of it; the game's own on a Series X, 0.15 metres
/// and 0.6606 radians, is the one taken before its upscaler names one.
#[test]
fn lenses_read_the_games_camera() {
    let lens = Lens::named(0.15, 0.6606).unwrap();
    assert!((lens.near - 0.15).abs() < f32::EPSILON);
    assert!((lens.half_height - 0.342_86).abs() < 1e-4);
    assert!((GAME_LENS.half_height - lens.half_height).abs() < 1e-4);
    assert!((GAME_LENS.near - lens.near).abs() < f32::EPSILON);
    assert_eq!(Lens::named(0.0, 0.66), None);
    assert_eq!(Lens::named(f32::INFINITY, 0.66), None);
    assert_eq!(Lens::named(0.15, 0.0), None);
    assert_eq!(Lens::named(0.15, 3.2), None);
}

/// Where no upscale dispatch named the camera, as on the game's own
/// upscaler on a Series X, the depth is read with the field of view the
/// camera's rows give, the top's ray's length over the middle's, 0.414 for
/// the 45 degrees of a camera on foot; a named camera wins, rows out of
/// reason are passed over, and with the rows not asked the fixed lens
/// stands.
#[test]
fn lenses_take_the_rows_where_none_is_named() {
    let rows = [0.736, -0.0, 0.0, 0.0, 0.414, 0.0, 0.0, 0.0, 1.0];
    let half = rows_half_height(&rows).unwrap();
    assert!((half - 0.414).abs() < 1e-4);
    let turned = [
        -0.464, -0.073, -0.756, 0.572, -0.059, -0.614, -0.0, 0.403, -0.227,
    ];
    let half_turned = rows_half_height(&turned).unwrap();
    assert!((half_turned - 0.414).abs() < 2e-3);
    assert_eq!(rows_half_height(&[0.0; 9]), None);
    assert_eq!(
        rows_half_height(&[1.0, 50.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
        None
    );
    let bits = half.to_bits();
    let from_rows = lens_from(0, bits, true);
    assert!((from_rows.half_height - half).abs() < f32::EPSILON);
    assert!((from_rows.near - GAME_LENS.near).abs() < f32::EPSILON);
    assert_eq!(lens_from(0, bits, false), GAME_LENS);
    assert_eq!(lens_from(0, 0, true), GAME_LENS);
    let named = Lens::named(0.15, 0.7314).unwrap();
    let packed = u64::from(named.near.to_bits()) << 32 | u64::from(named.half_height.to_bits());
    assert_eq!(lens_from(packed, bits, true), named);
}

/// The constants hold the depth's size, the share and level, the lens's
/// near plane and field of view, the creases, the slow mean's rate, the
/// ceiling, the haze's ceiling and the switch for the fill light's own
/// light, in that order.
#[test]
fn constants_in_order() {
    let targets = Targets {
        image: 1,
        depth: 2,
        size: [960, 540],
        layers: 1,
        depth_size: [1920, 1080],
        origin: None,
        camera: None,
        kept: None,
    };
    let settings = Settings {
        creases: [0.5, 2.0],
        own_only: true,
        ..asking(Amount::Estimate(0.7), None)
    };
    let words = constants(
        (0.7, 0.0),
        &targets,
        &Settings {
            floor: 0.25,
            ..settings
        },
        (
            Lens {
                near: 0.15,
                half_height: 0.5,
            },
            OPAQUE_LAYER,
        ),
    );
    let floats: Vec<f32> = words[2..13]
        .iter()
        .map(|&word| f32::from_bits(word))
        .collect();
    assert_eq!(words[..2], [1920, 1080]);
    assert_eq!(
        floats,
        [0.7, 0.0, 0.15, 0.5, 0.5, 2.0, 0.04, 4.0, 1.5, 1.0, 0.25]
    );
}

/// The reflections' shading reads a held way's share of the stand-in and
/// the ways' reach, 0.2 and 2 metres unset, none for `0`, each part that
/// is no number kept at its default and each held to its bounds.
#[test]
fn specular_shade_reads_its_parts() {
    assert_eq!(SHADE_UNSET, [0.2, 2.0]);
    assert_eq!(read_shade("0"), None);
    assert_eq!(read_shade(" 0 "), None);
    assert_eq!(read_shade("0.3,1.5"), Some([0.3, 1.5]));
    assert_eq!(read_shade("x"), Some(SHADE_UNSET));
    assert_eq!(read_shade("0.5"), Some([0.5, 2.0]));
    assert_eq!(read_shade("-1,20"), Some([0.0, 8.0]));
    assert_eq!(read_shade("2,0.1"), Some([1.0, 0.25]));
    assert_eq!(read_shade("nan,inf"), Some(SHADE_UNSET));
}

/// The constants' last three words carry the mode, the room's light, the
/// alpha layer, the sky kept inside the picture and above it, the shading,
/// the glass's depth, the camera's rows, the memory's sky, the holders'
/// light, the game's cones and the kept depth as the settings ask and the
/// targets bind them, and the shading's share and reach, 1 and 0 without
/// it; the first thirteen do not change with them.
#[test]
fn constants_carry_the_reflections_words() {
    let plain = Targets {
        image: 1,
        depth: 2,
        size: [736, 416],
        layers: 1,
        depth_size: [1472, 832],
        origin: None,
        camera: None,
        kept: None,
    };
    let bound = Targets {
        origin: Some(7),
        camera: Some(9),
        kept: Some(11),
        ..plain
    };
    let asked = asking(Amount::Off, None);
    let words = |targets: &Targets, settings: &Settings, layer: u32| {
        constants((1.0, 0.0), targets, settings, (GAME_LENS, layer))
    };
    let all = words(&bound, &asked, ALPHA_LAYER_RAYS);
    assert_eq!(
        all[13],
        MODE_ROOM
            | MODE_ALPHA
            | MODE_SKY
            | MODE_SHADE
            | MODE_ORIGIN
            | MODE_CAMERA
            | MODE_SEEN
            | MODE_HELD
            | MODE_CONES
            | MODE_FAR
            | MODE_STEADY
            | MODE_COVER
            | MODE_HOLD_SETTLE
            | MODE_ABOVE
            | MODE_KEPT
            | MODE_SMOOTH
            | MODE_THIN
            | MODE_OPEN
            | MODE_ROOFS
    );
    assert_eq!(
        all[14..]
            .iter()
            .map(|&word| f32::from_bits(word))
            .collect::<Vec<_>>(),
        [0.2, 2.0]
    );
    let opaque = words(&plain, &asked, OPAQUE_LAYER);
    assert_eq!(
        opaque[13],
        MODE_ROOM
            | MODE_SKY
            | MODE_SHADE
            | MODE_SEEN
            | MODE_HELD
            | MODE_CONES
            | MODE_FAR
            | MODE_STEADY
            | MODE_COVER
            | MODE_HOLD_SETTLE
            | MODE_ABOVE
            | MODE_SMOOTH
            | MODE_THIN
            | MODE_OPEN
            | MODE_ROOFS
    );
    assert_eq!(opaque[..13], all[..13]);
    let off = Settings {
        gloss: Gloss {
            room: false,
            shade: None,
            sky_kept: false,
            sky_above: false,
            held: false,
        },
        sky_seen: false,
        game_cones: false,
        sky_far: false,
        sky_steady: false,
        cover: false,
        hold_settle: false,
        smooth: false,
        thin: false,
        open: false,
        roofs: false,
        ..asked
    };
    let none = words(&plain, &off, OPAQUE_LAYER);
    assert_eq!(none[13], 0);
    assert_eq!(
        none[14..]
            .iter()
            .map(|&word| f32::from_bits(word))
            .collect::<Vec<_>>(),
        [1.0, 0.0]
    );
    assert_eq!(none[..13], all[..13]);
}

/// With the room's light the opaque layer's reflections find the tiles'
/// points, keep the room's level and memory and its lobe, then fill their
/// image, and the alpha layer's only fill theirs; without it both layers'
/// make the grid and fill as before; the diffuse resolve's are the same
/// either way, the spread in its groups of 32 by 2.
#[test]
fn steps_by_layer() {
    let targets = Targets {
        image: 1,
        depth: 2,
        size: [736, 416],
        layers: 1,
        depth_size: [1472, 832],
        origin: None,
        camera: None,
        kept: None,
    };
    let over = [92, 52, 1];
    assert_eq!(
        steps(Program::Reflections, &targets, (false, Rays::OpaqueRoom)),
        [
            (Step::Locate, [8, 9, 1]),
            (Step::Remember, [1, 1, 1]),
            (Step::Blur, [16, 1, 1]),
            (Step::Reflect, over)
        ]
    );
    assert_eq!(
        steps(Program::Reflections, &targets, (false, Rays::AlphaRoom)),
        [(Step::Reflect, over)]
    );
    assert_eq!(
        steps(Program::Reflections, &targets, (false, Rays::Estimate)),
        [
            (Step::Locate, [8, 9, 1]),
            (Step::Spread, [5, 45, 1]),
            (Step::Reflect, over)
        ]
    );
    let room = asking(Amount::Off, None);
    let before = Settings {
        gloss: Gloss {
            room: false,
            ..Gloss::UNSET
        },
        ..room
    };
    assert_eq!(filled_by(&room, OPAQUE_LAYER), Rays::OpaqueRoom);
    assert_eq!(filled_by(&room, ALPHA_LAYER_RAYS), Rays::AlphaRoom);
    assert_eq!(filled_by(&before, OPAQUE_LAYER), Rays::Estimate);
    assert_eq!(filled_by(&before, ALPHA_LAYER_RAYS), Rays::Estimate);
    assert_eq!(
        steps(Program::Diffuse, &targets, (false, Rays::OpaqueRoom)),
        steps(Program::Diffuse, &targets, (false, Rays::Estimate))
    );
    assert_eq!(Step::ALL.len(), 14);
}

/// The camera's rows are told by their columns, the rays for the right
/// edge, the top and the middle, each with its length, and by the cosines
/// between them.
#[test]
fn camera_rows_are_told_by_their_columns() {
    let rows = [0.6, 0.0, 0.0, 0.0, 0.34, 0.0, 0.0, 0.0, 1.0];
    assert_eq!(
        rows_described(&rows),
        "right (0.600, 0.000, 0.000) 0.600, up (0.000, 0.340, 0.000) 0.340, ahead (0.000, 0.000, 1.000) 1.000, cosines 0.000 0.000 0.000"
    );
    let turned = [0.0, 0.0, 1.0, 0.0, 0.34, 0.0, -0.6, 0.0, 0.0];
    assert!(rows_described(&turned).starts_with("right (0.000, 0.000, -0.600) 0.600"));
}

/// A raw buffer view reads its elements' bytes, four a word; a buffer view
/// that does not read raw words, an unordered one and a texture's read
/// none.
#[test]
fn raw_buffer_views_give_their_bytes() {
    let placed = |raw: u32, dimension: u32, unordered: bool| TitleView::Placed {
        unordered,
        resource: [dimension, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        view: [39, 1, 0, 0, 0, 0, 72, 0, raw, 0, 0x2040, 0xe15e, 0, 0, 0, 0],
    };
    assert_eq!(raw_bytes(&placed(1, 1, false)), Some(288));
    assert_eq!(raw_bytes(&placed(0, 1, false)), None);
    assert_eq!(raw_bytes(&placed(1, 3, false)), None);
    assert_eq!(raw_bytes(&placed(1, 1, true)), None);
    let described = TitleView::Resource {
        resource: 0x40,
        description: Some([39, 1, 0, 0, 0, 0, 16, 0, 1, 0]),
    };
    assert_eq!(raw_bytes(&described), Some(64));
    let texture = TitleView::Resource {
        resource: 0x40,
        description: Some([41, 4, 0, 0, 0, 0, 16, 0, 1, 0]),
    };
    assert_eq!(raw_bytes(&texture), None);
}

/// The light each wall settles at, frame after frame, as the sampling and
/// the lift treat it: each wall sending out `sent_share` of the light it
/// gets, the game's own light on each as `own` gives it, and every wall
/// raised to `level` of what they send out together, counted whole or,
/// with `own_only`, by the share of each wall's light that was the game's
/// own.
fn steady_light(level: f32, sent_share: f32, own: &[f32], own_only: bool) -> Vec<f32> {
    let walls = f32::from(u16::try_from(own.len()).unwrap());
    let mut light = own.to_vec();
    let mut own_part = vec![1.0_f32; own.len()];
    for _ in 0..400 {
        let counted: f32 = light
            .iter()
            .zip(&own_part)
            .map(|(&lit, &part)| sent_share * lit * if own_only { part } else { 1.0 })
            .sum();
        let estimate = level * counted / walls;
        for ((lit, part), &mine) in light.iter_mut().zip(own_part.iter_mut()).zip(own) {
            *lit = mine.max(estimate);
            *part = mine / lit.max(1e-6);
        }
    }
    light
}

/// Spec 09 case 33: a lit wall and a dark one at a level of 0.7 settle,
/// with the fill light's own light counted, at `0.7 a / 2 / (1 - 0.7 a /
/// 2)` on the dark wall for walls sending out `a` of 0.5 and of 0.8, over
/// a fifth more than one bounce; with only the game's own light counted,
/// at one bounce, `0.7 a / 2`; and two lit walls stay lit as they were.
#[test]
fn own_light_only_is_one_bounce() {
    for sent_share in [0.5_f32, 0.8] {
        let bounce = 0.7 * sent_share / 2.0;
        let counted = steady_light(0.7, sent_share, &[1.0, 0.0], false)[1];
        let own_only = steady_light(0.7, sent_share, &[1.0, 0.0], true)[1];
        assert!(
            (counted - bounce / (1.0 - bounce)).abs() < 1e-4,
            "{sent_share}: {counted}"
        );
        assert!((own_only - bounce).abs() < 1e-4, "{sent_share}: {own_only}");
        assert!(counted > 1.2 * own_only);
    }
    assert_eq!(steady_light(0.7, 0.5, &[1.0, 1.0], true), [1.0, 1.0]);
}

/// With host structures built the fill light gives no light to dark areas,
/// no floor, none to reflections and no haze ceiling, whatever its
/// switches ask, and follows none of the four programs; without them, all
/// as asked.
#[test]
fn host_structures_keep_the_fill_light_off() {
    let asked = Settings {
        amount: Amount::Estimate(0.8),
        reflected: Some(Reflected {
            share: 1.0,
            sky: 0.25,
        }),
        haze: 1.5,
        particles: 2.0,
        creases: [1.0, 0.6],
        floor: 0.2,
        own_only: false,
        alpha_too: true,
        gloss: Gloss::UNSET,
        sky_seen: true,
        game_cones: true,
        sky_far: true,
        sky_steady: true,
        cover: true,
        hold_settle: true,
        gather: true,
        smooth: true,
        thin: true,
        open: true,
        split: true,
        roofs: true,
    };
    let built = asked.under(true);
    assert_eq!(built.amount, Amount::Off);
    assert_eq!(built.reflected, None);
    assert!(built.floor.abs() < 1e-6);
    assert!(!built.asked());
    assert_eq!((built.haze, built.creases), (0.0, [1.0, 0.6]));
    assert!(built.particles.abs() < 1e-6);
    for program in Program::ALL {
        assert_eq!(plan(program, &built, true), Err(Left::Unasked));
    }
    assert_eq!(asked.under(false), asked);
}

/// The game's fallback light keeps the fill light off once it is taken,
/// unless the fill light is kept beside it; untaken, or not yet settled
/// before the card is known, the fill light runs as its switches ask.
#[test]
fn the_fallback_light_keeps_the_fill_light_off() {
    assert!(under_fallback(Some(true), false));
    assert!(!under_fallback(Some(true), true));
    assert!(!under_fallback(Some(false), false));
    assert!(!under_fallback(None, false));
}

/// Covered places are off unless `RAVANA_AMBIENT_COVER` is `1`: on walls
/// under real ceilings the cut took the light the open side before them
/// brings, black patches like puddles. Left alone where the test's
/// environment sets the switch.
#[test]
fn covered_places_are_off_unless_asked() {
    assert_eq!(super::COVER.name(), "RAVANA_AMBIENT_COVER");
    if std::env::var_os("RAVANA_AMBIENT_COVER").is_some() {
        return;
    }
    assert!(!super::COVER.on());
    assert!(!Settings::read().cover);
}

/// On the card, every pass compiles and makes its pipeline over the root
/// signature the first declares, the reflections' and the lift's marches
/// to the sky and the grid's share of it among them.
#[test]
fn the_passes_compile_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if let Err(error) = Passes::new(host) {
        panic!("{error}");
    }
}
