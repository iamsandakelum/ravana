//! The frame watch, `RAVANA_FRAME_WATCH`, only with 1: every picture the
//! title presents is measured on the card by one group of threads in the
//! present's own list, 64 columns by 36 rows of its pixels in six bands
//! from the top, each band's light, brightest light, black pixels, NaNs
//! and infinities written into a buffer the processor reads once the card
//! is past that list, a few presents later, never waited for. A frame of
//! the world, one of at least 1,000 draws, that turns mostly black in the
//! whole picture or in its upper third, where the sky is when the camera
//! looks ahead, right after three normal ones, or that holds NaN or
//! infinity right after three that held none, is told in one warning: the
//! frame, what fell and by how much, the bands before and now, and the
//! exposure the game drew its picture with as its upscale call gives it.
//! The first such frame in a minute, at most three a session, has the
//! frame after next kept whole, as `RAVANA_CAPTURE_TARGETS` keeps one:
//! its picture, every texture it draws with the NaNs and infinities each
//! holds, and its calls, in the logs folder. It is a tool for chasing such
//! a frame, off by default: in play what it caught were the game's own
//! black screens, and each frame it keeps stalls.
//!
//! The sky is watched apart, `RAVANA_SKY_WATCH`, on unless 0
//! ([`super::sky_watch`]): where the game's upscale call names its depth,
//! as it does while DLSS or FSR answers it, a second group reads the depth
//! within the render's extent at the same 64 by 36 points, every present
//! whatever `RAVANA_FRAME_WATCH` says: the sky is the points whose depth is
//! exactly 0, the pixels the game's sky pass fills, and each band keeps
//! its sky points, their light and the light of the others. With the
//! frame watch off, a present whose depth was not named is not measured
//! and the bands are left out.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATES, D3D12_SHADER_BYTECODE, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV,
    ID3D12DescriptorHeap, ID3D12Device, ID3D12GraphicsCommandList, ID3D12PipelineState,
    ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::draw::transition;
use super::sky_watch::Side;
use crate::host::Host;
use crate::list::barrier::laid;
use crate::list::barrier::scopes::TitleTexture;
use crate::memory::factory::{self, Buffer, Kind};
use crate::resource::copies::{self, Ask, PcTexture};

#[cfg(test)]
pub(crate) mod tests;

/// Whether presented frames are watched: `RAVANA_FRAME_WATCH`, only with 1.
static WATCH: Flag = Flag::new("RAVANA_FRAME_WATCH", Rule::OnlyIfOne);

/// Whether presents are measured at all: for the frame watch, or for the
/// sky watch.
fn measuring() -> bool {
    WATCH.on() || super::sky_watch::on()
}

/// Columns of pixels measured across the picture.
pub(crate) const COLUMNS: u32 = 64;

/// Bands the measured rows fall into, from the top.
pub(crate) const BANDS: usize = 6;

/// Rows measured in each band.
pub(crate) const ROWS_PER_BAND: u32 = 6;

/// The bands of the upper third, where the sky is when the camera looks
/// ahead.
const UPPER: Range<usize> = 0..2;

/// Every band.
const WHOLE: Range<usize> = 0..BANDS;

/// A pixel whose brightest channel is below this is black.
const BLACK_LEVEL: f32 = 0.03;

/// The most light one pixel adds to a band's sum.
const CEILING: f32 = 64.0;

/// Bytes of one present's measures in the buffer: sixteen a band, then
/// the sky's from [`SKY_AT`].
const ENTRY_BYTES: u32 = 256;

/// Where the sky's measures lie within a present's: twelve bytes a band.
const SKY_AT: u32 = 128;

/// Words of the sky's measures of a present: three a band.
const SKY_WORDS: usize = BANDS * 3;

/// The calls dropped are told by these many whys.
const DROPS: usize = crate::draw::drops::SPOKEN.len();

/// Presents measured before the first is read again: more than the
/// present lists that can be on the card at once.
const RING: usize = 8;

/// The present slots whose lists keep a view of their own.
const SLOTS: usize = 8;

/// The measuring program: each thread loads six pixels down one column of
/// a band, tells NaNs and infinities by their bits, counts the black ones
/// and sums the light of the rest, and the band's 64 threads add theirs up
/// in shared memory; the first of each band stores its counts packed ten
/// bits each, its light, its brightest light and its pixels.
const SOURCE: &str = r#"
#define ROOT "RootConstants(num32BitConstants = 4, b0), DescriptorTable(SRV(t0)), UAV(u0)"
cbuffer Shape : register(b0) { uint width; uint height; uint at; uint unused; };
Texture2D<float4> picture : register(t0);
RWByteAddressBuffer measures : register(u0);
groupshared float light[COLUMNS * BANDS];
groupshared float brightest[COLUMNS * BANDS];
groupshared uint counts[COLUMNS * BANDS];
uint kind(float value)
{
    uint bits = asuint(value) & 0x7fffffffu;
    return bits > 0x7f800000u ? 1u : (bits == 0x7f800000u ? 2u : 0u);
}
[RootSignature(ROOT)]
[numthreads(COLUMNS, BANDS, 1)]
void main(uint3 thread : SV_GroupThreadID, uint index : SV_GroupIndex)
{
    float sum = 0.0f;
    float top = 0.0f;
    uint black = 0u;
    uint nans = 0u;
    uint infinities = 0u;
    uint x = min((2u * thread.x + 1u) * width / (2u * COLUMNS), width - 1u);
    for (uint row = 0u; row < ROWS_PER_BAND; row++)
    {
        uint down = thread.y * ROWS_PER_BAND + row;
        uint y = min((2u * down + 1u) * height / (2u * ROWS), height - 1u);
        float3 colour = picture.Load(int3(x, y, 0)).rgb;
        uint3 kinds = uint3(kind(colour.r), kind(colour.g), kind(colour.b));
        if (any(kinds == 1u))
        {
            nans += 1u;
        }
        else if (any(kinds == 2u))
        {
            infinities += 1u;
        }
        else
        {
            float most = max(colour.r, max(colour.g, colour.b));
            float seen = min(dot(max(colour, 0.0f), float3(0.2126f, 0.7152f, 0.0722f)), CEILING);
            black += most < BLACK_LEVEL ? 1u : 0u;
            sum += seen;
            top = max(top, seen);
        }
    }
    light[index] = sum;
    brightest[index] = top;
    counts[index] = black | (nans << 10) | (infinities << 20);
    GroupMemoryBarrierWithGroupSync();
    for (uint step = COLUMNS / 2u; step > 0u; step >>= 1)
    {
        if (thread.x < step)
        {
            light[index] += light[index + step];
            brightest[index] = max(brightest[index], brightest[index + step]);
            counts[index] += counts[index + step];
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (thread.x == 0u)
    {
        measures.Store4(at + thread.y * 16u, uint4(counts[index], asuint(light[index]), asuint(brightest[index]), COLUMNS * ROWS_PER_BAND));
    }
}
"#;

/// The measuring program's source with its sizes and levels defined.
fn source() -> String {
    format!(
        "#define COLUMNS {COLUMNS}\n#define BANDS {BANDS}\n#define ROWS_PER_BAND {ROWS_PER_BAND}\n#define ROWS {}\n#define BLACK_LEVEL {BLACK_LEVEL:?}f\n#define CEILING {CEILING:?}f\n{SOURCE}",
        ROWS_PER_BAND * u32::try_from(BANDS).unwrap_or(0)
    )
}

/// The measuring program, compiled once.
///
/// # Errors
///
/// The compiler's words.
fn program() -> Result<&'static [u8], String> {
    static CODE: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();
    CODE.get_or_init(|| {
        ravana_d3d::compile_hlsl(&source(), "main", "cs_5_1").map_err(|error| error.to_string())
    })
    .as_deref()
    .map_err(Clone::clone)
}

/// The sky's program: each thread reads the depth at the same six points
/// down one column of a band as the measuring program reads the picture,
/// within the depth's extent given apart; a point whose depth is exactly 0
/// is the sky's, and its pixel's light, finite, is added to the sky's, any
/// other's to the rest's; the band's 64 threads add theirs up in shared
/// memory and the first of each band stores the band's sky points, their
/// light and the rest's.
const SKY_SOURCE: &str = r#"
#define ROOT "RootConstants(num32BitConstants = 8, b0), DescriptorTable(SRV(t0)), DescriptorTable(SRV(t1)), UAV(u0)"
cbuffer Shape : register(b0) { uint width; uint height; uint at; uint depth_width; uint depth_height; uint unused0; uint unused1; uint unused2; };
Texture2D<float4> picture : register(t0);
Texture2D<float> depth : register(t1);
RWByteAddressBuffer measures : register(u0);
groupshared float light[COLUMNS * BANDS];
groupshared float rests[COLUMNS * BANDS];
groupshared uint skies[COLUMNS * BANDS];
[RootSignature(ROOT)]
[numthreads(COLUMNS, BANDS, 1)]
void main(uint3 thread : SV_GroupThreadID, uint index : SV_GroupIndex)
{
    float sum = 0.0f;
    float rest = 0.0f;
    uint sky = 0u;
    uint x = min((2u * thread.x + 1u) * width / (2u * COLUMNS), width - 1u);
    uint dx = min((2u * thread.x + 1u) * depth_width / (2u * COLUMNS), depth_width - 1u);
    for (uint row = 0u; row < ROWS_PER_BAND; row++)
    {
        uint down = thread.y * ROWS_PER_BAND + row;
        uint y = min((2u * down + 1u) * height / (2u * ROWS), height - 1u);
        uint dy = min((2u * down + 1u) * depth_height / (2u * ROWS), depth_height - 1u);
        float3 colour = picture.Load(int3(x, y, 0)).rgb;
        uint3 bits = asuint(colour) & 0x7fffffffu;
        float seen = all(bits < 0x7f800000u) ? min(dot(max(colour, 0.0f), float3(0.2126f, 0.7152f, 0.0722f)), CEILING) : 0.0f;
        if (depth.Load(int3(dx, dy, 0)) == 0.0f)
        {
            sky += 1u;
            sum += seen;
        }
        else
        {
            rest += seen;
        }
    }
    light[index] = sum;
    rests[index] = rest;
    skies[index] = sky;
    GroupMemoryBarrierWithGroupSync();
    for (uint step = COLUMNS / 2u; step > 0u; step >>= 1)
    {
        if (thread.x < step)
        {
            light[index] += light[index + step];
            rests[index] += rests[index + step];
            skies[index] += skies[index + step];
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (thread.x == 0u)
    {
        measures.Store3(at + thread.y * 12u, uint3(skies[index], asuint(light[index]), asuint(rests[index])));
    }
}
"#;

/// The sky's program's source with its sizes and levels defined.
fn sky_source() -> String {
    format!(
        "#define COLUMNS {COLUMNS}\n#define BANDS {BANDS}\n#define ROWS_PER_BAND {ROWS_PER_BAND}\n#define ROWS {}\n#define CEILING {CEILING:?}f\n{SKY_SOURCE}",
        ROWS_PER_BAND * u32::try_from(BANDS).unwrap_or(0)
    )
}

/// The sky's program, compiled once.
///
/// # Errors
///
/// The compiler's words.
fn sky_program() -> Result<&'static [u8], String> {
    static CODE: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();
    CODE.get_or_init(|| {
        ravana_d3d::compile_hlsl(&sky_source(), "main", "cs_5_1").map_err(|error| error.to_string())
    })
    .as_deref()
    .map_err(Clone::clone)
}

/// One band's measures.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Band {
    /// Pixels measured.
    pub(crate) samples: u32,
    /// Those black.
    pub(crate) black: u32,
    /// Those with a NaN channel.
    pub(crate) nan: u32,
    /// Those with an infinite channel and none a NaN.
    pub(crate) inf: u32,
    /// The light of the finite ones, summed.
    pub(crate) light: f32,
    /// The brightest light among them.
    pub(crate) peak: f32,
}

/// A presented picture's measures, band by band from the top.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Measure {
    /// The bands.
    pub(crate) bands: [Band; BANDS],
}

/// Bands added together.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Region {
    /// Pixels measured.
    pub(crate) samples: u32,
    /// Those black.
    pub(crate) black: u32,
    /// Those NaN or infinite.
    pub(crate) non_finite: u32,
    /// The light of the finite ones, summed.
    pub(crate) light: f32,
}

impl Region {
    /// The light of a finite pixel on average; none without any.
    #[expect(clippy::cast_precision_loss, reason = "counts are at most 2,304")]
    pub(crate) fn mean(&self) -> f32 {
        let finite = self.samples.saturating_sub(self.non_finite);
        if finite == 0 {
            0.0
        } else {
            self.light / finite as f32
        }
    }

    /// The share of its pixels that are black.
    #[expect(clippy::cast_precision_loss, reason = "counts are at most 2,304")]
    pub(crate) fn black_share(&self) -> f32 {
        if self.samples == 0 {
            0.0
        } else {
            self.black as f32 / self.samples as f32
        }
    }

    /// Whether it reads as a normal picture: mostly not black, lit, and
    /// every pixel finite.
    fn normal(&self) -> bool {
        self.black_share() <= NORMAL_BLACK && self.mean() >= NORMAL_LIGHT && self.non_finite == 0
    }
}

impl Measure {
    /// The measures the program stored in `words`, four a band.
    pub(crate) fn of_words(words: &[u32; BANDS * 4]) -> Self {
        let mut measure = Self::default();
        for (band, at) in measure.bands.iter_mut().zip(words.as_chunks::<4>().0) {
            *band = Band {
                samples: at[3],
                black: at[0] & 0x3FF,
                nan: (at[0] >> 10) & 0x3FF,
                inf: (at[0] >> 20) & 0x3FF,
                light: f32::from_bits(at[1]),
                peak: f32::from_bits(at[2]),
            };
        }
        measure
    }

    /// The bands `bands` added together.
    pub(crate) fn region(&self, bands: Range<usize>) -> Region {
        self.bands
            .get(bands)
            .unwrap_or_default()
            .iter()
            .fold(Region::default(), |region, band| Region {
                samples: region.samples + band.samples,
                black: region.black + band.black,
                non_finite: region.non_finite + band.nan + band.inf,
                light: region.light + band.light,
            })
    }

    /// Each band's light on average.
    fn profile(&self) -> [f32; BANDS] {
        let mut means = [0.0; BANDS];
        for (mean, band) in means.iter_mut().zip(0..BANDS) {
            *mean = self.region(band..band + 1).mean();
        }
        means
    }

    /// The NaNs and the infinities of every band.
    fn non_finite(&self) -> (u32, u32) {
        self.bands
            .iter()
            .fold((0, 0), |(nan, inf), band| (nan + band.nan, inf + band.inf))
    }
}

/// One band's sky: the points whose depth is exactly 0, the light of their
/// pixels summed, and that of the others.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct SkyBand {
    /// The sky's points.
    pub(crate) points: u32,
    /// Their light, summed.
    pub(crate) light: f32,
    /// The light of the band's other points, summed.
    pub(crate) rest: f32,
}

/// A frame's sky, band by band from the top.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Sky {
    /// The bands.
    pub(crate) bands: [SkyBand; BANDS],
}

impl Sky {
    /// The sky the program stored in `words`, three a band.
    pub(crate) fn of_words(words: &[u32; SKY_WORDS]) -> Self {
        let mut sky = Self::default();
        for (band, at) in sky.bands.iter_mut().zip(words.as_chunks::<3>().0) {
            *band = SkyBand {
                points: at[0],
                light: f32::from_bits(at[1]),
                rest: f32::from_bits(at[2]),
            };
        }
        sky
    }

    /// Its points in all.
    pub(crate) fn points(&self) -> u32 {
        self.bands.iter().map(|band| band.points).sum()
    }

    /// Its share of the points measured.
    #[expect(clippy::cast_precision_loss, reason = "counts are at most 2,304")]
    pub(crate) fn share(&self) -> f32 {
        let measured = COLUMNS * ROWS_PER_BAND * u32::try_from(BANDS).unwrap_or(1);
        self.points() as f32 / measured as f32
    }

    /// Its light on average; nothing without points.
    #[expect(clippy::cast_precision_loss, reason = "counts are at most 2,304")]
    pub(crate) fn mean(&self) -> f32 {
        let points = self.points();
        if points == 0 {
            0.0
        } else {
            self.bands.iter().map(|band| band.light).sum::<f32>() / points as f32
        }
    }

    /// The light of its other points on average; nothing without any.
    #[expect(clippy::cast_precision_loss, reason = "counts are at most 2,304")]
    pub(crate) fn rest_mean(&self) -> f32 {
        let measured = COLUMNS * ROWS_PER_BAND * u32::try_from(BANDS).unwrap_or(1);
        let others = measured.saturating_sub(self.points());
        if others == 0 {
            0.0
        } else {
            self.bands.iter().map(|band| band.rest).sum::<f32>() / others as f32
        }
    }

    /// It as the sky watch takes it: its share, its light and the rest's.
    pub(crate) fn side(&self) -> Side {
        Side {
            share: self.share(),
            sky: self.mean(),
            ground: self.rest_mean(),
        }
    }
}

/// A frame measured: its number, its measures, the draws it took, the
/// exposure the game's upscale call last gave, its sky where its depth was
/// read, and the calls dropped so far.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Reading {
    /// The title's frame.
    pub(crate) frame: u64,
    /// Its measures.
    pub(crate) measure: Measure,
    /// The draws the title made for it.
    pub(crate) draws: u64,
    /// The exposure its picture was drawn with, when known.
    pub(crate) exposure: Option<f32>,
    /// Its sky, where the game's depth was read with it.
    pub(crate) sky: Option<Sky>,
    /// The calls dropped by why since the run began, as of its present.
    pub(crate) dropped: [u64; DROPS],
    /// The texture slots showing nothing, as of its present.
    pub(crate) blank: u64,
}

/// Draws a frame takes at least to be a frame of the world.
const WORLD_DRAWS: u64 = 1000;

/// Normal frames a fall must follow.
const NORMAL_FRAMES: usize = 3;

/// The most frames between two readings that still follow each other.
const NEXT_FRAMES: u64 = 4;

/// The share of black pixels at which a region is mostly black.
const MOSTLY_BLACK: f32 = 0.9;

/// The most black a region of a normal frame holds.
const NORMAL_BLACK: f32 = 0.5;

/// The least light a region of a normal frame has on average.
const NORMAL_LIGHT: f32 = 0.02;

/// The most of its light before a region that fell keeps.
const FALLEN: f32 = 0.2;

/// The least time between two warnings.
const SAY_GAP: Duration = Duration::from_secs(1);

/// The least time between two frames kept whole.
const CAPTURE_GAP: Duration = Duration::from_mins(1);

/// The most frames kept whole in a session.
const MOST_CAPTURES: u32 = 3;

/// What fell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fell {
    /// The whole picture turned mostly black.
    Whole,
    /// Its upper third turned mostly black.
    Upper,
    /// It holds NaN or infinity.
    NonFinite,
}

impl Fell {
    /// What fell, in words.
    const fn words(self) -> &'static str {
        match self {
            Self::Whole => "the whole picture",
            Self::Upper => "the upper third",
            Self::NonFinite => "NaN or infinity",
        }
    }

    /// The bands it is told by.
    const fn bands(self) -> Range<usize> {
        match self {
            Self::Upper => UPPER,
            Self::Whole | Self::NonFinite => WHOLE,
        }
    }
}

/// A frame that fell, and what to do of it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Verdict {
    /// What fell.
    pub(crate) fell: Fell,
    /// The frame it fell in.
    pub(crate) now: Reading,
    /// The normal frames before it, oldest first.
    pub(crate) before: Vec<Reading>,
    /// Whether it is told now.
    pub(crate) say: bool,
    /// Falls not told since the last told.
    pub(crate) unsaid: u32,
    /// Whether a frame is kept whole for it.
    pub(crate) capture: bool,
}

/// Judges each frame read against the normal ones before it, and holds
/// what has been told and kept.
#[derive(Debug, Default)]
pub(crate) struct Judge {
    /// The last frames of the world read, oldest first.
    recent: VecDeque<Reading>,
    /// When a fall was last told.
    said_at: Option<Instant>,
    /// Falls not told since.
    unsaid: u32,
    /// Frames kept whole so far.
    captures: u32,
    /// When a frame was last kept whole.
    captured_at: Option<Instant>,
}

impl Judge {
    /// What fell in `reading` at `now`, if anything: told at most once a
    /// second, a capture at most once a minute and three times a session;
    /// a frame not of the world starts the count of normal frames again.
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "one reading a frame, kept by value among the recent frames"
    )]
    pub(crate) fn judge(&mut self, reading: Reading, now: Instant) -> Option<Verdict> {
        if reading.draws < WORLD_DRAWS {
            self.recent.clear();
            return None;
        }
        let follows = self.recent.back().is_some_and(|last| {
            reading.frame > last.frame && reading.frame - last.frame <= NEXT_FRAMES
        });
        if !follows {
            self.recent.clear();
        }
        let fell = (self.recent.len() == NORMAL_FRAMES)
            .then(|| self.fell(&reading))
            .flatten();
        let before: Vec<Reading> = self.recent.iter().copied().collect();
        self.recent.push_back(reading);
        while self.recent.len() > NORMAL_FRAMES {
            self.recent.pop_front();
        }
        let fell = fell?;
        let capture = self.captures < MOST_CAPTURES
            && self
                .captured_at
                .is_none_or(|at| now.saturating_duration_since(at) >= CAPTURE_GAP);
        if capture {
            self.captures += 1;
            self.captured_at = Some(now);
        }
        let say = capture
            || self
                .said_at
                .is_none_or(|at| now.saturating_duration_since(at) >= SAY_GAP);
        let unsaid = if say {
            self.said_at = Some(now);
            std::mem::take(&mut self.unsaid)
        } else {
            self.unsaid += 1;
            0
        };
        Some(Verdict {
            fell,
            now: reading,
            before,
            say,
            unsaid,
            capture,
        })
    }

    /// What fell in `reading` after the normal frames held: NaN or
    /// infinity where they held none, else the whole picture or its upper
    /// third turned mostly black, keeping at most a fifth of their light,
    /// where they were normal.
    fn fell(&self, reading: &Reading) -> Option<Fell> {
        let measure = &reading.measure;
        let clean = self
            .recent
            .iter()
            .all(|reading| reading.measure.region(WHOLE).non_finite == 0);
        if clean && measure.region(WHOLE).non_finite > 0 {
            return Some(Fell::NonFinite);
        }
        [Fell::Whole, Fell::Upper].into_iter().find(|fell| {
            let now = measure.region(fell.bands());
            let normal = self
                .recent
                .iter()
                .all(|reading| reading.measure.region(fell.bands()).normal());
            normal
                && now.black_share() >= MOSTLY_BLACK
                && now.mean() <= FALLEN * self.mean_before(fell.bands())
        })
    }

    /// The light of `bands` on average over the frames held.
    #[expect(clippy::cast_precision_loss, reason = "at most three frames")]
    fn mean_before(&self, bands: Range<usize>) -> f32 {
        let count = self.recent.len().max(1) as f32;
        self.recent
            .iter()
            .map(|reading| reading.measure.region(bands.clone()).mean())
            .sum::<f32>()
            / count
    }
}

/// Bands' light on average in words, a figure each.
fn bands_words(bands: &[f32; BANDS]) -> String {
    bands
        .iter()
        .map(|mean| format!("{mean:.3}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A share as a whole percentage.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a share within [0, 1] scaled to a percentage"
)]
fn percent(share: f32) -> u32 {
    (share.clamp(0.0, 1.0) * 100.0).round() as u32
}

/// Tells `verdict` in one warning, the frame kept whole named when there
/// is one, `kept`, with the sky before and now where the depth was read
/// and the calls dropped by why since the frame before.
fn tell(verdict: &Verdict, kept: Option<u64>) {
    let bands = verdict.fell.bands();
    let last = verdict.before.last().map(|reading| reading.measure);
    let count = verdict.before.len().max(1);
    #[expect(clippy::cast_precision_loss, reason = "at most three frames")]
    let mean_before = verdict
        .before
        .iter()
        .map(|reading| reading.measure.region(bands.clone()).mean())
        .sum::<f32>()
        / count as f32;
    #[expect(clippy::cast_precision_loss, reason = "at most three frames")]
    let black_before = verdict
        .before
        .iter()
        .map(|reading| reading.measure.region(bands.clone()).black_share())
        .sum::<f32>()
        / count as f32;
    let now = verdict.now.measure.region(bands);
    let kept_down = if mean_before > 0.0 {
        1.0 - now.mean() / mean_before
    } else {
        0.0
    };
    let (nan, inf) = verdict.now.measure.non_finite();
    let message = match verdict.fell {
        Fell::NonFinite => "a frame holds NaN or infinity right after frames that held none",
        Fell::Whole | Fell::Upper => "a frame turned black right after normal ones",
    };
    let sky_before = verdict.before.last().and_then(|reading| reading.sky);
    let sky = verdict.now.sky;
    let dropped = crate::draw::drops::dropped_words(
        &verdict
            .before
            .last()
            .map_or(verdict.now.dropped, |reading| reading.dropped),
        &verdict.now.dropped,
    );
    tracing::warn!(
        target: "host",
        frame = verdict.now.frame,
        fell = verdict.fell.words(),
        light_before = format_args!("{mean_before:.3}"),
        light = format_args!("{:.3}", now.mean()),
        down = format_args!("{}%", percent(kept_down)),
        black_before = format_args!("{}%", percent(black_before)),
        black = format_args!("{}%", percent(now.black_share())),
        whole_before = format_args!("{:.3}", last.map_or(0.0, |measure| measure.region(WHOLE).mean())),
        whole = format_args!("{:.3}", verdict.now.measure.region(WHOLE).mean()),
        bands_before = %last.map_or_else(String::new, |measure| bands_words(&measure.profile())),
        bands = %bands_words(&verdict.now.measure.profile()),
        nan,
        inf,
        exposure_before = ?verdict.before.last().and_then(|reading| reading.exposure),
        exposure = ?verdict.now.exposure,
        draws = verdict.now.draws,
        sky_before = %sky_words(sky_before),
        sky = %sky_words(sky),
        dropped = %dropped,
        kept = ?kept,
        unsaid = verdict.unsaid,
        "{message}"
    );
}

/// A sky in words: its share of the points and its light on average;
/// none where the depth was not read.
fn sky_words(sky: Option<Sky>) -> String {
    sky.map_or_else(
        || String::from("-"),
        |sky| format!("{}% at {:.3}", percent(sky.share()), sky.mean()),
    )
}

/// How the list holding a measure went to the card.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Sent {
    /// Not yet.
    #[default]
    Not,
    /// Run and waited for.
    Waited,
    /// Without a wait, the submit fence reaching this value behind it.
    Ahead(u64),
}

/// A present measured: its frame, the draws and exposure it was measured
/// with, and how its list went to the card.
#[derive(Debug, Clone, Copy, Default)]
struct Entry {
    /// The title's frame.
    frame: u64,
    /// The draws the title made for it.
    draws: u64,
    /// The exposure its picture was drawn with, when known.
    exposure: Option<f32>,
    /// Whether it waits to be read.
    pending: bool,
    /// How its list went to the card.
    sent: Sent,
    /// Whether its sky was measured with it.
    sky: bool,
    /// The calls dropped by why since the run began, as of its present.
    dropped: [u64; DROPS],
    /// The texture slots showing nothing, as of its present.
    blank: u64,
}

/// What measuring takes on the card: the program, its root signature, a
/// view of the picture for each present slot, and the buffer the measures
/// go into, which the processor reads.
#[derive(Debug)]
struct Made {
    /// The device it was made on.
    device: ID3D12Device,
    /// The root signature.
    root: ID3D12RootSignature,
    /// The program.
    pipeline: ID3D12PipelineState,
    /// One view for each present slot.
    views: ID3D12DescriptorHeap,
    /// The distance between two views.
    step: usize,
    /// The measures, [`ENTRY_BYTES`] for each entry of the ring.
    measures: Buffer,
    /// The sky's program and its root signature; none where they could
    /// not be made, which was said.
    sky: Option<(ID3D12RootSignature, ID3D12PipelineState)>,
}

impl Made {
    /// What measuring takes on `host`.
    ///
    /// # Errors
    ///
    /// The compiler's or the device's words.
    fn new(host: &Host) -> Result<Self, String> {
        let device = host.device();
        let code = program()?;
        let root: ID3D12RootSignature =
            unsafe { device.CreateRootSignature(0, code) }.map_err(|error| error.message())?;
        let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let made: windows::core::Result<ID3D12PipelineState> =
            unsafe { device.CreateComputePipelineState(&raw const description) };
        drop(std::mem::ManuallyDrop::into_inner(
            description.pRootSignature,
        ));
        let pipeline = made.map_err(|error| error.message())?;
        let heap = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: u32::try_from(2 * SLOTS).unwrap_or(1),
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let views: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&raw const heap) }
            .map_err(|error| error.message())?;
        let step = usize::try_from(unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        })
        .unwrap_or(0);
        let bytes = u64::from(ENTRY_BYTES) * u64::try_from(RING).unwrap_or(1);
        let measures = factory::make(host, Kind::Shared, bytes)
            .filter(|buffer| buffer.cpu != 0)
            .ok_or_else(|| String::from("no buffer the processor reads for the measures"))?;
        let sky = sky_made(device)
            .inspect_err(
                |error| tracing::warn!(target: "host", %error, "the frames' skies are not watched"),
            )
            .ok();
        Ok(Self {
            device: device.clone(),
            root,
            pipeline,
            views,
            step,
            measures,
            sky,
        })
    }

    /// The words of the sky's measures entry `entry` of the ring holds.
    fn sky_words(&self, entry: usize) -> [u32; SKY_WORDS] {
        let mut words = [0_u32; SKY_WORDS];
        let start = self.measures.cpu
            + entry * usize::try_from(ENTRY_BYTES).unwrap_or(0)
            + usize::try_from(SKY_AT).unwrap_or(0);
        for (index, word) in words.iter_mut().enumerate() {
            let at = std::ptr::with_exposed_provenance::<u32>(start + index * 4);
            *word = unsafe { at.read_volatile() };
        }
        words
    }

    /// The words entry `entry` of the ring holds.
    fn words(&self, entry: usize) -> [u32; BANDS * 4] {
        let mut words = [0_u32; BANDS * 4];
        let start = self.measures.cpu + entry * usize::try_from(ENTRY_BYTES).unwrap_or(0);
        for (index, word) in words.iter_mut().enumerate() {
            let at = std::ptr::with_exposed_provenance::<u32>(start + index * 4);
            *word = unsafe { at.read_volatile() };
        }
        words
    }
}

/// The sky's program and its root signature, made on `device`.
///
/// # Errors
///
/// The compiler's or the device's words.
fn sky_made(device: &ID3D12Device) -> Result<(ID3D12RootSignature, ID3D12PipelineState), String> {
    let code = sky_program()?;
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, code) }.map_err(|error| error.message())?;
    let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    let made: windows::core::Result<ID3D12PipelineState> =
        unsafe { device.CreateComputePipelineState(&raw const description) };
    drop(std::mem::ManuallyDrop::into_inner(
        description.pRootSignature,
    ));
    Ok((root, made.map_err(|error| error.message())?))
}

/// The picture a present measures: its texture, the state it is in, which
/// it is left in, and the format it is read in.
pub(crate) type Measured<'a> = (&'a ID3D12Resource, D3D12_RESOURCE_STATES, u32);

/// The game's depth a present reads with its picture: its texture, which
/// compute programs can read as it stands, the format its depth is read
/// in, and the extent of it the game drew, its render's size.
pub(crate) type Depth<'a> = (&'a ID3D12Resource, u32, [u32; 2]);

/// A depth noted at an upscale call: the frame being made, the depth's
/// copy and the render's size.
type Noted = (u64, Arc<PcTexture>, [u32; 2]);

/// The game's depth of the frame being made, as its upscale call named it,
/// with that frame and the render's size, until the frame's present takes
/// it.
static DEPTH: Mutex<Option<Noted>> = Mutex::new(None);

/// The game's upscale call names `resource` as its depth, drawn at
/// `render`'s size: its copy on the card noted for the frame being made,
/// while presents are measured.
///
/// # Safety
///
/// `resource` is 0 or a live object the game named.
pub(crate) unsafe fn note_depth(resource: usize, render: [u32; 2]) {
    if !measuring() {
        return;
    }
    let Some((copy, _)) = (unsafe { copies::copy_of(resource, Ask::Peek) }) else {
        return;
    };
    let frame = crate::queue::presents() + 1;
    *DEPTH.lock().unwrap_or_else(PoisonError::into_inner) = Some((frame, copy, render));
}

/// The game's depth noted for frame `frame` and its render's size, taken;
/// none when its upscale call named none.
fn depth_of(frame: u64) -> Option<(Arc<PcTexture>, [u32; 2])> {
    let mut held = DEPTH.lock().unwrap_or_else(PoisonError::into_inner);
    let (at, _, _) = held.as_ref()?;
    if *at != frame {
        return None;
    }
    held.take().map(|(_, copy, render)| (copy, render))
}

/// The format a texture of `format` is read in for its depth: its first
/// plane, as a float; none for a format that holds no depth.
pub(crate) const fn depth_view(format: u32) -> Option<u32> {
    match format {
        19..=21 => Some(21),
        39..=41 => Some(41),
        44..=46 => Some(46),
        53 | 55 | 56 => Some(56),
        _ => None,
    }
}

/// Shader reads of the copy of a texture that is not laid out by the
/// title's barriers, a legacy state.
const NON_PIXEL_READ: u32 = 0x40;

/// How a copy is made readable by a compute program and left as it was:
/// the laid barriers there and back, and the legacy states it is moved
/// from and to.
type Readable = (
    Vec<TitleTexture>,
    Vec<TitleTexture>,
    Option<[D3D12_RESOURCE_STATES; 2]>,
);

/// How `copy`, as the lists submitted so far leave it, is made readable by
/// a compute program and taken back: a laid copy to the shader-resource
/// layout and back, any other from its state to shader reads and back
/// where its state lacks them.
fn readable(copy: &PcTexture) -> Readable {
    if copy.laid().is_some() {
        let (there, back) = laid::bracket(copy, laid::ACCESS_SHADER_RESOURCE);
        return (there, back, None);
    }
    let state = copy.state();
    let moves = state & NON_PIXEL_READ == 0;
    let states = [
        D3D12_RESOURCE_STATES(state.cast_signed()),
        D3D12_RESOURCE_STATES(NON_PIXEL_READ.cast_signed()),
    ];
    (Vec::new(), Vec::new(), moves.then_some(states))
}

/// The watch of one presenter.
#[derive(Debug, Default)]
pub(crate) struct Watch {
    /// What measuring takes, once made.
    made: Option<Made>,
    /// Whether it could not be made, said once.
    refused: bool,
    /// The ring of presents measured.
    ring: [Entry; RING],
    /// The entry the next present takes.
    next: usize,
    /// The judge of what is read.
    judge: Judge,
    /// The sky watch's judge.
    sky: super::sky_watch::SkyJudge,
}

impl Watch {
    /// Records into `list` on `host`, the list of present slot `slot`, the
    /// measure of `picture`, the title's frame `frame` of `draws` draws,
    /// with its sky where the game's upscale call named the frame's depth,
    /// that depth made readable around the measure and left as it was; the
    /// entry it goes into, as [`Watch::record_with`] gives it. With the
    /// frame watch off, a present without the frame's depth is not
    /// measured.
    pub(crate) fn record(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        picture: Measured<'_>,
        (slot, frame, draws): (usize, u64, u64),
    ) -> Option<usize> {
        let site = crate::resource::shared::Refusal::FrameWatch;
        let noted = depth_of(frame)
            .filter(|_| self.open(slot))
            .filter(|(copy, _)| !crate::resource::shared::refuses(copy, site));
        let format = noted.as_ref().and_then(|(copy, _)| {
            let shape = unsafe { copy.texture().GetDesc() };
            depth_view(copy.format()).filter(|_| shape.SampleDesc.Count == 1)
        });
        let (Some((copy, render)), Some(format)) = (noted, format) else {
            if !WATCH.on() {
                return None;
            }
            return self.record_with(host, list, (picture, None), (slot, frame, draws));
        };
        let (there, back_laid, states) = readable(&copy);
        laid::record_textures(list, &there);
        if let Some([from, to]) = states {
            unsafe { list.ResourceBarrier(&[transition(copy.texture(), from, to)]) };
        }
        let entry = self.record_with(
            host,
            list,
            (picture, Some((copy.texture(), format, render))),
            (slot, frame, draws),
        );
        if let Some([from, to]) = states {
            unsafe { list.ResourceBarrier(&[transition(copy.texture(), to, from)]) };
        }
        laid::record_textures(list, &back_laid);
        entry
    }

    /// Whether present slot `slot` may be measured now: the frame watch or
    /// the sky watch on, the slot among those kept, measuring not refused
    /// and the next entry not waiting to be read.
    fn open(&self, slot: usize) -> bool {
        measuring()
            && slot < SLOTS
            && !self.refused
            && self.ring.get(self.next).is_some_and(|held| !held.pending)
    }

    /// Records into `list` on `host`, the list of present slot `slot`, the
    /// measure of `picture`, with its sky where `depth`, readable by
    /// compute programs, is given, the title's frame `frame` of `draws`
    /// draws; the entry it goes into, its bands measured with the frame
    /// watch on. None while both watches are off, for a slot past those
    /// kept, while that entry waits to be read, or when what measuring
    /// takes cannot be made, which is said once.
    pub(crate) fn record_with(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        (picture, depth): (Measured<'_>, Option<Depth<'_>>),
        (slot, frame, draws): (usize, u64, u64),
    ) -> Option<usize> {
        if !measuring() || slot >= SLOTS || self.refused {
            return None;
        }
        if self.made.is_none() {
            match Made::new(host) {
                Ok(made) => {
                    if WATCH.on() {
                        tracing::info!(target: "host", "each frame shown is measured for one that turns black or holds NaN or infinity right after normal ones (RAVANA_FRAME_WATCH=1)");
                    }
                    if super::sky_watch::on() {
                        tracing::info!(target: "host", "the sky of each frame upscaled is read in the picture the game drew and in the one shown, for one turning dark (RAVANA_SKY_WATCH)");
                    }
                    self.made = Some(made);
                }
                Err(error) => {
                    self.refused = true;
                    tracing::warn!(target: "host", %error, "frames shown are not watched");
                    return None;
                }
            }
        }
        let entry = self.next;
        if self.ring.get(entry).is_none_or(|held| held.pending) {
            return None;
        }
        let made = self.made.as_ref()?;
        let sky = measure_into(made, list, (picture, depth), (slot, entry, WATCH.on()))?;
        self.next = (entry + 1) % RING;
        if let Some(held) = self.ring.get_mut(entry) {
            *held = Entry {
                frame,
                draws,
                exposure: crate::upscale::fidelityfx::pre_exposure(),
                pending: true,
                sent: Sent::Not,
                sky,
                dropped: crate::draw::drops::spoken(),
                blank: u64::try_from(crate::descriptor::standin::blank_count()).unwrap_or(u64::MAX),
            };
        }
        Some(entry)
    }

    /// Notes that the list holding `entry` was sent: without a wait, the
    /// submit fence then reaching `value`, or waited for, `None`.
    pub(crate) fn sent(&mut self, entry: Option<usize>, value: Option<u64>) {
        if let Some(held) = entry.and_then(|entry| self.ring.get_mut(entry)) {
            held.sent = value.map_or(Sent::Waited, Sent::Ahead);
        }
    }

    /// Gives up `entry`, whose list was not sent.
    pub(crate) fn dropped(&mut self, entry: Option<usize>) {
        if let Some(held) = entry.and_then(|entry| self.ring.get_mut(entry)) {
            held.pending = false;
        }
    }

    /// The frames whose lists the card is past, the submit fence having
    /// reached `finished`, read in frame order.
    pub(crate) fn read(&mut self, finished: u64) -> Vec<Reading> {
        let Some(made) = self.made.as_ref() else {
            return Vec::new();
        };
        let mut read = Vec::new();
        for (entry, held) in self.ring.iter_mut().enumerate() {
            let done = held.pending
                && match held.sent {
                    Sent::Not => false,
                    Sent::Waited => true,
                    Sent::Ahead(value) => value <= finished,
                };
            if !done {
                continue;
            }
            held.pending = false;
            read.push(Reading {
                frame: held.frame,
                measure: Measure::of_words(&made.words(entry)),
                draws: held.draws,
                exposure: held.exposure,
                sky: held.sky.then(|| Sky::of_words(&made.sky_words(entry))),
                dropped: held.dropped,
                blank: held.blank,
            });
        }
        read.sort_by_key(|reading| reading.frame);
        read
    }

    /// Reads the frames the card is past, the submit fence having reached
    /// `finished`, and judges each: with the frame watch, a fall is told and
    /// the frame after next kept whole when the judge allows it; with the
    /// sky watch, its sky, with the picture the game drew for the frame as
    /// the upscale call's probe read it, is judged and told, a fall keeping
    /// the frame after next whole with the frame watch on, and what it read
    /// is tallied in a line once a minute.
    pub(crate) fn poll(&mut self, finished: u64) {
        let now = Instant::now();
        for reading in self.read(finished) {
            if WATCH.on()
                && let Some(verdict) = self.judge.judge(reading, now)
            {
                let kept = verdict.capture.then(keep_after_next);
                if verdict.say {
                    tell(&verdict, kept);
                }
            }
            if !super::sky_watch::on() {
                continue;
            }
            let seen = super::sky_watch::Seen {
                frame: reading.frame,
                shown: reading.sky.map(|sky| sky.side()),
                drawn: crate::upscale::sky_probe::drawn(reading.frame),
                exposure: reading.exposure,
                dropped: reading.dropped,
                blank: reading.blank,
            };
            if let Some(event) = self.sky.judge(seen, now, WATCH.on()) {
                let kept = matches!(&event, super::sky_watch::Event::Fell(fall) if fall.capture)
                    .then(keep_after_next);
                super::sky_watch::tell(&event, kept);
            }
        }
        if super::sky_watch::on()
            && let Some(tally) = self.sky.tally(now)
        {
            super::sky_watch::tell_tally(&tally);
        }
    }
}

/// Keeps the frame after next whole; its number.
fn keep_after_next() -> u64 {
    let frame = crate::queue::presents() + 2;
    super::capture::keep_whole(frame);
    frame
}

/// Records into `list`, for present slot `slot`, the measure of `picture`
/// into entry `entry` of the ring of `made`, its bands where `bands`, with
/// the sky's where `depth` is given and the sky's program was made: the
/// picture taken to a state compute programs read and back around one
/// group of the program, and of the sky's after it. Whether the sky was
/// measured too; none when the picture was not, for a picture of many
/// samples or past the sizes a view takes.
fn measure_into(
    made: &Made,
    list: &ID3D12GraphicsCommandList,
    ((texture, state, format), depth): (Measured<'_>, Option<Depth<'_>>),
    (slot, entry, bands): (usize, usize, bool),
) -> Option<bool> {
    let description = unsafe { texture.GetDesc() };
    let (Ok(width), Ok(format), Ok(place), Ok(offset)) = (
        u32::try_from(description.Width),
        i32::try_from(format),
        u32::try_from(entry).map(|entry| ENTRY_BYTES * entry),
        u64::try_from(made.step * slot),
    ) else {
        return None;
    };
    if description.SampleDesc.Count > 1 {
        return None;
    }
    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    };
    let start = unsafe { made.views.GetCPUDescriptorHandleForHeapStart() };
    let at = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: start.ptr + made.step * slot,
    };
    unsafe {
        made.device
            .CreateShaderResourceView(texture, Some(&raw const view), at);
    }
    let table = D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: unsafe { made.views.GetGPUDescriptorHandleForHeapStart() }.ptr + offset,
    };
    let readable = state.0 & D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 != 0;
    if !readable {
        let into = transition(
            texture,
            state,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        );
        unsafe { list.ResourceBarrier(&[into]) };
    }
    let shape = [width, description.Height, place, 0];
    unsafe { list.SetDescriptorHeaps(&[Some(made.views.clone())]) };
    if bands {
        unsafe { list.SetComputeRootSignature(&made.root) };
        unsafe { list.SetPipelineState(&made.pipeline) };
        unsafe { list.SetComputeRoot32BitConstants(0, 4, shape.as_ptr().cast(), 0) };
        unsafe { list.SetComputeRootDescriptorTable(1, table) };
        unsafe { list.SetComputeRootUnorderedAccessView(2, made.measures.gpu) };
        unsafe { list.Dispatch(1, 1, 1) };
    }
    let sky = depth.is_some_and(|depth| {
        sky_into(
            made,
            list,
            (table, depth),
            (slot, [width, description.Height], place + SKY_AT),
        )
    });
    if !readable {
        let back = transition(
            texture,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            state,
        );
        unsafe { list.ResourceBarrier(&[back]) };
    }
    Some(sky)
}

/// Records into `list`, for present slot `slot`, one group of the sky's
/// program of `made` reading the picture through the view table `picture`,
/// of `size`, and the game's depth `depth` within the extent it was drawn
/// at, storing at `at` of the measures; whether it was: not without the
/// sky's program, for a depth of many samples or past the sizes a view
/// takes.
fn sky_into(
    made: &Made,
    list: &ID3D12GraphicsCommandList,
    (picture, (depth, format, render)): (D3D12_GPU_DESCRIPTOR_HANDLE, Depth<'_>),
    (slot, size, at): (usize, [u32; 2], u32),
) -> bool {
    let Some((root, pipeline)) = made.sky.as_ref() else {
        return false;
    };
    let description = unsafe { depth.GetDesc() };
    let (Ok(width), Ok(format), Ok(offset)) = (
        u32::try_from(description.Width),
        i32::try_from(format),
        u64::try_from(made.step * (SLOTS + slot)),
    ) else {
        return false;
    };
    if description.SampleDesc.Count > 1 {
        return false;
    }
    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    };
    let start = unsafe { made.views.GetCPUDescriptorHandleForHeapStart() };
    let held = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: start.ptr + made.step * (SLOTS + slot),
    };
    unsafe {
        made.device
            .CreateShaderResourceView(depth, Some(&raw const view), held);
    }
    let table = D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: unsafe { made.views.GetGPUDescriptorHandleForHeapStart() }.ptr + offset,
    };
    let drawn = [
        width.min(render[0]).max(1),
        description.Height.min(render[1]).max(1),
    ];
    let shape = [size[0], size[1], at, drawn[0], drawn[1], 0, 0, 0];
    unsafe { list.SetComputeRootSignature(root) };
    unsafe { list.SetPipelineState(pipeline) };
    unsafe { list.SetComputeRoot32BitConstants(0, 8, shape.as_ptr().cast(), 0) };
    unsafe { list.SetComputeRootDescriptorTable(1, picture) };
    unsafe { list.SetComputeRootDescriptorTable(2, table) };
    unsafe { list.SetComputeRootUnorderedAccessView(3, made.measures.gpu) };
    unsafe { list.Dispatch(1, 1, 1) };
    true
}
