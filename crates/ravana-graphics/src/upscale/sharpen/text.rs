//! The text of the sharpening pass's program, NVIDIA's shader and header as
//! the pass builds them in each mode, and its root signature: kept apart
//! from the pass, and from anything but the standard library, so Ravana's
//! build compiles the very text the pass compiles.

/// NVIDIA's shader, unchanged.
pub(crate) const MAIN: &str = include_str!("../nis/NIS_Main.hlsl");

/// NVIDIA's header, which the shader includes, unchanged.
pub(crate) const SCALER: &str = include_str!("../nis/NIS_Scaler.h");

/// The shader's line that includes the header.
pub(crate) const INCLUDE: &str = "#include \"NIS_Scaler.h\"";

/// The header's first function, which the bounded mode's reads and writes
/// go in front of, after the header's own texture macros.
pub(crate) const FIRST_FUNCTION: &str = "NVF getY(NVF3 rgba)";

/// The bounded mode's reads and writes: every value the pass samples
/// bounded to 0 to 1, each channel x / (1 + x) of the value held to the
/// largest half float, and every value it stores opened again, y / (1 -
/// y), held first between the least and the most of the bounded picture in
/// the three by three pixels around it, which keeps it below 1.
pub(crate) const BOUNDED: &str = "#undef NVTEX_SAMPLE
#define NVTEX_SAMPLE(x, sampler, pos) BoundedTexel(x.SampleLevel(sampler, pos, 0))
#undef NVTEX_STORE
#define NVTEX_STORE(x, pos, v) x[pos] = OpenedTexel(v, pos)
float4 BoundedTexel(float4 c)
{
    float3 v = clamp(c.rgb, 0.0f, 65504.0f);
    return float4(v / (1.0f + v), c.a);
}
float4 OpenedTexel(float4 v, float2 at)
{
    float3 least = 1.0f;
    float3 most = 0.0f;
    [unroll] for (int dy = -1; dy <= 1; ++dy)
    {
        [unroll] for (int dx = -1; dx <= 1; ++dx)
        {
            float2 uv = (at + float2(dx, dy) + 0.5f) * float2(kSrcNormX, kSrcNormY);
            float3 seen = BoundedTexel(in_texture.SampleLevel(samplerLinearClamp, uv, 0)).rgb;
            least = min(least, seen);
            most = max(most, seen);
        }
    }
    float3 held = clamp(v.rgb, least, most);
    return float4(held / (1.0f - held), v.a);
}
";

/// The pixels a block of the pass covers on a side, as NVIDIA's optimizer
/// gives NVIDIA cards for sharpening alone.
pub(crate) const BLOCK: u32 = 32;

/// The threads of a group of the pass, as NVIDIA's optimizer gives NVIDIA
/// cards.
pub(crate) const THREADS: u32 = 128;

/// The pass's root signature, compiled on its own: NIS's constants, the
/// copy's view and the output's, and a linear sampler clamping at the
/// edges.
pub(crate) const SIGNATURE: &str = "#define SIGNATURE \"RootConstants(num32BitConstants = 28, b0), DescriptorTable(SRV(t0), UAV(u0)), StaticSampler(s0, filter = FILTER_MIN_MAG_MIP_LINEAR, addressU = TEXTURE_ADDRESS_CLAMP, addressV = TEXTURE_ADDRESS_CLAMP, addressW = TEXTURE_ADDRESS_CLAMP)\"\n";

/// NVIDIA's header as the pass takes it: whole, or in the `bounded` mode
/// with [`BOUNDED`] in front of its first function, the line after
/// numbered as in the header; none when the header has no such function.
fn header(bounded: bool) -> Option<String> {
    if !bounded {
        return Some(String::from(SCALER));
    }
    let at = SCALER.find(FIRST_FUNCTION)?;
    let (before, after) = SCALER.split_at(at);
    let line = before.lines().count() + 1;
    Some(format!(
        "{before}{BOUNDED}#line {line} \"NIS_Scaler.h\"\n{after}"
    ))
}

/// The pass's source: the settings it is built with, NVIDIA's linear HDR
/// mode unclamped where `linear`, else its SDR mode clamped, then NVIDIA's
/// shader with its header, `bounded` or whole, where it includes it, lines
/// numbered as in each file; none when the shader does not include the
/// header.
pub(crate) fn source(linear: bool, bounded: bool) -> Option<String> {
    let (before, after) = MAIN.split_once(INCLUDE)?;
    let line = before.lines().count() + 2;
    let header = header(bounded)?;
    Some(format!(
        "#define NIS_SCALER 0\n#define NIS_HDR_MODE {}\n#define NIS_CLAMP_OUTPUT {}\n\
         #define NIS_BLOCK_WIDTH {BLOCK}\n#define NIS_BLOCK_HEIGHT {BLOCK}\n\
         #define NIS_THREAD_GROUP_SIZE {THREADS}\n#line 1 \"NIS_Main.hlsl\"\n{before}\
         #line 1 \"NIS_Scaler.h\"\n{header}\n#line {line} \"NIS_Main.hlsl\"{after}",
        u8::from(linear),
        u8::from(!linear),
    ))
}
