//! The fill light for dark areas, spec 09 3.19 and spec 06 3.21: what the
//! bounced light the title traces rays for would have been, put in where
//! those rays found nothing. While the ray-tracing structure builder does
//! not run, the program gathering the screen probes' diffuse light at each
//! pixel leaves the sky's light outdoors, black indoors wherever no lamp or
//! sun reaches, and in blocks of tiles whatever the probes' memory held;
//! the program resolving it then blends that with its own light of the
//! frames before, found where each pixel's point lay, and keeps the blend
//! for the next frame. With `RAVANA_AMBIENT_GATHER` the gather's light is
//! raised to an estimate taken from the frame right after each of the
//! gather's dispatches, before the resolve reads it, so the resolve carries
//! the raised light from frame to frame as it carries traced light, its
//! history its own; where the light a resolve reads was not raised so, it
//! is raised right after the resolve, as before, where it is also the
//! resolve's history. Raised after the resolve, each frame's estimate stood
//! over a history that kept the brightest of the frames before, and pixels
//! the resolve found no history for, along the edges of things the camera
//! moved past, showed the bare estimate in bands that faded as their
//! history grew. What the program left is held under a few times the
//! estimate where a ceiling stands over the place, or everywhere with
//! `RAVANA_AMBIENT_OPEN=0`: in the open the game's light is the sky's, and
//! held under an estimate the ground's own light feeds, shaded ground and
//! roads at night took blotches that moved as that light moved. With
//! `RAVANA_AMBIENT_ROOFS` a ceiling counts from a tenth of a metre over the
//! place, and so does a roof the picture shows from above that the way up
//! comes out over, as a car's over the figures in it seen from behind the
//! car, who otherwise kept the sky's whole light. Where the way leaves the
//! picture through its top, the memory of what the eye saw above decides;
//! with `RAVANA_AMBIENT_OPEN_SOFT` it is read between its cells and by how
//! sure they are, so the hold slopes smoothly across the screen where the
//! first cell it was sure of, one for each column, cut the picture into
//! light and dark bars from top to bottom, as under a bridge whose deck
//! lies above the picture.
//!
//! The estimate begins from the light the visible surfaces send out, which
//! the title keeps for its screen traces: the frame before is sampled in 64
//! by 36 tiles, with a slow mean of the last seconds so that turning into a
//! dark corner is not black at once; each point of a 160 by 90 grid takes
//! every tile, weighted by the share of its surroundings the tile covers
//! seen from the point, as a mean and a first moment by direction, so a
//! surface's own plane and the far side of a figure lend it next to
//! nothing, as rays leaving it would never reach them, and ground seen at a
//! slant counts for all it covers; and each texel takes those of the
//! grid's four points around it that show its own surface, along the
//! normal the depth gives, left to the game's final gather to shade in its
//! own screen-space cones (`RAVANA_AMBIENT_GAME_CONES`; at 0 shaded in
//! creases as before); each texel's interleaved gradient noise turns the
//! creases' ring, and with `RAVANA_AMBIENT_SMOOTH=0` moves where the grid
//! is read, which the upscaler's jitter turned into a shimmer at each point
//! of the world. The grid's points are spread four threads a point, the
//! tiles read into each group's memory (`RAVANA_AMBIENT_SPREAD_SPLIT`). The
//! sky, where nothing was drawn, is never raised and lends no light to what
//! stands before it: a thin part or a far rim none of the four points around
//! shows takes the light of the 4 by 4 points around it that show its
//! surface, or else of those within four times its distance
//! (`RAVANA_AMBIENT_THIN`), and keeps the game's own light only before the
//! sky or a wall far past it; a tile of the sky lights a surface no more
//! than it lights the eye. Depth is read with the near plane and field of view the game's
//! upscale dispatches name, or where none does, as on the game's own
//! upscaler on a Series X, with the field of view of the camera's rows the
//! reflections' program reads (`RAVANA_AMBIENT_LENS_ROWS`; at 0 a fixed
//! one). For the estimate, what lies off screen is taken
//! to send out what is on it, and nothing occludes but the creases. Under
//! a ceiling, a surface over the place whose side the picture shows faces
//! down, with `RAVANA_AMBIENT_COVER=1` each grid point marches eight ways
//! over
//! its surface, a way toward the eye taken as its like away from it: one
//! reaches the sky where it leads away from the eye to where the picture
//! shows the sky, or above its top where the top row does and the memory
//! below saw no surface that way (`RAVANA_AMBIENT_SKY_SEEN`), passing
//! behind no surface and under no ceiling, none nearer than two metres
//! with `RAVANA_AMBIENT_SKY_FAR`, as the game's own cones shade what
//! stands that near; and the game's own light, which there is the sky's
//! light its rays all finding nothing, is cut to the share that do
//! outright, however bright the estimate: a porch, an arcade or the ground
//! under a bridge darkens toward the estimate, as rays meeting the roof
//! would leave it. With `RAVANA_AMBIENT_SKY_STEADY` the lift reads a share
//! and a cover each point keeps from frame to frame: the mean over its
//! neighbours on the same surface, followed slowly while the point shows
//! the same depth, so neither a way flipping between held and open as the
//! game's jitter moves the depth nor a ceiling's edge leaves a patch that
//! moves from frame to frame. In the open nothing is marched and the
//! game's light is held as anywhere. Covered places are off by default:
//! on walls under real ceilings, a colonnade's roof, a balcony or an
//! awning, the cut took the light the open side before them brings, black
//! patches like puddles.
//!
//! It follows seven programs of the title's, known by the length and FNV-1a
//! 64 of names their containers hold: the diffuse gather, whose name its
//! four variant digits follow, and the diffuse resolve; the keeper of the
//! light visible surfaces send out, after which the frame's light is
//! sampled; the last pass over the light the air scatters, which without
//! rays fills a room's air with the sky's light too, a dull orange haze
//! indoors at dusk, held under `RAVANA_AMBIENT_AIR` times the light around
//! where it is set, unset leaving the air's light, which smoke and other
//! particles are drawn with too, as the game makes it;
//! and the miss program of the reflection rays, whose rays of opaque and
//! alpha surfaces get `RAVANA_AMBIENT_SPECULAR` of a stand-in in place of
//! the sky's cube maps, before the screen-space resolve writes what it
//! found over them. The stand-in is the room's light along the reflected
//! direction (`RAVANA_AMBIENT_SPECULAR_ROOM`): a memory, by the world's
//! direction around the eye, of the light the surfaces seen that way sent
//! out, the camera taken from the rows the miss program forms its view
//! rays by, with the sky and whatever sends out over twice the room's level
//! left out, as windows, doorways, lamps and sunlit patches do, so the
//! stand-in neither takes their light nor changes as the view turns. The
//! room's level is where the logarithms of the surfaces' light settle, each
//! held within a factor of two of it, moved most of the way at once where
//! nearly all lie past that. The alpha layer's glass takes the stand-in from
//! its own depth. Reflections are shaded by four ways marched along the
//! reflected direction (`RAVANA_AMBIENT_SPECULAR_SHADE`), a held way
//! bringing the light the surface holding it sent out where the picture
//! shows the side it meets (`RAVANA_AMBIENT_SPECULAR_HELD`; at 0, the
//! lift's creases and a share of the stand-in), and keep the game's sky
//! where the way reaches the sky inside the picture
//! (`RAVANA_AMBIENT_SPECULAR_SKY`), and where it leaves the picture through
//! its top over the sky and the memory is sure it saw the sky that way
//! (`RAVANA_AMBIENT_SPECULAR_SKY_ABOVE`), so wet ground in the open keeps
//! the sky as the view turns down to it; each of these at 0 gives the
//! reflections as they were before it.
//!
//! The reflections' passes read the picture's depth the opaque surfaces'
//! reflection pre-pass, the fifth program followed, read, kept by a pass right
//! after that program, at the game's own read of it
//! (`RAVANA_AMBIENT_SPECULAR_KEPT_DEPTH`), before any depth view the miss
//! program is given (`RAVANA_AMBIENT_SPECULAR_KEPT_FIRST`). The kept depth
//! counts only once its pass is recorded, a buffer for each size it is kept at,
//! and only within two frames begun of the one it was kept in. In runs in the
//! house of the story's start the place the miss program reads a depth at held
//! a 32-bit view of the picture's size while the game traced reflections on
//! water, the lake outside in view, and a texture of one texel otherwise, as in
//! the opening's rooms and at times in the open. Read before the kept depth,
//! that view showed no surface on the floors, glass and tables: the passes left
//! the misses' sky on every floor texel, as white as with no stand-in at all,
//! and gave glass the sky or the room's light texel by texel, a mosaic of
//! blocks, as no way they marched met a surface; in frames where the place held
//! one texel and the kept depth was read, in other views of the same rooms,
//! floors and glass took the room's light. That the view shows no surface is
//! inferred from those runs, not measured on the card. With water in view the
//! passes, the room's level and its memory work as they do elsewhere, where
//! over that view the passes left every texel as the misses made it and the
//! level stood still: wet and glossy ground by water keeps the sky only where
//! the sky's switches keep it, and the particles' hold follows the level as it
//! moves. At 0 the view is read first, as before. Where neither suits nor any
//! depth is kept lately they read a view of the depth in the frame's table, one
//! the miss program does not read itself, which left the opening's rooms the
//! same frost.
//!
//! The sixth program followed is the last pass over the light the game
//! draws transparent surfaces and particles with, a volume of the view its
//! rays gather where structures are built: without them every ray finds
//! nothing and takes the sky's light, a cell under a roof as one in the
//! open, and the dust drifting in a room glints white against its ceiling.
//! The game also gathers the haze's light, the light the air scatters,
//! from that volume, and shades some meshes it draws forward with it, so
//! the hold reaches them too. Each cell of it is held under
//! `RAVANA_AMBIENT_PARTICLES` times the room's light at its level, which
//! the sky never moves and windows and lamps move little, so a room's dust,
//! smoke and haze take about the light of its walls, as rays that found
//! them would bring. In the open, sunlit ground sends out about as much as
//! the sky and they keep the light the game gave them; in the shade they
//! take about twice the light of what is on screen, somewhat under what
//! the game's rays bring there, where without rays they took the sky's
//! whole light. The level moves slowly and alike over the whole volume, so
//! nothing in it changes in blocks as the view turns. The hold has a switch
//! of its own and runs beside light for dark areas or reflections: with
//! `RAVANA_AMBIENT` off and `RAVANA_AMBIENT_SPECULAR` unset or `0` it is not
//! held and the fill light does nothing but a floor asked for.
//!
//! `RAVANA_AMBIENT` is unset, `0` or `off` for the title's own light in
//! dark areas, a share of the estimate, or `constant:` and a level for an
//! even light,
//! shaded in creases only with `RAVANA_AMBIENT_GAME_CONES` at 0; the
//! launcher gives it from `[graphics] dark_areas`.
//! `RAVANA_AMBIENT_FLOOR=<level>` gives every place the resolve leaves a
//! floor of an even, slightly warm light of that level, shaded as the
//! estimate is, which the estimate then adds to, so a room no lamp
//! on screen lights, at night, is still seen in its shapes; only while the
//! title's structures are not built on the host, as with ray tracing off,
//! and off unless set.
//! `RAVANA_AMBIENT_SHADE=<strength>,<metres>` sets the creases,
//! `RAVANA_AMBIENT_ONCE=1` keeps the fill light's own light, sent back by
//! the surfaces it lit, out of the next estimate, and
//! `RAVANA_AMBIENT_SPECULAR_ALPHA=0` leaves the alpha layer's reflections
//! as the title made them. Every ten seconds a line tells the frames begun
//! and the frames of the world, as the keeper's dispatches count them, and
//! for each of the seven programs the dispatches the fill light ran after
//! and those it left as the title made them, and of the resolve's those it
//! left to blend a gather it raised, fed. It runs with ray
//! tracing off as well: the game still lights rooms and reflections
//! through its traced passes then, which find nothing with no structures
//! built. Where host structures are built (ray tracing `hardware`, or
//! `software` with `RAVANA_HOST_STRUCTURES=1`, on a card with DXR 1.1) it
//! stays off whatever the switches say, light for dark areas, for missed
//! reflections and the haze ceiling alike: the game's traced light then
//! finds what it stands in for. So it does where the game's own fallback
//! light is taken (`RAVANA_GI_FALLBACK=1`, `crate::unbuilt`), unless
//! `RAVANA_AMBIENT_FALLBACK=1` keeps it beside that light.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule, Text};
use ravana_programs::native::{Binding, RootKind};
use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

use crate::host::Host;
use crate::list::host::HostList;
use crate::list::state::{DrawState, Root};
use crate::pipeline::builder;
use crate::pipeline::host_build::HostPipeline;
use crate::pipeline::left_out::{Named, names, places};

pub mod find;
pub mod passes;

/// How much light the fill light gives.
static AMOUNT: Text = Text::new("RAVANA_AMBIENT");

/// The most the air scatters, as a multiple of the light around.
static HAZE: Text = Text::new("RAVANA_AMBIENT_AIR");

/// The most the light transparent surfaces, particles and the air's haze
/// are drawn with may be, as a multiple of the room's light at its level,
/// or of the surfaces' slow mean where no level is kept, held only beside
/// light for dark areas or reflections.
static PARTICLES: Text = Text::new("RAVANA_AMBIENT_PARTICLES");

/// The multiple of the room's light at its level the particles' light is
/// held under where `RAVANA_AMBIENT_PARTICLES` gives none.
pub const PARTICLES_UNSET: f32 = 2.0;

/// What reflection rays that found nothing get.
static REFLECTED: Text = Text::new("RAVANA_AMBIENT_SPECULAR");

/// Whether the alpha layer's reflections are followed too: unless `0`.
static ALPHA_LAYER: Text = Text::new("RAVANA_AMBIENT_SPECULAR_ALPHA");

/// The creases' strength and reach.
static CREASES: Text = Text::new("RAVANA_AMBIENT_SHADE");

/// Whether reflections take the room's light by direction:
/// `RAVANA_AMBIENT_SPECULAR_ROOM`, on unless 0.
static ROOM: Flag = Flag::new("RAVANA_AMBIENT_SPECULAR_ROOM", Rule::OnUnlessZero);

/// Whether the reflections' passes read the depth the reflections' pre-pass
/// read, kept, where nothing their program is given before it suits:
/// `RAVANA_AMBIENT_SPECULAR_KEPT_DEPTH`, on unless 0.
static KEPT_DEPTH: Flag = Flag::new("RAVANA_AMBIENT_SPECULAR_KEPT_DEPTH", Rule::OnUnlessZero);

/// Whether the depth kept from the reflections' pre-pass comes before the
/// depth views their program is given: `RAVANA_AMBIENT_SPECULAR_KEPT_FIRST`,
/// on unless 0.
static KEPT_FIRST: Flag = Flag::new("RAVANA_AMBIENT_SPECULAR_KEPT_FIRST", Rule::OnUnlessZero);

/// How reflections are shaded: `RAVANA_AMBIENT_SPECULAR_SHADE`.
static SPECULAR_SHADE: Text = Text::new("RAVANA_AMBIENT_SPECULAR_SHADE");

/// Whether reflections keep the game's sky their way reaches inside the
/// picture: `RAVANA_AMBIENT_SPECULAR_SKY`, on unless 0.
static SKY_KEPT: Flag = Flag::new("RAVANA_AMBIENT_SPECULAR_SKY", Rule::OnUnlessZero);

/// Whether reflections keep the game's sky also where their way leaves
/// the picture through its top over the sky and the memory is sure it saw
/// the sky that way: `RAVANA_AMBIENT_SPECULAR_SKY_ABOVE`, on unless 0.
static SKY_ABOVE: Flag = Flag::new("RAVANA_AMBIENT_SPECULAR_SKY_ABOVE", Rule::OnUnlessZero);

/// Whether a reflection's held way brings the light of the surface holding
/// it, in place of a share of the stand-in and the creases:
/// `RAVANA_AMBIENT_SPECULAR_HELD`, on unless 0.
static HELD: Flag = Flag::new("RAVANA_AMBIENT_SPECULAR_HELD", Rule::OnUnlessZero);

/// Whether the lift leaves its creases to the game's own screen-space
/// cones, which its final gather shades the lifted light in:
/// `RAVANA_AMBIENT_GAME_CONES`, on unless 0.
static GAME_CONES: Flag = Flag::new("RAVANA_AMBIENT_GAME_CONES", Rule::OnUnlessZero);

/// Whether, where no upscale dispatch of the game's names the camera, the
/// depth is read with the field of view the camera's rows give:
/// `RAVANA_AMBIENT_LENS_ROWS`, on unless 0.
static LENS_ROWS: Flag = Flag::new("RAVANA_AMBIENT_LENS_ROWS", Rule::OnUnlessZero);

/// Whether the share of the sky a surface sees holds back a way above the
/// picture where the memory saw a surface: `RAVANA_AMBIENT_SKY_SEEN`, on
/// unless 0.
static SKY_SEEN: Flag = Flag::new("RAVANA_AMBIENT_SKY_SEEN", Rule::OnUnlessZero);

/// Whether the share of the sky a surface sees counts a way held only by
/// a surface at least two metres off, nearer ones left to the game's own
/// cones: `RAVANA_AMBIENT_SKY_FAR`, on unless 0.
static SKY_FAR: Flag = Flag::new("RAVANA_AMBIENT_SKY_FAR", Rule::OnUnlessZero);

/// Whether the share of the sky the lift reads is the steady one each
/// grid point keeps: `RAVANA_AMBIENT_SKY_STEADY`, on
/// unless 0.
static SKY_STEADY: Flag = Flag::new("RAVANA_AMBIENT_SKY_STEADY", Rule::OnUnlessZero);

/// Whether under a ceiling the game's own light is cut to the share of the
/// sky a place sees, its ways passing under the ceiling holding:
/// `RAVANA_AMBIENT_COVER`, `1` only.
static COVER: Flag = Flag::new("RAVANA_AMBIENT_COVER", Rule::OnlyIfOne);

/// Whether the estimate the lift adds and holds the game's light under
/// follows a level each grid point keeps settled, rising fast and falling
/// slowly: `RAVANA_AMBIENT_HOLD_SETTLE`, on unless 0.
static HOLD_SETTLE: Flag = Flag::new("RAVANA_AMBIENT_HOLD_SETTLE", Rule::OnUnlessZero);

/// Whether the light the gather leaves is lifted before the diffuse
/// resolve takes it, the resolve left to blend it with its own history:
/// `RAVANA_AMBIENT_GATHER`, on unless 0.
static GATHER: Flag = Flag::new("RAVANA_AMBIENT_GATHER", Rule::OnUnlessZero);

/// Whether the lift reads the grid at each texel's own place, moved by no
/// noise: `RAVANA_AMBIENT_SMOOTH`, on unless 0.
static SMOOTH: Flag = Flag::new("RAVANA_AMBIENT_SMOOTH", Rule::OnUnlessZero);

/// Whether a texel no point around it shows the surface of takes the light
/// of the points further around: `RAVANA_AMBIENT_THIN`, on unless 0.
static THIN: Flag = Flag::new("RAVANA_AMBIENT_THIN", Rule::OnUnlessZero);

/// Whether the game's own light is held under four times the estimate only
/// where a ceiling stands over the place: `RAVANA_AMBIENT_OPEN`, on unless
/// 0.
static OPEN: Flag = Flag::new("RAVANA_AMBIENT_OPEN", Rule::OnUnlessZero);

/// Whether the grid is spread by threads sharing the tiles of each point
/// four ways: `RAVANA_AMBIENT_SPREAD_SPLIT`, on unless 0.
static SPREAD_SPLIT: Flag = Flag::new("RAVANA_AMBIENT_SPREAD_SPLIT", Rule::OnUnlessZero);

/// Whether the way up from a place finds a ceiling from a tenth of a metre
/// up and a roof the picture shows from above: `RAVANA_AMBIENT_ROOFS`, on
/// unless 0.
static ROOFS: Flag = Flag::new("RAVANA_AMBIENT_ROOFS", Rule::OnUnlessZero);

/// Whether, where the way up from a place leaves the picture through its
/// top, the memory's say on the sky that way is taken softly, between its
/// cells and by how sure they are: `RAVANA_AMBIENT_OPEN_SOFT`, on unless 0.
static OPEN_SOFT: Flag = Flag::new("RAVANA_AMBIENT_OPEN_SOFT", Rule::OnUnlessZero);

/// The reflections' shading where `RAVANA_AMBIENT_SPECULAR_SHADE` gives
/// none: a held way keeps a fifth of the stand-in, and the ways reach 2
/// metres.
pub const SHADE_UNSET: [f32; 2] = [0.2, 2.0];

/// The floor of light every place gets.
static FLOOR: Text = Text::new("RAVANA_AMBIENT_FLOOR");

/// The highest floor taken.
pub const FLOOR_MOST: f32 = 2.0;

/// Whether the estimate leaves the fill light's own light out.
static OWN_ONLY: Flag = Flag::new("RAVANA_AMBIENT_ONCE", Rule::OnlyIfOne);

/// Whether the fill light stays on beside the game's fallback light:
/// `RAVANA_AMBIENT_FALLBACK`, only with 1.
static WITH_FALLBACK: Flag = Flag::new("RAVANA_AMBIENT_FALLBACK", Rule::OnlyIfOne);

/// The creases' strength and reach in metres where `RAVANA_AMBIENT_SHADE`
/// gives neither.
pub const CREASES_UNSET: [f32; 2] = [1.0, 0.6];

/// The reflection rays of opaque surfaces, as the miss program's first root
/// constant says.
pub const OPAQUE_LAYER: u32 = 0;

/// The reflection rays of the alpha layer.
pub const ALPHA_LAYER_RAYS: u32 = 1;

/// Whether the light of a frame has been sampled, which every estimate
/// begins from.
static SAMPLED: AtomicBool = AtomicBool::new(false);

/// Programs followed so far.
static FOLLOWED: AtomicU32 = AtomicU32::new(0);

/// The programs followed first that are told.
const FOLLOWED_TOLD: u32 = 5;

/// Whether a program whose tables held no image or depth was said.
static UNFOUND_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a program whose image or depth did not suit was said.
static UNSUITED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the reflections' depth taken from the one kept was said.
static KEPT_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the pre-pass's depth being kept was said.
static KEEPING_SAID: AtomicBool = AtomicBool::new(false);

/// The reflections' programs whose views were told for want of an image
/// or depth.
static UNFOUND_TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The most reflections' programs whose views are told.
const UNFOUND_TOLD_MOST: usize = 16;

/// The seconds between the reflections' tally lines, and between the
/// lines of what came after each program.
const TALLY_SECONDS: f32 = 10.0;

/// Since the last line of what came after each program, a program each in
/// [`Program::ALL`]'s order: the dispatches the fill light ran after, those
/// it left as the title made them, and of the diffuse resolve's those left
/// to blend the light of a gather it lifted, as [`Came`] numbers them.
static COUNTS: [[AtomicU64; 3]; 7] = [const { [const { AtomicU64::new(0) }; 3] }; 7];

/// What came after a dispatch of a program the fill light follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Came {
    /// The fill light ran after it.
    Ran = 0,
    /// It was left as the title made it.
    Left = 1,
    /// A diffuse resolve left as the title made it, as the light of the
    /// gather it blends was lifted.
    Fed = 2,
}

/// Values noted and forgotten, at most a number of them, the oldest let go
/// first: the recordings whose grid was made after a gather, and the
/// gathers' light lifted that no resolve has read since.
#[derive(Debug)]
pub struct Marks {
    /// The values, oldest first.
    kept: Vec<u64>,
    /// The most kept.
    most: usize,
}

impl Marks {
    /// None noted, `most` kept at most.
    pub const fn new(most: usize) -> Self {
        Self {
            kept: Vec::new(),
            most,
        }
    }

    /// Notes `value`, letting the oldest go past the most kept.
    pub fn note(&mut self, value: u64) {
        if self.kept.contains(&value) {
            return;
        }
        if self.kept.len() >= self.most {
            self.kept.remove(0);
        }
        self.kept.push(value);
    }

    /// Whether `value` is noted.
    pub fn has(&self, value: u64) -> bool {
        self.kept.contains(&value)
    }

    /// Whether `value` was noted, forgetting it.
    pub fn take(&mut self, value: u64) -> bool {
        let at = self.kept.iter().position(|&kept| kept == value);
        if let Some(at) = at {
            self.kept.remove(at);
        }
        at.is_some()
    }
}

/// The list recordings, by [`HostList::recording`], whose estimate's grid
/// was made after a gather: a frame's gathers run in parts over the
/// picture, each lifted whole, the grid made after the first.
static GRIDDED: Mutex<Marks> = Mutex::new(Marks::new(8));

/// The title addresses of the gathers' light lifted that no diffuse resolve
/// has read since.
static FED: Mutex<Marks> = Mutex::new(Marks::new(8));

/// Whether the lift after the diffuse resolve, for want of a lifted gather,
/// was said.
static FALLBACK_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the gather's light lifted was said.
static GATHER_SAID: AtomicBool = AtomicBool::new(false);

/// The keeper's dispatches met so far, followed or left: one a frame the
/// title draws the world in. The frames begun outnumber them while it
/// shows a screen without the world, and the dispatches of one frame,
/// recorded while the next one begins, can fall on either side of a frame
/// begun, so a program's frames can only be told by its dispatches against
/// these.
static WORLD_FRAMES: AtomicU64 = AtomicU64::new(0);

/// When the last line of what came after each program was told, with the
/// frames begun and the frames of the world then; none before the first
/// count.
static COUNTS_TOLD: Mutex<Option<(Instant, u64, u64)>> = Mutex::new(None);

/// A title program the fill light follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    /// The gather of the screen probes' diffuse light at each pixel, which
    /// the resolve then blends with its own light of the frames before.
    Gather,
    /// The resolve of the screen probes' diffuse light.
    Diffuse,
    /// The keeper of the light visible surfaces send out.
    Emitted,
    /// The last pass over the light the air scatters before it is summed
    /// along the view.
    Haze,
    /// The miss program of the reflection rays, not the volumetric or the
    /// screen probes' one.
    Reflections,
    /// The pre-pass of the reflection rays of opaque surfaces, which reads
    /// the picture's depth as the miss program after it may not.
    PrePass,
    /// The last pass over the light transparent surfaces and particles are
    /// drawn with, a volume of the view.
    Particles,
}

impl Program {
    /// Every program, in the order the line of what came after each tells
    /// them.
    pub const ALL: [Self; 7] = [
        Self::Emitted,
        Self::Gather,
        Self::Diffuse,
        Self::PrePass,
        Self::Reflections,
        Self::Haze,
        Self::Particles,
    ];

    /// Its place in [`Program::ALL`].
    pub const fn index(self) -> usize {
        match self {
            Self::Emitted => 0,
            Self::Gather => 1,
            Self::Diffuse => 2,
            Self::PrePass => 3,
            Self::Reflections => 4,
            Self::Haze => 5,
            Self::Particles => 6,
        }
    }

    /// Whether the fill light lifts the diffuse light this program wrote.
    pub const fn lifts(self) -> bool {
        matches!(self, Self::Gather | Self::Diffuse)
    }
}

/// The names the fill light knows its programs by.
#[derive(Debug, Clone, Copy)]
pub struct Known {
    /// The gather's, which its containers follow with its four variant
    /// digits, each a digit and `_`.
    pub gather: Named,
    /// The diffuse resolve's.
    pub diffuse: Named,
    /// The keeper's.
    pub emitted: Named,
    /// The haze pass's.
    pub haze: Named,
    /// The reflections' miss program's, which its containers follow with
    /// the eight hex digits of a variant and `_`.
    pub reflections: Named,
    /// The opaque surfaces' reflection pre-pass's, which begins the names
    /// of its variants.
    pub pre_pass: Named,
    /// The particles' light's last pass's.
    pub particles: Named,
}

/// The title's names.
const TITLE: Known = Known {
    gather: Named {
        length: 15,
        hash: 0xc55b_47c7_cbe0_48bc,
    },
    diffuse: Named {
        length: 31,
        hash: 0x29db_9b1e_7101_035a,
    },
    emitted: Named {
        length: 27,
        hash: 0xbf86_bed2_7f1e_1975,
    },
    haze: Named {
        length: 41,
        hash: 0x5e42_4180_d956_b43c,
    },
    reflections: Named {
        length: 11,
        hash: 0x7471_fc99_f17a_0d35,
    },
    pre_pass: Named {
        length: 20,
        hash: 0x29d3_7b3d_c140_318a,
    },
    particles: Named {
        length: 21,
        hash: 0x157e_2a5d_2331_a116,
    },
};

/// The program a compute container is, among those the fill light
/// follows.
pub fn program(container: &[u8]) -> Option<Program> {
    program_among(container, &TITLE)
}

/// The program of `known` a container is: the first whose name it holds,
/// in the order the diffuse resolve, the keeper, the haze pass, the opaque
/// surfaces' reflection pre-pass, the particles' light's last pass, the
/// reflections' miss program followed by a variant, then the gather
/// followed by its four variant digits.
pub fn program_among(container: &[u8], known: &Known) -> Option<Program> {
    if names(container, known.diffuse) {
        Some(Program::Diffuse)
    } else if names(container, known.emitted) {
        Some(Program::Emitted)
    } else if names(container, known.haze) {
        Some(Program::Haze)
    } else if names(container, known.pre_pass) {
        Some(Program::PrePass)
    } else if names(container, known.particles) {
        Some(Program::Particles)
    } else if names_variant(container, known.reflections) {
        Some(Program::Reflections)
    } else if names_digits(container, known.gather) {
        Some(Program::Gather)
    } else {
        None
    }
}

/// Whether `container` holds the name of `named` followed by four digits,
/// each with `_` after it.
fn names_digits(container: &[u8], named: Named) -> bool {
    places(container, named).any(|at| {
        let from = at + named.length;
        container.get(from..from + 8).is_some_and(|tail| {
            tail.as_chunks::<2>()
                .0
                .iter()
                .all(|pair| pair[0].is_ascii_digit() && pair[1] == b'_')
        })
    })
}

/// Whether `container` holds the name of `named` followed by eight hex
/// digits and `_`.
fn names_variant(container: &[u8], named: Named) -> bool {
    places(container, named).any(|at| {
        let from = at + named.length;
        container
            .get(from..from + 9)
            .is_some_and(|tail| tail[..8].iter().all(u8::is_ascii_hexdigit) && tail[8] == b'_')
    })
}

/// How much light the fill light gives where the title's rays found
/// nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Amount {
    /// None: the title's own light.
    Off,
    /// This share of the estimate.
    Estimate(f32),
    /// An even light of this level, shaded as the estimate is.
    Even(f32),
}

/// A finite number above zero that `text` holds, spaces around it allowed.
fn above_zero(text: &str) -> Option<f32> {
    text.trim()
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite() && *value > 0.0)
}

/// The amount `text` asks for: `constant:` and a level for an even light,
/// a share of the estimate, off for anything else, zero and below among
/// them.
pub fn read_amount(text: &str) -> Amount {
    let text = text.trim();
    match text.strip_prefix("constant:") {
        Some(level) => above_zero(level).map_or(Amount::Off, Amount::Even),
        None => above_zero(text).map_or(Amount::Off, Amount::Estimate),
    }
}

/// What reflection rays that found nothing get.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reflected {
    /// The share of the estimate along the reflected direction.
    pub share: f32,
    /// The share of the title's sky kept, 0 to 1, made no brighter than
    /// the estimate.
    pub sky: f32,
}

/// What `text` asks of reflections, `<share>[,<sky>]`: none unless the
/// share is a finite number above zero; a sky out of 0 to 1 is cut to it,
/// one that is no number or missing is 0.
pub fn read_reflected(text: &str) -> Option<Reflected> {
    let mut parts = text.split(',').map(|part| {
        part.trim()
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())
    });
    let share = parts.next().flatten().filter(|share| *share > 0.0)?;
    let sky = parts
        .next()
        .flatten()
        .map_or(0.0, |sky| sky.clamp(0.0, 1.0));
    Some(Reflected { share, sky })
}

/// The haze ceiling `text` gives: a finite number above zero, else 0,
/// which leaves the haze as the title made it.
pub fn read_haze(text: &str) -> f32 {
    above_zero(text).unwrap_or(0.0)
}

/// The haze ceiling `RAVANA_AMBIENT_AIR` gives as `text`: none, as the
/// launcher leaves it, is 0, the haze as the title made it.
pub fn haze_ceiling(text: Option<&str>) -> f32 {
    text.map_or(0.0, read_haze)
}

/// The particles' ceiling `RAVANA_AMBIENT_PARTICLES` gives as `text`:
/// [`PARTICLES_UNSET`] where it is unset, else a finite number above zero,
/// and 0, the light as the title made it, for `0` and anything else.
pub fn particles_ceiling(text: Option<&str>) -> f32 {
    text.map_or(PARTICLES_UNSET, |text| above_zero(text).unwrap_or(0.0))
}

/// The floor `text` gives: a finite number above zero, no higher than
/// [`FLOOR_MOST`]; else 0, no floor.
pub fn read_floor(text: &str) -> f32 {
    above_zero(text).map_or(0.0, |level| level.min(FLOOR_MOST))
}

/// The creases' strength and reach `text` gives, `<strength>,<metres>`:
/// each that reads as a number in place of [`CREASES_UNSET`]'s.
pub fn read_creases(text: &str) -> [f32; 2] {
    let mut creases = CREASES_UNSET;
    for (kept, part) in creases.iter_mut().zip(text.split(',')) {
        if let Ok(value) = part.trim().parse() {
            *kept = value;
        }
    }
    creases
}

/// The reflections' shading `text` gives, `<blocked share>,<reach
/// metres>`: none for `0`; else each part that reads as a finite number in
/// place of [`SHADE_UNSET`]'s, the share held to 0 to 1 and the reach to a
/// quarter of a metre to 8 metres.
pub fn read_shade(text: &str) -> Option<[f32; 2]> {
    if text.trim() == "0" {
        return None;
    }
    let mut shade = SHADE_UNSET;
    for (kept, part) in shade.iter_mut().zip(text.split(',')) {
        if let Ok(value) = part.trim().parse::<f32>()
            && value.is_finite()
        {
            *kept = value;
        }
    }
    Some([shade[0].clamp(0.0, 1.0), shade[1].clamp(0.25, 8.0)])
}

/// What reflections' stand-ins are made of and how they are shaded.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a switch of its own that the passes read apart"
)]
pub struct Gloss {
    /// Whether they take the room's light by direction, the alpha layer's
    /// from the glass's own depth.
    pub room: bool,
    /// Their shading: the share of the stand-in a held way keeps and the
    /// ways' reach in metres; none for none.
    pub shade: Option<[f32; 2]>,
    /// Whether they keep the game's sky where their way reaches the sky
    /// inside the picture.
    pub sky_kept: bool,
    /// Whether, with the sky kept, they keep it too where their way leaves
    /// the picture through its top over the sky and the memory is sure it
    /// saw the sky that way.
    pub sky_above: bool,
    /// Whether, shaded, a held way brings the light of the surface holding
    /// it where the picture shows the side it meets, and the creases are
    /// left to the diffuse light.
    pub held: bool,
}

impl Gloss {
    /// What the switches give unset: the room's light, the shading at
    /// [`SHADE_UNSET`], the sky kept inside the picture and above it, and
    /// the holders' light.
    pub const UNSET: Self = Self {
        room: true,
        shade: Some(SHADE_UNSET),
        sky_kept: true,
        sky_above: true,
        held: true,
    };
}

/// The fill light's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a switch of its own that the passes read apart"
)]
pub struct Settings {
    /// How much light dark areas get.
    pub amount: Amount,
    /// What reflection rays that found nothing get; none for the sky.
    pub reflected: Option<Reflected>,
    /// The most the air scatters as a multiple of the light around; 0 for
    /// what the title has.
    pub haze: f32,
    /// The most the light transparent surfaces, particles and the air's
    /// haze are drawn with may be, as a multiple of the room's light at its
    /// level, or of the surfaces' slow mean where no level is kept, beside
    /// light for dark areas or reflections; 0 for what the title has.
    pub particles: f32,
    /// The creases' strength and reach in metres.
    pub creases: [f32; 2],
    /// The floor of light every place the resolve leaves gets; 0 for
    /// none.
    pub floor: f32,
    /// Whether the estimate leaves the fill light's own light out.
    pub own_only: bool,
    /// Whether the alpha layer's reflections are followed.
    pub alpha_too: bool,
    /// What reflections' stand-ins are made of and how they are shaded.
    pub gloss: Gloss,
    /// Whether the share of the sky a surface sees holds back a way above
    /// the picture where the memory saw a surface that way.
    pub sky_seen: bool,
    /// Whether the lift leaves its creases out, as the game's final gather
    /// shades the lifted light in its own screen-space cones.
    pub game_cones: bool,
    /// Whether the share of the sky a surface sees counts a way held only
    /// by a surface at least two metres off, as the game's own cones shade
    /// what stands nearer.
    pub sky_far: bool,
    /// Whether the share of the sky the lift reads is the steady one each
    /// grid point keeps.
    pub sky_steady: bool,
    /// Whether under a ceiling the game's own light is cut to the share of
    /// the sky the place sees, its ways passing under the ceiling holding.
    pub cover: bool,
    /// Whether the estimate the lift adds and holds the game's light under
    /// follows a level each grid point keeps settled, rising fast and
    /// falling slowly.
    pub hold_settle: bool,
    /// Whether the gather's light is lifted before the diffuse resolve
    /// takes it, the resolve then left as the game made it.
    pub gather: bool,
    /// Whether the lift reads the grid at each texel's own place.
    pub smooth: bool,
    /// Whether a texel none of the four points around it shows the surface
    /// of takes the light of those further around.
    pub thin: bool,
    /// Whether the game's own light is held under four times the estimate
    /// only where a ceiling stands over the place.
    pub open: bool,
    /// Whether the grid is spread by threads sharing each point's tiles.
    pub split: bool,
    /// Whether the way up from a place finds a ceiling from a tenth of a
    /// metre up, and a roof the picture shows from above, as a car's over
    /// the figures in it.
    pub roofs: bool,
    /// Whether, where the way up from a place leaves the picture through
    /// its top, the memory's say on the sky that way is taken softly,
    /// between its cells and by how sure they are, so the hold moves
    /// smoothly across the screen and from frame to frame.
    pub open_soft: bool,
}

impl Settings {
    /// The settings the switches give, under host structures where this
    /// run builds them and under the game's fallback light where it is
    /// taken and the fill light not kept beside it.
    fn read() -> Self {
        Self {
            amount: AMOUNT.get().map_or(Amount::Off, read_amount),
            reflected: REFLECTED.get().and_then(read_reflected),
            haze: haze_ceiling(HAZE.get()),
            particles: particles_ceiling(PARTICLES.get()),
            creases: CREASES.get().map_or(CREASES_UNSET, read_creases),
            floor: FLOOR.get().map_or(0.0, read_floor),
            own_only: OWN_ONLY.on(),
            alpha_too: ALPHA_LAYER.get().is_none_or(|text| text.trim() != "0"),
            gloss: Gloss {
                room: ROOM.on(),
                shade: SPECULAR_SHADE.get().map_or(Some(SHADE_UNSET), read_shade),
                sky_kept: SKY_KEPT.on(),
                sky_above: SKY_ABOVE.on(),
                held: HELD.on(),
            },
            sky_seen: SKY_SEEN.on(),
            game_cones: GAME_CONES.on(),
            sky_far: SKY_FAR.on(),
            sky_steady: SKY_STEADY.on(),
            cover: COVER.on(),
            hold_settle: HOLD_SETTLE.on(),
            gather: GATHER.on(),
            smooth: SMOOTH.on(),
            thin: THIN.on(),
            open: OPEN.on(),
            split: SPREAD_SPLIT.on(),
            roofs: ROOFS.on(),
            open_soft: OPEN_SOFT.on(),
        }
        .under(
            crate::structures::on()
                || under_fallback(crate::unbuilt::fallback_taken(), WITH_FALLBACK.on()),
        )
    }

    /// These settings where host structures are `built`, or the game's
    /// fallback light stands in: no light for dark areas, no floor of it,
    /// none for reflections, and no haze or particles' ceiling, as the
    /// game's own light then finds what the fill light makes up for.
    #[must_use]
    pub fn under(self, built: bool) -> Self {
        if !built {
            return self;
        }
        Self {
            amount: Amount::Off,
            reflected: None,
            haze: 0.0,
            particles: 0.0,
            floor: 0.0,
            ..self
        }
    }

    /// Whether anything is asked of the fill light: light for dark areas,
    /// a floor of it, or light for reflections. The ceiling on the
    /// particles' light runs only beside light for dark areas or
    /// reflections and asks for nothing on its own, so with both left to
    /// the game it is not held and the fill light does nothing but a floor.
    pub fn asked(&self) -> bool {
        self.amount != Amount::Off || self.reflected.is_some() || self.floor > 0.0
    }

    /// Whether the fill light follows reflection rays of `layer`: the
    /// opaque layer's, and the alpha layer's unless left out.
    pub fn follows_layer(&self, layer: u32) -> bool {
        layer == OPAQUE_LAYER || (self.alpha_too && layer == ALPHA_LAYER_RAYS)
    }

    /// Whether the grid is spread split: asked for, and covered places not,
    /// whose share of the sky only the spread a thread a point finds.
    pub const fn splits(&self) -> bool {
        self.split && !self.cover
    }

    /// These settings for the passes after `program`: after the gather, no
    /// settled hold and no steady share, as the game's resolve blends what
    /// the lift leaves with its own light of the frames before, carried to
    /// where each place now is; a memory of the grid's, whose points stand
    /// still on the screen, would hold what passed under them there.
    #[must_use]
    pub fn for_program(self, program: Program) -> Self {
        if program != Program::Gather {
            return self;
        }
        Self {
            hold_settle: false,
            sky_steady: false,
            ..self
        }
    }
}

/// Whether the game's fallback light stands in for the fill light: the
/// fallback `taken`, and the fill light not `kept` beside it.
pub fn under_fallback(taken: Option<bool>, kept: bool) -> bool {
    taken == Some(true) && !kept
}

/// The settings, read the first time.
pub fn settings() -> &'static Settings {
    static SETTINGS: OnceLock<Settings> = OnceLock::new();
    SETTINGS.get_or_init(Settings::read)
}

/// Why the fill light leaves a program's output as the title made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// Nothing is asked of it after this program.
    Unasked,
    /// No frame's light has been sampled yet for an estimate.
    Early,
    /// The haze is left as it is: no ceiling, or an even light.
    Haze,
}

/// The share of the estimate and the even level the fill light gives
/// after `program` with `settings`, a frame's light `sampled` or not yet:
/// the reflections take theirs, their pre-pass has its depth kept whenever
/// they are asked for, giving nothing, the particles' light is held under
/// its ceiling as the share once a frame's light is sampled and only while
/// light for dark areas or reflections is asked, the keeper samples even
/// when only the reflections ask, the gather is lifted only while its
/// switch asks, and the rest take the amount; an estimate waits for a
/// frame's light, and the haze for a ceiling and no even light. With a
/// floor the gather and the resolve are lifted to it with no estimate
/// while none is asked or no frame's light is sampled yet.
///
/// # Errors
///
/// Returns why the program's output is left as it is.
pub fn plan(program: Program, settings: &Settings, sampled: bool) -> Result<(f32, f32), Left> {
    if program == Program::Gather && !settings.gather {
        return Err(Left::Unasked);
    }
    let (share, even) = match (program, settings.amount, settings.reflected) {
        (Program::Reflections, _, reflected) => {
            let reflected = reflected.ok_or(Left::Unasked)?;
            (reflected.share, reflected.sky)
        }
        (Program::PrePass, _, reflected) => {
            reflected.ok_or(Left::Unasked)?;
            return Ok((0.0, 0.0));
        }
        (Program::Particles, amount, reflected) => {
            if settings.particles <= 0.0 || (amount == Amount::Off && reflected.is_none()) {
                return Err(Left::Unasked);
            }
            return if sampled {
                Ok((settings.particles, 0.0))
            } else {
                Err(Left::Early)
            };
        }
        (Program::Emitted, Amount::Off, Some(_)) => (0.0, 0.0),
        (Program::Diffuse | Program::Gather, Amount::Off, _) if settings.floor > 0.0 => (0.0, 0.0),
        (_, Amount::Off, _) => return Err(Left::Unasked),
        (_, Amount::Estimate(share), _) => (share, 0.0),
        (_, Amount::Even(level), _) => (0.0, level),
    };
    let estimates = program == Program::Reflections || (even <= 0.0 && share > 0.0);
    if program != Program::Emitted && estimates && !sampled {
        if program.lifts() && settings.floor > 0.0 {
            return Ok((0.0, 0.0));
        }
        return Err(Left::Early);
    }
    if program == Program::Haze && (even > 0.0 || settings.haze <= 0.0) {
        return Err(Left::Haze);
    }
    Ok((share, even))
}

/// Whether the passes after a program [`plan`] gives `planned` look in its
/// tables for an image and a depth: not where nothing is asked of them
/// after it or the haze is left as it is, so no depth is sought or said
/// for such a program; one waiting for a frame's light still is, so what
/// it lacks is told.
pub fn looks(planned: Result<(f32, f32), Left>) -> bool {
    !matches!(planned, Err(Left::Unasked | Left::Haze))
}

/// What the passes after a program read and write: PC descriptor handles
/// in the view heap the list has set, and the sizes of their copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Targets {
    /// The image the program wrote.
    pub image: u64,
    /// The picture's depth; the view heap's null 2D shader view after a
    /// program the passes read no depth for.
    pub depth: u64,
    /// The image's width and height.
    pub size: [u32; 2],
    /// The image's depth as a volume, else its layers.
    pub layers: u32,
    /// The depth's width and height.
    pub depth_size: [u32; 2],
    /// The glass's own depth, linear, at the image's size, for the alpha
    /// layer's reflections; none where the passes read none.
    pub origin: Option<u64>,
    /// The camera's rows the reflections' program reads, a raw buffer
    /// view; none where the passes read none.
    pub camera: Option<u64>,
    /// The card address of the depth the reflections' pre-pass read, kept:
    /// where the pass after the pre-pass keeps it, and where the passes
    /// after the reflections read the picture's depth in place of the
    /// depth's view; none where neither.
    pub kept: Option<u64>,
}

/// Whether the ray-tracing structure builder runs, so the title's rays
/// find what they hit.
fn builder_runs() -> bool {
    builder::on() && builder::runs(crate::frames_begun())
}

/// The layer the reflection rays of a dispatch are of: the first word of
/// the first root constants the program reads, from `roots`; `u32::MAX`
/// where it reads none.
pub fn layer(roots: &[Root], resources: &[Binding]) -> u32 {
    resources
        .iter()
        .find(|binding| binding.root == RootKind::Constants)
        .and_then(|binding| match roots.get(usize::from(binding.slot)) {
            Some(Root::Constants(words)) => words.first().copied(),
            _ => None,
        })
        .unwrap_or(u32::MAX)
}

/// After a dispatch of `made` recorded on `pc` of `host`, with the list's
/// `state` and title `heaps`: the fill light's passes when the program is
/// one it follows, an `indirect` dispatch only for the gather, the
/// reflections and their pre-pass, while anything is asked of it and the
/// structure builder does not run. A program nothing is asked of after it,
/// or a haze left as it is, is left before its tables are looked in, so no
/// depth is sought or said for it; else the image and depth are found in
/// the program's tables and judged, the estimate waiting for a frame's
/// light, and only then readied and bound; whatever is missing leaves the
/// program's output as the title made it. After the pre-pass its depth is
/// kept, while the reflections are asked for. With the gather lifted, a
/// diffuse resolve that reads the light of a gather lifted since is left as
/// the title made it, counted as fed, and one that reads none is lifted
/// after as before; the grid the gather's lift reads is made after the
/// first gather a list recording follows.
pub(crate) fn after_dispatch(
    host: &Host,
    pc: &mut HostList,
    (state, heaps): (&DrawState, [usize; 2]),
    made: &HostPipeline,
    indirect: bool,
) {
    let Some(first_stage) = made.stages.first() else {
        return;
    };
    let Some(program) = first_stage.shader.fill_light else {
        return;
    };
    let settings = settings();
    let indirect_followed = matches!(
        program,
        Program::Gather | Program::Reflections | Program::PrePass
    );
    if (indirect && !indirect_followed) || !settings.asked() || builder_runs() {
        return;
    }
    let roots = state.compute.as_slice();
    let resources = first_stage.translation.resources.as_slice();
    if program == Program::PrePass {
        keep_depth(host, pc, (roots, heaps), made, settings);
        return;
    }
    let rays = layer(roots, resources);
    if program == Program::Reflections && !settings.follows_layer(rays) {
        tally(Outcome::Water, settings);
        return;
    }
    let planned = plan(program, settings, SAMPLED.load(Ordering::Relaxed));
    if !looks(planned) {
        return;
    }
    if heaps[0] == 0 {
        count(program, false);
        return;
    }
    let view_heap = unsafe { find::title_heap(heaps[0]) };
    let tables = find::Tables::new(roots, view_heap, (resources, &first_stage.plan));
    if program == Program::Diffuse && settings.gather && planned.is_ok() && resolve_fed(&tables) {
        counted_as(program, Came::Fed);
        return;
    }
    let (image, depth) = picture(&tables, program);
    let (Some(image), Some(depth)) = (image, depth) else {
        unfound(program, &tables, &made.name, settings);
        return;
    };
    if !find::suits(program, &image.shape, &depth.shape()) {
        if !UNSUITED_SAID.swap(true, Ordering::Relaxed) {
            tracing::info!(target: "d3d12", ?program, format = image.shape.format, "the fill light leaves a program as it is: its image or depth is not of the format or size it takes");
        }
        early(program, settings);
        return;
    }
    let Some(passes) = passes::shared(host) else {
        count(program, false);
        return;
    };
    let Ok((share, even)) = planned else {
        early(program, settings);
        return;
    };
    let layer = if program == Program::Reflections {
        rays
    } else {
        OPAQUE_LAYER
    };
    let room = program == Program::Reflections && settings.gloss.room;
    let origin = (room && layer == ALPHA_LAYER_RAYS)
        .then(|| tables.origin(&image.shape))
        .flatten();
    let camera = room.then(|| tables.camera()).flatten();
    let extras = (origin, camera.map(|(place, _)| place));
    let Some(targets) = find::bound(host, pc, (&tables, heaps), (image, depth), extras) else {
        unfound(program, &tables, &made.name, settings);
        return;
    };
    if let Some(rows) = camera.and_then(|(_, address)| rows_at(address)) {
        passes::note_rows(&rows);
    }
    if FOLLOWED.fetch_add(1, Ordering::Relaxed) < FOLLOWED_TOLD {
        let rows = camera.map_or_else(|| String::from("none"), |(_, address)| rows_told(address));
        tracing::info!(target: "d3d12", ?program, layer, size = ?targets.size, share, even, image = ?image.place, depth = %depth.told(), depth_size = ?targets.depth_size, depth_format = depth.shape().format, origin = targets.origin.is_some(), camera = %rows, "the fill light follows a program of the title's");
    }
    if crate::output::card_times::on() {
        pc.time_work(host, crate::output::card_times::Program::Own("fill light"));
    }
    let recording = pc.recording();
    let gridded = program == Program::Gather && marked(&GRIDDED, recording);
    follow(
        pc.list(),
        passes,
        (program, layer),
        &targets,
        (share, even),
        (settings, gridded),
    );
    after_follow(
        program,
        (&tables, &targets),
        (recording, rays, camera.map(|(_, address)| address)),
        settings,
    );
}

/// After the passes followed `program` over `targets`, found in `tables`,
/// in the list recording `recording`: a gather's light noted as lifted and
/// its grid as made; a reflections' dispatch for rays of `rays` counted,
/// with the camera's rows it bound, read at title address `camera`, and the
/// glass's depth.
fn after_follow(
    program: Program,
    (tables, targets): (&find::Tables<'_>, &Targets),
    (recording, rays, camera): (u64, u32, Option<u64>),
    settings: &Settings,
) {
    if program == Program::Gather {
        gathered(tables, recording, targets.size);
    }
    if program != Program::Reflections {
        return;
    }
    if let Some(address) = camera
        && targets.camera.is_some()
    {
        TALLY.cameras.fetch_add(1, Ordering::Relaxed);
        LAST_CAMERA.store(address, Ordering::Relaxed);
    }
    if targets.origin.is_some() {
        TALLY.origins.fetch_add(1, Ordering::Relaxed);
    }
    tally(Outcome::Ran(rays), settings);
}

/// Whether `marks` holds `value`.
fn marked(marks: &Mutex<Marks>, value: u64) -> bool {
    marks
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .has(value)
}

/// Notes `value` in `marks`.
fn mark(marks: &Mutex<Marks>, value: u64) {
    marks
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .note(value);
}

/// After the gather's light, an image of `size` in its tables `tables`, is
/// lifted in the list recording `recording`: the grid noted as made there,
/// and the title address of the light noted as lifted for the resolve that
/// reads it, said the first time.
fn gathered(tables: &find::Tables<'_>, recording: u64, size: [u32; 2]) {
    mark(&GRIDDED, recording);
    let address = tables.address_at(find::GATHER_LIGHT);
    if let Some(address) = address {
        mark(&FED, address);
    }
    if !GATHER_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", ?address, ?size, "the fill light lifts the light the gather leaves, before the diffuse resolve blends it with its own (RAVANA_AMBIENT_GATHER)");
    }
}

/// Whether the diffuse resolve whose tables are `tables` reads the light of
/// a gather lifted since a resolve last read it, which it then forgets;
/// where not, said once, as the lift after it then runs.
fn resolve_fed(tables: &find::Tables<'_>) -> bool {
    let address = tables.address_at(find::GATHERED);
    let fed = address.is_some_and(|address| {
        FED.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(address)
    });
    if !fed && !FALLBACK_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", gathered = ?address, "the fill light lifts after the diffuse resolve: the light it reads was not lifted after a gather");
    }
    fed
}

/// The image and the depth the passes after `program` take from `tables`:
/// for the reflections, the depth their pre-pass read, kept within
/// [`passes::KEPT_FRAMES`] frames of this one at twice the image's size a
/// texel either way, where `RAVANA_AMBIENT_SPECULAR_KEPT_DEPTH` leaves it
/// on, before the depth views their program is given while
/// `RAVANA_AMBIENT_SPECULAR_KEPT_FIRST` leaves that on and after them
/// otherwise, said once; else a depth of the frame's table as before.
fn picture(
    tables: &find::Tables<'_>,
    program: Program,
) -> (Option<find::Hit>, Option<find::Depth>) {
    let kept = (program == Program::Reflections && KEPT_DEPTH.on())
        .then(|| passes::kept(crate::frames_begun()))
        .flatten()
        .map(|(address, size)| find::Depth::Kept {
            address,
            shape: find::kept_shape(size),
        });
    let first = KEPT_FIRST.on();
    let (image, depth) = tables.look(program, (kept, first));
    if matches!(depth, Some(find::Depth::Kept { .. })) && !KEPT_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", first, "the fill light takes the reflections' depth from the one their pre-pass read, kept");
    }
    (image, depth)
}

/// After a dispatch of the reflections' pre-pass, recorded on `pc` of
/// `host` with the compute `roots` and title `heaps` bound, its program
/// the first stage of `made`: the depth it reads kept in the
/// fill light's buffer of its size by a pass right after it, while the
/// reflections are asked for and `RAVANA_AMBIENT_SPECULAR_KEPT_DEPTH`
/// leaves it on; said the first time. Only once that pass is recorded is
/// the buffer the reflections' depth, noted with the frame begun. Its
/// dispatch is counted followed, or left where its depth or the buffer
/// cannot be had, which leaves the depth kept before as it was.
fn keep_depth(
    host: &Host,
    pc: &mut HostList,
    (roots, heaps): (&[Root], [usize; 2]),
    made: &HostPipeline,
    settings: &Settings,
) {
    let program = Program::PrePass;
    if !KEPT_DEPTH.on() || plan(program, settings, true).is_err() {
        return;
    }
    if heaps[0] == 0 {
        count(program, false);
        return;
    }
    let Some(stage) = made.stages.first() else {
        return;
    };
    let name = made.name.as_str();
    let view_heap = unsafe { find::title_heap(heaps[0]) };
    let read = (stage.translation.resources.as_slice(), &stage.plan);
    let tables = find::Tables::new(roots, view_heap, read);
    let Some(depth) = tables.picture_depth() else {
        unfound(program, &tables, name, settings);
        return;
    };
    let Ok(width) = u32::try_from(depth.shape.width) else {
        count(program, false);
        return;
    };
    let size = [width, depth.shape.height];
    let Some(passes) = passes::shared(host) else {
        count(program, false);
        return;
    };
    let Some(kept) = passes::keep_buffer(host, size) else {
        count(program, false);
        return;
    };
    let Some(targets) = find::keeping(host, pc, (&tables, heaps), depth, kept) else {
        unfound(program, &tables, name, settings);
        return;
    };
    if !KEEPING_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", place = ?depth.place, size = ?size, format = depth.shape.format, "the fill light keeps the depth the reflections' pre-pass reads, for the reflections' passes later in the frame");
    }
    if crate::output::card_times::on() {
        pc.time_work(host, crate::output::card_times::Program::Own("fill light"));
    }
    follow(
        pc.list(),
        passes,
        (program, OPAQUE_LAYER),
        &targets,
        (0.0, 0.0),
        (settings, false),
    );
    passes::kept_now(size, crate::frames_begun());
}

/// The camera's rows read from the title's memory at `address`, the first
/// byte of the view the miss program reads them from, for the lines telling
/// the first programs followed; `unread` where the memory cannot be read.
fn rows_told(address: u64) -> String {
    rows_at(address).map_or_else(|| String::from("unread"), |rows| rows_described(&rows))
}

/// The camera's rows in the title's memory at `address`, the first byte of
/// the view the miss program reads them from: nine floats from its byte
/// 16; none where the memory cannot be read.
fn rows_at(address: u64) -> Option<[f32; 9]> {
    let mut bytes = [0_u8; 36];
    let read = address
        .checked_add(16)
        .and_then(|at| usize::try_from(at).ok())
        .is_some_and(|at| ravana_sys::safe::read(at, &mut bytes));
    if !read {
        return None;
    }
    let mut rows = [0.0_f32; 9];
    for (row, word) in rows.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *row = f32::from_le_bytes(*word);
    }
    Some(rows)
}

/// The camera `rows` give, three rows of three as the miss program reads
/// them: its columns, the rays for the right edge, the top and the middle,
/// each with its length, and the dot products of the first two with each
/// other and of each with the third over their lengths.
pub fn rows_described(rows: &[f32; 9]) -> String {
    let column = |at: usize| [rows[at], rows[3 + at], rows[6 + at]];
    let [right, up, ahead] = [column(0), column(1), column(2)];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let length = |a: [f32; 3]| dot(a, a).sqrt();
    let cosine = |a: [f32; 3], b: [f32; 3]| dot(a, b) / (length(a) * length(b)).max(1e-9);
    let told = |a: [f32; 3]| format!("({:.3}, {:.3}, {:.3}) {:.3}", a[0], a[1], a[2], length(a));
    format!(
        "right {}, up {}, ahead {}, cosines {:.3} {:.3} {:.3}",
        told(right),
        told(up),
        told(ahead),
        cosine(right, up),
        cosine(right, ahead),
        cosine(up, ahead)
    )
}

/// What reflections of `layer` are filled with under `settings`: the room's
/// light, the opaque layer's passes keeping it, or the estimate as before.
pub fn filled_by(settings: &Settings, layer: u32) -> passes::Rays {
    match (settings.gloss.room, layer) {
        (false, _) => passes::Rays::Estimate,
        (true, ALPHA_LAYER_RAYS) => passes::Rays::AlphaRoom,
        (true, _) => passes::Rays::OpaqueRoom,
    }
}

/// Records on `list` the passes after `program` over `targets`, for rays of
/// `layer` after the reflections, giving `share` of the estimate or an
/// `even` level with `settings`' floor as they stand for the program, the
/// grid left as it is where the list's recording made it after a gather,
/// `gridded`, counted; after the keeper, a frame's light is sampled.
fn follow(
    list: &ID3D12GraphicsCommandList,
    passes: &passes::Passes,
    (program, layer): (Program, u32),
    targets: &Targets,
    (share, even): (f32, f32),
    (settings, gridded): (&Settings, bool),
) {
    let settings = settings.for_program(program);
    let lens = passes::lens(LENS_ROWS.on());
    let constants = passes::constants((share, even), targets, &settings, (lens, layer));
    let alone = even > 0.0 || share <= 0.0;
    let planned = passes::steps(program, targets, (alone, filled_by(&settings, layer)));
    let steps = passes::trimmed(planned, (gridded, settings.splits()));
    passes::record(list, passes, targets, &constants, &steps);
    count(program, true);
    if program == Program::Emitted {
        SAMPLED.store(true, Ordering::Relaxed);
    }
}

/// Counts a dispatch left as it is for want of a frame's light or of what
/// the passes need, a reflections' one in their tally too.
fn early(program: Program, settings: &Settings) {
    count(program, false);
    if program == Program::Reflections {
        tally(Outcome::Early, settings);
    }
}

/// Says once that a program's tables held no image or depth the passes
/// take, counts the dispatch left as it is, and for the first
/// [`UNFOUND_TOLD_MOST`] reflections' programs met so tells the views
/// their tables hold.
fn unfound(program: Program, tables: &find::Tables<'_>, name: &str, settings: &Settings) {
    if !UNFOUND_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", ?program, "the fill light leaves a program as it is: its tables hold no image or depth it takes");
    }
    early(program, settings);
    if program != Program::Reflections {
        return;
    }
    let mut told = UNFOUND_TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    if told.len() < UNFOUND_TOLD_MOST && !told.iter().any(|seen| seen == name) {
        told.push(name.to_owned());
        drop(told);
        tracing::info!(target: "d3d12", pipeline = name, views = %tables.described(), "the fill light found no image or depth among a reflections program's views");
    }
}

/// What came of a dispatch of the reflections' miss program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The fill light ran after it, for rays of this layer.
    Ran(u32),
    /// Left as the title made it: rays of water, or of a layer left out.
    Water,
    /// Left as the title made it: before a frame's light was sampled, or
    /// with no image or depth the passes take.
    Early,
}

/// The reflections' counts since the last line.
#[derive(Debug)]
struct Tally {
    /// Dispatches the fill light ran after.
    ran: AtomicU64,
    /// Dispatches of water or of a layer left out.
    water: AtomicU64,
    /// Dispatches before a frame's light, or with nothing to take.
    early: AtomicU64,
    /// The layers it ran for: bit 0 opaque, 1 alpha, 2 water, 3 others.
    layers: AtomicU64,
    /// Dispatches it ran after with the camera's rows bound.
    cameras: AtomicU64,
    /// Alpha dispatches it ran after with the glass's own depth bound.
    origins: AtomicU64,
}

/// The reflections' tally.
static TALLY: Tally = Tally {
    ran: AtomicU64::new(0),
    water: AtomicU64::new(0),
    early: AtomicU64::new(0),
    layers: AtomicU64::new(0),
    cameras: AtomicU64::new(0),
    origins: AtomicU64::new(0),
};

/// When the last tally line was told, with the frames of the world then;
/// none before the first count.
static TALLY_TOLD: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

/// The title address of the camera's rows the last reflections' dispatch
/// followed bound, for the tally line; 0 for none since the last line.
static LAST_CAMERA: AtomicU64 = AtomicU64::new(0);

/// The layers bits `layers` names, opaque, alpha, water and others, as a
/// list; `none` for none.
pub fn layer_names(layers: u64) -> String {
    let named: Vec<&str> = [(1, "opaque"), (2, "alpha"), (4, "water"), (8, "other")]
        .into_iter()
        .filter(|(bit, _)| layers & bit != 0)
        .map(|(_, name)| name)
        .collect();
    if named.is_empty() {
        String::from("none")
    } else {
        named.join(", ")
    }
}

/// Counts `outcome` while the reflections are asked for; once ten seconds
/// have passed since the first count or the last line, an info line tells
/// the counts beside the frames of the world, so a run shows the fill
/// light ran after the reflections, twice a frame, and for which layers,
/// how many had the camera's rows and the glass's own depth, the rows the
/// last of them read as the title's memory holds them now, and the
/// stand-in, shading and sky the settings ask for.
fn tally(outcome: Outcome, settings: &Settings) {
    let Some(reflected) = settings.reflected else {
        return;
    };
    let counts = &TALLY;
    match outcome {
        Outcome::Ran(layer) => {
            counts.ran.fetch_add(1, Ordering::Relaxed);
            counts.layers.fetch_or(1 << layer.min(3), Ordering::Relaxed);
        }
        Outcome::Water => {
            counts.water.fetch_add(1, Ordering::Relaxed);
        }
        Outcome::Early => {
            counts.early.fetch_add(1, Ordering::Relaxed);
        }
    }
    let world = WORLD_FRAMES.load(Ordering::Relaxed);
    let now = Instant::now();
    let mut told = TALLY_TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some((since, from)) = *told else {
        *told = Some((now, world));
        return;
    };
    let seconds = now.duration_since(since).as_secs_f32();
    if seconds < TALLY_SECONDS {
        return;
    }
    *told = Some((now, world));
    drop(told);
    let rows = match LAST_CAMERA.swap(0, Ordering::Relaxed) {
        0 => String::from("none"),
        address => rows_told(address),
    };
    tracing::info!(
        target: "d3d12",
        camera = %rows,
        share = reflected.share,
        sky = reflected.sky,
        room = settings.gloss.room,
        shade = ?settings.gloss.shade,
        sky_kept = settings.gloss.sky_kept,
        sky_above = settings.gloss.sky_above,
        held = settings.gloss.held,
        sky_seen = settings.sky_seen,
        sky_far = settings.sky_far,
        sky_steady = settings.sky_steady,
        cover = settings.cover,
        hold_settle = settings.hold_settle,
        "the fill light after the reflections in {seconds:.0} s: {} dispatches in {} frames of the world, layers {}, each followed before the screen-space resolve, {} with the camera's rows and {} of glass with its own depth; {} of water or a layer left out and {} early or without their views left as they were",
        counts.ran.swap(0, Ordering::Relaxed),
        world.saturating_sub(from),
        layer_names(counts.layers.swap(0, Ordering::Relaxed)),
        counts.cameras.swap(0, Ordering::Relaxed),
        counts.origins.swap(0, Ordering::Relaxed),
        counts.water.swap(0, Ordering::Relaxed),
        counts.early.swap(0, Ordering::Relaxed),
    );
}

/// Counts a dispatch of `program` the fill light ran after, when
/// `followed`, else one it left as the title made it, as [`counted_as`]
/// does.
fn count(program: Program, followed: bool) {
    counted_as(program, if followed { Came::Ran } else { Came::Left });
}

/// Counts a dispatch of `program` as `came` says, a keeper's among the
/// frames of the world whatever came; once ten seconds have passed since
/// the first count or the last line, an info line tells each program's
/// dispatches the fill light ran after and those it left, and the diffuse
/// resolve's left to blend a lifted gather, beside the frames begun and the
/// frames of the world, so a run shows whether each is followed in every
/// frame that draws the world: the keeper, the diffuse resolve and the haze
/// pass once a frame, the gather in each of its parts, the reflections
/// twice, and with the gather lifted the resolve fed in every frame and
/// lifted after only where its gather was not.
fn counted_as(program: Program, came: Came) {
    if program == Program::Emitted {
        WORLD_FRAMES.fetch_add(1, Ordering::Relaxed);
    }
    COUNTS[program.index()][came as usize].fetch_add(1, Ordering::Relaxed);
    let frame = crate::frames_begun();
    let world = WORLD_FRAMES.load(Ordering::Relaxed);
    let now = Instant::now();
    let mut told = COUNTS_TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some((since, from, world_from)) = *told else {
        *told = Some((now, frame, world));
        return;
    };
    let seconds = now.duration_since(since).as_secs_f32();
    if seconds < TALLY_SECONDS {
        return;
    }
    *told = Some((now, frame, world));
    drop(told);
    let counts = Program::ALL.map(|each| {
        COUNTS[each.index()]
            .each_ref()
            .map(|kept| kept.swap(0, Ordering::Relaxed))
    });
    tracing::info!(
        target: "d3d12",
        "the fill light in {seconds:.0} s: {} frames begun and {} frames of the world, as the keeper's dispatches count them; each program's dispatches it ran after and those it left as the title made them, and the diffuse resolve's fed a lifted gather: {}",
        frame.saturating_sub(from),
        world.saturating_sub(world_from),
        counted(&counts),
    );
}

/// Each program's counts `counts`, in [`Program::ALL`]'s order: the
/// dispatches the fill light ran after and those it left, and for the
/// diffuse resolve those it left to blend a lifted gather, as the line of
/// what came after each program tells them.
pub fn counted(counts: &[[u64; 3]; 7]) -> String {
    Program::ALL
        .iter()
        .zip(counts)
        .map(|(program, [ran, left, fed])| {
            if *program == Program::Diffuse {
                format!("{program:?} {ran}, {left}, {fed} fed")
            } else {
                format!("{program:?} {ran}, {left}")
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod motion;

#[cfg(test)]
mod rooms;

#[cfg(test)]
mod scenes;

#[cfg(test)]
mod tests;
