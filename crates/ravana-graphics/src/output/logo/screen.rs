//! What tells the game's start screen from every other picture, and the
//! programs that look for it in each picture shown and draw the logo over
//! it.
//!
//! The start screen is a flat slate with its prompts along the bottom.
//! Every pixel above the bottom 7% of the picture must be the slate's colour
//! to within 2 a channel, and the right half of that bottom band must hold
//! one lit pixel of the prompts' white text for every 4096 of the largest
//! 16:9 part of the picture, as the prompts keep their 16:9 size on wider
//! and taller pictures. Once the start screen was seen, the bare slate
//! passes too, as the game leaves its prompts out for a frame when it lays
//! them out again. The look counts both on the card, a thread a pixel, and
//! a single thread then writes the verdict where the logo's draw is
//! predicated on it.

/// The start screen's slate: red, green and blue.
pub(super) const FIELD: [u8; 3] = [32, 32, 44];

/// How far each channel of a pixel of the slate may be from it.
pub(super) const SLACK: u32 = 2;

/// The share of the picture's height the band of prompts takes at its
/// bottom, in hundredths.
const BAND: u32 = 7;

/// The least each channel of a pixel of the prompts' white text holds.
pub(super) const WHITE: u32 = 240;

/// Where the verdict starts in the tally buffer: whether the logo goes over
/// the picture, 64 bits, then the tiles with stray pixels and the lit
/// pixels, 32 bits each.
pub(super) const VERDICT_AT: u64 = 8;

/// Bytes of a verdict.
pub(super) const VERDICT_BYTES: u64 = 16;

/// Bytes of the tally buffer: the two counts the look adds to, the verdict,
/// then whether the start screen was ever seen.
pub(super) const TALLY_BYTES: u64 = 32;

/// Pixels across and down a tile of the look, a group of its threads.
pub(super) const TILE: u32 = 16;

/// The first row of the band in a picture `height` rows high.
pub(super) fn band(height: u32) -> u32 {
    u32::try_from(u64::from(height) * u64::from(100 - BAND) / 100).unwrap_or(height)
}

/// The lit pixels the band's right half needs in a picture of `width` by
/// `height` pixels: one for every 4096 of the largest 16:9 part of it, the
/// whole height of a wider picture and the whole width of a taller one.
pub(super) fn need(width: u32, height: u32) -> u32 {
    let (across, down) = (u64::from(width), u64::from(height));
    let pixels = if across * 9 >= down * 16 {
        down * down * 16 / 9
    } else {
        across * across * 9 / 16
    };
    u32::try_from(pixels / 4096).unwrap_or(u32::MAX)
}

/// What the look made of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Verdict {
    /// Whether the logo goes over it: the start screen, or the bare slate
    /// once that was seen.
    pub(super) found: bool,
    /// Tiles with a pixel above the band that is not the slate.
    pub(super) strays: u32,
    /// Lit pixels in the band's right half.
    pub(super) lit: u32,
}

impl Verdict {
    /// The verdict in its 16 bytes as the card writes them.
    pub(super) fn read(bytes: [u8; 16]) -> Self {
        let word = |at: usize| {
            bytes
                .get(at..at + 4)
                .and_then(|four| <[u8; 4]>::try_from(four).ok())
                .map_or(0, u32::from_le_bytes)
        };
        Self {
            found: word(0) | word(4) != 0,
            strays: word(8),
            lit: word(12),
        }
    }
}

/// The constants the programs read, in the order they lay them out.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Constants {
    /// The part of the buffer the picture covers: left, top, width and
    /// height.
    pub(super) area: [u32; 4],
    /// The band's first row, from the area's top.
    pub(super) band: u32,
    /// The lit pixels the band's right half needs.
    pub(super) need: u32,
    /// The slate's colour, red in the low byte.
    pub(super) field: u32,
    /// How far a channel of the slate may stray.
    pub(super) slack: u32,
    /// The least of each channel of a lit pixel.
    pub(super) white: u32,
    /// The logo's top left corner in the buffer.
    pub(super) at: [u32; 2],
    /// How strongly the logo is drawn, 0 to 1.
    pub(super) fade: f32,
}

/// 32-bit values in [`Constants`].
pub(super) const CONSTANTS: u32 = 12;

impl Constants {
    /// The look's constants for the part `area` of a buffer a picture
    /// covers: left, top, width and height.
    pub(super) fn look(area: [u32; 4]) -> Self {
        Self {
            area,
            band: band(area[3]),
            need: need(area[2], area[3]),
            field: u32::from_le_bytes([FIELD[0], FIELD[1], FIELD[2], 0]),
            slack: SLACK,
            white: WHITE,
            at: [0, 0],
            fade: 0.0,
        }
    }
}

/// The look and the verdict: each thread of a tile tests one pixel of the
/// picture, the tile adds what it found once, and a single thread then
/// writes the verdict, keeps whether the start screen was seen and clears
/// the counts for the next picture.
pub(super) const LOOK: &str = r"
cbuffer Splash : register(b0) {
    uint4 area;
    uint band;
    uint need;
    uint field;
    uint slack;
    uint white;
    uint2 at;
    float fade;
};
Texture2D<float4> picture : register(t0);
RWByteAddressBuffer tally : register(u0);
groupshared uint stray;
groupshared uint lit;
[numthreads(16, 16, 1)]
void look(uint3 id : SV_DispatchThreadID, uint flat : SV_GroupIndex) {
    if (flat == 0) {
        stray = 0;
        lit = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    if (id.x < area.z && id.y < area.w) {
        float3 shown = saturate(picture.Load(int3(area.xy + id.xy, 0)).rgb);
        int3 level = int3(round(shown * 255.0));
        if (id.y < band) {
            int3 slate = int3(field & 255, (field >> 8) & 255, (field >> 16) & 255);
            if (any(abs(level - slate) > int(slack))) {
                stray = 1;
            }
        } else if (id.x >= area.z / 2 && all(level >= int(white))) {
            InterlockedAdd(lit, 1);
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (flat == 0) {
        if (stray != 0) {
            tally.InterlockedAdd(0, 1);
        }
        if (lit != 0) {
            tally.InterlockedAdd(4, lit);
        }
    }
}
[numthreads(1, 1, 1)]
void judge() {
    uint2 counts = tally.Load2(0);
    uint seen = tally.Load(24);
    uint start = (counts.x == 0 && counts.y >= need) ? 1 : 0;
    uint shows = (counts.x == 0 && (start | seen) != 0) ? 1 : 0;
    tally.Store4(0, uint4(0, 0, shows, 0));
    tally.Store2(16, counts);
    tally.Store(24, seen | start);
}
";

/// The logo: one triangle over the viewport, each pixel loading the
/// coverage the logo's texture holds for it, which reads as white
/// premultiplied by it, scaled by the fade; pixels the ink misses are
/// left alone.
pub(super) const DRAW: &str = r"
cbuffer Splash : register(b0) {
    uint4 area;
    uint band;
    uint need;
    uint field;
    uint slack;
    uint white;
    uint2 at;
    float fade;
};
Texture2D<float4> art : register(t0);
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 corner = float2((id << 1) & 2, id & 2);
    return float4(corner * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}
float4 ps(float4 position : SV_Position) : SV_Target {
    float4 ink = art.Load(int3(int2(position.xy) - int2(at), 0)) * fade;
    if (ink.a <= 0.0) {
        discard;
    }
    return ink;
}
";

#[cfg(test)]
mod tests {
    use super::{CONSTANTS, Constants, Verdict, band, need};

    /// The band starts 93% of the way down, and the prompts must light one
    /// pixel in 4096: 2025 of a 4K picture and 900 of a 1440p one.
    #[test]
    fn measures_the_band() {
        assert_eq!(band(2160), 2008);
        assert_eq!(band(1440), 1339);
        assert_eq!(need(3840, 2160), 2025);
        assert_eq!(need(2560, 1440), 900);
    }

    /// Wide start screens show the logo: a wider or taller picture needs
    /// the lit pixels of its largest 16:9 part, as its prompts keep their
    /// 16:9 size, so 5120x1440, 3440x1440 and 2560x1600 need what
    /// 2560x1440 does.
    #[test]
    fn wide_start_screens_show_the_logo() {
        let console = need(2560, 1440);
        assert_eq!(need(5120, 1440), console);
        assert_eq!(need(3440, 1440), console);
        assert_eq!(need(2560, 1600), console);
        assert_eq!(need(3840, 2400), need(3840, 2160));
        assert_eq!(need(0, 1440), 0);
    }

    /// A verdict reads as the card writes it, little-endian.
    #[test]
    fn reads_verdicts() {
        let mut bytes = [0_u8; 16];
        bytes[0] = 1;
        bytes[8..12].copy_from_slice(&3_u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&21_374_u32.to_le_bytes());
        assert_eq!(
            Verdict::read(bytes),
            Verdict {
                found: true,
                strays: 3,
                lit: 21_374,
            }
        );
        assert!(!Verdict::read([0; 16]).found);
    }

    /// The constants fill the twelve values the programs read.
    #[test]
    fn lays_out_the_constants() {
        assert_eq!(size_of::<Constants>(), CONSTANTS as usize * 4);
        let look = Constants::look([0, 0, 3840, 2160]);
        assert_eq!(
            (look.band, look.need, look.field),
            (2008, 2025, 0x002C_2020)
        );
    }
}
