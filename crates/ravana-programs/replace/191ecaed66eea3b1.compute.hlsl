// 191ecaed66eea3b1, compute: the sun tiled cascade shadow renderer, a host thread a console lane (work in progress: values not yet named).
// interface: user data b0 space0 10 dwords [7:DispatchFold/0/0 8:TableList/1/0 9:TableList/0/0]; constant buffers b space1 []; raw views t space1 [247]; raw views u space1 []; structures t space1 []; ordered views from u0 of spaces []; samplers s0 to s4 space0 [0:00000000/00c00000/18500000/00000000 1:00000092/00c00000/14500000/00000000 2:00000092/00c00000/14000000/00000000 3:00003092/00c00000/18500000/00000000/compare 4:000001b6/00c00000/14000000/00000000]

cbuffer UserData : register(b0, space0) { uint4 user[3]; };
ByteAddressBuffer lists : register(t247, space1);

float fused(float a, float b, float c);

SamplerState samp_0 : register(s0, space0);
SamplerState samp_1 : register(s1, space0);
SamplerState samp_2 : register(s2, space0);
SamplerComparisonState samp_3 : register(s3, space0);
SamplerState samp_4 : register(s4, space0);
#define SAMPLER_00000000_00c00000_18500000_00000000 samp_0
#define SAMPLER_00000092_00c00000_14500000_00000000 samp_1
#define SAMPLER_00000092_00c00000_14000000_00000000 samp_2
#define SAMPLER_00003092_00c00000_18500000_00000000 samp_3
#define SAMPLER_000001b6_00c00000_14000000_00000000 samp_4

static const uint NULL_SLOT = 999999u;
static const uint TITLE_SLOTS = 737855u;
static const uint FOLD_ROW = 65535u;

groupshared uint wave_flags[8];

struct Rows { uint4 row[4096]; };

uint table_list(uint t) { return t == 0u ? user[2].y : user[2].x; }
uint list_word(uint t, uint b) { return min(lists.Load(((table_list(t) + b) >> 5u) << 2u), NULL_SLOT); }
uint view_shift(uint e) { return 0u; }

uint2 cbv_at(uint e, uint off) { return uint2(e, off); }
uint2 cbv_at_index(uint e, uint off) { return uint2(e, off); }
uint cb_dword(uint2 w, uint k)
{
    ConstantBuffer<Rows> c = ResourceDescriptorHeap[w.x];
    uint byte = w.y + 4u * k;
    uint4 r = c.row[byte >> 4u];
    uint i = (byte >> 2u) & 3u;
    return i == 3u ? r.w : i == 2u ? r.z : i == 1u ? r.y : r.x;
}
uint2 raw_const(uint e, uint sh, uint off) { return uint2(e, off); }
uint2 raw_at(uint e, uint sh, uint off) { return uint2(e, off); }
uint view_dword(uint2 w, uint k) { ByteAddressBuffer b = ResourceDescriptorHeap[w.x]; return b.Load(w.y + 4u * k); }

static const uint STRIDE_0_260 = 48u, STRIDE_0_60 = 32u, STRIDE_0_1e0 = 32u, STRIDE_0_220 = 4u, STRIDE_1_e0 = 16u;

uint typed_x(uint e, uint i) { Buffer<float4> b = ResourceDescriptorHeap[e]; return asuint(b.Load(i).x); }
uint typed_rw_x(uint e, uint i) { RWBuffer<uint> b = ResourceDescriptorHeap[e]; return b[i]; }
void typed_rw_store(uint e, uint i, uint w) { RWBuffer<uint> b = ResourceDescriptorHeap[e]; b[i] = w; }

Texture2D<float4> tex(uint e) { Texture2D<float4> t = ResourceDescriptorHeap[e]; return t; }
Texture2DArray<float4> tex_array(uint e) { Texture2DArray<float4> t = ResourceDescriptorHeap[e]; return t; }
RWTexture2D<float4> rwtex(uint e) { RWTexture2D<float4> t = ResourceDescriptorHeap[e]; return t; }
Texture2D<float4> heap_tex(uint x) { Texture2D<float4> t = ResourceDescriptorHeap[min(x >> 5u, TITLE_SLOTS)]; return t; }

float2 nudged(Texture2D<float4> t, float2 uv)
{
    uint w, h, levels;
    t.GetDimensions(0u, w, h, levels);
    precise float x = uv.x + 0.001953125f / float(w);
    precise float y = uv.y + 0.001953125f / float(h);
    return float2(x, y);
}

float fadd(float a, float b) { precise float r = a + b; return r; }
float fsub(float a, float b) { precise float r = a - b; return r; }
float fmul(float a, float b) { precise float r = a * b; return r; }
float fneg(float a) { precise float r = -0.0f - a; return r; }
float fmad(float a, float b, float c) { return fused(a, b, c); }
float mul_legacy(float a, float b) { precise float p = a * b; return (a == 0.0f || b == 0.0f) ? 0.0f : p; }
float legacy(float a, float b) { return mul_legacy(a, b); }
float vmax(float a, float b)
{
    precise float r = max(a, b);
    uint ia = asuint(a), ib = asuint(b);
    return ((ia | ib) & 0x7fffffffu) == 0u ? asfloat(ia & ib) : r;
}
float vmin(float a, float b)
{
    precise float r = min(a, b);
    uint ia = asuint(a), ib = asuint(b);
    return ((ia | ib) & 0x7fffffffu) == 0u ? asfloat(ia | ib) : r;
}
float pmax(float a, float b) { precise float r = max(a, b); return r; }
float pmin(float a, float b) { precise float r = min(a, b); return r; }
float max_zero(float x) { precise float r = x > 0.0f ? x : 0.0f; return r; }
bool is_nan(float x) { return (asuint(x) & 0x7fffffffu) > 0x7f800000u; }
float med3_f32(float a, float b, float c)
{
    precise float lo = min(a, b);
    precise float hi = max(a, b);
    precise float median = max(lo, min(hi, c));
    precise float least = min(lo, c);
    return (is_nan(a) || is_nan(b) || is_nan(c)) ? least : median;
}
float rcp_(float a) { precise float r = 1.0f / a; return r; }
float rsq_(float a) { precise float r = rsqrt(a); return r; }
float sqrt_(float a) { precise float r = sqrt(a); return r; }
float exp2_(float a) { precise float r = exp2(a); return r; }
float log2_(float a) { precise float r = log2(a); return r; }
float trunc_(float a) { precise float r = trunc(a); return r; }
float fract_(float a) { precise float r = frac(a); return r >= 1.0f ? asfloat(0x3f7fffffu) : r; }
float sin_turns(float x)
{
    precise float part = (x == 0.0f) ? x : x - round(x);
    precise float r = sin(part * 6.28318548f);
    return abs(part) == 0.5f ? 0.0f : r;
}
float cos_turns(float x)
{
    precise float part = (x == 0.0f) ? x : x - round(x);
    precise float r = cos(part * 6.28318548f);
    return abs(part) == 0.25f ? 0.0f : r;
}
uint bfe_u32(uint a, uint off, uint w)
{
    uint m = w >= 32u ? 0xffffffffu : ((1u << (w & 31u)) - 1u);
    return (a >> (off & 31u)) & m;
}
int med3_i32_(int a, int b, int c) { int lo = min(a, b), hi = max(a, b); return max(lo, min(hi, c)); }
uint med3_i32(uint a, uint b, uint c) { return uint(med3_i32_(int(a), int(b), int(c))); }
uint mul_hi_u32(uint a, uint b) { return uint((uint64_t(a) * uint64_t(b)) >> 32u); }

[shader("compute")]
[numthreads(16, 16, 1)]
void main(uint3 group_id : SV_GroupID, uint3 thread : SV_GroupThreadID, uint gi : SV_GroupIndex)
{
    uint heap0_1 = 0u;
    uint heap1_1 = 0u;
    precise float s0_1 = 0.0f;
    precise float s0_10 = 0.0f;
    uint s0_11 = 0u;
    uint s0_12 = 0u;
    precise float s0_2 = 0.0f;
    precise float s0_29 = 0.0f;
    precise float s0_30 = 0.0f;
    uint s0_32 = 0u;
    uint s0_33 = 0u;
    precise float s0_34 = 0.0f;
    uint s0_35 = 0u;
    uint s0_36 = 0u;
    precise float s0_4 = 0.0f;
    precise float s0_5 = 0.0f;
    precise float s0_53 = 0.0f;
    precise float s0_6 = 0.0f;
    uint s0_8 = 0u;
    uint s0_9 = 0u;
    precise float s10_1 = 0.0f;
    precise float s10_2 = 0.0f;
    uint s10_3 = 0u;
    precise float s10_4 = 0.0f;
    precise float s10_5 = 0.0f;
    precise float s10_6 = 0.0f;
    precise float s10_7 = 0.0f;
    precise float s10_8 = 0.0f;
    precise float s10_9 = 0.0f;
    precise float s11_1 = 0.0f;
    precise float s11_2 = 0.0f;
    precise float s11_3 = 0.0f;
    precise float s11_4 = 0.0f;
    precise float s11_5 = 0.0f;
    precise float s11_6 = 0.0f;
    precise float s11_7 = 0.0f;
    precise float s11_8 = 0.0f;
    precise float s12_1 = 0.0f;
    precise float s12_10 = 0.0f;
    precise float s12_11 = 0.0f;
    precise float s12_12 = 0.0f;
    precise float s12_2 = 0.0f;
    precise float s12_3 = 0.0f;
    precise float s12_4 = 0.0f;
    precise float s12_5 = 0.0f;
    precise float s12_6 = 0.0f;
    precise float s12_7 = 0.0f;
    precise float s12_8 = 0.0f;
    precise float s12_9 = 0.0f;
    precise float s13_1 = 0.0f;
    precise float s13_10 = 0.0f;
    precise float s13_11 = 0.0f;
    precise float s13_12 = 0.0f;
    precise float s13_2 = 0.0f;
    precise float s13_3 = 0.0f;
    precise float s13_4 = 0.0f;
    precise float s13_5 = 0.0f;
    precise float s13_6 = 0.0f;
    precise float s13_7 = 0.0f;
    precise float s13_8 = 0.0f;
    precise float s13_9 = 0.0f;
    precise float s14_1 = 0.0f;
    precise float s14_10 = 0.0f;
    precise float s14_11 = 0.0f;
    precise float s14_12 = 0.0f;
    precise float s14_2 = 0.0f;
    precise float s14_3 = 0.0f;
    precise float s14_4 = 0.0f;
    precise float s14_5 = 0.0f;
    precise float s14_6 = 0.0f;
    precise float s14_7 = 0.0f;
    precise float s14_8 = 0.0f;
    precise float s14_9 = 0.0f;
    precise float s15_1 = 0.0f;
    precise float s15_10 = 0.0f;
    uint s15_11 = 0u;
    precise float s15_12 = 0.0f;
    precise float s15_13 = 0.0f;
    precise float s15_14 = 0.0f;
    precise float s15_15 = 0.0f;
    precise float s15_16 = 0.0f;
    precise float s15_17 = 0.0f;
    precise float s15_18 = 0.0f;
    uint s15_19 = 0u;
    precise float s15_2 = 0.0f;
    precise float s15_20 = 0.0f;
    uint s15_21 = 0u;
    precise float s15_22 = 0.0f;
    uint s15_23 = 0u;
    precise float s15_24 = 0.0f;
    precise float s15_25 = 0.0f;
    precise float s15_26 = 0.0f;
    precise float s15_3 = 0.0f;
    precise float s15_4 = 0.0f;
    precise float s15_5 = 0.0f;
    precise float s15_6 = 0.0f;
    uint s15_7 = 0u;
    precise float s15_8 = 0.0f;
    uint s15_9 = 0u;
    precise float s16_1 = 0.0f;
    precise float s16_10 = 0.0f;
    precise float s16_11 = 0.0f;
    precise float s16_12 = 0.0f;
    uint s16_14 = 0u;
    precise float s16_15 = 0.0f;
    precise float s16_16 = 0.0f;
    precise float s16_17 = 0.0f;
    precise float s16_2 = 0.0f;
    precise float s16_26 = 0.0f;
    uint s16_27 = 0u;
    precise float s16_28 = 0.0f;
    precise float s16_29 = 0.0f;
    uint s16_3 = 0u;
    precise float s16_30 = 0.0f;
    uint s16_31 = 0u;
    uint s16_32 = 0u;
    precise float s16_33 = 0.0f;
    precise float s16_34 = 0.0f;
    precise float s16_35 = 0.0f;
    precise float s16_36 = 0.0f;
    uint s16_38 = 0u;
    precise float s16_39 = 0.0f;
    precise float s16_4 = 0.0f;
    precise float s16_40 = 0.0f;
    precise float s16_41 = 0.0f;
    precise float s16_5 = 0.0f;
    precise float s16_6 = 0.0f;
    uint s16_7 = 0u;
    uint s16_8 = 0u;
    precise float s16_9 = 0.0f;
    precise float s17_1 = 0.0f;
    precise float s17_11 = 0.0f;
    precise float s17_12 = 0.0f;
    precise float s17_13 = 0.0f;
    precise float s17_14 = 0.0f;
    precise float s17_2 = 0.0f;
    precise float s17_22 = 0.0f;
    precise float s17_23 = 0.0f;
    precise float s17_24 = 0.0f;
    precise float s17_25 = 0.0f;
    precise float s17_26 = 0.0f;
    precise float s17_27 = 0.0f;
    precise float s17_28 = 0.0f;
    precise float s17_29 = 0.0f;
    precise float s17_3 = 0.0f;
    precise float s17_31 = 0.0f;
    precise float s17_32 = 0.0f;
    precise float s17_33 = 0.0f;
    precise float s17_34 = 0.0f;
    precise float s17_4 = 0.0f;
    precise float s17_5 = 0.0f;
    precise float s17_6 = 0.0f;
    precise float s17_7 = 0.0f;
    precise float s17_8 = 0.0f;
    precise float s17_9 = 0.0f;
    precise float s18_1 = 0.0f;
    precise float s18_10 = 0.0f;
    uint s18_12 = 0u;
    uint s18_13 = 0u;
    precise float s18_14 = 0.0f;
    precise float s18_15 = 0.0f;
    precise float s18_2 = 0.0f;
    precise float s18_23 = 0.0f;
    precise float s18_24 = 0.0f;
    precise float s18_25 = 0.0f;
    uint s18_26 = 0u;
    uint s18_27 = 0u;
    precise float s18_28 = 0.0f;
    precise float s18_29 = 0.0f;
    precise float s18_3 = 0.0f;
    precise float s18_30 = 0.0f;
    precise float s18_31 = 0.0f;
    uint s18_33 = 0u;
    uint s18_34 = 0u;
    precise float s18_35 = 0.0f;
    precise float s18_36 = 0.0f;
    precise float s18_4 = 0.0f;
    uint s18_5 = 0u;
    uint s18_6 = 0u;
    precise float s18_7 = 0.0f;
    precise float s18_8 = 0.0f;
    precise float s18_9 = 0.0f;
    precise float s19_1 = 0.0f;
    precise float s19_10 = 0.0f;
    precise float s19_11 = 0.0f;
    precise float s19_12 = 0.0f;
    precise float s19_13 = 0.0f;
    precise float s19_2 = 0.0f;
    precise float s19_21 = 0.0f;
    precise float s19_22 = 0.0f;
    precise float s19_23 = 0.0f;
    precise float s19_24 = 0.0f;
    precise float s19_25 = 0.0f;
    precise float s19_26 = 0.0f;
    precise float s19_27 = 0.0f;
    precise float s19_29 = 0.0f;
    precise float s19_3 = 0.0f;
    precise float s19_30 = 0.0f;
    precise float s19_31 = 0.0f;
    precise float s19_32 = 0.0f;
    precise float s19_4 = 0.0f;
    precise float s19_5 = 0.0f;
    precise float s19_6 = 0.0f;
    precise float s19_7 = 0.0f;
    precise float s19_8 = 0.0f;
    precise float s1_1 = 0.0f;
    precise float s1_2 = 0.0f;
    precise float s1_25 = 0.0f;
    precise float s1_27 = 0.0f;
    precise float s1_4 = 0.0f;
    precise float s1_5 = 0.0f;
    precise float s1_6 = 0.0f;
    precise float s1_8 = 0.0f;
    precise float s20_1 = 0.0f;
    uint s20_11 = 0u;
    precise float s20_12 = 0.0f;
    uint s20_13 = 0u;
    precise float s20_14 = 0.0f;
    uint s20_15 = 0u;
    precise float s20_16 = 0.0f;
    precise float s20_17 = 0.0f;
    precise float s20_18 = 0.0f;
    uint s20_2 = 0u;
    uint s20_22 = 0u;
    precise float s20_23 = 0.0f;
    precise float s20_3 = 0.0f;
    uint s20_4 = 0u;
    precise float s20_5 = 0.0f;
    precise float s20_6 = 0.0f;
    precise float s20_7 = 0.0f;
    precise float s21_1 = 0.0f;
    precise float s21_10 = 0.0f;
    precise float s21_11 = 0.0f;
    uint s21_12 = 0u;
    precise float s21_13 = 0.0f;
    precise float s21_14 = 0.0f;
    uint s21_15 = 0u;
    precise float s21_19 = 0.0f;
    precise float s21_2 = 0.0f;
    uint s21_3 = 0u;
    precise float s21_4 = 0.0f;
    precise float s21_5 = 0.0f;
    uint s21_6 = 0u;
    precise float s22_1 = 0.0f;
    precise float s22_10 = 0.0f;
    precise float s22_11 = 0.0f;
    uint s22_12 = 0u;
    precise float s22_13 = 0.0f;
    precise float s22_14 = 0.0f;
    uint s22_15 = 0u;
    precise float s22_19 = 0.0f;
    precise float s22_2 = 0.0f;
    uint s22_3 = 0u;
    precise float s22_4 = 0.0f;
    precise float s22_5 = 0.0f;
    uint s22_6 = 0u;
    precise float s23_1 = 0.0f;
    precise float s23_10 = 0.0f;
    precise float s23_11 = 0.0f;
    uint s23_12 = 0u;
    precise float s23_13 = 0.0f;
    precise float s23_14 = 0.0f;
    uint s23_15 = 0u;
    precise float s23_19 = 0.0f;
    precise float s23_2 = 0.0f;
    uint s23_3 = 0u;
    precise float s23_4 = 0.0f;
    precise float s23_5 = 0.0f;
    uint s23_6 = 0u;
    precise float s24_1 = 0.0f;
    uint s24_2 = 0u;
    uint s24_3 = 0u;
    precise float s24_4 = 0.0f;
    uint s24_5 = 0u;
    uint s24_6 = 0u;
    precise float s25_1 = 0.0f;
    uint s25_2 = 0u;
    uint s25_3 = 0u;
    precise float s25_4 = 0.0f;
    uint s25_5 = 0u;
    uint s25_6 = 0u;
    precise float s26_1 = 0.0f;
    uint s26_2 = 0u;
    uint s26_3 = 0u;
    precise float s26_4 = 0.0f;
    uint s26_5 = 0u;
    uint s26_6 = 0u;
    precise float s27_1 = 0.0f;
    uint s27_2 = 0u;
    uint s27_3 = 0u;
    precise float s27_4 = 0.0f;
    uint s27_5 = 0u;
    uint s27_6 = 0u;
    precise float s28_1 = 0.0f;
    uint s28_2 = 0u;
    uint s28_3 = 0u;
    precise float s28_4 = 0.0f;
    precise float s28_5 = 0.0f;
    uint s28_6 = 0u;
    uint s28_7 = 0u;
    precise float s28_8 = 0.0f;
    precise float s29_1 = 0.0f;
    uint s29_2 = 0u;
    uint s29_3 = 0u;
    precise float s29_4 = 0.0f;
    precise float s29_5 = 0.0f;
    uint s29_6 = 0u;
    uint s29_7 = 0u;
    precise float s29_8 = 0.0f;
    precise float s2_1 = 0.0f;
    uint s2_10 = 0u;
    uint s2_11 = 0u;
    uint s2_12 = 0u;
    precise float s2_2 = 0.0f;
    uint s2_29 = 0u;
    uint s2_30 = 0u;
    precise float s2_31 = 0.0f;
    uint s2_33 = 0u;
    uint s2_34 = 0u;
    uint s2_35 = 0u;
    precise float s2_4 = 0.0f;
    precise float s2_5 = 0.0f;
    uint s2_6 = 0u;
    uint s2_7 = 0u;
    precise float s2_8 = 0.0f;
    precise float s30_1 = 0.0f;
    uint s30_2 = 0u;
    uint s30_3 = 0u;
    precise float s30_4 = 0.0f;
    precise float s30_5 = 0.0f;
    uint s30_6 = 0u;
    uint s30_7 = 0u;
    precise float s30_8 = 0.0f;
    precise float s31_1 = 0.0f;
    uint s31_2 = 0u;
    precise float s31_3 = 0.0f;
    precise float s31_4 = 0.0f;
    precise float s31_5 = 0.0f;
    uint s31_6 = 0u;
    precise float s31_7 = 0.0f;
    precise float s31_8 = 0.0f;
    precise float s32_1 = 0.0f;
    precise float s32_2 = 0.0f;
    precise float s32_3 = 0.0f;
    uint s32_4 = 0u;
    precise float s32_5 = 0.0f;
    precise float s32_6 = 0.0f;
    uint s32_7 = 0u;
    precise float s33_1 = 0.0f;
    precise float s33_2 = 0.0f;
    precise float s33_3 = 0.0f;
    uint s33_4 = 0u;
    precise float s33_5 = 0.0f;
    precise float s33_6 = 0.0f;
    uint s33_7 = 0u;
    precise float s34_1 = 0.0f;
    precise float s34_2 = 0.0f;
    uint s34_3 = 0u;
    precise float s34_4 = 0.0f;
    precise float s34_5 = 0.0f;
    uint s34_6 = 0u;
    precise float s35_1 = 0.0f;
    precise float s35_2 = 0.0f;
    uint s35_3 = 0u;
    precise float s35_4 = 0.0f;
    precise float s35_5 = 0.0f;
    precise float s35_6 = 0.0f;
    uint s35_7 = 0u;
    precise float s35_8 = 0.0f;
    precise float s36_1 = 0.0f;
    precise float s36_2 = 0.0f;
    precise float s37_1 = 0.0f;
    precise float s37_2 = 0.0f;
    precise float s38_1 = 0.0f;
    precise float s38_2 = 0.0f;
    precise float s39_1 = 0.0f;
    precise float s39_2 = 0.0f;
    precise float s3_1 = 0.0f;
    uint s3_2 = 0u;
    precise float s3_26 = 0.0f;
    uint s3_28 = 0u;
    precise float s3_3 = 0.0f;
    precise float s3_5 = 0.0f;
    precise float s3_6 = 0.0f;
    precise float s3_7 = 0.0f;
    uint s3_9 = 0u;
    precise float s40_1 = 0.0f;
    precise float s40_3 = 0.0f;
    precise float s41_1 = 0.0f;
    precise float s41_3 = 0.0f;
    precise float s42_1 = 0.0f;
    uint s42_2 = 0u;
    precise float s42_4 = 0.0f;
    uint s42_5 = 0u;
    precise float s43_1 = 0.0f;
    precise float s43_3 = 0.0f;
    precise float s44_1 = 0.0f;
    precise float s44_3 = 0.0f;
    precise float s45_1 = 0.0f;
    precise float s45_3 = 0.0f;
    uint s46_1 = 0u;
    uint s46_3 = 0u;
    precise float s47_1 = 0.0f;
    precise float s47_3 = 0.0f;
    precise float s48_1 = 0.0f;
    uint s48_2 = 0u;
    precise float s49_1 = 0.0f;
    precise float s49_2 = 0.0f;
    precise float s50_1 = 0.0f;
    uint s50_2 = 0u;
    precise float s51_1 = 0.0f;
    precise float s52_1 = 0.0f;
    uint s52_2 = 0u;
    precise float s52_3 = 0.0f;
    precise float s53_1 = 0.0f;
    precise float s53_2 = 0.0f;
    precise float s53_3 = 0.0f;
    precise float s54_1 = 0.0f;
    uint s54_2 = 0u;
    precise float s54_3 = 0.0f;
    precise float s55_1 = 0.0f;
    precise float s55_2 = 0.0f;
    precise float s56_1 = 0.0f;
    precise float s57_1 = 0.0f;
    precise float s58_1 = 0.0f;
    precise float s59_1 = 0.0f;
    precise float s64_1 = 0.0f;
    precise float s65_1 = 0.0f;
    precise float s66_1 = 0.0f;
    precise float s67_1 = 0.0f;
    precise float s68_1 = 0.0f;
    precise float s69_1 = 0.0f;
    precise float s70_1 = 0.0f;
    precise float s71_1 = 0.0f;
    uint s74_1 = 0u;
    precise float s82_1 = 0.0f;
    precise float s83_1 = 0.0f;
    uint s85_1 = 0u;
    uint s86_1 = 0u;
    uint s87_1 = 0u;
    uint s88_1 = 0u;
    precise float s88_2 = 0.0f;
    uint s89_1 = 0u;
    precise float s8_1 = 0.0f;
    uint s8_10 = 0u;
    uint s8_13 = 0u;
    precise float s8_14 = 0.0f;
    precise float s8_15 = 0.0f;
    precise float s8_16 = 0.0f;
    precise float s8_17 = 0.0f;
    uint s8_18 = 0u;
    uint s8_19 = 0u;
    precise float s8_2 = 0.0f;
    precise float s8_21 = 0.0f;
    precise float s8_22 = 0.0f;
    uint s8_23 = 0u;
    uint s8_26 = 0u;
    precise float s8_27 = 0.0f;
    precise float s8_28 = 0.0f;
    precise float s8_3 = 0.0f;
    precise float s8_4 = 0.0f;
    uint s8_5 = 0u;
    uint s8_6 = 0u;
    precise float s8_8 = 0.0f;
    precise float s8_9 = 0.0f;
    precise float s9_1 = 0.0f;
    precise float s9_10 = 0.0f;
    precise float s9_2 = 0.0f;
    precise float s9_3 = 0.0f;
    precise float s9_4 = 0.0f;
    precise float s9_5 = 0.0f;
    precise float s9_6 = 0.0f;
    precise float s9_7 = 0.0f;
    precise float s9_8 = 0.0f;
    precise float s9_9 = 0.0f;
    uint v0_2 = 0u;
    precise float v10_10 = 0.0f;
    precise float v10_3 = 0.0f;
    uint v10_5 = 0u;
    precise float v10_6 = 0.0f;
    precise float v10_7 = 0.0f;
    precise float v10_8 = 0.0f;
    uint v11_11 = 0u;
    precise float v11_12 = 0.0f;
    precise float v11_13 = 0.0f;
    uint v11_15 = 0u;
    uint v11_17 = 0u;
    uint v11_3 = 0u;
    precise float v11_6 = 0.0f;
    precise float v12_10 = 0.0f;
    precise float v12_11 = 0.0f;
    uint v12_13 = 0u;
    uint v12_19 = 0u;
    precise float v12_6 = 0.0f;
    uint v12_9 = 0u;
    uint v13_1 = 0u;
    precise float v13_11 = 0.0f;
    precise float v13_13 = 0.0f;
    precise float v13_14 = 0.0f;
    precise float v13_16 = 0.0f;
    uint v13_20 = 0u;
    uint v13_21 = 0u;
    uint v13_22 = 0u;
    precise float v13_28 = 0.0f;
    precise float v13_29 = 0.0f;
    precise float v13_31 = 0.0f;
    precise float v13_33 = 0.0f;
    precise float v13_35 = 0.0f;
    precise float v13_36 = 0.0f;
    precise float v13_38 = 0.0f;
    uint v13_42 = 0u;
    uint v13_43 = 0u;
    uint v13_44 = 0u;
    precise float v13_6 = 0.0f;
    precise float v13_7 = 0.0f;
    precise float v13_9 = 0.0f;
    precise float v14_10 = 0.0f;
    precise float v14_11 = 0.0f;
    precise float v14_13 = 0.0f;
    precise float v14_16 = 0.0f;
    precise float v14_17 = 0.0f;
    precise float v14_18 = 0.0f;
    precise float v14_21 = 0.0f;
    precise float v14_23 = 0.0f;
    precise float v14_26 = 0.0f;
    precise float v14_27 = 0.0f;
    precise float v14_28 = 0.0f;
    precise float v14_4 = 0.0f;
    precise float v14_8 = 0.0f;
    precise float v14_9 = 0.0f;
    precise float v15_10 = 0.0f;
    uint v15_12 = 0u;
    precise float v15_16 = 0.0f;
    uint v15_18 = 0u;
    uint v15_5 = 0u;
    precise float v15_8 = 0.0f;
    precise float v15_9 = 0.0f;
    uint v16_12 = 0u;
    precise float v16_15 = 0.0f;
    uint v16_19 = 0u;
    precise float v16_6 = 0.0f;
    precise float v16_7 = 0.0f;
    precise float v16_8 = 0.0f;
    precise float v17_1 = 0.0f;
    precise float v17_13 = 0.0f;
    precise float v17_15 = 0.0f;
    precise float v17_17 = 0.0f;
    uint v17_21 = 0u;
    uint v17_23 = 0u;
    precise float v17_26 = 0.0f;
    precise float v17_28 = 0.0f;
    uint v17_3 = 0u;
    uint v17_32 = 0u;
    uint v17_34 = 0u;
    precise float v17_5 = 0.0f;
    precise float v17_6 = 0.0f;
    precise float v17_7 = 0.0f;
    uint v18_12 = 0u;
    precise float v18_15 = 0.0f;
    precise float v18_16 = 0.0f;
    precise float v18_17 = 0.0f;
    precise float v18_18 = 0.0f;
    precise float v18_19 = 0.0f;
    precise float v18_2 = 0.0f;
    uint v18_20 = 0u;
    precise float v18_23 = 0.0f;
    uint v18_25 = 0u;
    uint v18_26 = 0u;
    precise float v18_27 = 0.0f;
    uint v18_28 = 0u;
    uint v18_3 = 0u;
    uint v18_31 = 0u;
    precise float v18_34 = 0.0f;
    uint v18_36 = 0u;
    uint v18_37 = 0u;
    precise float v18_39 = 0.0f;
    precise float v18_40 = 0.0f;
    precise float v18_41 = 0.0f;
    precise float v18_42 = 0.0f;
    precise float v18_43 = 0.0f;
    precise float v18_47 = 0.0f;
    uint v18_50 = 0u;
    precise float v18_53 = 0.0f;
    precise float v18_54 = 0.0f;
    precise float v18_55 = 0.0f;
    precise float v18_56 = 0.0f;
    precise float v18_57 = 0.0f;
    uint v18_58 = 0u;
    precise float v18_61 = 0.0f;
    uint v18_63 = 0u;
    uint v18_64 = 0u;
    precise float v18_65 = 0.0f;
    uint v18_66 = 0u;
    uint v18_69 = 0u;
    precise float v18_71 = 0.0f;
    precise float v18_74 = 0.0f;
    precise float v18_78 = 0.0f;
    precise float v18_79 = 0.0f;
    precise float v18_8 = 0.0f;
    precise float v18_80 = 0.0f;
    precise float v18_81 = 0.0f;
    precise float v18_82 = 0.0f;
    precise float v18_86 = 0.0f;
    precise float v18_9 = 0.0f;
    precise float v19_1 = 0.0f;
    precise float v19_12 = 0.0f;
    precise float v19_13 = 0.0f;
    precise float v19_15 = 0.0f;
    uint v19_16 = 0u;
    precise float v19_19 = 0.0f;
    precise float v19_23 = 0.0f;
    precise float v19_24 = 0.0f;
    precise float v19_25 = 0.0f;
    precise float v19_26 = 0.0f;
    precise float v19_27 = 0.0f;
    precise float v19_28 = 0.0f;
    precise float v19_29 = 0.0f;
    precise float v19_3 = 0.0f;
    precise float v19_31 = 0.0f;
    precise float v19_40 = 0.0f;
    precise float v19_44 = 0.0f;
    precise float v19_45 = 0.0f;
    precise float v19_46 = 0.0f;
    precise float v19_47 = 0.0f;
    precise float v19_48 = 0.0f;
    precise float v19_49 = 0.0f;
    precise float v19_53 = 0.0f;
    precise float v19_55 = 0.0f;
    precise float v19_58 = 0.0f;
    precise float v19_59 = 0.0f;
    precise float v19_6 = 0.0f;
    precise float v19_61 = 0.0f;
    uint v19_62 = 0u;
    precise float v19_65 = 0.0f;
    precise float v19_69 = 0.0f;
    precise float v19_70 = 0.0f;
    precise float v19_71 = 0.0f;
    precise float v19_72 = 0.0f;
    precise float v19_73 = 0.0f;
    precise float v19_74 = 0.0f;
    precise float v19_75 = 0.0f;
    precise float v19_77 = 0.0f;
    precise float v19_8 = 0.0f;
    uint v19_85 = 0u;
    uint v19_86 = 0u;
    precise float v19_88 = 0.0f;
    precise float v19_89 = 0.0f;
    precise float v19_9 = 0.0f;
    precise float v19_90 = 0.0f;
    precise float v19_91 = 0.0f;
    precise float v19_92 = 0.0f;
    precise float v19_93 = 0.0f;
    precise float v19_97 = 0.0f;
    uint v1_2 = 0u;
    precise float v20_1 = 0.0f;
    precise float v20_16 = 0.0f;
    precise float v20_17 = 0.0f;
    precise float v20_22 = 0.0f;
    precise float v20_25 = 0.0f;
    uint v20_26 = 0u;
    precise float v20_28 = 0.0f;
    precise float v20_29 = 0.0f;
    uint v20_3 = 0u;
    precise float v20_30 = 0.0f;
    precise float v20_31 = 0.0f;
    precise float v20_32 = 0.0f;
    precise float v20_33 = 0.0f;
    precise float v20_36 = 0.0f;
    precise float v20_37 = 0.0f;
    precise float v20_38 = 0.0f;
    precise float v20_39 = 0.0f;
    precise float v20_40 = 0.0f;
    precise float v20_41 = 0.0f;
    precise float v20_42 = 0.0f;
    precise float v20_52 = 0.0f;
    precise float v20_53 = 0.0f;
    precise float v20_58 = 0.0f;
    precise float v20_61 = 0.0f;
    uint v20_62 = 0u;
    precise float v20_64 = 0.0f;
    precise float v20_65 = 0.0f;
    precise float v20_66 = 0.0f;
    precise float v20_67 = 0.0f;
    precise float v20_68 = 0.0f;
    precise float v20_69 = 0.0f;
    precise float v20_7 = 0.0f;
    precise float v20_72 = 0.0f;
    precise float v20_73 = 0.0f;
    precise float v20_74 = 0.0f;
    precise float v20_75 = 0.0f;
    precise float v20_76 = 0.0f;
    precise float v20_77 = 0.0f;
    precise float v20_78 = 0.0f;
    uint v21_1 = 0u;
    uint v21_10 = 0u;
    precise float v21_12 = 0.0f;
    uint v21_16 = 0u;
    precise float v21_17 = 0.0f;
    uint v21_19 = 0u;
    precise float v21_21 = 0.0f;
    uint v21_24 = 0u;
    uint v21_25 = 0u;
    uint v21_26 = 0u;
    precise float v21_28 = 0.0f;
    uint v21_3 = 0u;
    uint v21_32 = 0u;
    precise float v21_33 = 0.0f;
    precise float v21_5 = 0.0f;
    uint v21_8 = 0u;
    uint v21_9 = 0u;
    uint v22_1 = 0u;
    uint v22_10 = 0u;
    uint v22_13 = 0u;
    precise float v22_14 = 0.0f;
    uint v22_15 = 0u;
    precise float v22_17 = 0.0f;
    precise float v22_18 = 0.0f;
    precise float v22_22 = 0.0f;
    precise float v22_23 = 0.0f;
    precise float v22_24 = 0.0f;
    precise float v22_25 = 0.0f;
    precise float v22_26 = 0.0f;
    precise float v22_27 = 0.0f;
    precise float v22_32 = 0.0f;
    precise float v22_35 = 0.0f;
    precise float v22_37 = 0.0f;
    precise float v22_38 = 0.0f;
    precise float v22_39 = 0.0f;
    precise float v22_40 = 0.0f;
    precise float v22_41 = 0.0f;
    precise float v22_42 = 0.0f;
    precise float v22_43 = 0.0f;
    precise float v22_44 = 0.0f;
    precise float v22_50 = 0.0f;
    precise float v22_52 = 0.0f;
    uint v22_54 = 0u;
    uint v22_57 = 0u;
    precise float v22_59 = 0.0f;
    precise float v22_6 = 0.0f;
    uint v22_60 = 0u;
    precise float v22_63 = 0.0f;
    uint v22_64 = 0u;
    uint v22_65 = 0u;
    precise float v22_67 = 0.0f;
    precise float v22_68 = 0.0f;
    precise float v22_69 = 0.0f;
    precise float v22_70 = 0.0f;
    precise float v22_71 = 0.0f;
    precise float v22_72 = 0.0f;
    precise float v22_77 = 0.0f;
    precise float v22_8 = 0.0f;
    precise float v22_81 = 0.0f;
    precise float v22_83 = 0.0f;
    precise float v22_84 = 0.0f;
    precise float v22_85 = 0.0f;
    precise float v22_86 = 0.0f;
    precise float v22_87 = 0.0f;
    precise float v22_88 = 0.0f;
    precise float v22_89 = 0.0f;
    precise float v22_90 = 0.0f;
    uint v23_1 = 0u;
    precise float v23_10 = 0.0f;
    uint v23_15 = 0u;
    uint v23_18 = 0u;
    precise float v23_21 = 0.0f;
    uint v23_22 = 0u;
    precise float v23_25 = 0.0f;
    uint v23_26 = 0u;
    precise float v23_28 = 0.0f;
    precise float v23_29 = 0.0f;
    precise float v23_30 = 0.0f;
    precise float v23_31 = 0.0f;
    precise float v23_32 = 0.0f;
    precise float v23_34 = 0.0f;
    precise float v23_35 = 0.0f;
    uint v23_36 = 0u;
    precise float v23_39 = 0.0f;
    precise float v23_4 = 0.0f;
    precise float v23_40 = 0.0f;
    uint v23_41 = 0u;
    precise float v23_42 = 0.0f;
    precise float v23_43 = 0.0f;
    precise float v23_44 = 0.0f;
    precise float v23_45 = 0.0f;
    precise float v23_46 = 0.0f;
    precise float v23_47 = 0.0f;
    uint v23_49 = 0u;
    precise float v23_5 = 0.0f;
    precise float v23_52 = 0.0f;
    precise float v23_53 = 0.0f;
    precise float v23_56 = 0.0f;
    precise float v23_57 = 0.0f;
    precise float v23_6 = 0.0f;
    precise float v23_61 = 0.0f;
    precise float v23_62 = 0.0f;
    precise float v23_63 = 0.0f;
    precise float v23_64 = 0.0f;
    precise float v23_65 = 0.0f;
    precise float v23_67 = 0.0f;
    precise float v23_68 = 0.0f;
    uint v23_69 = 0u;
    precise float v23_71 = 0.0f;
    precise float v23_72 = 0.0f;
    uint v23_73 = 0u;
    precise float v23_74 = 0.0f;
    precise float v23_75 = 0.0f;
    precise float v23_76 = 0.0f;
    precise float v23_77 = 0.0f;
    precise float v23_78 = 0.0f;
    precise float v23_79 = 0.0f;
    uint v23_81 = 0u;
    precise float v24_1 = 0.0f;
    uint v24_2 = 0u;
    precise float v24_3 = 0.0f;
    uint v24_4 = 0u;
    precise float v24_5 = 0.0f;
    precise float v25_1 = 0.0f;
    precise float v25_10 = 0.0f;
    precise float v25_12 = 0.0f;
    uint v25_13 = 0u;
    precise float v25_14 = 0.0f;
    precise float v25_17 = 0.0f;
    precise float v25_18 = 0.0f;
    precise float v25_19 = 0.0f;
    uint v25_2 = 0u;
    precise float v25_20 = 0.0f;
    precise float v25_21 = 0.0f;
    precise float v25_22 = 0.0f;
    precise float v25_23 = 0.0f;
    precise float v25_24 = 0.0f;
    precise float v25_26 = 0.0f;
    precise float v25_28 = 0.0f;
    precise float v25_30 = 0.0f;
    precise float v25_31 = 0.0f;
    precise float v25_34 = 0.0f;
    precise float v25_35 = 0.0f;
    precise float v25_36 = 0.0f;
    precise float v25_37 = 0.0f;
    precise float v25_38 = 0.0f;
    precise float v25_39 = 0.0f;
    uint v25_42 = 0u;
    uint v25_46 = 0u;
    uint v25_47 = 0u;
    uint v25_48 = 0u;
    precise float v25_49 = 0.0f;
    precise float v25_50 = 0.0f;
    precise float v25_52 = 0.0f;
    precise float v25_53 = 0.0f;
    precise float v25_56 = 0.0f;
    precise float v25_57 = 0.0f;
    precise float v25_58 = 0.0f;
    precise float v25_59 = 0.0f;
    uint v25_6 = 0u;
    precise float v25_60 = 0.0f;
    precise float v25_61 = 0.0f;
    precise float v25_62 = 0.0f;
    precise float v25_63 = 0.0f;
    precise float v25_65 = 0.0f;
    precise float v25_67 = 0.0f;
    precise float v25_69 = 0.0f;
    uint v25_7 = 0u;
    precise float v25_70 = 0.0f;
    precise float v25_73 = 0.0f;
    precise float v25_74 = 0.0f;
    precise float v25_75 = 0.0f;
    precise float v25_76 = 0.0f;
    precise float v25_77 = 0.0f;
    precise float v25_78 = 0.0f;
    uint v25_8 = 0u;
    precise float v25_9 = 0.0f;
    precise float v26_1 = 0.0f;
    precise float v26_100 = 0.0f;
    uint v26_101 = 0u;
    precise float v26_103 = 0.0f;
    precise float v26_106 = 0.0f;
    precise float v26_107 = 0.0f;
    precise float v26_108 = 0.0f;
    precise float v26_109 = 0.0f;
    uint v26_111 = 0u;
    precise float v26_112 = 0.0f;
    uint v26_113 = 0u;
    precise float v26_116 = 0.0f;
    uint v26_117 = 0u;
    uint v26_12 = 0u;
    precise float v26_120 = 0.0f;
    uint v26_121 = 0u;
    uint v26_124 = 0u;
    precise float v26_126 = 0.0f;
    precise float v26_127 = 0.0f;
    uint v26_13 = 0u;
    precise float v26_133 = 0.0f;
    precise float v26_134 = 0.0f;
    uint v26_136 = 0u;
    uint v26_137 = 0u;
    precise float v26_139 = 0.0f;
    uint v26_141 = 0u;
    precise float v26_142 = 0.0f;
    uint v26_143 = 0u;
    precise float v26_146 = 0.0f;
    uint v26_147 = 0u;
    precise float v26_150 = 0.0f;
    uint v26_151 = 0u;
    precise float v26_154 = 0.0f;
    uint v26_155 = 0u;
    uint v26_158 = 0u;
    precise float v26_160 = 0.0f;
    precise float v26_18 = 0.0f;
    precise float v26_20 = 0.0f;
    uint v26_21 = 0u;
    precise float v26_23 = 0.0f;
    precise float v26_26 = 0.0f;
    precise float v26_27 = 0.0f;
    precise float v26_28 = 0.0f;
    uint v26_30 = 0u;
    precise float v26_31 = 0.0f;
    uint v26_32 = 0u;
    precise float v26_35 = 0.0f;
    uint v26_36 = 0u;
    precise float v26_39 = 0.0f;
    uint v26_4 = 0u;
    uint v26_40 = 0u;
    uint v26_43 = 0u;
    precise float v26_45 = 0.0f;
    precise float v26_46 = 0.0f;
    precise float v26_5 = 0.0f;
    precise float v26_50 = 0.0f;
    precise float v26_53 = 0.0f;
    uint v26_55 = 0u;
    uint v26_56 = 0u;
    precise float v26_58 = 0.0f;
    uint v26_60 = 0u;
    precise float v26_61 = 0.0f;
    uint v26_62 = 0u;
    precise float v26_65 = 0.0f;
    uint v26_66 = 0u;
    precise float v26_69 = 0.0f;
    uint v26_70 = 0u;
    precise float v26_73 = 0.0f;
    uint v26_74 = 0u;
    uint v26_77 = 0u;
    precise float v26_79 = 0.0f;
    uint v26_84 = 0u;
    precise float v26_85 = 0.0f;
    precise float v26_89 = 0.0f;
    precise float v26_9 = 0.0f;
    uint v26_92 = 0u;
    uint v26_93 = 0u;
    precise float v26_98 = 0.0f;
    uint v27_1 = 0u;
    precise float v27_102 = 0.0f;
    uint v27_105 = 0u;
    uint v27_111 = 0u;
    precise float v27_116 = 0.0f;
    uint v27_121 = 0u;
    precise float v27_122 = 0.0f;
    precise float v27_127 = 0.0f;
    precise float v27_128 = 0.0f;
    precise float v27_13 = 0.0f;
    uint v27_130 = 0u;
    uint v27_131 = 0u;
    precise float v27_133 = 0.0f;
    uint v27_137 = 0u;
    precise float v27_142 = 0.0f;
    precise float v27_143 = 0.0f;
    precise float v27_144 = 0.0f;
    precise float v27_145 = 0.0f;
    uint v27_146 = 0u;
    precise float v27_148 = 0.0f;
    uint v27_149 = 0u;
    precise float v27_152 = 0.0f;
    uint v27_156 = 0u;
    uint v27_157 = 0u;
    uint v27_160 = 0u;
    uint v27_161 = 0u;
    precise float v27_165 = 0.0f;
    precise float v27_170 = 0.0f;
    uint v27_172 = 0u;
    precise float v27_174 = 0.0f;
    uint v27_176 = 0u;
    uint v27_177 = 0u;
    precise float v27_178 = 0.0f;
    precise float v27_179 = 0.0f;
    uint v27_18 = 0u;
    uint v27_183 = 0u;
    uint v27_186 = 0u;
    uint v27_187 = 0u;
    precise float v27_19 = 0.0f;
    precise float v27_191 = 0.0f;
    uint v27_195 = 0u;
    uint v27_196 = 0u;
    uint v27_199 = 0u;
    uint v27_2 = 0u;
    precise float v27_200 = 0.0f;
    uint v27_201 = 0u;
    uint v27_204 = 0u;
    precise float v27_24 = 0.0f;
    precise float v27_25 = 0.0f;
    uint v27_27 = 0u;
    uint v27_28 = 0u;
    precise float v27_30 = 0.0f;
    uint v27_34 = 0u;
    precise float v27_39 = 0.0f;
    precise float v27_40 = 0.0f;
    precise float v27_41 = 0.0f;
    precise float v27_42 = 0.0f;
    uint v27_43 = 0u;
    precise float v27_45 = 0.0f;
    uint v27_46 = 0u;
    precise float v27_49 = 0.0f;
    precise float v27_54 = 0.0f;
    precise float v27_59 = 0.0f;
    precise float v27_64 = 0.0f;
    precise float v27_69 = 0.0f;
    uint v27_71 = 0u;
    precise float v27_73 = 0.0f;
    precise float v27_75 = 0.0f;
    precise float v27_77 = 0.0f;
    precise float v27_78 = 0.0f;
    uint v27_8 = 0u;
    uint v27_82 = 0u;
    uint v27_85 = 0u;
    uint v27_86 = 0u;
    uint v27_89 = 0u;
    uint v27_90 = 0u;
    uint v27_93 = 0u;
    uint v27_94 = 0u;
    uint v27_97 = 0u;
    precise float v27_98 = 0.0f;
    uint v27_99 = 0u;
    precise float v28_1 = 0.0f;
    precise float v28_10 = 0.0f;
    uint v28_101 = 0u;
    precise float v28_105 = 0.0f;
    precise float v28_107 = 0.0f;
    precise float v28_109 = 0.0f;
    uint v28_112 = 0u;
    precise float v28_113 = 0.0f;
    precise float v28_116 = 0.0f;
    uint v28_119 = 0u;
    uint v28_121 = 0u;
    uint v28_124 = 0u;
    uint v28_127 = 0u;
    uint v28_13 = 0u;
    precise float v28_130 = 0.0f;
    uint v28_136 = 0u;
    precise float v28_138 = 0.0f;
    precise float v28_139 = 0.0f;
    precise float v28_14 = 0.0f;
    precise float v28_140 = 0.0f;
    precise float v28_141 = 0.0f;
    uint v28_142 = 0u;
    uint v28_144 = 0u;
    uint v28_145 = 0u;
    uint v28_150 = 0u;
    precise float v28_154 = 0.0f;
    uint v28_159 = 0u;
    uint v28_162 = 0u;
    precise float v28_163 = 0.0f;
    uint v28_164 = 0u;
    precise float v28_166 = 0.0f;
    uint v28_167 = 0u;
    precise float v28_168 = 0.0f;
    precise float v28_17 = 0.0f;
    precise float v28_171 = 0.0f;
    precise float v28_173 = 0.0f;
    uint v28_174 = 0u;
    precise float v28_178 = 0.0f;
    uint v28_182 = 0u;
    uint v28_183 = 0u;
    precise float v28_187 = 0.0f;
    uint v28_192 = 0u;
    uint v28_195 = 0u;
    uint v28_196 = 0u;
    uint v28_2 = 0u;
    uint v28_20 = 0u;
    uint v28_22 = 0u;
    uint v28_25 = 0u;
    uint v28_28 = 0u;
    precise float v28_31 = 0.0f;
    uint v28_37 = 0u;
    precise float v28_39 = 0.0f;
    precise float v28_40 = 0.0f;
    precise float v28_43 = 0.0f;
    precise float v28_44 = 0.0f;
    uint v28_45 = 0u;
    precise float v28_48 = 0.0f;
    uint v28_54 = 0u;
    uint v28_57 = 0u;
    uint v28_58 = 0u;
    precise float v28_6 = 0.0f;
    uint v28_61 = 0u;
    uint v28_62 = 0u;
    uint v28_65 = 0u;
    precise float v28_66 = 0.0f;
    uint v28_67 = 0u;
    precise float v28_69 = 0.0f;
    uint v28_70 = 0u;
    precise float v28_73 = 0.0f;
    precise float v28_74 = 0.0f;
    precise float v28_76 = 0.0f;
    uint v28_77 = 0u;
    precise float v28_8 = 0.0f;
    precise float v28_81 = 0.0f;
    uint v28_86 = 0u;
    precise float v28_90 = 0.0f;
    uint v28_95 = 0u;
    uint v28_98 = 0u;
    uint v28_99 = 0u;
    precise float v29_1 = 0.0f;
    precise float v29_10 = 0.0f;
    precise float v29_100 = 0.0f;
    uint v29_101 = 0u;
    uint v29_102 = 0u;
    precise float v29_103 = 0.0f;
    precise float v29_106 = 0.0f;
    uint v29_108 = 0u;
    uint v29_109 = 0u;
    precise float v29_110 = 0.0f;
    uint v29_112 = 0u;
    uint v29_113 = 0u;
    precise float v29_114 = 0.0f;
    uint v29_115 = 0u;
    precise float v29_117 = 0.0f;
    uint v29_118 = 0u;
    precise float v29_121 = 0.0f;
    precise float v29_122 = 0.0f;
    precise float v29_123 = 0.0f;
    uint v29_124 = 0u;
    precise float v29_127 = 0.0f;
    precise float v29_128 = 0.0f;
    uint v29_13 = 0u;
    uint v29_130 = 0u;
    uint v29_131 = 0u;
    uint v29_132 = 0u;
    precise float v29_133 = 0.0f;
    precise float v29_135 = 0.0f;
    precise float v29_14 = 0.0f;
    precise float v29_15 = 0.0f;
    uint v29_16 = 0u;
    uint v29_19 = 0u;
    precise float v29_2 = 0.0f;
    uint v29_20 = 0u;
    precise float v29_22 = 0.0f;
    precise float v29_27 = 0.0f;
    precise float v29_3 = 0.0f;
    uint v29_30 = 0u;
    uint v29_31 = 0u;
    precise float v29_32 = 0.0f;
    uint v29_33 = 0u;
    uint v29_34 = 0u;
    precise float v29_36 = 0.0f;
    uint v29_38 = 0u;
    uint v29_39 = 0u;
    precise float v29_4 = 0.0f;
    uint v29_40 = 0u;
    uint v29_41 = 0u;
    uint v29_42 = 0u;
    uint v29_43 = 0u;
    uint v29_44 = 0u;
    precise float v29_45 = 0.0f;
    uint v29_46 = 0u;
    precise float v29_48 = 0.0f;
    uint v29_49 = 0u;
    precise float v29_52 = 0.0f;
    precise float v29_53 = 0.0f;
    precise float v29_54 = 0.0f;
    uint v29_55 = 0u;
    precise float v29_58 = 0.0f;
    precise float v29_59 = 0.0f;
    precise float v29_6 = 0.0f;
    uint v29_61 = 0u;
    precise float v29_62 = 0.0f;
    uint v29_64 = 0u;
    precise float v29_65 = 0.0f;
    uint v29_67 = 0u;
    precise float v29_68 = 0.0f;
    precise float v29_69 = 0.0f;
    precise float v29_7 = 0.0f;
    precise float v29_70 = 0.0f;
    precise float v29_72 = 0.0f;
    precise float v29_73 = 0.0f;
    precise float v29_76 = 0.0f;
    uint v29_79 = 0u;
    precise float v29_80 = 0.0f;
    precise float v29_81 = 0.0f;
    uint v29_82 = 0u;
    uint v29_85 = 0u;
    uint v29_86 = 0u;
    precise float v29_88 = 0.0f;
    precise float v29_96 = 0.0f;
    uint v29_98 = 0u;
    uint v29_99 = 0u;
    precise float v2_2 = 0.0f;
    uint v2_7 = 0u;
    uint v30_1 = 0u;
    uint v30_10 = 0u;
    uint v30_100 = 0u;
    precise float v30_101 = 0.0f;
    precise float v30_102 = 0.0f;
    precise float v30_105 = 0.0f;
    uint v30_123 = 0u;
    precise float v30_126 = 0.0f;
    precise float v30_127 = 0.0f;
    precise float v30_128 = 0.0f;
    uint v30_133 = 0u;
    uint v30_15 = 0u;
    precise float v30_16 = 0.0f;
    uint v30_18 = 0u;
    uint v30_19 = 0u;
    uint v30_2 = 0u;
    precise float v30_22 = 0.0f;
    precise float v30_23 = 0.0f;
    uint v30_27 = 0u;
    precise float v30_28 = 0.0f;
    uint v30_29 = 0u;
    precise float v30_30 = 0.0f;
    uint v30_48 = 0u;
    precise float v30_51 = 0.0f;
    precise float v30_52 = 0.0f;
    uint v30_53 = 0u;
    uint v30_57 = 0u;
    uint v30_75 = 0u;
    uint v30_83 = 0u;
    uint v30_88 = 0u;
    precise float v30_89 = 0.0f;
    uint v30_91 = 0u;
    uint v30_92 = 0u;
    precise float v30_95 = 0.0f;
    precise float v30_96 = 0.0f;
    precise float v30_97 = 0.0f;
    precise float v31_104 = 0.0f;
    uint v31_110 = 0u;
    uint v31_112 = 0u;
    precise float v31_12 = 0.0f;
    precise float v31_124 = 0.0f;
    precise float v31_125 = 0.0f;
    uint v31_126 = 0u;
    uint v31_128 = 0u;
    precise float v31_17 = 0.0f;
    uint v31_22 = 0u;
    uint v31_23 = 0u;
    uint v31_24 = 0u;
    uint v31_28 = 0u;
    uint v31_29 = 0u;
    precise float v31_3 = 0.0f;
    precise float v31_35 = 0.0f;
    precise float v31_4 = 0.0f;
    precise float v31_40 = 0.0f;
    precise float v31_44 = 0.0f;
    uint v31_47 = 0u;
    precise float v31_5 = 0.0f;
    precise float v31_59 = 0.0f;
    precise float v31_6 = 0.0f;
    precise float v31_60 = 0.0f;
    uint v31_61 = 0u;
    precise float v31_63 = 0.0f;
    precise float v31_73 = 0.0f;
    precise float v31_74 = 0.0f;
    precise float v31_75 = 0.0f;
    precise float v31_81 = 0.0f;
    precise float v31_86 = 0.0f;
    uint v31_91 = 0u;
    uint v31_92 = 0u;
    uint v31_93 = 0u;
    uint v31_97 = 0u;
    uint v31_98 = 0u;
    uint v32_13 = 0u;
    precise float v32_14 = 0.0f;
    uint v32_20 = 0u;
    precise float v32_22 = 0.0f;
    precise float v32_24 = 0.0f;
    precise float v32_25 = 0.0f;
    uint v32_28 = 0u;
    precise float v32_3 = 0.0f;
    precise float v32_4 = 0.0f;
    uint v32_40 = 0u;
    precise float v32_51 = 0.0f;
    uint v32_56 = 0u;
    uint v32_60 = 0u;
    precise float v32_61 = 0.0f;
    uint v32_67 = 0u;
    precise float v32_69 = 0.0f;
    precise float v32_71 = 0.0f;
    precise float v32_72 = 0.0f;
    uint v32_88 = 0u;
    uint v32_9 = 0u;
    precise float v33_11 = 0.0f;
    uint v33_13 = 0u;
    precise float v33_16 = 0.0f;
    precise float v33_24 = 0.0f;
    precise float v33_3 = 0.0f;
    uint v33_31 = 0u;
    precise float v33_37 = 0.0f;
    precise float v33_41 = 0.0f;
    uint v33_43 = 0u;
    precise float v33_46 = 0.0f;
    precise float v33_54 = 0.0f;
    precise float v33_7 = 0.0f;
    precise float v34_1 = 0.0f;
    uint v34_2 = 0u;
    precise float v34_3 = 0.0f;
    precise float v34_4 = 0.0f;
    uint v34_7 = 0u;
    precise float v34_8 = 0.0f;
    precise float v34_9 = 0.0f;
    precise float v35_1 = 0.0f;
    uint v35_15 = 0u;
    uint v35_16 = 0u;
    precise float v35_20 = 0.0f;
    precise float v35_28 = 0.0f;
    precise float v35_44 = 0.0f;
    precise float v35_46 = 0.0f;
    uint v35_56 = 0u;
    uint v35_57 = 0u;
    uint v35_6 = 0u;
    precise float v35_61 = 0.0f;
    precise float v35_69 = 0.0f;
    precise float v35_85 = 0.0f;
    precise float v35_87 = 0.0f;
    precise float v36_102 = 0.0f;
    precise float v36_11 = 0.0f;
    precise float v36_12 = 0.0f;
    uint v36_13 = 0u;
    uint v36_14 = 0u;
    precise float v36_15 = 0.0f;
    precise float v36_20 = 0.0f;
    precise float v36_21 = 0.0f;
    precise float v36_3 = 0.0f;
    uint v36_4 = 0u;
    precise float v36_55 = 0.0f;
    precise float v36_59 = 0.0f;
    uint v36_60 = 0u;
    uint v36_61 = 0u;
    precise float v36_62 = 0.0f;
    precise float v36_67 = 0.0f;
    precise float v36_68 = 0.0f;
    precise float v37_1 = 0.0f;
    precise float v37_12 = 0.0f;
    uint v37_13 = 0u;
    precise float v37_16 = 0.0f;
    precise float v37_19 = 0.0f;
    precise float v37_22 = 0.0f;
    uint v37_23 = 0u;
    precise float v37_24 = 0.0f;
    precise float v37_27 = 0.0f;
    uint v37_28 = 0u;
    precise float v37_31 = 0.0f;
    precise float v37_34 = 0.0f;
    uint v37_4 = 0u;
    uint v37_5 = 0u;
    precise float v37_7 = 0.0f;
    uint v37_8 = 0u;
    precise float v37_9 = 0.0f;
    precise float v38_1 = 0.0f;
    uint v38_11 = 0u;
    uint v38_12 = 0u;
    precise float v38_14 = 0.0f;
    precise float v38_15 = 0.0f;
    uint v38_19 = 0u;
    uint v38_2 = 0u;
    precise float v38_20 = 0.0f;
    precise float v38_24 = 0.0f;
    uint v38_27 = 0u;
    uint v38_28 = 0u;
    precise float v38_30 = 0.0f;
    precise float v38_31 = 0.0f;
    uint v38_35 = 0u;
    precise float v38_36 = 0.0f;
    precise float v38_5 = 0.0f;
    precise float v38_6 = 0.0f;
    precise float v38_8 = 0.0f;
    precise float v39_1 = 0.0f;
    precise float v39_10 = 0.0f;
    precise float v39_12 = 0.0f;
    precise float v39_13 = 0.0f;
    precise float v39_15 = 0.0f;
    uint v39_19 = 0u;
    uint v39_20 = 0u;
    precise float v39_22 = 0.0f;
    precise float v39_23 = 0.0f;
    precise float v39_25 = 0.0f;
    precise float v39_26 = 0.0f;
    precise float v39_28 = 0.0f;
    uint v39_32 = 0u;
    uint v39_33 = 0u;
    precise float v39_35 = 0.0f;
    precise float v39_4 = 0.0f;
    uint v39_8 = 0u;
    uint v3_10 = 0u;
    precise float v3_21 = 0.0f;
    precise float v3_23 = 0.0f;
    precise float v3_24 = 0.0f;
    precise float v3_25 = 0.0f;
    uint v3_27 = 0u;
    precise float v3_28 = 0.0f;
    uint v3_29 = 0u;
    precise float v3_3 = 0.0f;
    precise float v3_33 = 0.0f;
    uint v3_37 = 0u;
    uint v3_4 = 0u;
    precise float v3_46 = 0.0f;
    precise float v3_49 = 0.0f;
    uint v3_50 = 0u;
    uint v3_51 = 0u;
    uint v3_53 = 0u;
    uint v3_54 = 0u;
    precise float v3_57 = 0.0f;
    precise float v3_58 = 0.0f;
    uint v3_60 = 0u;
    uint v3_61 = 0u;
    precise float v3_62 = 0.0f;
    uint v3_66 = 0u;
    precise float v3_75 = 0.0f;
    precise float v3_78 = 0.0f;
    uint v3_79 = 0u;
    uint v3_80 = 0u;
    uint v3_82 = 0u;
    uint v3_83 = 0u;
    precise float v3_86 = 0.0f;
    precise float v3_87 = 0.0f;
    uint v3_89 = 0u;
    uint v3_90 = 0u;
    precise float v40_1 = 0.0f;
    precise float v40_11 = 0.0f;
    precise float v40_16 = 0.0f;
    precise float v40_17 = 0.0f;
    precise float v40_19 = 0.0f;
    precise float v40_2 = 0.0f;
    precise float v40_27 = 0.0f;
    uint v40_3 = 0u;
    uint v40_4 = 0u;
    precise float v40_40 = 0.0f;
    precise float v40_45 = 0.0f;
    precise float v40_46 = 0.0f;
    precise float v40_48 = 0.0f;
    precise float v40_56 = 0.0f;
    precise float v40_7 = 0.0f;
    precise float v40_8 = 0.0f;
    precise float v41_1 = 0.0f;
    precise float v41_10 = 0.0f;
    precise float v41_11 = 0.0f;
    uint v41_12 = 0u;
    precise float v41_17 = 0.0f;
    precise float v41_18 = 0.0f;
    precise float v41_19 = 0.0f;
    precise float v41_26 = 0.0f;
    precise float v41_37 = 0.0f;
    uint v41_38 = 0u;
    precise float v41_43 = 0.0f;
    precise float v41_44 = 0.0f;
    precise float v41_45 = 0.0f;
    precise float v41_5 = 0.0f;
    precise float v41_52 = 0.0f;
    precise float v41_6 = 0.0f;
    uint v41_7 = 0u;
    precise float v41_8 = 0.0f;
    precise float v42_1 = 0.0f;
    uint v42_10 = 0u;
    precise float v42_103 = 0.0f;
    precise float v42_108 = 0.0f;
    precise float v42_113 = 0.0f;
    precise float v42_118 = 0.0f;
    precise float v42_123 = 0.0f;
    precise float v42_128 = 0.0f;
    precise float v42_133 = 0.0f;
    precise float v42_138 = 0.0f;
    precise float v42_143 = 0.0f;
    precise float v42_148 = 0.0f;
    uint v42_16 = 0u;
    uint v42_17 = 0u;
    precise float v42_18 = 0.0f;
    precise float v42_20 = 0.0f;
    precise float v42_22 = 0.0f;
    precise float v42_33 = 0.0f;
    precise float v42_38 = 0.0f;
    uint v42_4 = 0u;
    precise float v42_43 = 0.0f;
    precise float v42_48 = 0.0f;
    precise float v42_5 = 0.0f;
    precise float v42_53 = 0.0f;
    precise float v42_58 = 0.0f;
    precise float v42_6 = 0.0f;
    precise float v42_63 = 0.0f;
    precise float v42_68 = 0.0f;
    precise float v42_73 = 0.0f;
    precise float v42_78 = 0.0f;
    precise float v42_8 = 0.0f;
    uint v42_80 = 0u;
    uint v42_86 = 0u;
    uint v42_87 = 0u;
    precise float v42_88 = 0.0f;
    precise float v42_90 = 0.0f;
    precise float v42_92 = 0.0f;
    precise float v43_1 = 0.0f;
    precise float v43_103 = 0.0f;
    precise float v43_108 = 0.0f;
    uint v43_11 = 0u;
    precise float v43_113 = 0.0f;
    precise float v43_118 = 0.0f;
    precise float v43_12 = 0.0f;
    precise float v43_123 = 0.0f;
    precise float v43_128 = 0.0f;
    precise float v43_14 = 0.0f;
    precise float v43_16 = 0.0f;
    uint v43_2 = 0u;
    precise float v43_22 = 0.0f;
    precise float v43_27 = 0.0f;
    precise float v43_32 = 0.0f;
    precise float v43_37 = 0.0f;
    uint v43_4 = 0u;
    precise float v43_42 = 0.0f;
    precise float v43_47 = 0.0f;
    precise float v43_52 = 0.0f;
    precise float v43_57 = 0.0f;
    precise float v43_6 = 0.0f;
    precise float v43_62 = 0.0f;
    precise float v43_67 = 0.0f;
    uint v43_69 = 0u;
    uint v43_72 = 0u;
    precise float v43_73 = 0.0f;
    precise float v43_75 = 0.0f;
    precise float v43_77 = 0.0f;
    uint v43_8 = 0u;
    precise float v43_83 = 0.0f;
    precise float v43_88 = 0.0f;
    precise float v43_93 = 0.0f;
    precise float v43_98 = 0.0f;
    precise float v44_1 = 0.0f;
    uint v44_11 = 0u;
    uint v44_16 = 0u;
    precise float v44_2 = 0.0f;
    precise float v44_20 = 0.0f;
    precise float v44_22 = 0.0f;
    uint v44_3 = 0u;
    uint v44_4 = 0u;
    uint v44_48 = 0u;
    uint v44_53 = 0u;
    precise float v44_57 = 0.0f;
    precise float v44_59 = 0.0f;
    precise float v44_6 = 0.0f;
    precise float v45_1 = 0.0f;
    uint v45_11 = 0u;
    precise float v45_15 = 0.0f;
    precise float v45_17 = 0.0f;
    uint v45_19 = 0u;
    precise float v45_2 = 0.0f;
    uint v45_24 = 0u;
    precise float v45_28 = 0.0f;
    uint v45_3 = 0u;
    precise float v45_30 = 0.0f;
    precise float v45_5 = 0.0f;
    uint v45_6 = 0u;
    precise float v46_1 = 0.0f;
    uint v46_10 = 0u;
    precise float v46_14 = 0.0f;
    precise float v46_16 = 0.0f;
    precise float v46_17 = 0.0f;
    uint v46_18 = 0u;
    uint v46_19 = 0u;
    uint v46_2 = 0u;
    precise float v46_23 = 0.0f;
    precise float v46_25 = 0.0f;
    precise float v46_26 = 0.0f;
    uint v46_9 = 0u;
    precise float v47_1 = 0.0f;
    uint v47_12 = 0u;
    precise float v47_14 = 0.0f;
    precise float v47_16 = 0.0f;
    uint v47_2 = 0u;
    uint v47_23 = 0u;
    precise float v47_25 = 0.0f;
    precise float v47_27 = 0.0f;
    precise float v47_3 = 0.0f;
    precise float v47_5 = 0.0f;
    uint v48_1 = 0u;
    precise float v48_10 = 0.0f;
    precise float v48_11 = 0.0f;
    precise float v48_2 = 0.0f;
    uint v48_6 = 0u;
    precise float v48_7 = 0.0f;
    precise float v48_8 = 0.0f;
    uint v48_9 = 0u;
    uint v49_1 = 0u;
    uint v49_2 = 0u;
    precise float v49_3 = 0.0f;
    precise float v49_4 = 0.0f;
    uint v49_5 = 0u;
    precise float v49_6 = 0.0f;
    precise float v49_7 = 0.0f;
    precise float v4_10 = 0.0f;
    precise float v4_11 = 0.0f;
    precise float v4_2 = 0.0f;
    precise float v4_22 = 0.0f;
    uint v4_24 = 0u;
    uint v4_30 = 0u;
    uint v4_31 = 0u;
    uint v4_32 = 0u;
    precise float v4_34 = 0.0f;
    uint v4_37 = 0u;
    uint v4_40 = 0u;
    precise float v4_43 = 0.0f;
    precise float v4_46 = 0.0f;
    uint v4_47 = 0u;
    uint v4_5 = 0u;
    uint v4_53 = 0u;
    uint v4_54 = 0u;
    uint v4_55 = 0u;
    precise float v4_57 = 0.0f;
    uint v4_60 = 0u;
    uint v4_63 = 0u;
    precise float v4_66 = 0.0f;
    precise float v4_69 = 0.0f;
    uint v4_7 = 0u;
    uint v4_70 = 0u;
    uint v50_1 = 0u;
    precise float v50_10 = 0.0f;
    uint v50_11 = 0u;
    precise float v50_12 = 0.0f;
    precise float v50_13 = 0.0f;
    precise float v50_3 = 0.0f;
    precise float v50_5 = 0.0f;
    precise float v50_6 = 0.0f;
    precise float v50_7 = 0.0f;
    uint v50_8 = 0u;
    precise float v50_9 = 0.0f;
    uint v51_1 = 0u;
    precise float v51_3 = 0.0f;
    precise float v51_5 = 0.0f;
    precise float v51_8 = 0.0f;
    uint v52_1 = 0u;
    precise float v52_7 = 0.0f;
    precise float v53_1 = 0.0f;
    precise float v53_2 = 0.0f;
    precise float v53_5 = 0.0f;
    precise float v54_1 = 0.0f;
    precise float v54_3 = 0.0f;
    precise float v54_4 = 0.0f;
    precise float v54_5 = 0.0f;
    precise float v54_6 = 0.0f;
    precise float v55_1 = 0.0f;
    precise float v55_2 = 0.0f;
    precise float v55_3 = 0.0f;
    precise float v5_11 = 0.0f;
    uint v5_12 = 0u;
    uint v5_16 = 0u;
    uint v5_17 = 0u;
    uint v5_2 = 0u;
    precise float v5_25 = 0.0f;
    uint v5_26 = 0u;
    uint v5_30 = 0u;
    uint v5_31 = 0u;
    precise float v5_39 = 0.0f;
    uint v5_4 = 0u;
    uint v5_40 = 0u;
    uint v5_6 = 0u;
    uint v6_1 = 0u;
    precise float v6_11 = 0.0f;
    precise float v6_12 = 0.0f;
    uint v6_21 = 0u;
    precise float v6_24 = 0.0f;
    precise float v6_25 = 0.0f;
    precise float v6_26 = 0.0f;
    precise float v6_28 = 0.0f;
    precise float v6_3 = 0.0f;
    precise float v6_30 = 0.0f;
    uint v6_31 = 0u;
    precise float v6_37 = 0.0f;
    precise float v6_38 = 0.0f;
    precise float v6_44 = 0.0f;
    precise float v6_45 = 0.0f;
    precise float v6_5 = 0.0f;
    precise float v6_8 = 0.0f;
    precise float v6_9 = 0.0f;
    precise float v7_1 = 0.0f;
    precise float v7_16 = 0.0f;
    precise float v7_17 = 0.0f;
    uint v7_18 = 0u;
    precise float v7_2 = 0.0f;
    precise float v7_20 = 0.0f;
    precise float v7_22 = 0.0f;
    precise float v7_24 = 0.0f;
    uint v7_25 = 0u;
    precise float v7_27 = 0.0f;
    precise float v7_29 = 0.0f;
    precise float v7_30 = 0.0f;
    precise float v7_35 = 0.0f;
    uint v7_36 = 0u;
    precise float v7_4 = 0.0f;
    precise float v7_40 = 0.0f;
    precise float v7_42 = 0.0f;
    uint v7_43 = 0u;
    precise float v7_5 = 0.0f;
    precise float v7_53 = 0.0f;
    precise float v7_54 = 0.0f;
    uint v7_55 = 0u;
    precise float v7_57 = 0.0f;
    precise float v7_59 = 0.0f;
    uint v7_6 = 0u;
    precise float v7_61 = 0.0f;
    precise float v7_62 = 0.0f;
    precise float v7_66 = 0.0f;
    precise float v7_68 = 0.0f;
    precise float v7_69 = 0.0f;
    precise float v7_74 = 0.0f;
    uint v7_75 = 0u;
    uint v7_79 = 0u;
    precise float v8_12 = 0.0f;
    precise float v8_13 = 0.0f;
    precise float v8_15 = 0.0f;
    precise float v8_16 = 0.0f;
    precise float v8_22 = 0.0f;
    precise float v8_23 = 0.0f;
    precise float v8_29 = 0.0f;
    precise float v8_3 = 0.0f;
    uint v8_30 = 0u;
    precise float v8_31 = 0.0f;
    precise float v8_32 = 0.0f;
    precise float v8_35 = 0.0f;
    uint v8_37 = 0u;
    precise float v8_38 = 0.0f;
    precise float v8_39 = 0.0f;
    precise float v8_42 = 0.0f;
    uint v8_44 = 0u;
    precise float v8_6 = 0.0f;
    precise float v8_7 = 0.0f;
    precise float v8_9 = 0.0f;
    precise float v9_1 = 0.0f;
    precise float v9_10 = 0.0f;
    precise float v9_11 = 0.0f;
    precise float v9_12 = 0.0f;
    precise float v9_13 = 0.0f;
    precise float v9_14 = 0.0f;
    uint v9_16 = 0u;
    precise float v9_18 = 0.0f;
    precise float v9_19 = 0.0f;
    precise float v9_2 = 0.0f;
    uint v9_23 = 0u;
    uint v9_24 = 0u;
    precise float v9_26 = 0.0f;
    precise float v9_27 = 0.0f;
    precise float v9_28 = 0.0f;
    precise float v9_29 = 0.0f;
    precise float v9_30 = 0.0f;
    precise float v9_31 = 0.0f;
    precise float v9_32 = 0.0f;
    precise float v9_33 = 0.0f;
    precise float v9_34 = 0.0f;
    uint v9_35 = 0u;
    precise float v9_4 = 0.0f;
    precise float v9_40 = 0.0f;
    precise float v9_43 = 0.0f;
    uint v9_45 = 0u;
    uint v9_46 = 0u;
    precise float v9_48 = 0.0f;
    precise float v9_50 = 0.0f;
    precise float v9_51 = 0.0f;
    precise float v9_52 = 0.0f;
    precise float v9_53 = 0.0f;
    precise float v9_54 = 0.0f;
    precise float v9_55 = 0.0f;
    uint v9_57 = 0u;
    precise float v9_59 = 0.0f;
    precise float v9_60 = 0.0f;
    uint v9_64 = 0u;
    uint v9_65 = 0u;
    precise float v9_67 = 0.0f;
    precise float v9_68 = 0.0f;
    precise float v9_69 = 0.0f;
    precise float v9_7 = 0.0f;
    precise float v9_70 = 0.0f;
    precise float v9_71 = 0.0f;
    precise float v9_72 = 0.0f;
    precise float v9_73 = 0.0f;
    precise float v9_74 = 0.0f;
    precise float v9_75 = 0.0f;
    uint v9_76 = 0u;
    precise float v9_81 = 0.0f;
    precise float v9_9 = 0.0f;
    precise bool c0 = false;
    precise bool c1 = false;
    precise bool c2 = false;
    precise bool c3 = false;
    precise bool c4 = false;
    precise bool c5 = false;
    precise bool c6 = false;
    precise bool c7 = false;
    precise bool c8 = false;
    precise bool c9 = false;
    precise bool c10 = false;
    precise bool c11 = false;
    precise bool c12 = false;
    precise bool c13 = false;
    precise bool c14 = false;
    precise bool c15 = false;
    precise bool c16 = false;
    precise bool c17 = false;
    precise bool c18 = false;
    precise bool c19 = false;
    precise bool c20 = false;
    precise bool c21 = false;
    precise bool c22 = false;
    precise bool c23 = false;
    precise bool c24 = false;
    precise bool c25 = false;
    precise bool c26 = false;
    precise bool c27 = false;
    precise bool c28 = false;
    precise bool c29 = false;
    precise bool c30 = false;
    precise bool c31 = false;
    precise bool c32 = false;
    precise bool c33 = false;
    precise bool c34 = false;
    precise bool c35 = false;
    precise bool c36 = false;
    precise bool c37 = false;
    precise bool c38 = false;
    precise bool c39 = false;
    precise bool c40 = false;
    precise bool c41 = false;
    precise bool c42 = false;
    precise bool c43 = false;
    precise bool c44 = false;
    precise bool c45 = false;
    precise bool c46 = false;
    precise bool c47 = false;
    precise bool c48 = false;
    precise bool c49 = false;
    precise bool c50 = false;
    precise bool c51 = false;
    precise bool c52 = false;
    precise bool c53 = false;
    precise bool c54 = false;
    precise bool c55 = false;
    precise bool c56 = false;
    precise bool c57 = false;
    precise bool c58 = false;
    precise bool c59 = false;
    precise bool c60 = false;
    precise bool c61 = false;
    precise bool c62 = false;
    precise bool c63 = false;
    precise bool c64 = false;
    precise bool c65 = false;
    precise bool c66 = false;
    precise bool c67 = false;
    precise bool c68 = false;
    precise bool c69 = false;
    precise bool c70 = false;
    precise bool c71 = false;
    precise bool c72 = false;
    precise bool c73 = false;
    precise bool c74 = false;
    precise bool c75 = false;
    precise bool c76 = false;
    precise bool c77 = false;
    precise bool c78 = false;
    precise bool c79 = false;
    precise bool c80 = false;
    precise bool c81 = false;
    precise bool c82 = false;
    precise bool c83 = false;
    precise bool c84 = false;
    precise bool c85 = false;
    precise bool c86 = false;
    precise bool c87 = false;
    precise bool c88 = false;
    precise bool c89 = false;
    precise bool c90 = false;
    precise bool c91 = false;
    precise bool c92 = false;
    precise bool c93 = false;
    precise bool c94 = false;
    precise bool c95 = false;
    precise bool c96 = false;
    precise bool c97 = false;
    precise bool c98 = false;
    precise bool c99 = false;
    precise bool c100 = false;
    precise bool c101 = false;
    precise bool c102 = false;
    precise bool c103 = false;
    precise bool c104 = false;
    precise bool c105 = false;
    precise bool c106 = false;
    precise bool c107 = false;
    precise bool c108 = false;
    precise bool c109 = false;
    precise bool c110 = false;
    precise bool c111 = false;
    precise bool c112 = false;
    precise bool c113 = false;
    precise bool c114 = false;
    precise bool c115 = false;
    precise bool c116 = false;
    precise bool c117 = false;
    precise bool c118 = false;
    precise bool c119 = false;
    precise bool c120 = false;
    precise bool c121 = false;
    precise bool c122 = false;
    precise bool c123 = false;
    precise bool c124 = false;
    precise bool c125 = false;
    precise bool c126 = false;
    precise bool c127 = false;
    precise bool c128 = false;
    precise bool c129 = false;
    precise bool c130 = false;
    precise bool c131 = false;
    precise bool c132 = false;
    precise bool c133 = false;
    precise bool c134 = false;
    precise bool c135 = false;
    precise bool c136 = false;
    precise bool c137 = false;
    precise bool c138 = false;
    precise bool c139 = false;
    precise bool c140 = false;
    precise bool c141 = false;
    precise bool c142 = false;
    precise bool c143 = false;
    precise bool c144 = false;
    precise bool c145 = false;
    precise bool c146 = false;
    precise bool c147 = false;
    precise bool c148 = false;
    precise bool c149 = false;
    precise bool c150 = false;
    precise bool c151 = false;
    precise bool c152 = false;
    precise bool c153 = false;
    precise bool c154 = false;
    precise bool c155 = false;
    precise bool c156 = false;
    precise bool c157 = false;
    precise bool c158 = false;
    precise bool c159 = false;
    precise bool c160 = false;
    precise bool c161 = false;
    precise bool c162 = false;
    precise bool c163 = false;
    precise bool c164 = false;
    precise bool c165 = false;
    precise bool c166 = false;
    precise bool c167 = false;
    precise bool c168 = false;
    precise bool c169 = false;
    precise bool c170 = false;
    precise bool c171 = false;
    precise bool c172 = false;
    precise bool c173 = false;
    precise bool c174 = false;
    precise bool c175 = false;
    precise bool c176 = false;
    precise bool c177 = false;
    precise bool c178 = false;
    precise bool c179 = false;
    precise bool c180 = false;
    precise bool c181 = false;
    precise bool c182 = false;
    precise bool c183 = false;
    precise bool c184 = false;
    precise bool c185 = false;
    precise bool c186 = false;
    precise bool c187 = false;
    precise bool c188 = false;
    precise bool c189 = false;
    precise bool c190 = false;
    precise bool c191 = false;
    precise bool c192 = false;
    precise bool c193 = false;
    precise bool c194 = false;
    precise bool c195 = false;
    precise bool c196 = false;
    precise bool c197 = false;
    precise bool c198 = false;
    precise bool c199 = false;
    precise bool c200 = false;
    precise bool c201 = false;
    precise bool c202 = false;
    precise bool c203 = false;
    precise bool c204 = false;
    precise bool c205 = false;
    precise bool c206 = false;
    precise bool c207 = false;
    precise bool c208 = false;
    precise bool c209 = false;
    precise bool c210 = false;
    precise bool c211 = false;
    precise bool c212 = false;
    precise bool c213 = false;
    precise bool c214 = false;
    precise bool c215 = false;
    precise bool c216 = false;
    precise bool c217 = false;
    precise bool c218 = false;
    precise bool c219 = false;
    precise bool c220 = false;
    precise bool c221 = false;
    precise bool c222 = false;
    precise bool c223 = false;
    precise bool c224 = false;
    precise bool c225 = false;
    precise bool c226 = false;
    precise bool c227 = false;
    precise bool c228 = false;
    precise bool c229 = false;
    precise bool c230 = false;
    precise bool c231 = false;
    precise bool c232 = false;
    precise bool c233 = false;
    precise bool c234 = false;
    precise bool c235 = false;
    precise bool c236 = false;
    precise bool c237 = false;
    precise bool c238 = false;
    precise bool c239 = false;
    precise bool c240 = false;
    precise bool c241 = false;
    precise bool c242 = false;
    precise bool c243 = false;
    precise bool c244 = false;
    precise bool c245 = false;
    precise bool c246 = false;
    precise bool c247 = false;
    precise bool c248 = false;
    precise bool c249 = false;
    precise bool c250 = false;
    precise bool c251 = false;
    precise bool c252 = false;
    precise bool c253 = false;
    precise bool c254 = false;
    precise bool c255 = false;
    precise bool c256 = false;
    precise bool c257 = false;
    precise bool c258 = false;
    precise bool c259 = false;
    precise bool c260 = false;
    precise bool c261 = false;
    precise bool c262 = false;
    precise bool c263 = false;
    precise bool c264 = false;
    precise bool c265 = false;
    precise bool c266 = false;
    precise bool c267 = false;
    precise bool c268 = false;
    precise bool c269 = false;
    precise bool c270 = false;
    precise bool c271 = false;
    precise bool c272 = false;
    precise bool c273 = false;
    precise bool c274 = false;
    precise bool c275 = false;
    precise bool c276 = false;
    precise bool c277 = false;
    precise bool c278 = false;
    precise bool c279 = false;
    precise bool c280 = false;
    precise bool c281 = false;
    precise bool c282 = false;
    precise bool c283 = false;
    precise bool c284 = false;
    precise bool c285 = false;
    precise bool c286 = false;
    precise bool c287 = false;
    precise bool c288 = false;
    precise bool c289 = false;
    precise bool c290 = false;
    precise bool c291 = false;
    precise bool c292 = false;
    precise bool c293 = false;
    precise bool c294 = false;
    precise bool c295 = false;
    precise bool c296 = false;
    precise bool c297 = false;
    precise bool c298 = false;
    precise bool c299 = false;
    precise bool c300 = false;
    precise bool c301 = false;
    precise bool c302 = false;
    precise bool c303 = false;
    precise bool c304 = false;
    precise bool c305 = false;
    precise bool c306 = false;
    precise bool c307 = false;
    precise bool c308 = false;
    precise bool c309 = false;
    precise bool c310 = false;
    precise bool c311 = false;
    precise bool c312 = false;
    precise bool c313 = false;
    precise bool c314 = false;
    precise bool c315 = false;
    precise bool c316 = false;
    precise bool c317 = false;
    precise bool c318 = false;
    precise bool c319 = false;
    precise bool c320 = false;
    precise bool c321 = false;
    precise bool c322 = false;
    precise bool c323 = false;
    precise bool c324 = false;
    precise bool c325 = false;
    precise bool c326 = false;
    precise bool c327 = false;
    precise bool c328 = false;
    precise bool c329 = false;
    precise bool c330 = false;
    precise bool c331 = false;
    precise bool c332 = false;
    precise bool c333 = false;
    precise bool c334 = false;
    precise bool c335 = false;
    precise bool c336 = false;
    precise bool c337 = false;
    precise bool c338 = false;
    precise bool c339 = false;
    precise bool c340 = false;
    precise bool c341 = false;
    precise bool c342 = false;
    precise bool c343 = false;
    precise bool c344 = false;
    precise bool c345 = false;
    precise bool c346 = false;
    precise bool c347 = false;
    precise bool c348 = false;
    precise bool c349 = false;
    precise bool c350 = false;
    precise bool c351 = false;
    precise bool c352 = false;
    precise bool c353 = false;
    precise bool c354 = false;
    precise bool c355 = false;
    precise bool c356 = false;
    precise bool c357 = false;
    precise bool c358 = false;
    precise bool c359 = false;
    precise bool c360 = false;
    precise bool c361 = false;
    precise bool c362 = false;
    precise bool c363 = false;
    precise bool c364 = false;
    precise bool c365 = false;
    precise bool c366 = false;
    precise bool c367 = false;
    precise bool c368 = false;
    precise bool c369 = false;
    precise bool c370 = false;
    precise bool c371 = false;
    precise bool c372 = false;
    precise bool c373 = false;
    precise bool c374 = false;
    precise bool c375 = false;
    precise bool c376 = false;
    precise bool c377 = false;
    precise bool c378 = false;
    precise bool c379 = false;
    precise bool c380 = false;
    precise bool c381 = false;
    precise bool c382 = false;
    precise bool c383 = false;
    precise bool c384 = false;
    precise bool c385 = false;
    precise bool c386 = false;
    precise bool c387 = false;
    precise bool c388 = false;
    precise bool c389 = false;
    precise bool c390 = false;
    precise bool c391 = false;
    precise bool c392 = false;
    precise bool c393 = false;
    precise bool c394 = false;
    precise bool c395 = false;
    precise bool c396 = false;
    precise bool c397 = false;
    precise bool c398 = false;
    precise bool c399 = false;
    precise bool c400 = false;
    precise bool c401 = false;
    precise bool c402 = false;
    precise bool c403 = false;
    precise bool c404 = false;
    precise bool c405 = false;
    precise bool c406 = false;
    precise bool c407 = false;
    precise bool c408 = false;
    precise bool c409 = false;
    precise bool c410 = false;
    precise bool c411 = false;
    precise bool c412 = false;
    precise bool c413 = false;
    precise bool c414 = false;
    precise bool c415 = false;
    precise bool c416 = false;
    precise bool c417 = false;
    precise bool c418 = false;
    precise bool c419 = false;
    precise bool c420 = false;
    precise bool c421 = false;
    precise bool c422 = false;
    precise bool c423 = false;
    precise bool c424 = false;
    precise bool c425 = false;
    precise bool c426 = false;
    precise bool c427 = false;
    precise bool c428 = false;
    precise bool c429 = false;
    precise bool c430 = false;
    precise bool c431 = false;
    precise bool c432 = false;
    precise bool c433 = false;
    precise bool c434 = false;
    precise bool c435 = false;
    precise bool c436 = false;
    precise bool c437 = false;
    precise bool c438 = false;
    precise bool c439 = false;
    precise bool c440 = false;
    precise bool c441 = false;
    precise bool c442 = false;
    precise bool c443 = false;
    precise bool c444 = false;
    precise bool c445 = false;
    precise bool c446 = false;
    precise bool c447 = false;
    precise bool c448 = false;
    precise bool c449 = false;
    precise bool c450 = false;
    precise bool c451 = false;
    precise bool c452 = false;
    precise bool c453 = false;
    precise bool c454 = false;
    precise bool c455 = false;
    precise bool c456 = false;
    precise bool c457 = false;
    precise bool c458 = false;
    precise bool c459 = false;
    precise bool c460 = false;
    precise bool c461 = false;
    precise bool c462 = false;
    precise bool c463 = false;
    precise bool c464 = false;
    precise bool c465 = false;
    precise bool c466 = false;
    precise bool c467 = false;
    precise bool c468 = false;
    precise bool c469 = false;
    precise bool c470 = false;
    precise bool c471 = false;
    precise bool c472 = false;
    precise bool c473 = false;
    precise bool c474 = false;
    precise bool c475 = false;
    precise bool c476 = false;
    precise bool c477 = false;
    precise bool c478 = false;
    precise bool c479 = false;
    precise bool c480 = false;
    precise bool c481 = false;
    precise bool c482 = false;
    precise bool c483 = false;
    precise bool c484 = false;
    precise bool c485 = false;
    precise bool c486 = false;
    precise bool c487 = false;
    precise bool c488 = false;
    precise bool c489 = false;
    precise bool c490 = false;
    precise bool c491 = false;
    precise bool c492 = false;
    precise bool c493 = false;
    precise bool c494 = false;
    precise bool c495 = false;
    precise bool c496 = false;
    precise bool c497 = false;
    precise bool c498 = false;
    precise bool c499 = false;
    precise bool c500 = false;
    precise bool c501 = false;
    precise bool c502 = false;
    precise bool c503 = false;
    uint e_0_60 = list_word(0u, 0x60u);
    uint e_0_a0 = list_word(0u, 0xa0u);
    uint e_0_120 = list_word(0u, 0x120u);
    uint e_0_140 = list_word(0u, 0x140u);
    uint e_0_1e0 = list_word(0u, 0x1e0u);
    uint e_0_220 = list_word(0u, 0x220u);
    uint e_0_260 = list_word(0u, 0x260u);
    uint e_0_2c0 = list_word(0u, 0x2c0u);
    uint e_0_320 = list_word(0u, 0x320u);
    uint e_0_340 = list_word(0u, 0x340u);
    uint e_0_360 = list_word(0u, 0x360u);
    uint e_0_380 = list_word(0u, 0x380u);
    uint e_0_3c0 = list_word(0u, 0x3c0u);
    uint e_0_3e0 = list_word(0u, 0x3e0u);
    uint e_0_420 = list_word(0u, 0x420u);
    uint e_0_440 = list_word(0u, 0x440u);
    uint e_0_480 = list_word(0u, 0x480u);
    uint e_0_4a0 = list_word(0u, 0x4a0u);
    uint e_0_4c0 = list_word(0u, 0x4c0u);
    uint e_0_4e0 = list_word(0u, 0x4e0u);
    uint e_0_520 = list_word(0u, 0x520u);
    uint e_0_540 = list_word(0u, 0x540u);
    uint e_0_560 = list_word(0u, 0x560u);
    uint e_0_5e0 = list_word(0u, 0x5e0u);
    uint e_0_680 = list_word(0u, 0x680u);
    uint e_0_6a0 = list_word(0u, 0x6a0u);
    uint e_0_6e0 = list_word(0u, 0x6e0u);
    uint e_0_720 = list_word(0u, 0x720u);
    uint e_0_740 = list_word(0u, 0x740u);
    uint e_0_760 = list_word(0u, 0x760u);
    uint e_0_780 = list_word(0u, 0x780u);
    uint e_0_7c0 = list_word(0u, 0x7c0u);
    uint e_0_7e0 = list_word(0u, 0x7e0u);
    uint e_0_840 = list_word(0u, 0x840u);
    uint e_0_860 = list_word(0u, 0x860u);
    uint e_0_880 = list_word(0u, 0x880u);
    uint e_0_8a0 = list_word(0u, 0x8a0u);
    uint e_1_0 = list_word(1u, 0x0u);
    uint e_1_20 = list_word(1u, 0x20u);
    uint e_1_80 = list_word(1u, 0x80u);
    uint e_1_c0 = list_word(1u, 0xc0u);
    uint e_1_e0 = list_word(1u, 0xe0u);
    uint e_1_100 = list_word(1u, 0x100u);
    uint e_1_120 = list_word(1u, 0x120u);
    uint sh_0_60 = view_shift(e_0_60);
    uint sh_0_120 = view_shift(e_0_120);
    uint sh_0_140 = view_shift(e_0_140);
    uint sh_0_1e0 = view_shift(e_0_1e0);
    uint sh_0_220 = view_shift(e_0_220);
    uint sh_0_260 = view_shift(e_0_260);
    uint sh_1_0 = view_shift(e_1_0);
    uint sh_1_20 = view_shift(e_1_20);
    uint sh_1_80 = view_shift(e_1_80);
    uint2 w_c_1_0_272 = raw_const(e_1_0, sh_1_0, 272u);
    uint c_1_0_272_0 = view_dword(w_c_1_0_272, 0u);
    uint c_1_0_272_1 = view_dword(w_c_1_0_272, 1u);
    uint c_1_0_272_2 = view_dword(w_c_1_0_272, 2u);
    uint c_1_0_272_3 = view_dword(w_c_1_0_272, 3u);
    uint2 w_c_1_e0_80 = cbv_at(e_1_e0, 80u);
    uint c_1_e0_80_0 = cb_dword(w_c_1_e0_80, 0u);
    uint c_1_e0_80_1 = cb_dword(w_c_1_e0_80, 1u);
    uint c_1_e0_80_2 = cb_dword(w_c_1_e0_80, 2u);
    uint c_1_e0_80_3 = cb_dword(w_c_1_e0_80, 3u);
    uint c_1_e0_80_4 = cb_dword(w_c_1_e0_80, 4u);
    uint c_1_e0_80_5 = cb_dword(w_c_1_e0_80, 5u);
    uint c_1_e0_80_6 = cb_dword(w_c_1_e0_80, 6u);
    uint c_1_e0_80_7 = cb_dword(w_c_1_e0_80, 7u);
    {
        uint asked = user[1].w;
        uint rows = asked == 0u ? 1u : (asked + (FOLD_ROW - 1u)) / FOLD_ROW;
        uint across = (asked + rows - 1u) / rows;
        uint folded = (group_id.y % rows) * across + group_id.x;
        uint group = asked == 0u ? group_id.x : folded;
        if (asked != 0u && folded >= asked) return;
        uint k = (cb_dword(cbv_at(e_1_c0, 0u), 0u) & 31u) << 3u;
        uint tile = typed_rw_x(e_0_780, view_dword(raw_const(e_1_20, 0u, k), 0u) + group);
        s87_1 = (tile & 0xffu) << 4u;
        s86_1 = ((tile >> 8u) & 0xffu) << 4u;
        s85_1 = tile >> 16u;
    }
    if (gi < 8u) wave_flags[gi] = 0u;
    GroupMemoryBarrierWithGroupSync();
    { uint2 w = raw_const(e_1_80, sh_1_80, 68u); s64_1 = asfloat(view_dword(w, 0u)); s65_1 = asfloat(view_dword(w, 1u)); s66_1 = asfloat(view_dword(w, 2u)); s67_1 = asfloat(view_dword(w, 3u)); }
    v0_2 = s87_1 + (thread.x);
    v1_2 = s86_1 + (thread.y);
    c0 = s64_1 > float(v0_2);
    c1 = s65_1 > float(v1_2);
    if (c0 && c1) {
        v24_1 = float(int(v0_2));
        v29_1 = float(int(v1_2));
        v22_1 = uint(v24_1);
        v21_1 = uint(v29_1);
        v7_1 = legacy(s66_1, (0.5f + v24_1));
        s88_1 = s85_1 & 0x2004u;
        c2 = s88_1 != 0u;
        c3 = s88_1 == 0x0u;
        v9_1 = legacy(s67_1, (0.5f + v29_1));
        { uint2 w = cbv_at(e_1_e0, 32u); s68_1 = asfloat(cb_dword(w, 0u)); s69_1 = asfloat(cb_dword(w, 1u)); s70_1 = asfloat(cb_dword(w, 2u)); s71_1 = asfloat(cb_dword(w, 3u)); }
        { float4 t = tex(e_0_680).Load(int3(uint2(v22_1, v21_1), 0)); v40_1 = t.x; v41_1 = t.y; v42_1 = t.z; v43_1 = t.w; }
        { uint2 w = cbv_at(e_1_120, 32u); s0_1 = asfloat(cb_dword(w, 0u)); s1_1 = asfloat(cb_dword(w, 1u)); s2_1 = asfloat(cb_dword(w, 2u)); s3_1 = asfloat(cb_dword(w, 3u)); }
        { uint2 w = cbv_at(e_1_120, 64u); s82_1 = asfloat(cb_dword(w, 0u)); s83_1 = asfloat(cb_dword(w, 1u)); }
        { float4 t = tex(e_0_3c0).Load(int3(uint2(v22_1, v21_1), 0)); v2_2 = t.w; }
        { float4 t = tex(e_0_560).Load(int3(uint2(v22_1, v21_1), 0)); v37_1 = t.x; v38_1 = t.z; v39_1 = t.w; }
        { float4 t = tex(e_0_540).Load(int3(uint2(v22_1, v21_1), 0)); v6_1 = asuint(t.x); }
        { uint2 w = cbv_at(e_1_120, 0u); s16_1 = asfloat(cb_dword(w, 0u)); s17_1 = asfloat(cb_dword(w, 1u)); s18_1 = asfloat(cb_dword(w, 2u)); s19_1 = asfloat(cb_dword(w, 3u)); s20_1 = asfloat(cb_dword(w, 4u)); s21_1 = asfloat(cb_dword(w, 5u)); s22_1 = asfloat(cb_dword(w, 6u)); s23_1 = asfloat(cb_dword(w, 7u)); }
        { uint2 w = cbv_at(e_1_e0, 0u); s8_1 = asfloat(cb_dword(w, 0u)); s9_1 = asfloat(cb_dword(w, 1u)); s10_1 = asfloat(cb_dword(w, 2u)); s11_1 = asfloat(cb_dword(w, 3u)); s12_1 = asfloat(cb_dword(w, 4u)); s13_1 = asfloat(cb_dword(w, 5u)); s14_1 = asfloat(cb_dword(w, 6u)); s15_1 = asfloat(cb_dword(w, 7u)); }
        { uint2 w = raw_const(e_0_140, sh_0_140, 308u); s88_2 = asfloat(view_dword(w, 0u)); }
        { float4 t = tex(e_0_320).Load(int3(uint2(v22_1, v21_1), 0)); v13_1 = asuint(t.y); }
        { float4 t = tex(e_0_440).Load(int3(uint2(v22_1, v21_1), 0)); v3_3 = t.y; v4_2 = t.z; v5_2 = asuint(t.w); }
        s3_2 = s85_1 & 0x8u;
        c4 = s3_2 != 0u;
        c5 = s3_2 == 0x0u;
        v8_3 = legacy(s19_1, (s82_1 + fused(v7_1, 2.0f, -1.0f)));
        v10_3 = legacy(s23_1, (s83_1 + fused(v9_1, -2.0f, 1.0f)));
        v28_1 = (fused(s20_1, v10_3, legacy(s16_1, v8_3)) - s0_1);
        v25_1 = (fused(s21_1, v10_3, legacy(s17_1, v8_3)) - s1_1);
        v26_1 = (fused(s22_1, v10_3, legacy(s18_1, v8_3)) - s2_1);
        v31_3 = fused(s68_1, v26_1, fused(s12_1, v25_1, legacy(s8_1, v28_1)));
        v32_3 = fused(s69_1, v26_1, fused(s13_1, v25_1, legacy(s9_1, v28_1)));
        v33_3 = fused(s70_1, v26_1, fused(s14_1, v25_1, legacy(s10_1, v28_1)));
        v11_3 = (uint(legacy(255.0f, v42_1)) << (0x8u & 31u)) | uint(legacy(255.0f, v41_1));
        v11_6 = fused(0.000488400517f, float((0xfffu & v11_3)), -1.0f);
        v12_6 = fused(0.000488400517f, float(bfe_u32(((uint(legacy(255.0f, v43_1)) << (0x10u & 31u)) | v11_3), 0xcu, 0xcu)), -1.0f);
        c6 = 0.0f <= v12_6;
        v20_1 = ((1.0f - abs(v11_6)) - abs(v12_6));
        v17_1 = saturate(max((-v20_1), (-v20_1)));
        c7 = 0.0f <= v11_6;
        v19_1 = (((c6) ? (-v17_1) : v17_1) + v12_6);
        v8_6 = (((c7) ? (-v17_1) : v17_1) + v11_6);
        v17_3 = 0x0u;
        v35_1 = legacy(s88_2, legacy(fused(v37_1, 5.759042f, -2.879521f), abs(fused(v37_1, 2.0f, -1.0f))));
        v30_1 = (uint(legacy(255.0f, v39_1)) << (0x8u & 31u)) | uint(legacy(255.0f, v38_1));
        v18_2 = rsqrt(fused(v20_1, v20_1, fused(v8_6, v8_6, legacy(v19_1, v19_1))));
        v27_1 = 0x1fu & uint(legacy(255.0f, v2_2));
        v11_11 = asuint(legacy(v8_6, v18_2));
        v12_9 = asuint(legacy(v19_1, v18_2));
        v10_5 = asuint(legacy(v18_2, v20_1));
        c8 = 0x0u != v27_1;
        if (c8) {
            v17_3 = 0x1u;
            c9 = 0x1u != v27_1;
            if (c9) {
                v17_3 = 0x4u;
                c10 = 0x2u != v27_1;
                if (c10) {
                    v17_3 = 0x2u;
                    c11 = 0x3u != v27_1;
                    if (c11) {
                        v17_3 = 0x40u;
                        c12 = 0x4u != v27_1;
                        if (c12) {
                            v17_3 = 0x10u;
                            c13 = 0x5u != v27_1;
                            if (c13) {
                                v17_3 = 0x80u;
                                c14 = 0x6u != v27_1;
                                if (c14) {
                                    v17_3 = 0x8u;
                                    c15 = 0x7u != v27_1;
                                    if (c15) {
                                        v17_3 = 0x1000u;
                                        c16 = 0x8u != v27_1;
                                        if (c16) {
                                            v17_3 = 0x200u;
                                            c17 = 0x9u != v27_1;
                                            if (c17) {
                                                v17_3 = 0x4000u;
                                                c18 = 0xau != v27_1;
                                                if (c18) {
                                                    v17_3 = 0x8000u;
                                                    c19 = 0xbu != v27_1;
                                                    if (c19) {
                                                        v17_3 = 0x18000u;
                                                        c20 = 0xcu != v27_1;
                                                        if (c20) {
                                                            v17_3 = 0x40000u;
                                                            c21 = 0x1cu != v27_1;
                                                            if (c21) {
                                                                v17_3 = 0x2020u;
                                                                c22 = 0x1du != v27_1;
                                                                if (c22) {
                                                                    v17_3 = 0x5u;
                                                                    c23 = 0xdu != v27_1;
                                                                    if (c23) {
                                                                        v17_3 = 0x8001u;
                                                                        c24 = 0xeu != v27_1;
                                                                        if (c24) {
                                                                            v17_3 = 0x18001u;
                                                                            c25 = 0xfu != v27_1;
                                                                            if (c25) {
                                                                                v17_3 = 0x3u;
                                                                                c26 = 0x10u != v27_1;
                                                                                if (c26) {
                                                                                    v17_3 = 0x1001u;
                                                                                    c27 = 0x11u != v27_1;
                                                                                    if (c27) {
                                                                                        v17_3 = 0xcu;
                                                                                        c28 = 0x12u != v27_1;
                                                                                        if (c28) {
                                                                                            v17_3 = 0x2cu;
                                                                                            c29 = 0x13u != v27_1;
                                                                                            if (c29) {
                                                                                                v17_3 = 0xau;
                                                                                                c30 = 0x14u != v27_1;
                                                                                                if (c30) {
                                                                                                    v17_3 = 0x422u;
                                                                                                    c31 = 0x15u != v27_1;
                                                                                                    if (c31) {
                                                                                                        v17_3 = 0x622u;
                                                                                                        c32 = 0x16u != v27_1;
                                                                                                        if (c32) {
                                                                                                            v17_3 = 0x240u;
                                                                                                            c33 = 0x17u != v27_1;
                                                                                                            if (c33) {
                                                                                                                v17_3 = 0x8040u;
                                                                                                                c34 = 0x18u != v27_1;
                                                                                                                if (c34) {
                                                                                                                    v17_3 = 0x8200u;
                                                                                                                    c35 = 0x19u != v27_1;
                                                                                                                    if (c35) {
                                                                                                                        c36 = 0x1bu == v27_1;
                                                                                                                        c37 = 0x1au != v27_1;
                                                                                                                        v17_3 = (c37) ? ((c36) ? 0x21010u : 0x0u) : 0x21000u;
                                                                                                                    }
                                                                                                                }
                                                                                                            }
                                                                                                        }
                                                                                                    }
                                                                                                }
                                                                                            }
                                                                                        }
                                                                                    }
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        v8_7 = (s64_1 + -1.0f);
        v6_3 = float(int(v22_1));
        v14_4 = (s65_1 + -1.0f);
        v38_2 = v5_2;
        v23_1 = uint(int(v8_7));
        c38 = v6_3 == v8_7;
        v15_5 = uint(int(v14_4));
        v18_3 = (c38) ? 0xffffffffu : 0x1u;
        v6_5 = fused(((v6_3 + 0.5f) * 2.0f), s66_1, -1.0f);
        { float4 t = tex(e_0_540).Load(int3(uint2(med3_i32((v18_3 + v22_1), 0x0u, v23_1), med3_i32(v21_1, 0x0u, v15_5)), 0)); v16_6 = t.x; }
        v19_3 = float(int(v21_1));
        c39 = v19_3 == v14_4;
        v20_3 = (c39) ? 0xffffffffu : 0x1u;
        c40 = v18_3 != v20_3;
        { float4 t = tex(e_0_540).Load(int3(uint2(med3_i32(v22_1, 0x0u, v23_1), med3_i32((v20_3 + v21_1), 0x0u, v15_5)), 0)); v8_9 = t.x; }
        v14_8 = fused((-((v19_3 + 0.5f) * 2.0f)), s67_1, 1.0f);
        { uint2 w = raw_const(e_1_80, sh_1_80, 8u); s8_2 = asfloat(view_dword(w, 0u)); s9_2 = asfloat(view_dword(w, 1u)); s10_2 = asfloat(view_dword(w, 2u)); s11_2 = asfloat(view_dword(w, 3u)); s12_2 = asfloat(view_dword(w, 4u)); s13_2 = asfloat(view_dword(w, 5u)); s14_2 = asfloat(view_dword(w, 6u)); s15_2 = asfloat(view_dword(w, 7u)); }
        { uint2 w = raw_const(e_1_80, sh_1_80, 40u); s0_2 = asfloat(view_dword(w, 0u)); s1_2 = asfloat(view_dword(w, 1u)); s2_2 = asfloat(view_dword(w, 2u)); s3_3 = asfloat(view_dword(w, 3u)); }
        v34_1 = (s9_2 + 1.0f);
        v14_9 = fused((-(asfloat(asuint(float(int(v20_3)))) * 2.0f)), s67_1, v14_8);
        v15_8 = fused((asfloat(asuint(float(int(v18_3)))) * 2.0f), s66_1, v6_5);
        v2_7 = asuint(legacy(s8_2, (1.0f / (v34_1 - asfloat((0x7fffffffu & v6_1))))));
        v14_10 = legacy(asfloat(v2_7), v25_1);
        v15_9 = legacy(asfloat(v2_7), v26_1);
        v16_7 = legacy(asfloat(v2_7), v28_1);
        v6_8 = legacy(s8_2, (1.0f / (v34_1 - abs(v16_6))));
        v19_6 = fused(fused(s10_2, v15_8, fused(s11_2, v14_8, s12_2)), v6_8, (-v16_7));
        v23_4 = fused(fused(s13_2, v15_8, fused(s14_2, v14_8, s15_2)), v6_8, (-v14_10));
        v6_9 = fused(fused(s0_2, v15_8, fused(v14_8, s1_2, s2_2)), v6_8, (-v15_9));
        v8_12 = legacy(s8_2, (1.0f / (v34_1 - abs(v8_9))));
        v36_3 = fused(fused(s0_2, v6_5, fused(v14_9, s1_2, s2_2)), v8_12, (-v15_9));
        v39_4 = fused(fused(s10_2, v6_5, fused(s11_2, v14_9, s12_2)), v8_12, (-v16_7));
        v8_13 = fused(fused(s13_2, v6_5, fused(s14_2, v14_9, s15_2)), v8_12, (-v14_10));
        v41_5 = fused(v8_13, v6_9, (-legacy(v36_3, v23_4)));
        v6_11 = fused(v36_3, v19_6, (-legacy(v39_4, v6_9)));
        v8_15 = fused(v39_4, v23_4, (-legacy(v8_13, v19_6)));
        v36_4 = asuint((1.0f - v40_1));
        v23_5 = legacy(rsqrt(fused(v8_15, v8_15, fused(v41_5, v41_5, legacy(v6_11, v6_11)))), ((c40) ? -1.0f : 1.0f));
        v6_12 = legacy(v23_5, v6_11);
        v18_8 = legacy(v23_5, v41_5);
        v8_16 = legacy(v23_5, v8_15);
        v23_6 = rsqrt(fused(v8_16, v8_16, fused(v18_8, v18_8, legacy(v6_12, v6_12))));
        v20_7 = legacy(v18_8, v23_6);
        v18_9 = legacy(v6_12, v23_6);
        v19_8 = legacy(v8_16, v23_6);
        c41 = 0x0u == (0x80u & v17_3);
        if (c41) {
            c42 = 0x0u == (0x2400u & v17_3);
            if (c42) {
                v3_4 = 0x0u;
                c43 = 0x5u != (0x5u & v17_3);
                if (c43) {
                    c44 = 0x8001u == (0x8001u & v17_3);
                    c45 = 0x3u == (0x3u & v17_3);
                    c46 = 0x1001u == (0x1001u & v17_3);
                    v3_4 = 0x0u;
                    if (!c44 && (!c45 && !c46)) {
                        c47 = 0xcu == (0xcu & v17_3);
                        if (c47) {
                            c48 = 0.0f < asfloat(v5_2);
                            v4_5 = (c48) ? (0x10u | v17_3) : v17_3;
                        }
                        if (!c47) {
                            c49 = 0xau == (0xau & v17_3);
                            if (c49) {
                                c50 = 0.0f < asfloat(v5_2);
                                v4_5 = (c50) ? (0x10u | v17_3) : v17_3;
                            }
                            if (!c49) {
                                v3_10 = 0x0u;
                                c51 = 0x8040u != (0x8040u & v17_3);
                                if (c51) {
                                    c52 = 0x0u == (0x1000u & v17_3);
                                    if (c52) {
                                        c53 = 0x0u == (0x10u & v17_3);
                                        if (c53) {
                                            v3_10 = 0x0u;
                                            v4_7 = v17_3;
                                            c54 = 0x0u == (0x4201u & v17_3);
                                            if (c54) {
                                                c55 = 0x0u != v17_3;
                                                c56 = 0.0f < asfloat(v5_2);
                                                v3_10 = (c55 && c56) ? v5_2 : 0x0u;
                                                v4_7 = (c55 && c56) ? (0x10u | v17_3) : v17_3;
                                            }
                                        }
                                        if (!c53) {
                                            c57 = 0x1bu == v27_1;
                                            if (c57) {
                                                v38_2 = asuint(legacy(0.0666666701f, float(bfe_u32(uint(legacy(255.0f, asfloat(v5_2))), 0x4u, 0x4u) & 0xffu)));
                                            }
                                            v4_7 = v17_3;
                                            v3_10 = v38_2;
                                        }
                                    }
                                    if (!c52) {
                                        v3_10 = 0x0u;
                                        c58 = 0x20010u == (0x20010u & v17_3);
                                        if (c58) {
                                            v3_10 = asuint(legacy(0.0666666701f, float(bfe_u32(uint(legacy(255.0f, asfloat(v5_2))), 0x4u, 0x4u) & 0xffu)));
                                        }
                                        v4_7 = v17_3;
                                    }
                                    v17_3 = v4_7;
                                }
                                v4_5 = v17_3;
                                v38_2 = v3_10;
                            }
                        }
                        v17_3 = v4_5;
                        v3_4 = v38_2;
                    }
                }
            }
            if (!c42) {
                v5_4 = uint(fused(s64_1, float(v21_1), float(v22_1)));
                { float4 t = tex(e_0_480).Load(int3(uint2(v22_1, v21_1), 0)); v44_1 = t.x; v45_1 = t.y; v46_1 = t.z; v47_1 = t.w; }
                { float4 t = tex(e_0_740).Load(int3(uint2(v22_1, v21_1), 0)); v40_2 = t.x; v41_6 = t.y; v42_4 = asuint(t.z); v43_2 = asuint(t.w); }
                v5_6 = (0x1u << (v5_4 & 31u)) & typed_x(e_0_a0, (v5_4 >> (0x5u & 31u)));
                v6_21 = (uint(legacy(255.0f, v45_1)) << (0x8u & 31u)) | uint(legacy(255.0f, v44_1));
                v6_24 = fused(0.000488400517f, float((0xfffu & v6_21)), -1.0f);
                v8_22 = fused(0.000488400517f, float(bfe_u32(((uint(legacy(255.0f, v46_1)) << (0x10u & 31u)) | v6_21), 0xcu, 0xcu)), -1.0f);
                c59 = 0.0f <= v8_22;
                v44_2 = ((1.0f - abs(v6_24)) - abs(v8_22));
                v23_10 = saturate(max((-v44_2), (-v44_2)));
                c60 = 0.0f <= v6_24;
                v38_5 = (((c59) ? (-v23_10) : v23_10) + v8_22);
                v6_25 = (((c60) ? (-v23_10) : v23_10) + v6_24);
                v45_2 = rsqrt(fused(v44_2, v44_2, fused(v6_25, v6_25, legacy(v38_5, v38_5))));
                v23_15 = asuint((1.0f - v47_1));
                v8_23 = legacy(v6_25, v45_2);
                v38_6 = legacy(v38_5, v45_2);
                v6_26 = legacy(v45_2, v44_2);
                c61 = 0x0u == (0x2000u & v17_3);
                if (c61) {
                    v44_3 = 0x0u;
                    v39_8 = 0x0u;
                    c62 = 0x1u == (0x1u & (v17_3 >> (0xau & 31u)));
                    if (c62) {
                        v41_7 = 0x0u;
                        v47_2 = 0x3f800000u;
                        v40_3 = uint(legacy(255.0f, v41_6));
                        v44_4 = v41_7;
                        v45_3 = v47_2;
                        v39_8 = bfe_u32(uint(legacy(255.0f, v37_1)), 0x6u, 0x1u);
                        v43_4 = v41_7;
                        v48_1 = v41_7;
                        v46_2 = v41_7;
                        v49_1 = v47_2;
                        v37_4 = ((v40_3 << (0x8u & 31u)) & 0x700u) | uint(legacy(255.0f, v40_2));
                        v40_4 = v41_7;
                        v50_1 = v10_5;
                        v51_1 = v12_9;
                        v52_1 = v11_11;
                        c63 = 0x0u == (0x8u & v40_3);
                        v35_6 = (c63) ? v42_4 : 0x0u;
                        c64 = 0x7ffu != v37_4;
                        if (c64) {
                            v50_1 = v10_5;
                            v51_1 = v12_9;
                            v52_1 = v11_11;
                            { uint2 w = raw_at(e_0_1e0, sh_0_1e0, v37_4 * STRIDE_0_1e0 + 0u); v53_1 = asfloat(view_dword(w, 0u)); v54_1 = asfloat(view_dword(w, 1u)); v55_1 = asfloat(view_dword(w, 2u)); }
                            { uint2 w = raw_at(e_0_1e0, sh_0_1e0, v37_4 * STRIDE_0_1e0 + 12u); v43_4 = view_dword(w, 0u); v44_4 = view_dword(w, 1u); v45_3 = view_dword(w, 2u); }
                            v40_7 = fused(v55_1, asfloat(v45_3), fused(v53_1, asfloat(v43_4), legacy(v54_1, asfloat(v44_4))));
                            v41_8 = fused(asfloat(v44_4), (-v40_7), v54_1);
                            v47_3 = fused(asfloat(v43_4), (-v40_7), v53_1);
                            v40_8 = fused(asfloat(v45_3), (-v40_7), v55_1);
                            v48_2 = rsqrt(fused(v40_8, v40_8, fused(v47_3, v47_3, legacy(v41_8, v41_8))));
                            v49_1 = asuint(legacy(v47_3, v48_2));
                            v46_2 = asuint(legacy(v41_8, v48_2));
                            v40_4 = asuint(legacy(v40_8, v48_2));
                            v47_5 = fused(asfloat(v43_4), v55_1, (-legacy(asfloat(v45_3), v53_1)));
                            v41_10 = fused(asfloat(v45_3), v54_1, (-legacy(asfloat(v44_4), v55_1)));
                            v53_2 = fused(asfloat(v44_4), v53_1, (-legacy(asfloat(v43_4), v54_1)));
                            v54_3 = rsqrt(fused(v53_2, v53_2, fused(v41_10, v41_10, legacy(v47_5, v47_5))));
                            v48_1 = asuint(legacy(v41_10, v54_3));
                            v47_2 = asuint(legacy(v47_5, v54_3));
                            v41_7 = asuint(legacy(v53_2, v54_3));
                            c65 = 1.0f > asfloat(v42_4);
                            if (c65) {
                                { uint2 w = cbv_at(e_0_840, 56u); s32_1 = asfloat(cb_dword(w, 0u)); s33_1 = asfloat(cb_dword(w, 1u)); }
                                v42_5 = (1.0f - asfloat(v42_4));
                                { float4 t = tex(e_0_2c0).SampleLevel(SAMPLER_00000000_00c00000_18500000_00000000, float2(legacy(s33_1, v3_3), legacy(s33_1, v4_2)), 0.0f); v50_3 = t.x; v51_3 = t.y; }
                                v51_5 = legacy(s32_1, fused(v51_3, 2.0f, -1.0f));
                                v50_5 = legacy(s32_1, fused(v50_3, 2.0f, -1.0f));
                                v54_4 = fused(fused(v50_5, asfloat(v46_2), legacy(v51_5, asfloat(v47_2))), v42_5, asfloat(v12_9));
                                v50_6 = fused(fused(v50_5, asfloat(v49_1), legacy(v51_5, asfloat(v48_1))), v42_5, asfloat(v11_11));
                                v42_6 = fused(fused(v50_5, asfloat(v40_4), legacy(v51_5, asfloat(v41_7))), v42_5, asfloat(v10_5));
                                v53_5 = rsqrt(fused(v42_6, v42_6, fused(v50_6, v50_6, legacy(v54_4, v54_4))));
                                v52_1 = asuint(legacy(v50_6, v53_5));
                                v51_1 = asuint(legacy(v54_4, v53_5));
                                v50_1 = asuint(legacy(v42_6, v53_5));
                            }
                        }
                        c66 = 0x7ffu != v37_4;
                        c67 = 0.0196078438f < asfloat(v35_6);
                        v51_8 = fused((v38_6 - asfloat(v51_1)), asfloat(v23_15), asfloat(v51_1));
                        v52_7 = fused((v8_23 - asfloat(v52_1)), asfloat(v23_15), asfloat(v52_1));
                        v50_7 = fused((v6_26 - asfloat(v50_1)), asfloat(v23_15), asfloat(v50_1));
                        v37_5 = 0x1u | v17_3;
                        v6_28 = rsqrt(fused(v50_7, v50_7, fused(v52_7, v52_7, legacy(v51_8, v51_8))));
                        v8_23 = legacy(v6_28, v52_7);
                        v38_6 = legacy(v6_28, v51_8);
                        v6_26 = legacy(v6_28, v50_7);
                        if (c66 && c67) {
                            v4_10 = fused(v4_2, 2.0f, -1.0f);
                            v3_21 = fused(v3_3, 2.0f, -1.0f);
                            { uint2 w = cbv_at(e_0_840, 80u); s0_4 = asfloat(cb_dword(w, 0u)); s1_4 = asfloat(cb_dword(w, 1u)); s2_4 = asfloat(cb_dword(w, 2u)); s3_5 = asfloat(cb_dword(w, 3u)); }
                            v37_5 = 0x805u | v17_3;
                            { uint2 w = cbv_at(e_0_840, 64u); s10_3 = cb_dword(w, 0u); }
                            v42_8 = fused(asfloat(v47_2), v4_10, legacy(asfloat(v46_2), v3_21));
                            v17_5 = fused(asfloat(v48_1), v4_10, legacy(asfloat(v49_1), v3_21));
                            v3_23 = fused(asfloat(v41_7), v4_10, legacy(asfloat(v40_4), v3_21));
                            v4_11 = rsqrt(fused(v3_23, v3_23, fused(v17_5, v17_5, legacy(v42_8, v42_8))));
                            v17_6 = fused((-v17_5), v4_11, (-asfloat(v43_4)));
                            v36_11 = exp2(legacy(s2_4, log2(saturate(legacy(s0_4, sqrt(fused(v3_21, v3_21, legacy(v4_10, v4_10))))))));
                            v3_24 = fused((-v3_23), v4_11, (-asfloat(v45_3)));
                            v17_7 = fused((-v42_8), v4_11, (-asfloat(v44_4)));
                            v43_6 = fused((-v36_11), legacy(s1_4, v17_6), fused(s1_4, v17_6, asfloat(v43_4)));
                            v45_5 = fused((-v36_11), legacy(s1_4, v3_24), fused(s1_4, v3_24, asfloat(v45_3)));
                            v44_6 = fused((-v36_11), legacy(s1_4, v17_7), fused(s1_4, v17_7, asfloat(v44_4)));
                            v36_4 = s10_3;
                            v3_25 = rsqrt(fused(v45_5, v45_5, fused(v43_6, v43_6, legacy(v44_6, v44_6))));
                            v12_10 = fused(fused(v44_6, v3_25, (-asfloat(v12_9))), asfloat(v35_6), asfloat(v12_9));
                            v11_12 = fused(fused(v43_6, v3_25, (-asfloat(v11_11))), asfloat(v35_6), asfloat(v11_11));
                            v10_6 = fused(fused(v45_5, v3_25, (-asfloat(v10_5))), asfloat(v35_6), asfloat(v10_5));
                            v17_13 = rsqrt(fused(v10_6, v10_6, fused(v11_12, v11_12, legacy(v12_10, v12_10))));
                            v11_11 = asuint(legacy(v11_12, v17_13));
                            v12_9 = asuint(legacy(v12_10, v17_13));
                            v10_5 = asuint(legacy(v10_6, v17_13));
                        }
                        v17_3 = v37_5;
                        v44_3 = v23_15;
                        v35_1 = 0.0f;
                    }
                    v3_4 = 0x0u;
                }
                if (!c61) {
                    c68 = 0x0u != v5_6;
                    v17_3 = 0x10u | v17_3;
                    v39_8 = 0x0u;
                    v3_27 = (c68) ? v23_15 : 0x0u;
                    c69 = 0x0u != ((uint(legacy(255.0f, v40_2)) & 0x80u) | v5_6);
                    if (c69) {
                        v39_8 = bfe_u32(uint(legacy(255.0f, v37_1)), 0x6u, 0x1u);
                    }
                    v44_3 = 0x0u;
                    if (c68) {
                        v44_3 = v23_15;
                        v4_22 = fused(asfloat(v3_27), (v38_6 - asfloat(v12_9)), asfloat(v12_9));
                        v8_29 = fused(asfloat(v3_27), (v8_23 - asfloat(v11_11)), asfloat(v11_11));
                        v3_28 = fused(asfloat(v3_27), (v6_26 - asfloat(v10_5)), asfloat(v10_5));
                        v6_30 = rsqrt(fused(v3_28, v3_28, fused(v8_29, v8_29, legacy(v4_22, v4_22))));
                        v8_23 = legacy(v6_30, v8_29);
                        v38_6 = legacy(v6_30, v4_22);
                        v6_26 = legacy(v6_30, v3_28);
                    }
                    v35_1 = 0.0f;
                    v3_4 = v43_2;
                }
                c70 = 0x0u != v39_8;
                c71 = 0x0u != ((v17_3 & 0x400u) | v5_6);
                if (c70 && c71) {
                    v12_11 = fused(asfloat(v44_3), (v38_6 - asfloat(v12_9)), asfloat(v12_9));
                    v11_13 = fused(asfloat(v44_3), (v8_23 - asfloat(v11_11)), asfloat(v11_11));
                    v10_7 = fused(asfloat(v44_3), (v6_26 - asfloat(v10_5)), asfloat(v10_5));
                    v5_11 = rsqrt(fused(v10_7, v10_7, fused(v11_13, v11_13, legacy(v12_11, v12_11))));
                    v11_11 = asuint(legacy(v5_11, v11_13));
                    v12_9 = asuint(legacy(v5_11, v12_11));
                    v10_5 = asuint(legacy(v5_11, v10_7));
                }
            }
            v38_2 = v3_4;
        }
        v3_29 = 0x0u;
        v23_18 = 0x7u & v13_1;
        v6_31 = 0x0u;
        v4_24 = v3_29;
        v5_12 = v3_29;
        v8_30 = v3_29;
        c72 = 0x7u != v23_18;
        if (c72) {
            c73 = 0x0u == (0x490u & v17_3);
            if (c73) {
                { s0_5 = asfloat(c_1_0_272_0); s1_5 = asfloat(c_1_0_272_1); s2_5 = asfloat(c_1_0_272_2); s3_6 = asfloat(c_1_0_272_3); }
                v6_31 = 0x0u;
                v3_29 = 0x0u;
                v4_24 = v3_29;
                v5_12 = v3_29;
                v8_30 = v3_29;
                c74 = 0.0f <= (0.01f + fused((-asfloat(v10_5)), s2_5, fused(asfloat(v11_11), (-s0_5), (-legacy(s1_5, asfloat(v12_9))))));
                if (c74) {
                    { float4 t = tex(e_0_4a0).Load(int3(uint2(v22_1, v21_1), 0)); v3_33 = t.x; }
                    { uint2 w = raw_const(e_1_80, sh_1_80, 8u); s8_3 = asfloat(view_dword(w, 0u)); }
                    c75 = 0.0f == asfloat(v36_4);
                    v8_31 = 1.0f;
                    { uint2 w = cbv_at(e_1_120, 280u); s20_2 = cb_dword(w, 0u); }
                    { uint2 w = cbv_at(e_1_120, 48u); s52_1 = asfloat(cb_dword(w, 0u)); s53_1 = asfloat(cb_dword(w, 1u)); s54_1 = asfloat(cb_dword(w, 2u)); s55_1 = asfloat(cb_dword(w, 3u)); }
                    c76 = 0x1u == (0x1u & (v17_3 >> (0x6u & 31u)));
                    s2_6 = s20_2 >> (0x1u & 31u);
                    c77 = s2_6 != 0u;
                    s2_7 = 0x1u & s2_6;
                    c78 = s2_7 != 0u;
                    c79 = s2_7 == 0x1u;
                    v34_2 = (c75 && c76) ? asuint(legacy(s8_3, (1.0f / (v34_1 - v3_33)))) : v2_7;
                    v39_10 = fused(asfloat(v34_2), v28_1, s52_1);
                    v40_11 = fused(asfloat(v34_2), v25_1, s53_1);
                    v41_11 = fused(asfloat(v34_2), v26_1, s54_1);
                    if (!c5) {
                        v3_37 = 0x0u;
                        v37_7 = 1.0f;
                        { uint2 w = raw_const(e_0_120, sh_0_120, 580u); s16_2 = asfloat(view_dword(w, 0u)); s17_2 = asfloat(view_dword(w, 1u)); }
                        { uint2 w = cbv_at(e_1_e0, 528u); s8_4 = asfloat(cb_dword(w, 0u)); s9_3 = asfloat(cb_dword(w, 1u)); s10_4 = asfloat(cb_dword(w, 2u)); s11_3 = asfloat(cb_dword(w, 3u)); s12_3 = asfloat(cb_dword(w, 4u)); s13_3 = asfloat(cb_dword(w, 5u)); s14_3 = asfloat(cb_dword(w, 6u)); s15_3 = asfloat(cb_dword(w, 7u)); }
                        { uint2 w = cbv_at(e_1_e0, 560u); s0_6 = asfloat(cb_dword(w, 0u)); s1_6 = asfloat(cb_dword(w, 1u)); s2_8 = asfloat(cb_dword(w, 2u)); s3_7 = asfloat(cb_dword(w, 3u)); }
                        v8_32 = (s11_3 + fused(s10_4, v41_11, fused(s9_3, v40_11, legacy(s8_4, v39_10))));
                        v36_12 = (s15_3 + fused(s14_3, v41_11, fused(s13_3, v40_11, legacy(s12_3, v39_10))));
                        v4_30 = asuint(fused(v8_32, 2.0f, -1.0f));
                        v5_16 = asuint(fused(v36_12, 2.0f, -1.0f));
                        c80 = abs(asfloat(v4_30)) <= 1.0f;
                        c81 = abs(asfloat(v5_16)) <= 1.0f;
                        v4_31 = v3_37;
                        v5_17 = v3_37;
                        if (c80 && c81) {
                            { float4 t = tex(e_0_4e0).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(v8_32, v36_12), 1.0f); v3_37 = asuint(t.x); v4_31 = asuint(t.y); v5_17 = asuint(t.z); }
                            v37_7 = saturate(legacy(10.0f, (-0.9f + vmax(asfloat((0x7fffffffu & v4_30)), asfloat((0x7fffffffu & v5_16))))));
                        }
                        v8_35 = saturate((exp2(legacy(-1.442695f, vmin(asfloat(v5_17), max_zero(fused(asfloat(v4_31), (s3_7 + fused(s2_8, v41_11, fused(s1_6, v40_11, legacy(s0_6, v39_10)))), (-asfloat(v3_37))))))) + s17_2));
                        v8_31 = fused((s16_2 - v8_35), v37_7, v8_35);
                    }
                    s89_1 = s20_2 & 0x2u;
                    c82 = s89_1 != 0u;
                    v36_13 = uint(int(v24_1));
                    v37_8 = uint(int(v29_1));
                    v4_32 = 0x0u;
                    v6_37 = legacy(asfloat(v34_2), v31_3);
                    c83 = 0.0f < asfloat(v38_2);
                    c84 = 0x0u == v23_18;
                    v38_8 = legacy(asfloat(v34_2), v32_3);
                    v32_4 = legacy(asfloat(v34_2), v33_3);
                    { uint2 w = raw_const(e_0_140, sh_0_140, 1520u); s54_2 = view_dword(w, 0u); }
                    { float4 t = tex_array(e_0_5e0).Load(int4(uint3((0x3fu & v36_13), (0x3fu & v37_8), v4_32), 0)); v3_46 = t.x; }
                    s2_10 = s54_2 & 0x3fu;
                    c85 = s2_10 != 0u;
                    { uint2 w = cbv_at(e_1_e0, 136u); s52_2 = cb_dword(w, 0u); s53_2 = asfloat(cb_dword(w, 1u)); }
                    { uint2 w = cbv_at(e_1_e0, 452u); s2_11 = cb_dword(w, 0u); }
                    c86 = s2_11 != 0x0u;
                    c87 = s52_2 != 0x0u;
                    v24_2 = asuint(fract_(fused(0.618034f, float(s2_10 & 0xffu), v3_46)));
                    v3_49 = (asfloat(v24_2) - trunc(asfloat(v24_2)));
                    v29_2 = sin_turns(v3_49);
                    v31_4 = cos_turns(v3_49);
                    v3_50 = v4_32;
                    if (c83 && c84) {
                        { uint2 w = raw_at(e_0_260, sh_0_260, v30_1 * STRIDE_0_260 + 12u); v3_51 = view_dword(w, 0u); }
                        { uint2 w = raw_at(e_0_60, sh_0_60, (v3_51 >> (0x10u & 31u)) * STRIDE_0_60 + 24u); v3_53 = view_dword(w, 0u); }
                        v3_50 = bfe_u32(v3_53, 0x14u, 0x1u);
                        c88 = 0x200000u == (0x300000u & v3_53);
                        v4_32 = (c88) ? 0x1u : 0x0u;
                    }
                    c89 = 0x0u != v3_50;
                    v30_2 = 0x0u;
                    v3_54 = 0x3f800000u;
                    { uint2 w = cbv_at(e_1_e0, 60u); s8_5 = cb_dword(w, 0u); }
                    c90 = s8_5 != 0x0u;
                    if (c90) {
                        c91 = 0x6u != v27_1;
                        { s12_4 = asfloat(c_1_e0_80_0); s13_4 = asfloat(c_1_e0_80_1); s14_4 = asfloat(c_1_e0_80_2); s15_4 = asfloat(c_1_e0_80_3); s16_3 = c_1_e0_80_4; s17_3 = asfloat(c_1_e0_80_5); s18_2 = asfloat(c_1_e0_80_6); s19_2 = asfloat(c_1_e0_80_7); }
                        { uint2 w = cbv_at(e_1_e0, 336u); s56_1 = asfloat(cb_dword(w, 0u)); s57_1 = asfloat(cb_dword(w, 1u)); s58_1 = asfloat(cb_dword(w, 2u)); s59_1 = asfloat(cb_dword(w, 3u)); }
                        c92 = 0x0u != v4_32;
                        v4_34 = legacy(s88_2, 0.5f);
                        v3_57 = fused((-s71_1), asfloat(v24_2), 0.5f);
                        v55_2 = legacy(0.25f, s59_1);
                        { uint2 w = cbv_at(e_1_e0, 144u); s16_4 = asfloat(cb_dword(w, 0u)); s17_4 = asfloat(cb_dword(w, 1u)); s18_3 = asfloat(cb_dword(w, 2u)); s19_3 = asfloat(cb_dword(w, 3u)); s20_3 = asfloat(cb_dword(w, 4u)); s21_2 = asfloat(cb_dword(w, 5u)); s22_2 = asfloat(cb_dword(w, 6u)); s23_2 = asfloat(cb_dword(w, 7u)); s24_1 = asfloat(cb_dword(w, 8u)); s25_1 = asfloat(cb_dword(w, 9u)); s26_1 = asfloat(cb_dword(w, 10u)); s27_1 = asfloat(cb_dword(w, 11u)); s28_1 = asfloat(cb_dword(w, 12u)); s29_1 = asfloat(cb_dword(w, 13u)); s30_1 = asfloat(cb_dword(w, 14u)); s31_1 = asfloat(cb_dword(w, 15u)); }
                        { uint2 w = cbv_at(e_1_e0, 208u); s32_2 = asfloat(cb_dword(w, 0u)); s33_2 = asfloat(cb_dword(w, 1u)); s34_1 = asfloat(cb_dword(w, 2u)); s35_1 = asfloat(cb_dword(w, 3u)); s36_1 = asfloat(cb_dword(w, 4u)); s37_1 = asfloat(cb_dword(w, 5u)); s38_1 = asfloat(cb_dword(w, 6u)); s39_1 = asfloat(cb_dword(w, 7u)); s40_1 = asfloat(cb_dword(w, 8u)); s41_1 = asfloat(cb_dword(w, 9u)); s42_1 = asfloat(cb_dword(w, 10u)); s43_1 = asfloat(cb_dword(w, 11u)); s44_1 = asfloat(cb_dword(w, 12u)); s45_1 = asfloat(cb_dword(w, 13u)); s46_1 = cb_dword(w, 14u); s47_1 = asfloat(cb_dword(w, 15u)); }
                        v25_2 = asuint(fused(s16_4, v6_37, s32_2));
                        v27_2 = asuint(fused(s17_4, v38_8, s33_2));
                        v28_2 = asuint(fused(s18_3, v32_4, s34_1));
                        v3_58 = max(abs(asfloat(v25_2)), abs(asfloat(v27_2)));
                        if (c86) {
                            v3_58 = vmax(legacy(5.00000048f, max_zero((-0.4f + abs((-0.5f + asfloat(v28_2)))))), v3_58);
                        }
                        v46_9 = 0x8u;
                        c93 = v3_58 < fused(asfloat(s16_3), (-s58_1), v3_57);
                        if (c93) {
                            v4_37 = 0xffffffffu;
                            { uint2 w = raw_const(e_0_140, sh_0_140, 1324u); s8_6 = view_dword(w, 0u); }
                            c94 = s8_6 != 0x3f800000u;
                            if (c94) {
                                v4_40 = (uint(s64_1) * v37_8) + v36_13;
                                { uint2 w = raw_at(e_0_220, sh_0_220, (v4_40 >> (0x5u & 31u)) * STRIDE_0_220 + 0u); v35_15 = view_dword(w, 0u); }
                                c95 = 0x0u != ((0x1u << (v4_40 & 31u)) & v35_15);
                                v4_37 = (c95) ? 0xffffffffu : 0x0u;
                            }
                            c96 = 0xffffffffu == v4_37;
                            v46_9 = (c96) ? 0x9u : 0x8u;
                        }
                        v35_16 = asuint(fused(s20_3, v6_37, s36_1));
                        v42_10 = asuint(fused(s21_2, v38_8, s37_1));
                        v43_8 = asuint(fused(s22_2, v32_4, s38_1));
                        v4_43 = max(abs(asfloat(v35_16)), abs(asfloat(v42_10)));
                        if (c86) {
                            v4_43 = vmax(legacy(5.00000048f, max_zero((-0.4f + abs((-0.5f + asfloat(v43_8)))))), v4_43);
                        }
                        v44_11 = asuint(fused(s25_1, v38_8, s41_1));
                        v45_6 = asuint(fused(s24_1, v6_37, s40_1));
                        c97 = v4_43 < fused(s17_3, (-s58_1), v3_57);
                        v5_25 = max(abs(asfloat(v45_6)), abs(asfloat(v44_11)));
                        v50_8 = (c97) ? (0x2u | v46_9) : v46_9;
                        v46_10 = asuint(fused(s26_1, v32_4, s42_1));
                        if (c86) {
                            v5_25 = vmax(legacy(5.00000048f, max_zero((-0.4f + abs((-0.5f + asfloat(v46_10)))))), v5_25);
                        }
                        v48_6 = asuint(fused(s29_1, v38_8, s45_1));
                        v49_2 = asuint(fused(s28_1, v6_37, s44_1));
                        c98 = v5_25 < fused(s18_2, (-s58_1), v3_57);
                        v47_12 = asuint(fused(s30_1, v32_4, asfloat(s46_1)));
                        v6_38 = max(abs(asfloat(v49_2)), abs(asfloat(v48_6)));
                        if (c86) {
                            v6_38 = vmax(legacy(5.00000048f, max_zero((-0.4f + abs((-0.5f + asfloat(v47_12)))))), v6_38);
                        }
                        v32_9 = firstbitlow(((c98) ? (0x4u | v50_8) : v50_8));
                        c99 = 0x1u == v32_9;
                        c100 = 0x2u == v32_9;
                        v50_9 = float(int(v32_9));
                        c101 = 0x3u == v32_9;
                        { s32_3 = asfloat(c_1_0_272_0); s33_3 = asfloat(c_1_0_272_1); s34_2 = asfloat(c_1_0_272_2); s35_2 = asfloat(c_1_0_272_3); }
                        { uint2 w = cbv_at_index(e_1_e0, (0x9u + v32_9) * STRIDE_1_e0 + 8u); v33_7 = asfloat(cb_dword(w, 0u)); }
                        { uint2 w = cbv_at(e_1_e0, 272u); s20_4 = cb_dword(w, 0u); s21_3 = cb_dword(w, 1u); s22_3 = cb_dword(w, 2u); s23_3 = cb_dword(w, 3u); s24_2 = cb_dword(w, 4u); s25_2 = cb_dword(w, 5u); s26_2 = cb_dword(w, 6u); s27_2 = cb_dword(w, 7u); }
                        { uint2 w = cbv_at(e_1_120, 292u); s35_3 = cb_dword(w, 0u); }
                        { uint2 w = cbv_at(e_1_e0, 304u); s28_2 = cb_dword(w, 0u); s29_2 = cb_dword(w, 1u); s30_2 = cb_dword(w, 2u); s31_2 = cb_dword(w, 3u); }
                        c102 = 0x0u == v32_9;
                        v38_11 = v24_2;
                        v25_6 = asuint((0.5f + asfloat(((c101) ? v49_2 : ((c100) ? v45_6 : ((c99) ? v35_16 : v25_2))))));
                        c103 = s35_3 != 0x0u;
                        v28_6 = fused(s34_2, asfloat(v10_5), fused(s32_3, asfloat(v11_11), legacy(s33_3, asfloat(v12_9))));
                        v26_4 = asuint(legacy(0.25f, ((0.5f + v50_9) + asfloat(((c101) ? v48_6 : ((c100) ? v44_11 : ((c99) ? v42_10 : v27_2)))))));
                        v32_13 = (c101) ? s23_3 : ((c100) ? s22_3 : ((c99) ? s21_3 : s20_4));
                        c104 = 0.0f < v28_6;
                        v42_16 = v32_13;
                        if (c92 && (c102 && c104)) {
                            v28_8 = fused(7.0f, (1.0f - abs(v28_6)), 2.0f);
                            v38_11 = asuint((v28_8 + asfloat(v24_2)));
                            v42_16 = asuint(legacy(v28_8, asfloat(v32_13)));
                        }
                        v27_8 = asuint(fused((-vmin(fused(legacy(saturate((v28_6 + 1.0f)), (1.0f / s56_1)), asfloat(((c101) ? s27_2 : ((c100) ? s26_2 : ((c99) ? s25_2 : s24_2)))), asfloat(v32_13)), asfloat(((c101) ? s31_2 : ((c100) ? s30_2 : ((c99) ? s29_2 : s28_2)))))), asfloat(v38_11), (fused((-legacy((1.0f / fused((v50_9 + v50_9), saturate(legacy(-0.05f, (-35.0f + asfloat(v34_2)))), 1.0f)), fused(1.5f, abs(med3_f32(legacy(fused((-asfloat(v10_5)), v26_1, fused(asfloat(v11_11), (-v28_1), (-legacy(asfloat(v12_9), v25_1)))), v35_1), legacy(s88_2, -0.5f), v4_34)), asfloat(((c91) ? asuint((vmin(abs(v35_1), v4_34) * 0.5f)) : 0x0u))))), v33_7, asfloat(((c101) ? v47_12 : ((c100) ? v46_10 : ((c99) ? v43_8 : v28_2))))) - asfloat(v42_16))));
                        v28_10 = saturate(legacy(1.33333337f, (1.0f - v8_31)));
                        { uint2 w = cbv_at(e_1_100, 192u); s16_5 = asfloat(cb_dword(w, 0u)); s17_5 = asfloat(cb_dword(w, 1u)); s18_4 = asfloat(cb_dword(w, 2u)); s19_4 = asfloat(cb_dword(w, 3u)); }
                        { uint2 w = cbv_at(e_0_860, 1852u); s42_2 = cb_dword(w, 0u); }
                        { uint2 w = cbv_at(e_0_860, 1856u); s28_3 = cb_dword(w, 0u); s29_3 = cb_dword(w, 1u); s30_3 = cb_dword(w, 2u); s31_3 = asfloat(cb_dword(w, 3u)); }
                        v35_20 = (v41_11 - s18_4);
                        s18_5 = s42_2 & 0x3u;
                        c105 = s18_5 != 0u;
                        c106 = s18_5 != 0x0u;
                        c107 = s31_3 > v35_20;
                        if (c106 && c107) {
                            v41_12 = s30_3;
                            v43_11 = s29_3;
                            v45_11 = s28_3;
                            s18_6 = s42_2 & 0x8u;
                            c108 = s18_6 != 0u;
                            c109 = s18_6 != 0x0u;
                            { uint2 w = cbv_at(e_0_860, 1840u); s32_4 = cb_dword(w, 0u); s33_4 = cb_dword(w, 1u); s34_3 = cb_dword(w, 2u); s35_4 = asfloat(cb_dword(w, 3u)); }
                            v38_12 = s34_3;
                            v42_17 = s33_4;
                            v44_16 = s32_4;
                            if (c109) {
                                v42_18 = (v39_10 - s16_5);
                                v43_12 = (v40_11 - s17_5);
                                { uint2 w = cbv_at(e_0_8a0, 0u); s16_6 = asfloat(cb_dword(w, 0u)); s17_6 = asfloat(cb_dword(w, 1u)); s18_7 = asfloat(cb_dword(w, 2u)); s19_5 = asfloat(cb_dword(w, 3u)); s20_5 = asfloat(cb_dword(w, 4u)); s21_4 = asfloat(cb_dword(w, 5u)); s22_4 = asfloat(cb_dword(w, 6u)); s23_4 = asfloat(cb_dword(w, 7u)); }
                                v47_14 = legacy((v42_18 - s20_5), (1.0f / s22_4));
                                v48_7 = fused((-(v43_12 - s21_4)), (1.0f / s23_4), 1.0f);
                                v49_3 = legacy((v42_18 - s16_6), (1.0f / s18_7));
                                v50_10 = fused((-(v43_12 - s17_6)), (1.0f / s19_5), 1.0f);
                                v46_14 = saturate(legacy(5.00000048f, (-0.8f + vmax(saturate(legacy(abs((fused(-0.5f, s22_4, v42_18) - s20_5)), (1.0f / legacy(s22_4, 0.5f)))), saturate(legacy(abs((fused(-0.5f, s23_4, v43_12) - s21_4)), (1.0f / legacy(s23_4, 0.5f))))))));
                                { float4 t = tex(e_0_4c0).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(v47_14, v48_7), 0.0f); v38_14 = t.x; v39_12 = t.y; v40_16 = t.z; v41_17 = t.w; }
                                v46_16 = legacy(legacy(v46_14, v46_14), ((-2.0f * v46_14) + 3.0f));
                                { float4 t = tex(e_0_380).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(v49_3, v50_10), 0.0f); v42_20 = t.x; v43_14 = t.y; v44_20 = t.z; v45_15 = t.w; }
                                v54_5 = fused(v46_16, (v45_15 - v41_17), v41_17);
                                { float4 t = tex(e_0_720).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(v47_14, v48_7), 0.0f); v38_15 = t.x; v39_13 = t.y; v40_17 = t.z; v41_18 = t.w; }
                                { float4 t = tex(e_0_340).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(v49_3, v50_10), 0.0f); v42_22 = t.x; v43_16 = t.y; v44_22 = t.z; v45_17 = t.w; }
                                v41_19 = fused(v46_16, (v45_17 - v41_18), v41_18);
                                v44_16 = asuint(legacy(fused(v46_16, (v42_20 - v38_14), v38_14), v54_5));
                                v42_17 = asuint(legacy(fused(v46_16, (v43_14 - v39_12), v39_12), v54_5));
                                v38_12 = asuint(legacy(fused(v46_16, (v44_20 - v40_16), v40_16), v54_5));
                                v43_11 = asuint(legacy(fused(v46_16, (v43_16 - v39_13), v39_13), v41_19));
                                v45_11 = asuint(legacy(fused(v46_16, (v42_22 - v38_15), v38_15), v41_19));
                                v41_12 = asuint(legacy(fused(v46_16, (v44_22 - v40_17), v40_17), v41_19));
                            }
                            s16_7 = s42_2 & 0x28u;
                            c110 = s16_7 != 0u;
                            c111 = s16_7 == 0x28u;
                            if (c111) {
                                v44_16 = asuint(legacy(asfloat(s32_4), asfloat(v44_16)));
                                v42_17 = asuint(legacy(asfloat(s33_4), asfloat(v42_17)));
                                v38_12 = asuint(legacy(asfloat(s34_3), asfloat(v38_12)));
                                v45_11 = asuint(legacy(asfloat(s28_3), asfloat(v45_11)));
                                v43_11 = asuint(legacy(asfloat(s29_3), asfloat(v43_11)));
                                v41_12 = asuint(legacy(asfloat(s30_3), asfloat(v41_12)));
                            }
                            s16_8 = s42_2 & 0x10u;
                            c112 = s16_8 != 0u;
                            c113 = s16_8 != 0x0u;
                            if (c113) {
                                { uint2 w = cbv_at(e_0_860, 1792u); s16_9 = asfloat(cb_dword(w, 0u)); s17_7 = asfloat(cb_dword(w, 1u)); s18_8 = asfloat(cb_dword(w, 2u)); s19_6 = asfloat(cb_dword(w, 3u)); s20_6 = asfloat(cb_dword(w, 4u)); s21_5 = asfloat(cb_dword(w, 5u)); s22_5 = asfloat(cb_dword(w, 6u)); s23_5 = asfloat(cb_dword(w, 7u)); }
                                v39_15 = (s16_9 - asfloat(v44_16));
                                v40_19 = (s17_7 - asfloat(v42_17));
                                v46_17 = (s18_8 - asfloat(v38_12));
                                v47_16 = (s20_6 - asfloat(v45_11));
                                v48_8 = (s21_5 - asfloat(v43_11));
                                v49_4 = (s22_5 - asfloat(v41_12));
                                v44_16 = asuint(fused(s19_6, v39_15, asfloat(v44_16)));
                                v42_17 = asuint(fused(s19_6, v40_19, asfloat(v42_17)));
                                v38_12 = asuint(fused(s19_6, v46_17, asfloat(v38_12)));
                                v45_11 = asuint(fused(s19_6, v47_16, asfloat(v45_11)));
                                v43_11 = asuint(fused(s19_6, v48_8, asfloat(v43_11)));
                                v41_12 = asuint(fused(s19_6, v49_4, asfloat(v41_12)));
                            }
                            { uint2 w = cbv_at(e_1_e0, 76u); s16_10 = asfloat(cb_dword(w, 0u)); }
                            v28_10 = vmax(v28_10, (1.0f - exp2(legacy(s16_10, legacy(legacy(-1.442695f, ((vmax(asfloat(v43_11), asfloat(v42_17)) + vmax(asfloat(v45_11), asfloat(v44_16))) + vmax(asfloat(v41_12), asfloat(v38_12)))), max_zero(legacy((s31_3 - v35_20), (1.0f / max(0.0001f, (-s70_1))))))))));
                        }
                        { s16_11 = asfloat(c_1_e0_80_0); s17_8 = asfloat(c_1_e0_80_1); s18_9 = asfloat(c_1_e0_80_2); s19_7 = asfloat(c_1_e0_80_3); s20_7 = asfloat(c_1_e0_80_4); s21_6 = c_1_e0_80_5; s22_6 = c_1_e0_80_6; s23_6 = c_1_e0_80_7; }
                        { uint2 w = cbv_at(e_1_e0, 112u); s24_3 = cb_dword(w, 0u); s25_3 = cb_dword(w, 1u); s26_3 = cb_dword(w, 2u); s27_3 = cb_dword(w, 3u); }
                        v38_19 = (c101) ? s23_6 : ((c100) ? s22_6 : ((c99) ? s21_6 : s16_3));
                        v35_28 = legacy(fused(s17_8, saturate(max(v28_10, v28_10)), s16_11), asfloat(((c101) ? s27_3 : ((c100) ? s26_3 : ((c99) ? s25_3 : s24_3)))));
                        v28_13 = 0x3f800000u;
                        c114 = 0x0u == (0x8u & v13_1);
                        if (c114) {
                            { float4 t = tex(e_0_760).Load(int3(uint2(v36_13, v37_8), 0)); v28_13 = asuint(t.x); }
                        }
                        v30_10 = 0x0u;
                        c115 = 0.0f < asfloat(v28_13);
                        if (c115) {
                            { s12_5 = asfloat(c_1_e0_80_0); s13_5 = asfloat(c_1_e0_80_1); s14_5 = asfloat(c_1_e0_80_2); s15_5 = asfloat(c_1_e0_80_3); s16_12 = asfloat(c_1_e0_80_4); s17_9 = asfloat(c_1_e0_80_5); s18_10 = asfloat(c_1_e0_80_6); s19_8 = asfloat(c_1_e0_80_7); }
                            v38_19 = asuint(legacy(fused((s14_5 + -1.0f), asfloat(v28_13), 1.0f), asfloat(v38_19)));
                            v30_10 = v28_13;
                        }
                        c116 = 2.0f > asfloat(v38_19);
                        v39_19 = (c101 || c116) ? 0x1u : 0x0u;
                        { float4 t = tex(e_0_420).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_420), float2(asfloat(v25_6), asfloat(v26_4))), 0.0f); v28_14 = t.x; }
                        if (c103) {
                            v36_14 = 0xffffffffu;
                            if (!c101 && !c116) {
                                { float4 t = tex(e_0_520).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_520), float2(asfloat(v25_6), asfloat(v26_4))), 0.0f); v36_15 = t.x; v37_9 = t.y; }
                                c117 = asfloat(v27_8) > fused(0.5f, v33_7, v37_9);
                                c118 = !(2.0f < legacy((asfloat(v27_8) - v36_15), v35_28));
                                v36_14 = (c117 || c118) ? 0xffffffffu : 0x0u;
                            }
                            c119 = 0xffffffffu == v36_14;
                            v39_19 = (c119) ? 0x1u : 0x0u;
                        }
                        { float4 t = float4(tex(e_0_360).SampleCmpLevelZero(SAMPLER_00003092_00c00000_18500000_00000000, float2(fused(s58_1, (v29_2 + v29_2), asfloat(v25_6)), fused(s59_1, legacy(0.5f, v31_4), asfloat(v26_4))), asfloat(v27_8)), 0.0f, 0.0f, 0.0f); v33_11 = t.x; }
                        { float4 t = float4(tex(e_0_360).SampleCmpLevelZero(SAMPLER_00003092_00c00000_18500000_00000000, float2(fused(s58_1, (-v31_4), asfloat(v25_6)), fused(s59_1, legacy(0.25f, v29_2), asfloat(v26_4))), asfloat(v27_8)), 0.0f, 0.0f, 0.0f); v36_20 = t.x; }
                        { float4 t = float4(tex(e_0_360).SampleCmpLevelZero(SAMPLER_00003092_00c00000_18500000_00000000, float2(fused(s58_1, legacy(0.5f, v29_2), asfloat(v25_6)), fused(s59_1, legacy(-0.125f, v31_4), asfloat(v26_4))), asfloat(v27_8)), 0.0f, 0.0f, 0.0f); v37_12 = t.x; }
                        v36_21 = ((v33_11 + v36_20) + v37_12);
                        v37_13 = 0x0u;
                        v33_13 = asuint(legacy(0.333333343f, v36_21));
                        c120 = 0x0u == v39_19;
                        if (c120) {
                            c121 = 0.0001f <= asfloat(v33_13);
                            v39_20 = 0x0u;
                            if (!c104 || c121) {
                                v29_3 = legacy(asfloat(v38_19), v29_2);
                                v31_5 = legacy(asfloat(v38_19), v31_4);
                                v38_20 = legacy(s58_1, v29_3);
                                v29_4 = legacy(v29_3, v55_2);
                                v32_14 = legacy(legacy(asfloat(v38_19), (fused(asfloat(v30_10), 0.5f, 0.5f) * 2.0f)), asfloat(v32_13));
                                v37_16 = legacy(s58_1, v31_5);
                                v31_6 = legacy(v31_5, v55_2);
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.0441941731f, fused(0.258819073f, v37_16, (-legacy(0.965925813f, v38_20))), asfloat(v25_6)), fused(0.0441941731f, fused(0.258819073f, v29_4, legacy(0.965925813f, v31_6)), asfloat(v26_4)))), 0.0f); v40_27 = t.x; }
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.0950907245f, fused(0.707106888f, v38_20, (-legacy(0.70710665f, v37_16))), asfloat(v25_6)), fused(0.0950907245f, fused(-0.707106888f, v31_6, (-legacy(0.70710665f, v29_4))), asfloat(v26_4)))), 0.0f); v42_33 = t.x; }
                                c122 = fused(-0.0441941731f, v32_14, asfloat(v27_8)) > v40_27;
                                v41_26 = (c122) ? 0.95580584f : 0.0f;
                                c123 = fused(-0.0950907245f, v32_14, asfloat(v27_8)) > v42_33;
                                v43_22 = (c123) ? 0.90490925f : 0.0f;
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.157518f, fused(0.965925813f, v37_16, (-legacy(0.258819163f, v38_20))), asfloat(v25_6)), fused(0.157518f, fused(0.965925813f, v29_4, legacy(0.258819163f, v31_6)), asfloat(v26_4)))), 0.0f); v42_38 = t.x; }
                                c124 = fused(-0.157518f, v32_14, asfloat(v27_8)) > v42_38;
                                v43_27 = (c124) ? 0.842482f : 0.0f;
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.229639664f, fused(-0.258819431f, v38_20, (-legacy(0.965925694f, v37_16))), asfloat(v25_6)), fused(0.229639664f, fused(0.258819431f, v31_6, (-legacy(0.965925694f, v29_4))), asfloat(v26_4)))), 0.0f); v42_43 = t.x; }
                                c125 = fused(-0.229639664f, v32_14, asfloat(v27_8)) > v42_43;
                                v43_32 = (c125) ? 0.77036035f : 0.0f;
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.310293138f, fused(0.707106829f, v37_16, legacy(0.707106769f, v38_20)), asfloat(v25_6)), fused(0.310293138f, fused(0.707106829f, v29_4, (-legacy(0.707106769f, v31_6))), asfloat(v26_4)))), 0.0f); v42_48 = t.x; }
                                c126 = fused(-0.310293138f, v32_14, asfloat(v27_8)) > v42_48;
                                v43_37 = (c126) ? 0.68970686f : 0.0f;
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.398655891f, fused(-0.965925694f, v38_20, (-legacy(0.258819491f, v37_16))), asfloat(v25_6)), fused(0.398655891f, fused(0.965925694f, v31_6, (-legacy(0.258819491f, v29_4))), asfloat(v26_4)))), 0.0f); v42_53 = t.x; }
                                c127 = fused(-0.398655891f, v32_14, asfloat(v27_8)) > v42_53;
                                v43_42 = (c127) ? 0.6013441f : 0.0f;
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.494105875f, fused(0.96592629f, v38_20, (-legacy(0.258817255f, v37_16))), asfloat(v25_6)), fused(0.494105875f, fused(-0.96592629f, v31_6, (-legacy(0.258817255f, v29_4))), asfloat(v26_4)))), 0.0f); v42_58 = t.x; }
                                c128 = fused(-0.494105875f, v32_14, asfloat(v27_8)) > v42_58;
                                v43_47 = (c128) ? 0.5058941f : 0.0f;
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.596151292f, fused(0.707106531f, v37_16, (-legacy(0.707107067f, v38_20))), asfloat(v25_6)), fused(0.596151292f, fused(0.707106531f, v29_4, legacy(0.707107067f, v31_6)), asfloat(v26_4)))), 0.0f); v42_63 = t.x; }
                                c129 = fused(-0.596151292f, v32_14, asfloat(v27_8)) > v42_63;
                                v43_52 = (c129) ? 0.4038487f : 0.0f;
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.704390585f, fused(0.258819818f, v38_20, (-legacy(0.965925634f, v37_16))), asfloat(v25_6)), fused(0.704390585f, fused(-0.258819818f, v31_6, (-legacy(0.965925634f, v29_4))), asfloat(v26_4)))), 0.0f); v42_68 = t.x; }
                                c130 = fused(-0.704390585f, v32_14, asfloat(v27_8)) > v42_68;
                                v43_57 = (c130) ? 0.2956094f : 0.0f;
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.818487585f, fused(0.965926647f, v37_16, legacy(0.258816f, v38_20)), asfloat(v25_6)), fused(0.818487585f, fused(0.965926647f, v29_4, (-legacy(0.258816f, v31_6))), asfloat(v26_4)))), 0.0f); v42_73 = t.x; }
                                c131 = fused(-0.818487585f, v32_14, asfloat(v27_8)) > v42_73;
                                v43_62 = (c131) ? 0.18151242f : 0.0f;
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.938155591f, fused(-0.707105637f, v38_20, (-legacy(0.707107961f, v37_16))), asfloat(v25_6)), fused(0.938155591f, fused(0.707105637f, v31_6, (-legacy(0.707107961f, v29_4))), asfloat(v26_4)))), 0.0f); v42_78 = t.x; }
                                { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(1.06314647f, fused(0.258819222f, v37_16, legacy(0.965925753f, v38_20)), asfloat(v25_6)), fused(1.06314647f, fused(0.258819222f, v29_4, (-legacy(0.965925753f, v31_6))), asfloat(v26_4)))), 0.0f); v29_6 = t.x; }
                                c132 = fused(-0.938155591f, v32_14, asfloat(v27_8)) > v42_78;
                                c133 = fused(-1.06314647f, v32_14, asfloat(v27_8)) > v29_6;
                                v43_67 = (c132) ? 0.06184441f : 0.0f;
                                v31_12 = (c133) ? -0.06314647f : 0.0f;
                                v29_7 = (((((((((((v43_22 + v41_26) + v43_27) + v43_32) + v43_37) + v43_42) + v43_47) + v43_52) + v43_57) + v43_62) + v43_67) + v31_12);
                                c134 = (0.0f < v29_7) || (0.0f > v29_7);
                                v29_10 = max(0.031250f, saturate(legacy(asfloat(((c134) ? asuint(legacy(fused((1.0f / max(0.000010f, v29_7)), (-fused(v31_12, v29_6, fused(v43_67, v42_78, fused(v43_62, v42_73, fused(v43_57, v42_68, fused(v43_52, v42_63, fused(v43_47, v42_58, fused(v43_42, v42_53, fused(v43_37, v42_48, fused(v43_32, v42_43, fused(v43_27, v42_38, fused(v43_22, v42_33, legacy(v41_26, v40_27))))))))))))), asfloat(v27_8)), v35_28)) : 0x0u)), (1.0f / asfloat(v38_19)))));
                                v31_17 = legacy(v29_10, v29_10);
                                v31_22 = asuint(legacy(((((((((((((asfloat(((c122) ? 0x0u : asuint(saturate((-0.0009765625f + min(0.00195312488f, v31_17)))))) + asfloat(((c104) ? 0x3a800000u : asuint(legacy(0.000325520843f, v36_21))))) + asfloat(((c123) ? 0x0u : asuint(saturate((-0.00195312488f + min(0.00904224627f, v31_17))))))) + asfloat(((c124) ? 0x0u : asuint(saturate((-0.00904224627f + min(0.0248119198f, v31_17))))))) + asfloat(((c125) ? 0x0u : asuint(saturate((-0.0248119198f + min(0.052734375f, v31_17))))))) + asfloat(((c126) ? 0x0u : asuint(saturate((-0.052734375f + min(0.0962818339f, v31_17))))))) + asfloat(((c127) ? 0x0u : asuint(saturate((-0.0962818339f + min(0.158926517f, v31_17))))))) + asfloat(((c128) ? 0x0u : asuint(saturate((-0.158926517f + min(0.24414061f, v31_17))))))) + asfloat(((c129) ? 0x0u : asuint(saturate((-0.24414061f + min(0.35539636f, v31_17))))))) + asfloat(((c130) ? 0x0u : asuint(saturate((-0.35539636f + min(0.49616611f, v31_17))))))) + asfloat(((c131) ? 0x0u : asuint(saturate((-0.49616611f + min(0.669921935f, v31_17))))))) + asfloat(((c132) ? 0x0u : asuint(saturate((-0.669921935f + min(0.880135894f, v31_17))))))) + asfloat(((c133) ? 0x0u : asuint(saturate((-0.880135894f + min(1.13028038f, v31_17))))))), (1.0f / v31_17)));
                                v31_23 = (c104) ? asuint(legacy(asfloat(v31_22), asfloat(v33_13))) : v31_22;
                                v39_22 = legacy(asfloat(v31_23), asfloat(v31_23));
                                v39_20 = asuint(fused(legacy(saturate(legacy(3.0f, v29_10)), asfloat(v30_10)), fused(v39_22, fused(asfloat(v31_23), -2.0f, 3.0f), (-v39_22)), v39_22));
                            }
                            v37_13 = 0x1u;
                            v33_13 = v39_20;
                        }
                        v29_13 = 0x3f800000u;
                        v30_15 = v29_13;
                        v31_24 = v29_13;
                        c135 = v28_14 < asfloat(v27_8);
                        if (c135) {
                            { float4 t = tex(e_0_3e0).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(asfloat(v25_6), asfloat(v26_4)), 0.0f); v29_13 = asuint(t.x); v30_15 = asuint(t.y); v31_24 = asuint(t.z); }
                        }
                        v25_7 = 0x3f800000u;
                        v26_5 = 0.0f;
                        if (c87) {
                            v3_60 = asuint(min(1.0f, vmin(vmin(v3_58, v4_43), v5_25)));
                            c136 = uint(int(s53_2)) == 0x3u;
                            v3_61 = (c136) ? v3_60 : asuint(vmin(asfloat(v3_60), v6_38));
                            s8_8 = 16.666668f;
                            v4_46 = saturate(fused(asfloat(v3_61), s8_8, -7.0f));
                            v25_7 = asuint(saturate(fused(asfloat(v3_61), s8_8, -6.0f)));
                            v26_5 = legacy(v4_46, v4_46);
                        }
                        v4_47 = asuint(saturate((v26_5 + asfloat(v30_15))));
                        v3_54 = asuint(saturate((v26_5 + asfloat(v29_13))));
                        v5_26 = asuint(saturate((v26_5 + asfloat(v31_24))));
                        v30_2 = asuint(legacy(saturate((v26_5 + 1.0f)), saturate((v26_5 + asfloat(v33_13)))));
                    }
                    if (!c90) {
                        v25_7 = v30_2;
                        v5_26 = v3_54;
                        v4_47 = v3_54;
                        v37_13 = 0x0u;
                    }
                    c137 = 0x0u != v37_13;
                    v6_31 = (c137) ? 0xffffffffu : 0x0u;
                    if (c89) {
                        { s8_9 = asfloat(c_1_0_272_0); s9_4 = asfloat(c_1_0_272_1); s10_5 = asfloat(c_1_0_272_2); s11_4 = asfloat(c_1_0_272_3); }
                        v26_9 = saturate(legacy(5.0f, fused(s10_5, asfloat(v10_5), fused(s8_9, asfloat(v11_11), legacy(s9_4, asfloat(v12_9))))));
                        v30_2 = asuint(legacy(saturate(fused((-legacy(v26_9, v26_9)), ((-2.0f * v26_9) + 3.0f), 1.0f)), asfloat(v30_2)));
                    }
                    c138 = 0.0001f < asfloat(v30_2);
                    v8_37 = (c138) ? asuint(legacy(asfloat(v30_2), v8_31)) : v30_2;
                    c139 = 0.0001f < asfloat(v8_37);
                    if (c139) {
                        v25_8 = asuint((1.0f - asfloat(v25_7)));
                        if (!c3) {
                            v26_12 = (c79) ? 0x0u : v25_8;
                            c140 = s89_1 == 0x0u;
                            if (c140) {
                                { uint2 w = raw_const(e_0_140, sh_0_140, 1532u); s2_12 = view_dword(w, 0u); s3_9 = view_dword(w, 1u); }
                                v27_13 = legacy(0.333333343f, float((s2_12 + v22_1)));
                                v28_17 = legacy(0.333333343f, float((s3_9 + v21_1)));
                                v29_14 = fract_(v27_13);
                                c141 = v27_13 >= (-v27_13);
                                v29_15 = fract_(v28_17);
                                c142 = v28_17 >= (-v28_17);
                                v27_18 = s54_2 + uint(int(fused(9.0f, ((c142) ? v29_15 : (-v29_15)), legacy(3.0f, ((c141) ? v29_14 : (-v29_14))))));
                                v28_20 = mul_hi_u32(0x38e38e39u, v27_18) >> (0x1u & 31u);
                                v28_22 = v27_18 - ((v28_20 << (0x3u & 31u)) + v28_20);
                                v27_19 = 0.9f;
                                c143 = 0x0u != v28_22;
                                if (c143) {
                                    v27_19 = legacy(0.1f, float(bfe_u32(0x18476352u, (0x1cu & ((v28_22 << (0x2u & 31u)) + 0x1cu)), 0x4u) & 0xffu));
                                }
                                v29_16 = asuint(float(v22_1));
                                v27_24 = fused(v27_19, 0.5f, (-trunc(legacy(0.5f, v27_19))));
                                v28_25 = asuint(float(v21_1));
                                v30_16 = sin_turns(v27_24);
                                v27_25 = cos_turns(v27_24);
                                v30_18 = uint(fused(1.05f, v30_16, asfloat(v28_25))) >> (0x1u & 31u);
                                v32_20 = uint(fused(1.05f, v27_25, asfloat(v28_25))) >> (0x1u & 31u);
                                v27_27 = uint(fused(-1.05f, v27_25, asfloat(v29_16))) >> (0x1u & 31u);
                                v31_28 = uint(fused(1.05f, v30_16, asfloat(v29_16))) >> (0x1u & 31u);
                                v28_28 = uint(fused(-1.05f, v30_16, asfloat(v28_25))) >> (0x1u & 31u);
                                v29_19 = uint(fused(1.05f, v27_25, asfloat(v29_16))) >> (0x1u & 31u);
                                { float4 t = tex(e_0_6a0).Load(int3(uint2(v27_27, v30_18), 0)); v33_16 = t.x; }
                                { float4 t = tex(e_0_6a0).Load(int3(uint2(v31_28, v32_20), 0)); v35_44 = t.x; }
                                { float4 t = tex(e_0_6a0).Load(int3(uint2(v29_19, v28_28), 0)); v36_55 = t.x; }
                                { float4 t = tex(e_0_6a0).Load(int3(uint2(v27_27, v28_28), 0)); v37_19 = t.x; }
                                { float4 t = tex(e_0_6e0).Load(int3(uint2(v31_28, v32_20), 0)); v31_29 = asuint(t.x); }
                                { float4 t = tex(e_0_6e0).Load(int3(uint2(v27_27, v30_18), 0)); v30_19 = asuint(t.x); }
                                { float4 t = tex(e_0_6e0).Load(int3(uint2(v29_19, v28_28), 0)); v29_20 = asuint(t.x); }
                                { float4 t = tex(e_0_6e0).Load(int3(uint2(v27_27, v28_28), 0)); v27_28 = asuint(t.x); }
                                { float4 t = tex(e_0_6e0).Load(int3(uint2((v22_1 >> (0x1u & 31u)), (v21_1 >> (0x1u & 31u))), 0)); v21_3 = asuint(t.x); }
                                v27_30 = legacy(0.00392156886f, float(v27_28 & 0xffu));
                                c144 = 0.075f > abs(fused((-abs(asfloat(v34_2))), (1.0f / abs(v33_16)), 1.0f));
                                v28_31 = legacy(0.00392156886f, float(v31_29 & 0xffu));
                                c145 = 0.075f > abs(fused((-abs(asfloat(v34_2))), (1.0f / abs(v35_44)), 1.0f));
                                v32_22 = (c144) ? 1.0f : 0.0f;
                                v35_46 = (c145) ? 1.0f : 0.0f;
                                v22_6 = legacy(0.00392156886f, float(v30_19 & 0xffu));
                                c146 = 0.075f > abs(fused((-abs(asfloat(v34_2))), (1.0f / abs(v36_55)), 1.0f));
                                v34_3 = (c146) ? 1.0f : 0.0f;
                                c147 = 0.075f > abs(fused((-abs(asfloat(v34_2))), (1.0f / abs(v37_19)), 1.0f));
                                v29_22 = legacy(0.00392156886f, float(v29_20 & 0xffu));
                                v30_22 = (c147) ? 1.0f : 0.0f;
                                v22_8 = (((v32_22 + v35_46) + v34_3) + v30_22);
                                v21_5 = legacy(0.00392156886f, float(v21_3 & 0xffu));
                                c148 = 0x1u == (0x1u & (v21_3 >> (0xdu & 31u)));
                                c149 = 0.0f < (((float(bfe_u32(v30_19, 0xdu, 0x1u) & 0xffu) + float(bfe_u32(v31_29, 0xdu, 0x1u) & 0xffu)) + float(bfe_u32(v29_20, 0xdu, 0x1u) & 0xffu)) + float(bfe_u32(v27_28, 0xdu, 0x1u) & 0xffu));
                                c150 = 0.0f == v22_8;
                                v21_8 = (c150) ? ((c148 || c149) ? 0x0u : asuint(legacy(v21_5, v21_5))) : asuint(legacy(fused(legacy(v27_30, v27_30), v30_22, fused(legacy(v29_22, v29_22), v34_3, fused(legacy(v22_6, v22_6), v32_22, legacy(legacy(v28_31, v28_31), v35_46)))), (1.0f / v22_8)));
                                v26_13 = (c148 || c149) ? v21_8 : asuint(saturate((asfloat(v21_8) + asfloat(v26_12))));
                            }
                        }
                        if (c3) {
                            v21_9 = v8_37;
                        }
                        if (!c3 && !c140) {
                            { float4 t = tex(e_0_6e0).Load(int3(uint2(v22_1, v21_1), 0)); v21_10 = asuint(t.x); }
                            v21_12 = legacy(0.00392156886f, float(v21_10 & 0xffu));
                            v26_13 = asuint(saturate(fused(v21_12, v21_12, asfloat(v26_12))));
                        }
                        if (!c3) {
                            v22_10 = asuint(legacy(asfloat(v26_13), asfloat(v8_37)));
                            v21_9 = asuint(legacy(asfloat(v26_13), asfloat(v8_37)));
                            v8_37 = v22_10;
                        }
                        c151 = 0.0001f < asfloat(v8_37);
                        c152 = 0.0001f < asfloat(v21_9);
                        if (c151 || c152) {
                            v25_9 = saturate(((asfloat(v25_8) * -2.0f) + 1.0f));
                            c153 = 0x1u == (0x3u & v13_1);
                            c154 = 0.0f == v25_9;
                            { uint2 w = cbv_at(e_1_120, 96u); s16_14 = cb_dword(w, 0u); s17_11 = asfloat(cb_dword(w, 1u)); s18_12 = cb_dword(w, 2u); s19_10 = asfloat(cb_dword(w, 3u)); }
                            { uint2 w = cbv_at(e_1_120, 296u); s20_11 = cb_dword(w, 0u); }
                            { s12_6 = asfloat(c_1_0_272_0); s13_6 = asfloat(c_1_0_272_1); s14_6 = asfloat(c_1_0_272_2); s15_6 = asfloat(c_1_0_272_3); }
                            c155 = 0x1u == (0x1u & (v13_1 >> (0x3u & 31u)));
                            v16_8 = fused(s19_10, legacy(asfloat(v11_11), asfloat(v2_7)), v16_7);
                            v14_11 = fused(s19_10, legacy(asfloat(v12_9), asfloat(v2_7)), v14_10);
                            v15_10 = fused(s19_10, legacy(asfloat(v10_5), asfloat(v2_7)), v15_9);
                            c156 = s20_11 != 0x0u;
                            if ((c153 ? c154 : (c154 && c155))) {
                                { uint2 w = cbv_at(e_1_120, 184u); s15_7 = cb_dword(w, 0u); }
                                v21_16 = s15_7;
                            }
                            if ((c153 ? !c154 : (!c154 || !c155))) {
                                { uint2 w = cbv_at(e_1_120, 116u); s15_8 = asfloat(cb_dword(w, 0u)); }
                                v21_16 = asuint(fused(s15_8, v25_9, s17_11));
                            }
                            if ((c153 ? c154 : (c154 && c155))) {
                                { uint2 w = cbv_at(e_1_120, 152u); s15_9 = cb_dword(w, 0u); }
                                v27_34 = s15_9;
                            }
                            if ((c153 ? !c154 : (!c154 || !c155))) {
                                { uint2 w = cbv_at(e_1_120, 120u); s15_10 = asfloat(cb_dword(w, 0u)); }
                                v27_34 = asuint(fused(s15_10, v25_9, asfloat(s18_12)));
                            }
                            { uint2 w = cbv_at(e_1_120, 240u); s16_15 = asfloat(cb_dword(w, 0u)); s17_12 = asfloat(cb_dword(w, 1u)); s18_13 = cb_dword(w, 2u); s19_11 = asfloat(cb_dword(w, 3u)); }
                            if ((c153 ? c154 : (c154 && c155))) {
                                v22_13 = s18_13;
                            }
                            if ((c153 ? !c154 : (!c154 || !c155))) {
                                v22_13 = asuint(fused(s17_12, v25_9, s16_15));
                            }
                            if ((c153 ? c154 : (c154 && c155))) {
                                { uint2 w = cbv_at(e_1_120, 180u); s15_11 = cb_dword(w, 0u); }
                                v28_37 = s15_11;
                            }
                            if ((c153 ? !c154 : (!c154 || !c155))) {
                                { uint2 w = cbv_at(e_1_120, 112u); s15_12 = asfloat(cb_dword(w, 0u)); }
                                v28_37 = asuint(fused(s15_12, v25_9, asfloat(s16_14)));
                                if (!c154) {
                                    { uint2 w = cbv_at(e_1_120, 256u); s16_16 = asfloat(cb_dword(w, 0u)); s17_13 = asfloat(cb_dword(w, 1u)); s18_14 = asfloat(cb_dword(w, 2u)); s19_12 = asfloat(cb_dword(w, 3u)); }
                                    { uint2 w = cbv_at(e_1_120, 272u); s15_13 = asfloat(cb_dword(w, 0u)); }
                                    v30_23 = (s18_14 - asfloat(v22_13));
                                    v31_35 = (s19_12 - asfloat(v28_37));
                                    v32_24 = (s15_13 - asfloat(v27_34));
                                    v26_18 = saturate(legacy((asfloat(v2_7) - s16_16), (1.0f / (s17_13 - s16_16))));
                                    v26_20 = legacy(legacy(v26_18, v26_18), ((-2.0f * v26_18) + 3.0f));
                                    v27_34 = asuint(fused(v32_24, v26_20, asfloat(v27_34)));
                                    v28_37 = asuint(fused(v31_35, v26_20, asfloat(v28_37)));
                                    v22_13 = asuint(fused(v26_20, v30_23, asfloat(v22_13)));
                                }
                            }
                            v26_21 = 0x3f666666u;
                            if (!c155) {
                                { uint2 w = cbv_at(e_1_120, 276u); s8_10 = cb_dword(w, 0u); }
                                v26_21 = s8_10;
                            }
                            c157 = 0x1u == (0x1u & (v13_1 >> (0x6u & 31u)));
                            if ((c153 ? (c154 || c157) : ((c154 ? (c155 || c157) : c157)))) {
                                v13_6 = fused(v19_8, asfloat(v10_5), fused(v20_7, asfloat(v11_11), legacy(v18_9, asfloat(v12_9))));
                                v13_7 = legacy(v13_6, v13_6);
                                v13_9 = legacy(saturate(fused((-v13_7), v13_7, 1.0f)), fused(0.005f, asfloat(v24_2), 0.005f));
                                v16_8 = fused(v13_9, v20_7, v16_8);
                                v14_11 = fused(v13_9, v18_9, v14_11);
                                v15_10 = fused(v13_9, v19_8, v15_10);
                            }
                            if ((c153 ? (!c154 && !c157) : ((c154 ? (!c155 && !c157) : !c157)))) {
                                c158 = 0x5u != v23_18;
                                c159 = 0x0u == (0xc20u & v17_3);
                                if (c83 && (c158 && c159)) {
                                    v13_11 = legacy(v18_9, asfloat(v12_9));
                                }
                                if (c83 && (c158 && c159)) {
                                    v13_13 = fused(v19_8, asfloat(v10_5), fused(v20_7, asfloat(v11_11), v13_11));
                                    v13_14 = legacy(v13_13, v13_13);
                                    v13_16 = legacy(saturate(fused((-v13_14), v13_14, 1.0f)), fused(0.005f, asfloat(v24_2), 0.005f));
                                    v16_8 = fused(v13_16, v20_7, v16_8);
                                    v14_11 = fused(v13_16, v18_9, v14_11);
                                    v15_10 = fused(v13_16, v19_8, v15_10);
                                }
                            }
                            v17_15 = legacy(vmax(asfloat(v2_7), asfloat((((c153 ? c154 : (c154 && c155))) ? (0x3ecccccdu) : 0x40200000u))), asfloat(v28_37));
                            v13_20 = asuint(sqrt(asfloat(v27_34)));
                            { uint2 w = cbv_at(e_1_120, 252u); s8_13 = cb_dword(w, 0u); }
                            if (c154) {
                                v19_9 = vmin(asfloat(((c153 || c155) ? (0x3e4ccccdu) : 0x41000000u)), v17_15);
                                v18_12 = s8_13;
                            }
                            if (!c154) {
                                s0_8 = s8_13 & 0xffffffefu;
                                c160 = s0_8 != 0u;
                                c161 = v25_9 > asfloat(v24_2);
                                v18_12 = (c161) ? s0_8 : s8_13;
                                v19_9 = fused(fused(v17_15, fused(0.65f, v25_9, 1.0f), -8.0f), v25_9, 8.0f);
                            }
                            c162 = 0x1u < (0xfffffffdu + v23_18);
                            v11_15 = 0x3c4ccccdu;
                            c163 = -0.0f > fused(s14_6, asfloat(v10_5), fused(s12_6, asfloat(v11_11), legacy(s13_6, asfloat(v12_9))));
                            v10_8 = (c163) ? 1.0f : 0.0f;
                            if ((c153 ? (!c154 && c162) : ((c154 ? (!c155 && c162) : c162)))) {
                                { uint2 w = cbv_at(e_1_120, 156u); s0_9 = cb_dword(w, 0u); }
                                v11_15 = s0_9;
                            }
                            v25_10 = (v16_8 - legacy(s12_6, v19_9));
                            v17_17 = (v14_11 - legacy(s13_6, v19_9));
                            v29_27 = (c156) ? 2.0f : 1.0f;
                            v19_12 = (v15_10 - legacy(s14_6, v19_9));
                            v12_13 = ((c153 ? c154 : (c154 && c155))) ? (0x3f933333u) : 0x3fa00000u;
                            v23_21 = (1.0f / asfloat((((c153 ? c154 : (c154 && c155))) ? (0x40c00000u) : 0x42000000u)));
                            { uint2 w = cbv_at(e_1_100, 360u); s30_4 = asfloat(cb_dword(w, 0u)); s31_4 = asfloat(cb_dword(w, 1u)); }
                            { uint2 w = cbv_at(e_1_120, 496u); s8_14 = asfloat(cb_dword(w, 0u)); s9_5 = asfloat(cb_dword(w, 1u)); s10_6 = asfloat(cb_dword(w, 2u)); s11_5 = asfloat(cb_dword(w, 3u)); s12_7 = asfloat(cb_dword(w, 4u)); s13_7 = asfloat(cb_dword(w, 5u)); s14_7 = asfloat(cb_dword(w, 6u)); s15_14 = asfloat(cb_dword(w, 7u)); s16_17 = asfloat(cb_dword(w, 8u)); s17_14 = asfloat(cb_dword(w, 9u)); s18_15 = asfloat(cb_dword(w, 10u)); s19_13 = asfloat(cb_dword(w, 11u)); s20_12 = asfloat(cb_dword(w, 12u)); s21_10 = asfloat(cb_dword(w, 13u)); s22_10 = asfloat(cb_dword(w, 14u)); s23_10 = asfloat(cb_dword(w, 15u)); }
                            { uint2 w = cbv_at(e_1_100, 376u); s28_4 = asfloat(cb_dword(w, 0u)); s29_4 = asfloat(cb_dword(w, 1u)); }
                            { uint2 w = cbv_at(e_1_100, 392u); s8_15 = asfloat(cb_dword(w, 0u)); s9_6 = asfloat(cb_dword(w, 1u)); }
                            { uint2 w = cbv_at(e_1_100, 408u); s0_10 = asfloat(cb_dword(w, 0u)); s1_8 = asfloat(cb_dword(w, 1u)); }
                            v20_16 = (s23_10 + fused(s19_13, v19_12, fused(s15_14, v17_17, legacy(s11_5, v25_10))));
                            v32_25 = (1.0f / v20_16);
                            v34_4 = ((((-s21_10) - fused(s17_14, v19_12, fused(s13_7, v17_17, legacy(s9_5, v25_10)))) + v20_16) * 0.5f);
                            v20_17 = (((s20_12 + fused(s16_17, v19_12, fused(s12_7, v17_17, legacy(s8_14, v25_10)))) + v20_16) * 0.5f);
                            v33_24 = (s0_10 + fused(s8_15, v15_10, fused(s28_4, v14_11, legacy(s30_4, v16_8))));
                            v16_12 = 0xffffffffu;
                            v19_13 = (1.0f / (s1_8 + fused(s9_6, v15_10, fused(s29_4, v14_11, legacy(s31_4, v16_8)))));
                            v25_12 = legacy(fused(v34_4, v32_25, (-v9_1)), v23_21);
                            v27_39 = legacy(fused(v20_17, v32_25, (-v7_1)), v23_21);
                            v28_39 = legacy((s22_10 + fused(s18_15, v19_12, fused(s14_7, v17_17, legacy(s10_6, v25_10)))), v32_25);
                            c164 = 0x1u == (0x1u & (v18_12 >> (0x2u & 31u)));
                            v14_13 = legacy(s65_1, v25_12);
                            v31_40 = legacy(s64_1, v27_39);
                            v15_12 = (c164) ? v22_13 : v21_16;
                            v22_14 = legacy(fused(v19_13, (-v33_24), v28_39), v23_21);
                            v17_21 = (c164) ? v26_21 : v13_20;
                            v14_16 = rsqrt(fused(v31_40, v31_40, legacy(v14_13, v14_13)));
                            v7_2 = fused(legacy(v27_39, v29_27), v14_16, v7_1);
                            v9_2 = fused(legacy(v25_12, v29_27), v14_16, v9_1);
                            v26_23 = fused(legacy(v22_14, v29_27), v14_16, legacy(v33_24, v19_13));
                            v14_17 = 1.0f;
                            c165 = 0x1u == (0x1u & (v18_12 >> (0x9u & 31u)));
                            if (c165) {
                                v14_18 = (v28_39 - v26_23);
                                v14_17 = vmax(abs(v14_18), (v26_23 - v14_18));
                                v16_12 = 0x0u;
                            }
                            v28_40 = fused(v22_14, asfloat(v24_2), v26_23);
                            { uint2 w = cbv_at(e_0_880, 536u); s0_11 = cb_dword(w, 0u); }
                            s0_12 = s0_11 << (0x5u & 31u);
                            c166 = s0_12 != 0u;
                            heap0_1 = s0_12;
                            { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v27_39, asfloat(v24_2), v7_2), fused(v25_12, asfloat(v24_2), v9_2))), 0.0f); v29_30 = asuint(t.x); }
                            c167 = 0.0f > asfloat(v29_30);
                            v30_27 = 0x7fffffffu & v29_30;
                            v29_31 = (c167) ? v13_20 : v17_21;
                            c168 = 0x0u == (0x20u & v18_12);
                            if (c168) {
                                c169 = 0xffffffffu == v16_12;
                                if (c169) {
                                    v19_15 = (s55_1 + 1.0f);
                                    v19_16 = 0x3f800000u;
                                    c170 = (v19_15 - v28_40) < legacy(asfloat(((c167) ? v15_12 : v21_16)), (v19_15 - asfloat(v30_27)));
                                    if (c170) {
                                        c171 = asfloat(v30_27) < v28_40;
                                        v19_16 = asuint(fused(((c171) ? 0.0f : -1.0f), asfloat(v29_31), 1.0f));
                                    }
                                }
                                if (!c169) {
                                    c172 = abs((fused(v14_17, v23_21, v28_40) - asfloat(v30_27))) < legacy(v14_17, v23_21);
                                    v19_16 = (c172) ? asuint((1.0f - asfloat(v29_31))) : 0x3f800000u;
                                }
                                v20_22 = (v7_2 + v27_39);
                                v29_32 = legacy(v27_39, asfloat(v12_13));
                                v28_43 = (v9_2 + v25_12);
                                v30_28 = legacy(v25_12, asfloat(v12_13));
                                v27_40 = (v26_23 + v22_14);
                                v31_44 = legacy(v22_14, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v29_32, asfloat(v24_2), v20_22), fused(v30_28, asfloat(v24_2), v28_43))), 0.0f); v25_13 = asuint(t.x); }
                                v7_4 = legacy(v23_21, asfloat(v12_13));
                                v9_4 = fused(v31_44, asfloat(v24_2), v27_40);
                                c173 = 0.0f > asfloat(v25_13);
                                v23_22 = 0x7fffffffu & v25_13;
                                v22_15 = (c173) ? v13_20 : v17_21;
                                c174 = 0xffffffffu == v16_12;
                                if (c174) {
                                    v25_14 = (s55_1 + 1.0f);
                                    v32_28 = 0x3f800000u;
                                    c175 = (v25_14 - v9_4) < legacy(asfloat(((c173) ? v15_12 : v21_16)), (v25_14 - asfloat(v23_22)));
                                    if (c175) {
                                        c176 = asfloat(v23_22) < v9_4;
                                        v32_28 = asuint(fused(((c176) ? 0.0f : -1.0f), asfloat(v22_15), 1.0f));
                                    }
                                }
                                if (!c174) {
                                    c177 = abs((fused(v14_17, v7_4, v9_4) - asfloat(v23_22))) < legacy(v14_17, v7_4);
                                    v32_28 = (c177) ? asuint((1.0f - asfloat(v22_15))) : 0x3f800000u;
                                }
                                v22_17 = (v28_43 + v30_28);
                                v26_26 = legacy(v30_28, asfloat(v12_13));
                                v9_7 = (v20_22 + v29_32);
                                v25_17 = legacy(v29_32, asfloat(v12_13));
                                v28_44 = legacy(v7_4, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v25_17, asfloat(v24_2), v9_7), fused(v26_26, asfloat(v24_2), v22_17))), 0.0f); v29_33 = asuint(t.x); }
                                v23_25 = (v27_40 + v31_44);
                                v27_41 = legacy(v31_44, asfloat(v12_13));
                                v19_19 = fused(v27_41, asfloat(v24_2), v23_25);
                                c178 = 0.0f > asfloat(v29_33);
                                v30_29 = 0x7fffffffu & v29_33;
                                v29_34 = (c178) ? v13_20 : v17_21;
                                c179 = 0xffffffffu == v16_12;
                                if (c179) {
                                    v7_5 = (s55_1 + 1.0f);
                                    v7_6 = 0x3f800000u;
                                    c180 = (v7_5 - v19_19) < legacy(asfloat(((c178) ? v15_12 : v21_16)), (v7_5 - asfloat(v30_29)));
                                    if (c180) {
                                        c181 = asfloat(v30_29) < v19_19;
                                        v7_6 = asuint(fused(((c181) ? 0.0f : -1.0f), asfloat(v29_34), 1.0f));
                                    }
                                }
                                if (!c179) {
                                    c182 = abs((fused(v14_17, v28_44, v19_19) - asfloat(v30_29))) < legacy(v14_17, v28_44);
                                    v7_6 = (c182) ? asuint((1.0f - asfloat(v29_34))) : 0x3f800000u;
                                }
                                v29_36 = (v9_7 + v25_17);
                                v30_30 = (v22_17 + v26_26);
                                v25_18 = legacy(v25_17, asfloat(v12_13));
                                v26_27 = legacy(v26_26, asfloat(v12_13));
                                v20_25 = legacy(v28_44, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v25_18, asfloat(v24_2), v29_36), fused(v26_27, asfloat(v24_2), v30_30))), 0.0f); v31_47 = asuint(t.x); }
                                v9_9 = (v23_25 + v27_41);
                                v19_23 = legacy(v27_41, asfloat(v12_13));
                                v22_18 = fused(v19_23, asfloat(v24_2), v9_9);
                                c183 = 0.0f > asfloat(v31_47);
                                v28_45 = 0x7fffffffu & v31_47;
                                v23_26 = (c183) ? v13_20 : v17_21;
                                c184 = 0xffffffffu == v16_12;
                                if (c184) {
                                    v27_42 = (s55_1 + 1.0f);
                                    v27_43 = 0x3f800000u;
                                    c185 = (v27_42 - v22_18) < legacy(asfloat(((c183) ? v15_12 : v21_16)), (v27_42 - asfloat(v28_45)));
                                    if (c185) {
                                        c186 = asfloat(v28_45) < v22_18;
                                        v27_43 = asuint(fused(((c186) ? 0.0f : -1.0f), asfloat(v23_26), 1.0f));
                                    }
                                }
                                if (!c184) {
                                    c187 = abs((fused(v14_17, v20_25, v22_18) - asfloat(v28_45))) < legacy(v14_17, v20_25);
                                    v27_43 = (c187) ? asuint((1.0f - asfloat(v23_26))) : 0x3f800000u;
                                }
                                v22_22 = (v29_36 + v25_18);
                                v23_28 = (v30_30 + v26_27);
                                v25_19 = legacy(v25_18, asfloat(v12_13));
                                v26_28 = legacy(v26_27, asfloat(v12_13));
                                v9_10 = (v9_9 + v19_23);
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v25_19, asfloat(v24_2), v22_22), fused(v26_28, asfloat(v24_2), v23_28))), 0.0f); v29_38 = asuint(t.x); }
                                c188 = 0x0u == (0x10u & v18_12);
                                v18_15 = legacy(v19_23, asfloat(v12_13));
                                v19_24 = legacy(v20_25, asfloat(v12_13));
                                c189 = 0.0f > asfloat(v29_38);
                                v29_39 = 0x7fffffffu & v29_38;
                                v28_48 = fused(v18_15, asfloat(v24_2), v9_10);
                                v20_26 = (c189) ? v13_20 : asuint(legacy(((c188 || c189) ? 1.0f : 0.0f), asfloat(v17_21)));
                                c190 = 0xffffffffu == v16_12;
                                if (c190) {
                                    v27_45 = (s55_1 + 1.0f);
                                    v27_46 = 0x3f800000u;
                                    c191 = (v27_45 - v28_48) < legacy(asfloat(((c189) ? v15_12 : v21_16)), (v27_45 - asfloat(v29_39)));
                                    if (c191) {
                                        c192 = asfloat(v29_39) < v28_48;
                                        v27_46 = asuint(fused(asfloat(v20_26), ((c192) ? 0.0f : -1.0f), 1.0f));
                                    }
                                }
                                if (!c190) {
                                    c193 = abs((fused(v14_17, v19_24, v28_48) - asfloat(v29_39))) < legacy(v14_17, v19_24);
                                    v27_46 = (c193) ? asuint((1.0f - asfloat(v20_26))) : 0x3f800000u;
                                }
                                v20_28 = (v22_22 + v25_19);
                                v22_23 = (v23_28 + v26_28);
                                v23_29 = legacy(v25_19, asfloat(v12_13));
                                v25_20 = legacy(v26_28, asfloat(v12_13));
                                v9_11 = (v9_10 + v18_15);
                                v18_16 = legacy(v18_15, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v23_29, asfloat(v24_2), v20_28), fused(v25_20, asfloat(v24_2), v22_23))), 0.0f); v26_30 = asuint(t.x); }
                                v19_25 = legacy(v19_24, asfloat(v12_13));
                                v27_49 = fused(v18_16, asfloat(v24_2), v9_11);
                                c194 = 0.0f > asfloat(v26_30);
                                v29_40 = 0x7fffffffu & v26_30;
                                v28_54 = (c194) ? v13_20 : asuint(legacy(((c188 || c194) ? 1.0f : 0.0f), asfloat(v17_21)));
                                c195 = 0xffffffffu == v16_12;
                                if (c195) {
                                    v26_31 = (s55_1 + 1.0f);
                                    v26_32 = 0x3f800000u;
                                    c196 = (v26_31 - v27_49) < legacy(asfloat(((c194) ? v15_12 : v21_16)), (v26_31 - asfloat(v29_40)));
                                    if (c196) {
                                        c197 = asfloat(v29_40) < v27_49;
                                        v26_32 = asuint(fused(asfloat(v28_54), ((c197) ? 0.0f : -1.0f), 1.0f));
                                    }
                                }
                                if (!c195) {
                                    c198 = abs((fused(v14_17, v19_25, v27_49) - asfloat(v29_40))) < legacy(v14_17, v19_25);
                                    v26_32 = (c198) ? asuint((1.0f - asfloat(v28_54))) : 0x3f800000u;
                                }
                                v20_29 = (v20_28 + v23_29);
                                v22_24 = (v22_23 + v25_20);
                                v23_30 = legacy(v23_29, asfloat(v12_13));
                                v25_21 = legacy(v25_20, asfloat(v12_13));
                                v9_12 = (v9_11 + v18_16);
                                v18_17 = legacy(v18_16, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v23_30, asfloat(v24_2), v20_29), fused(v25_21, asfloat(v24_2), v22_24))), 0.0f); v28_57 = asuint(t.x); }
                                v19_26 = legacy(v19_25, asfloat(v12_13));
                                c199 = 0.0f > asfloat(v28_57);
                                v29_41 = 0x7fffffffu & v28_57;
                                v27_54 = fused(v18_17, asfloat(v24_2), v9_12);
                                v28_58 = (c199) ? v13_20 : asuint(legacy(((c188 || c199) ? 1.0f : 0.0f), asfloat(v17_21)));
                                c200 = 0xffffffffu == v16_12;
                                if (c200) {
                                    v26_35 = (s55_1 + 1.0f);
                                    v26_36 = 0x3f800000u;
                                    c201 = (v26_35 - v27_54) < legacy(asfloat(((c199) ? v15_12 : v21_16)), (v26_35 - asfloat(v29_41)));
                                    if (c201) {
                                        c202 = asfloat(v29_41) < v27_54;
                                        v26_36 = asuint(fused(asfloat(v28_58), ((c202) ? 0.0f : -1.0f), 1.0f));
                                    }
                                }
                                if (!c200) {
                                    c203 = abs((fused(v14_17, v19_26, v27_54) - asfloat(v29_41))) < legacy(v14_17, v19_26);
                                    v26_36 = (c203) ? asuint((1.0f - asfloat(v28_58))) : 0x3f800000u;
                                }
                                v20_30 = (v20_29 + v23_30);
                                v22_25 = (v22_24 + v25_21);
                                v23_31 = legacy(v23_30, asfloat(v12_13));
                                v25_22 = legacy(v25_21, asfloat(v12_13));
                                v9_13 = (v9_12 + v18_17);
                                v18_18 = legacy(v18_17, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v23_31, asfloat(v24_2), v20_30), fused(v25_22, asfloat(v24_2), v22_25))), 0.0f); v28_61 = asuint(t.x); }
                                v19_27 = legacy(v19_26, asfloat(v12_13));
                                c204 = 0.0f > asfloat(v28_61);
                                v29_42 = 0x7fffffffu & v28_61;
                                v27_59 = fused(v18_18, asfloat(v24_2), v9_13);
                                v28_62 = (c204) ? v13_20 : asuint(legacy(((c188 || c204) ? 1.0f : 0.0f), asfloat(v17_21)));
                                c205 = 0xffffffffu == v16_12;
                                if (c205) {
                                    v26_39 = (s55_1 + 1.0f);
                                    v26_40 = 0x3f800000u;
                                    c206 = (v26_39 - v27_59) < legacy(asfloat(((c204) ? v15_12 : v21_16)), (v26_39 - asfloat(v29_42)));
                                    if (c206) {
                                        c207 = asfloat(v29_42) < v27_59;
                                        v26_40 = asuint(fused(asfloat(v28_62), ((c207) ? 0.0f : -1.0f), 1.0f));
                                    }
                                }
                                if (!c205) {
                                    c208 = abs((fused(v14_17, v19_27, v27_59) - asfloat(v29_42))) < legacy(v14_17, v19_27);
                                    v26_40 = (c208) ? asuint((1.0f - asfloat(v28_62))) : 0x3f800000u;
                                }
                                v20_31 = (v20_30 + v23_31);
                                v22_26 = (v22_25 + v25_22);
                                v23_32 = legacy(v23_31, asfloat(v12_13));
                                v25_23 = legacy(v25_22, asfloat(v12_13));
                                v9_14 = (v9_13 + v18_18);
                                v18_19 = legacy(v18_18, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v23_32, asfloat(v24_2), v20_31), fused(v25_23, asfloat(v24_2), v22_26))), 0.0f); v28_65 = asuint(t.x); }
                                v19_28 = legacy(v19_27, asfloat(v12_13));
                                c209 = 0.0f > asfloat(v28_65);
                                v29_43 = 0x7fffffffu & v28_65;
                                v27_64 = fused(v18_19, asfloat(v24_2), v9_14);
                                v26_43 = (c209) ? v13_20 : asuint(legacy(((c188 || c209) ? 1.0f : 0.0f), asfloat(v17_21)));
                                c210 = 0xffffffffu == v16_12;
                                if (c210) {
                                    v28_66 = (s55_1 + 1.0f);
                                    v28_67 = 0x3f800000u;
                                    c211 = (v28_66 - v27_64) < legacy(asfloat(((c209) ? v15_12 : v21_16)), (v28_66 - asfloat(v29_43)));
                                    if (c211) {
                                        c212 = asfloat(v29_43) < v27_64;
                                        v28_67 = asuint(fused(asfloat(v26_43), ((c212) ? 0.0f : -1.0f), 1.0f));
                                    }
                                }
                                if (!c210) {
                                    c213 = abs((fused(v14_17, v19_28, v27_64) - asfloat(v29_43))) < legacy(v14_17, v19_28);
                                    v28_67 = (c213) ? asuint((1.0f - asfloat(v26_43))) : 0x3f800000u;
                                }
                                v22_27 = (v22_26 + v25_23);
                                v25_24 = legacy(v25_23, asfloat(v12_13));
                                v20_32 = (v20_31 + v23_32);
                                v26_45 = legacy(v23_32, asfloat(v12_13));
                                v28_69 = legacy(v19_28, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v26_45, asfloat(v24_2), v20_32), fused(v25_24, asfloat(v24_2), v22_27))), 0.0f); v29_44 = asuint(t.x); }
                                v23_34 = (v9_14 + v18_19);
                                v27_69 = legacy(v18_19, asfloat(v12_13));
                                v19_29 = fused(v27_69, asfloat(v24_2), v23_34);
                                c214 = 0.0f > asfloat(v29_44);
                                v18_20 = 0x7fffffffu & v29_44;
                                v9_16 = (c214) ? v13_20 : asuint(legacy(((c188 || c214) ? 1.0f : 0.0f), asfloat(v17_21)));
                                c215 = 0xffffffffu == v16_12;
                                if (c215) {
                                    v29_45 = (s55_1 + 1.0f);
                                    v29_46 = 0x3f800000u;
                                    c216 = (v29_45 - v19_29) < legacy(asfloat(((c214) ? v15_12 : v21_16)), (v29_45 - asfloat(v18_20)));
                                    if (c216) {
                                        c217 = asfloat(v18_20) < v19_29;
                                        v29_46 = asuint(fused(asfloat(v9_16), ((c217) ? 0.0f : -1.0f), 1.0f));
                                    }
                                }
                                if (!c215) {
                                    c218 = abs((fused(v14_17, v28_69, v19_29) - asfloat(v18_20))) < legacy(v14_17, v28_69);
                                    v29_46 = (c218) ? asuint((1.0f - asfloat(v9_16))) : 0x3f800000u;
                                }
                                v18_23 = (v20_32 + v26_45);
                                v9_18 = (v22_27 + v25_24);
                                v19_31 = legacy(v25_24, asfloat(v12_13));
                                v20_33 = legacy(v26_45, asfloat(v12_13));
                                v23_35 = (v23_34 + v27_69);
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v20_33, asfloat(v24_2), v18_23), fused(v19_31, asfloat(v24_2), v9_18))), 0.0f); v30_48 = asuint(t.x); }
                                v25_26 = legacy(v27_69, asfloat(v12_13));
                                v26_46 = fused(v25_26, asfloat(v24_2), v23_35);
                                c219 = 0.0f > asfloat(v30_48);
                                v7_16 = legacy(v28_69, asfloat(v12_13));
                                v28_70 = 0x7fffffffu & v30_48;
                                v27_71 = (c219) ? v13_20 : asuint(legacy(((c188 || c219) ? 1.0f : 0.0f), asfloat(v17_21)));
                                c220 = 0xffffffffu == v16_12;
                                if (c220) {
                                    v29_48 = (s55_1 + 1.0f);
                                    v29_49 = 0x3f800000u;
                                    c221 = (v29_48 - v26_46) < legacy(asfloat(((c219) ? v15_12 : v21_16)), (v29_48 - asfloat(v28_70)));
                                    if (c221) {
                                        c222 = asfloat(v28_70) < v26_46;
                                        v29_49 = asuint(fused(asfloat(v27_71), ((c222) ? 0.0f : -1.0f), 1.0f));
                                    }
                                }
                                if (!c220) {
                                    c223 = abs((fused(v14_17, v7_16, v26_46) - asfloat(v28_70))) < legacy(v14_17, v7_16);
                                    v29_49 = (c223) ? asuint((1.0f - asfloat(v27_71))) : 0x3f800000u;
                                }
                                v24_3 = legacy(asfloat(v12_13), asfloat(v24_2));
                                v9_19 = (fused(v24_3, v25_26, v25_26) + v23_35);
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2((fused(v24_3, v20_33, v20_33) + v18_23), (fused(v24_3, v19_31, v19_31) + v9_18))), 0.0f); v18_25 = asuint(t.x); }
                                c224 = 0.0f > asfloat(v18_25);
                                v18_26 = 0x7fffffffu & v18_25;
                                v13_21 = (c224) ? v13_20 : asuint(legacy(((c188 || c224) ? 1.0f : 0.0f), asfloat(v17_21)));
                                c225 = 0xffffffffu == v16_12;
                                if (c225) {
                                    v7_17 = (s55_1 + 1.0f);
                                    v7_18 = 0x3f800000u;
                                    c226 = (v7_17 - v9_19) < legacy(asfloat(((c224) ? v15_12 : v21_16)), (v7_17 - asfloat(v18_26)));
                                    if (c226) {
                                        c227 = asfloat(v18_26) < v9_19;
                                        v7_18 = asuint(fused(asfloat(v13_21), ((c227) ? 0.0f : -1.0f), 1.0f));
                                    }
                                }
                                if (!c225) {
                                    v7_20 = legacy(v7_16, asfloat(v12_13));
                                    c228 = abs((fused(v14_17, v7_20, v9_19) - asfloat(v18_26))) < legacy(v14_17, v7_20);
                                    v7_18 = (c228) ? asuint((1.0f - asfloat(v13_21))) : 0x3f800000u;
                                }
                                v7_22 = legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(asfloat(v32_28), asfloat(v19_16)), asfloat(v7_6)), asfloat(v27_43)), asfloat(v27_46)), asfloat(v26_32)), asfloat(v26_36)), asfloat(v26_40)), asfloat(v28_67)), asfloat(v29_46)), asfloat(v29_49)), asfloat(v7_18));
                            }
                            if (!c168) {
                                c229 = 0xffffffffu == v16_12;
                                if (c229) {
                                    v18_27 = (s55_1 + 1.0f);
                                    v18_28 = 0x3f800000u;
                                    c230 = (v18_27 - v28_40) < legacy(asfloat(((c167) ? v15_12 : v21_16)), (v18_27 - asfloat(v30_27)));
                                    if (c230) {
                                        c231 = asfloat(v30_27) < v28_40;
                                        v18_28 = asuint(fused(((c231) ? 0.0f : -1.0f), asfloat(v29_31), 1.0f));
                                    }
                                }
                                if (!c229) {
                                    c232 = abs((fused(v14_17, v23_21, v28_40) - asfloat(v30_27))) < legacy(v14_17, v23_21);
                                    v18_28 = (c232) ? asuint((1.0f - asfloat(v29_31))) : 0x3f800000u;
                                }
                                v28_73 = (v7_2 + v27_39);
                                v27_73 = legacy(v27_39, asfloat(v12_13));
                                v29_52 = (v9_2 + v25_12);
                                v30_51 = legacy(v25_12, asfloat(v12_13));
                                v25_28 = (v26_23 + v22_14);
                                v31_59 = legacy(v22_14, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v27_73, asfloat(v24_2), v28_73), fused(v30_51, asfloat(v24_2), v29_52))), 0.0f); v9_23 = asuint(t.x); }
                                v7_24 = legacy(v23_21, asfloat(v12_13));
                                v22_32 = fused(v31_59, asfloat(v24_2), v25_28);
                                c233 = 0.0f > asfloat(v9_23);
                                v23_36 = 0x7fffffffu & v9_23;
                                v9_24 = (c233) ? v13_20 : v17_21;
                                c234 = 0xffffffffu == v16_12;
                                if (c234) {
                                    v26_50 = (s55_1 + 1.0f);
                                    v32_40 = 0x3f800000u;
                                    c235 = (v26_50 - v22_32) < legacy(asfloat(((c233) ? v15_12 : v21_16)), (v26_50 - asfloat(v23_36)));
                                    if (c235) {
                                        c236 = asfloat(v23_36) < v22_32;
                                        v32_40 = asuint(fused(((c236) ? 0.0f : -1.0f), asfloat(v9_24), 1.0f));
                                    }
                                }
                                if (!c234) {
                                    c237 = abs((fused(v14_17, v7_24, v22_32) - asfloat(v23_36))) < legacy(v14_17, v7_24);
                                    v32_40 = (c237) ? asuint((1.0f - asfloat(v9_24))) : 0x3f800000u;
                                }
                                v9_26 = (v28_73 + v27_73);
                                v22_35 = (v29_52 + v30_51);
                                v26_53 = legacy(v27_73, asfloat(v12_13));
                                v28_74 = legacy(v30_51, asfloat(v12_13));
                                v29_53 = legacy(v31_59, asfloat(v12_13));
                                v30_52 = legacy(v7_24, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v26_53, asfloat(v24_2), v9_26), fused(v28_74, asfloat(v24_2), v22_35))), 0.0f); v33_31 = asuint(t.x); }
                                v23_39 = (v25_28 + v31_59);
                                v27_75 = fused(v29_53, asfloat(v24_2), v23_39);
                                c238 = 0.0f > asfloat(v33_31);
                                v18_31 = 0x7fffffffu & v33_31;
                                v7_25 = (c238) ? v13_20 : v17_21;
                                c239 = 0xffffffffu == v16_12;
                                if (c239) {
                                    v31_60 = (s55_1 + 1.0f);
                                    v31_61 = 0x3f800000u;
                                    c240 = (v31_60 - v27_75) < legacy(asfloat(((c238) ? v15_12 : v21_16)), (v31_60 - asfloat(v18_31)));
                                    if (c240) {
                                        c241 = asfloat(v18_31) < v27_75;
                                        v31_61 = asuint(fused(((c241) ? 0.0f : -1.0f), asfloat(v7_25), 1.0f));
                                    }
                                }
                                if (!c239) {
                                    c242 = abs((fused(v14_17, v30_52, v27_75) - asfloat(v18_31))) < legacy(v14_17, v30_52);
                                    v31_61 = (c242) ? asuint((1.0f - asfloat(v7_25))) : 0x3f800000u;
                                }
                                v7_27 = (v9_26 + v26_53);
                                v27_77 = (v22_35 + v28_74);
                                v9_27 = legacy(v26_53, asfloat(v12_13));
                                v18_34 = legacy(v28_74, asfloat(v12_13));
                                v25_30 = legacy(v30_52, asfloat(v12_13));
                                { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v9_27, asfloat(v24_2), v7_27), fused(v18_34, asfloat(v24_2), v27_77))), 0.0f); v26_55 = asuint(t.x); }
                                v22_37 = (v23_39 + v29_53);
                                v23_40 = legacy(v29_53, asfloat(v12_13));
                                v31_63 = fused(v23_40, asfloat(v24_2), v22_37);
                                c243 = 0.0f > asfloat(v26_55);
                                v30_53 = 0x7fffffffu & v26_55;
                                v26_56 = (c243) ? v13_20 : v17_21;
                                c244 = 0xffffffffu == v16_12;
                                if (c244) {
                                    v29_54 = (s55_1 + 1.0f);
                                    v29_55 = 0x3f800000u;
                                    c245 = (v29_54 - v31_63) < legacy(asfloat(((c243) ? v15_12 : v21_16)), (v29_54 - asfloat(v30_53)));
                                    if (c245) {
                                        c246 = asfloat(v30_53) < v31_63;
                                        v29_55 = asuint(fused(((c246) ? 0.0f : -1.0f), asfloat(v26_56), 1.0f));
                                    }
                                }
                                if (!c244) {
                                    c247 = abs((fused(v14_17, v25_30, v31_63) - asfloat(v30_53))) < legacy(v14_17, v25_30);
                                    v29_55 = (c247) ? asuint((1.0f - asfloat(v26_56))) : 0x3f800000u;
                                }
                                v26_58 = (v7_27 + v9_27);
                                v27_78 = (v27_77 + v18_34);
                                { float4 t = tex(e_0_540).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(tex(e_0_540), float2(fused((legacy(v20_17, v32_25) - v26_58), asfloat(v24_2), v26_58), fused((legacy(v34_4, v32_25) - v27_78), asfloat(v24_2), v27_78))), 0.0f); v7_29 = t.x; }
                                c248 = 0.0f > v7_29;
                                v7_22 = legacy(legacy(legacy(asfloat(v32_40), asfloat(v18_28)), asfloat(v31_61)), asfloat(v29_55));
                            }
                        }
                    }
                }
            }
        }
    }
    if (c0 && (c1 && (c72 && (c73 && (c74 && (c139 && ((c151 ? (!c168 && c248) : (c152 && (!c168 && c248)))))))))) wave_flags[0u * 4u + (gi >> 6u)] = 1u;
    GroupMemoryBarrierWithGroupSync();
    bool wave_any0 = wave_flags[0u * 4u + (gi >> 6u)] != 0u;
    if (c0 && (c1 && (c72 && (c73 && (c74 && (c139 && ((c151 ? !c168 : (c152 && !c168))))))))) {
        if (wave_any0) {
            v29_58 = (asfloat(v12_13) * v9_27);
            v28_76 = (asfloat(v12_13) * v18_34);
            v20_36 = (v22_37 + v23_40);
            v22_38 = (asfloat(v12_13) * v23_40);
            v9_28 = (asfloat(v12_13) * v25_30);
            { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v29_58, asfloat(v24_2), v26_58), fused(v28_76, asfloat(v24_2), v27_78))), 0.0f); v18_36 = asuint(t.x); }
            c249 = 0.0f > asfloat(v18_36);
            v23_41 = 0x7fffffffu & v18_36;
            v19_40 = fused(v22_38, asfloat(v24_2), v20_36);
            v18_37 = (c249) ? v13_20 : asuint(legacy(((c249) ? 1.0f : 0.0f), asfloat(v17_21)));
            c250 = 0xffffffffu == v16_12;
            if (c250) {
                v25_31 = (s55_1 + 1.0f);
                v30_57 = 0x3f800000u;
                c251 = (v25_31 - v19_40) < legacy(asfloat(((c249) ? v15_12 : v21_16)), (v25_31 - asfloat(v23_41)));
                if (c251) {
                    c252 = asfloat(v23_41) < v19_40;
                    v30_57 = asuint(fused(asfloat(v18_37), ((c252) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c250) {
                c253 = abs((fused(v9_28, v14_17, v19_40) - asfloat(v23_41))) < legacy(v9_28, v14_17);
                v30_57 = (c253) ? asuint((1.0f - asfloat(v18_37))) : 0x3f800000u;
            }
            v18_39 = (v26_58 + v29_58);
            v25_34 = (asfloat(v12_13) * v29_58);
            v19_44 = (v27_78 + v28_76);
            v23_42 = (asfloat(v12_13) * v28_76);
            v20_37 = (v20_36 + v22_38);
            v22_39 = (asfloat(v12_13) * v22_38);
            v7_30 = legacy(asfloat(v30_57), v7_22);
            { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v25_34, asfloat(v24_2), v18_39), fused(v23_42, asfloat(v24_2), v19_44))), 0.0f); v26_60 = asuint(t.x); }
            v9_29 = (asfloat(v12_13) * v9_28);
            v29_59 = fused(v22_39, asfloat(v24_2), v20_37);
            c254 = 0.0f > asfloat(v26_60);
            v28_77 = 0x7fffffffu & v26_60;
            v27_82 = (c254) ? v13_20 : asuint(legacy(((c254) ? 1.0f : 0.0f), asfloat(v17_21)));
            c255 = 0xffffffffu == v16_12;
            if (c255) {
                v26_61 = (s55_1 + 1.0f);
                v26_62 = 0x3f800000u;
                c256 = (v26_61 - v29_59) < legacy(asfloat(((c254) ? v15_12 : v21_16)), (v26_61 - asfloat(v28_77)));
                if (c256) {
                    c257 = asfloat(v28_77) < v29_59;
                    v26_62 = asuint(fused(asfloat(v27_82), ((c257) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c255) {
                c258 = abs((fused(v9_29, v14_17, v29_59) - asfloat(v28_77))) < legacy(v9_29, v14_17);
                v26_62 = (c258) ? asuint((1.0f - asfloat(v27_82))) : 0x3f800000u;
            }
            v18_40 = (v18_39 + v25_34);
            v19_45 = (v19_44 + v23_42);
            v25_35 = (asfloat(v12_13) * v25_34);
            v23_43 = (asfloat(v12_13) * v23_42);
            v20_38 = (v20_37 + v22_39);
            v22_40 = (asfloat(v12_13) * v22_39);
            { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v25_35, asfloat(v24_2), v18_40), fused(v23_43, asfloat(v24_2), v19_45))), 0.0f); v27_85 = asuint(t.x); }
            v9_30 = (asfloat(v12_13) * v9_29);
            c259 = 0.0f > asfloat(v27_85);
            v29_61 = 0x7fffffffu & v27_85;
            v28_81 = fused(v22_40, asfloat(v24_2), v20_38);
            v27_86 = (c259) ? v13_20 : asuint(legacy(((c259) ? 1.0f : 0.0f), asfloat(v17_21)));
            c260 = 0xffffffffu == v16_12;
            if (c260) {
                v26_65 = (s55_1 + 1.0f);
                v26_66 = 0x3f800000u;
                c261 = (v26_65 - v28_81) < legacy(asfloat(((c259) ? v15_12 : v21_16)), (v26_65 - asfloat(v29_61)));
                if (c261) {
                    c262 = asfloat(v29_61) < v28_81;
                    v26_66 = asuint(fused(asfloat(v27_86), ((c262) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c260) {
                c263 = abs((fused(v9_30, v14_17, v28_81) - asfloat(v29_61))) < legacy(v9_30, v14_17);
                v26_66 = (c263) ? asuint((1.0f - asfloat(v27_86))) : 0x3f800000u;
            }
            v18_41 = (v18_40 + v25_35);
            v19_46 = (v19_45 + v23_43);
            v25_36 = (asfloat(v12_13) * v25_35);
            v23_44 = (asfloat(v12_13) * v23_43);
            v20_39 = (v20_38 + v22_40);
            v22_41 = (asfloat(v12_13) * v22_40);
            { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v25_36, asfloat(v24_2), v18_41), fused(v23_44, asfloat(v24_2), v19_46))), 0.0f); v27_89 = asuint(t.x); }
            v9_31 = (asfloat(v12_13) * v9_30);
            v29_62 = fused(v22_41, asfloat(v24_2), v20_39);
            c264 = 0.0f > asfloat(v27_89);
            v28_86 = 0x7fffffffu & v27_89;
            v27_90 = (c264) ? v13_20 : asuint(legacy(((c264) ? 1.0f : 0.0f), asfloat(v17_21)));
            c265 = 0xffffffffu == v16_12;
            if (c265) {
                v26_69 = (s55_1 + 1.0f);
                v26_70 = 0x3f800000u;
                c266 = (v26_69 - v29_62) < legacy(asfloat(((c264) ? v15_12 : v21_16)), (v26_69 - asfloat(v28_86)));
                if (c266) {
                    c267 = asfloat(v28_86) < v29_62;
                    v26_70 = asuint(fused(asfloat(v27_90), ((c267) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c265) {
                c268 = abs((fused(v9_31, v14_17, v29_62) - asfloat(v28_86))) < legacy(v9_31, v14_17);
                v26_70 = (c268) ? asuint((1.0f - asfloat(v27_90))) : 0x3f800000u;
            }
            v18_42 = (v18_41 + v25_36);
            v19_47 = (v19_46 + v23_44);
            v25_37 = (asfloat(v12_13) * v25_36);
            v23_45 = (asfloat(v12_13) * v23_44);
            v20_40 = (v20_39 + v22_41);
            v22_42 = (asfloat(v12_13) * v22_41);
            { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v25_37, asfloat(v24_2), v18_42), fused(v23_45, asfloat(v24_2), v19_47))), 0.0f); v27_93 = asuint(t.x); }
            v9_32 = (asfloat(v12_13) * v9_31);
            c269 = 0.0f > asfloat(v27_93);
            v29_64 = 0x7fffffffu & v27_93;
            v28_90 = fused(v22_42, asfloat(v24_2), v20_40);
            v27_94 = (c269) ? v13_20 : asuint(legacy(((c269) ? 1.0f : 0.0f), asfloat(v17_21)));
            c270 = 0xffffffffu == v16_12;
            if (c270) {
                v26_73 = (s55_1 + 1.0f);
                v26_74 = 0x3f800000u;
                c271 = (v26_73 - v28_90) < legacy(asfloat(((c269) ? v15_12 : v21_16)), (v26_73 - asfloat(v29_64)));
                if (c271) {
                    c272 = asfloat(v29_64) < v28_90;
                    v26_74 = asuint(fused(asfloat(v27_94), ((c272) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c270) {
                c273 = abs((fused(v9_32, v14_17, v28_90) - asfloat(v29_64))) < legacy(v9_32, v14_17);
                v26_74 = (c273) ? asuint((1.0f - asfloat(v27_94))) : 0x3f800000u;
            }
            v18_43 = (v18_42 + v25_37);
            v19_48 = (v19_47 + v23_45);
            v25_38 = (asfloat(v12_13) * v25_37);
            v23_46 = (asfloat(v12_13) * v23_45);
            v20_41 = (v20_40 + v22_42);
            v22_43 = (asfloat(v12_13) * v22_42);
            { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v25_38, asfloat(v24_2), v18_43), fused(v23_46, asfloat(v24_2), v19_48))), 0.0f); v27_97 = asuint(t.x); }
            v9_33 = (asfloat(v12_13) * v9_32);
            v29_65 = fused(v22_43, asfloat(v24_2), v20_41);
            c274 = 0.0f > asfloat(v27_97);
            v28_95 = 0x7fffffffu & v27_97;
            v26_77 = (c274) ? v13_20 : asuint(legacy(((c274) ? 1.0f : 0.0f), asfloat(v17_21)));
            c275 = 0xffffffffu == v16_12;
            if (c275) {
                v27_98 = (s55_1 + 1.0f);
                v27_99 = 0x3f800000u;
                c276 = (v27_98 - v29_65) < legacy(asfloat(((c274) ? v15_12 : v21_16)), (v27_98 - asfloat(v28_95)));
                if (c276) {
                    c277 = asfloat(v28_95) < v29_65;
                    v27_99 = asuint(fused(asfloat(v26_77), ((c277) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c275) {
                c278 = abs((fused(v9_33, v14_17, v29_65) - asfloat(v28_95))) < legacy(v9_33, v14_17);
                v27_99 = (c278) ? asuint((1.0f - asfloat(v26_77))) : 0x3f800000u;
            }
            v26_79 = (v18_43 + v25_38);
            v19_49 = (v19_48 + v23_46);
            v25_39 = (asfloat(v12_13) * v25_38);
            v23_47 = (asfloat(v12_13) * v23_46);
            v20_42 = (v20_41 + v22_43);
            v22_44 = (asfloat(v12_13) * v22_43);
            { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused(v25_39, asfloat(v24_2), v26_79), fused(v23_47, asfloat(v24_2), v19_49))), 0.0f); v28_98 = asuint(t.x); }
            c279 = 0.0f > asfloat(v28_98);
            v29_67 = 0x7fffffffu & v28_98;
            v7_35 = (asfloat(v12_13) * v9_33);
            v27_102 = fused(v22_44, asfloat(v24_2), v20_42);
            v28_99 = (c279) ? v13_20 : asuint(legacy(((c279) ? 1.0f : 0.0f), asfloat(v17_21)));
            c280 = 0xffffffffu == v16_12;
            if (c280) {
                v9_34 = (s55_1 + 1.0f);
                v9_35 = 0x3f800000u;
                c281 = (v9_34 - v27_102) < legacy(asfloat(((c279) ? v15_12 : v21_16)), (v9_34 - asfloat(v29_67)));
                if (c281) {
                    c282 = asfloat(v29_67) < v27_102;
                    v9_35 = asuint(fused(asfloat(v28_99), ((c282) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c280) {
                c283 = abs((fused(v7_35, v14_17, v27_102) - asfloat(v29_67))) < legacy(v7_35, v14_17);
                v9_35 = (c283) ? asuint((1.0f - asfloat(v28_99))) : 0x3f800000u;
            }
            { float4 t = heap_tex(heap0_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap0_1), float2(fused((asfloat(v12_13) * v25_39), asfloat(v24_2), (v26_79 + v25_39)), fused((asfloat(v12_13) * v23_47), asfloat(v24_2), (v19_49 + v23_47)))), 0.0f); v23_49 = asuint(t.x); }
            v19_53 = fused((asfloat(v12_13) * v22_44), asfloat(v24_2), (v20_42 + v22_44));
            c284 = 0.0f > asfloat(v23_49);
            v17_23 = 0x7fffffffu & v23_49;
            v13_22 = (c284) ? v13_20 : asuint(legacy(((c284) ? 1.0f : 0.0f), asfloat(v17_21)));
            c285 = 0xffffffffu == v16_12;
            if (c285) {
                v18_47 = (s55_1 + 1.0f);
                v7_36 = 0x3f800000u;
                c286 = (v18_47 - v19_53) < legacy(asfloat(((c284) ? v15_12 : v21_16)), (v18_47 - asfloat(v17_23)));
                if (c286) {
                    c287 = asfloat(v17_23) < v19_53;
                    v7_36 = asuint(fused(asfloat(v13_22), ((c287) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c285) {
                v21_17 = (asfloat(v12_13) * v7_35);
                c288 = abs((fused(v21_17, v14_17, v19_53) - asfloat(v17_23))) < legacy(v21_17, v14_17);
                v7_36 = (c288) ? asuint((1.0f - asfloat(v13_22))) : 0x3f800000u;
            }
            v7_22 = legacy(asfloat(v7_36), legacy(asfloat(v9_35), legacy(asfloat(v27_99), legacy(asfloat(v26_74), legacy(asfloat(v26_70), legacy(asfloat(v26_66), legacy(asfloat(v26_62), v7_30)))))));
        }
    }
    if (c0 && (c1 && (c72 && (c73 && (c74 && (c139 && (c151 || c152))))))) {
        v9_40 = fused((-1.0f + v7_22), v10_8, 1.0f);
        v8_37 = asuint(legacy(saturate(fused((v7_22 - v9_40), saturate(legacy(asfloat(v11_15), asfloat(v2_7))), v9_40)), asfloat(v8_37)));
    }
    if (c0 && (c1 && (c72 && (c73 && c74)))) {
        { uint2 w = cbv_at(e_1_120, 88u); s0_29 = asfloat(cb_dword(w, 0u)); }
        v8_30 = asuint(fused(s0_29, (1.0f - asfloat(v8_37)), asfloat(v8_37)));
        v3_29 = asuint(fused(s0_29, (1.0f - asfloat(v3_54)), asfloat(v3_54)));
        v4_24 = asuint(fused(s0_29, (1.0f - asfloat(v4_47)), asfloat(v4_47)));
        v5_12 = asuint(fused(s0_29, (1.0f - asfloat(v5_26)), asfloat(v5_26)));
    }
    if (c0 && (c1 && (c72 && !c73))) {
        c289 = 0.0f == asfloat(v36_4);
        v8_38 = 1.0f;
        { float4 t = tex(e_0_4a0).Load(int3(uint2(v22_1, v21_1), 0)); v3_62 = t.x; }
        { uint2 w = raw_const(e_1_80, sh_1_80, 8u); s8_16 = asfloat(view_dword(w, 0u)); }
        { uint2 w = cbv_at(e_1_120, 280u); s20_13 = cb_dword(w, 0u); }
        { uint2 w = cbv_at(e_1_120, 48u); s48_1 = asfloat(cb_dword(w, 0u)); s49_1 = asfloat(cb_dword(w, 1u)); s50_1 = asfloat(cb_dword(w, 2u)); s51_1 = asfloat(cb_dword(w, 3u)); }
        c290 = 0x1u == (0x1u & (v17_3 >> (0x6u & 31u)));
        s2_29 = s20_13 >> (0x1u & 31u);
        c291 = s2_29 != 0u;
        s2_30 = 0x1u & s2_29;
        c292 = s2_30 != 0u;
        c293 = s2_30 == 0x1u;
        v34_7 = (c289 && c290) ? asuint(legacy(s8_16, (1.0f / (v34_1 - v3_62)))) : v2_7;
        v39_23 = fused(asfloat(v34_7), v28_1, s48_1);
        v40_40 = fused(asfloat(v34_7), v25_1, s49_1);
        v41_37 = fused(asfloat(v34_7), v26_1, s50_1);
        if (!c5) {
            v3_66 = 0x0u;
            v37_22 = 1.0f;
            { uint2 w = raw_const(e_0_120, sh_0_120, 580u); s16_26 = asfloat(view_dword(w, 0u)); s17_22 = asfloat(view_dword(w, 1u)); }
            { uint2 w = cbv_at(e_1_e0, 528u); s8_17 = asfloat(cb_dword(w, 0u)); s9_7 = asfloat(cb_dword(w, 1u)); s10_7 = asfloat(cb_dword(w, 2u)); s11_6 = asfloat(cb_dword(w, 3u)); s12_8 = asfloat(cb_dword(w, 4u)); s13_8 = asfloat(cb_dword(w, 5u)); s14_8 = asfloat(cb_dword(w, 6u)); s15_15 = asfloat(cb_dword(w, 7u)); }
            { uint2 w = cbv_at(e_1_e0, 560u); s0_30 = asfloat(cb_dword(w, 0u)); s1_25 = asfloat(cb_dword(w, 1u)); s2_31 = asfloat(cb_dword(w, 2u)); s3_26 = asfloat(cb_dword(w, 3u)); }
            v8_39 = (s11_6 + fused(s10_7, v41_37, fused(s9_7, v40_40, legacy(s8_17, v39_23))));
            v36_59 = (s15_15 + fused(s14_8, v41_37, fused(s13_8, v40_40, legacy(s12_8, v39_23))));
            v4_53 = asuint(fused(v8_39, 2.0f, -1.0f));
            v5_30 = asuint(fused(v36_59, 2.0f, -1.0f));
            c294 = abs(asfloat(v4_53)) <= 1.0f;
            c295 = abs(asfloat(v5_30)) <= 1.0f;
            v4_54 = v3_66;
            v5_31 = v3_66;
            if (c294 && c295) {
                { float4 t = tex(e_0_4e0).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(v8_39, v36_59), 1.0f); v3_66 = asuint(t.x); v4_54 = asuint(t.y); v5_31 = asuint(t.z); }
                v37_22 = saturate(legacy(10.0f, (-0.9f + vmax(asfloat((0x7fffffffu & v4_53)), asfloat((0x7fffffffu & v5_30))))));
            }
            v8_42 = saturate((exp2(legacy(-1.442695f, vmin(asfloat(v5_31), max_zero(fused(asfloat(v4_54), (s3_26 + fused(s2_31, v41_37, fused(s1_25, v40_40, legacy(s0_30, v39_23)))), (-asfloat(v3_66))))))) + s17_22));
            v8_38 = fused((s16_26 - v8_42), v37_22, v8_42);
        }
        s74_1 = s20_13 & 0x2u;
        c296 = s74_1 != 0u;
        v36_60 = uint(int(v24_1));
        v37_23 = uint(int(v29_1));
        v4_55 = 0x0u;
        v6_44 = legacy(asfloat(v34_7), v31_3);
        c297 = 0.0f < asfloat(v38_2);
        c298 = 0x0u == v23_18;
        v38_24 = legacy(asfloat(v34_7), v32_3);
        v32_51 = legacy(asfloat(v34_7), v33_3);
        { uint2 w = raw_const(e_0_140, sh_0_140, 1520u); s50_2 = view_dword(w, 0u); }
        { float4 t = tex_array(e_0_5e0).Load(int4(uint3((0x3fu & v36_60), (0x3fu & v37_23), v4_55), 0)); v3_75 = t.x; }
        s2_33 = s50_2 & 0x3fu;
        c299 = s2_33 != 0u;
        { uint2 w = cbv_at(e_1_e0, 136u); s48_2 = cb_dword(w, 0u); s49_2 = asfloat(cb_dword(w, 1u)); }
        { uint2 w = cbv_at(e_1_e0, 452u); s2_34 = cb_dword(w, 0u); }
        c300 = s2_34 != 0x0u;
        c301 = s48_2 != 0x0u;
        v24_4 = asuint(fract_(fused(0.618034f, float(s2_33 & 0xffu), v3_75)));
        v3_78 = (asfloat(v24_4) - trunc(asfloat(v24_4)));
        v29_68 = sin_turns(v3_78);
        v31_73 = cos_turns(v3_78);
        v3_79 = v4_55;
        if (c297 && c298) {
            { uint2 w = raw_at(e_0_260, sh_0_260, v30_1 * STRIDE_0_260 + 12u); v3_80 = view_dword(w, 0u); }
            { uint2 w = raw_at(e_0_60, sh_0_60, (v3_80 >> (0x10u & 31u)) * STRIDE_0_60 + 24u); v3_82 = view_dword(w, 0u); }
            v3_79 = bfe_u32(v3_82, 0x14u, 0x1u);
            c302 = 0x200000u == (0x300000u & v3_82);
            v4_55 = (c302) ? 0x1u : 0x0u;
        }
        c303 = 0x0u != v3_79;
        v30_75 = 0x0u;
        v3_83 = 0x3f800000u;
        { uint2 w = cbv_at(e_1_e0, 60u); s8_18 = cb_dword(w, 0u); }
        c304 = s8_18 != 0x0u;
        if (c304) {
            c305 = 0x6u != v27_1;
            { s12_9 = asfloat(c_1_e0_80_0); s13_9 = asfloat(c_1_e0_80_1); s14_9 = asfloat(c_1_e0_80_2); s15_16 = asfloat(c_1_e0_80_3); s16_27 = c_1_e0_80_4; s17_23 = asfloat(c_1_e0_80_5); s18_23 = asfloat(c_1_e0_80_6); s19_21 = asfloat(c_1_e0_80_7); }
            { uint2 w = cbv_at(e_1_e0, 336u); s52_3 = asfloat(cb_dword(w, 0u)); s53_3 = asfloat(cb_dword(w, 1u)); s54_3 = asfloat(cb_dword(w, 2u)); s55_2 = asfloat(cb_dword(w, 3u)); }
            c306 = 0x0u != v4_55;
            v4_57 = legacy(s88_2, 0.5f);
            v3_86 = fused((-s71_1), asfloat(v24_4), 0.5f);
            v55_3 = legacy(0.25f, s55_2);
            { uint2 w = cbv_at(e_1_e0, 144u); s16_28 = asfloat(cb_dword(w, 0u)); s17_24 = asfloat(cb_dword(w, 1u)); s18_24 = asfloat(cb_dword(w, 2u)); s19_22 = asfloat(cb_dword(w, 3u)); s20_14 = asfloat(cb_dword(w, 4u)); s21_11 = asfloat(cb_dword(w, 5u)); s22_11 = asfloat(cb_dword(w, 6u)); s23_11 = asfloat(cb_dword(w, 7u)); s24_4 = asfloat(cb_dword(w, 8u)); s25_4 = asfloat(cb_dword(w, 9u)); s26_4 = asfloat(cb_dword(w, 10u)); s27_4 = asfloat(cb_dword(w, 11u)); s28_5 = asfloat(cb_dword(w, 12u)); s29_5 = asfloat(cb_dword(w, 13u)); s30_5 = asfloat(cb_dword(w, 14u)); s31_5 = asfloat(cb_dword(w, 15u)); }
            { uint2 w = cbv_at(e_1_e0, 208u); s32_5 = asfloat(cb_dword(w, 0u)); s33_5 = asfloat(cb_dword(w, 1u)); s34_4 = asfloat(cb_dword(w, 2u)); s35_5 = asfloat(cb_dword(w, 3u)); s36_2 = asfloat(cb_dword(w, 4u)); s37_2 = asfloat(cb_dword(w, 5u)); s38_2 = asfloat(cb_dword(w, 6u)); s39_2 = asfloat(cb_dword(w, 7u)); s40_3 = asfloat(cb_dword(w, 8u)); s41_3 = asfloat(cb_dword(w, 9u)); s42_4 = asfloat(cb_dword(w, 10u)); s43_3 = asfloat(cb_dword(w, 11u)); s44_3 = asfloat(cb_dword(w, 12u)); s45_3 = asfloat(cb_dword(w, 13u)); s46_3 = cb_dword(w, 14u); s47_3 = asfloat(cb_dword(w, 15u)); }
            v25_42 = asuint(fused(s16_28, v6_44, s32_5));
            v27_105 = asuint(fused(s17_24, v38_24, s33_5));
            v28_101 = asuint(fused(s18_24, v32_51, s34_4));
            v3_87 = max(abs(asfloat(v25_42)), abs(asfloat(v27_105)));
            if (c300) {
                v3_87 = vmax(legacy(5.00000048f, max_zero((-0.4f + abs((-0.5f + asfloat(v28_101)))))), v3_87);
            }
            v46_18 = 0x8u;
            c307 = v3_87 < fused(asfloat(s16_27), (-s54_3), v3_86);
            if (c307) {
                v4_60 = 0xffffffffu;
                { uint2 w = raw_const(e_0_140, sh_0_140, 1324u); s8_19 = view_dword(w, 0u); }
                c308 = s8_19 != 0x3f800000u;
                if (c308) {
                    v4_63 = (uint(s64_1) * v37_23) + v36_60;
                    { uint2 w = raw_at(e_0_220, sh_0_220, (v4_63 >> (0x5u & 31u)) * STRIDE_0_220 + 0u); v35_56 = view_dword(w, 0u); }
                    c309 = 0x0u != ((0x1u << (v4_63 & 31u)) & v35_56);
                    v4_60 = (c309) ? 0xffffffffu : 0x0u;
                }
                c310 = 0xffffffffu == v4_60;
                v46_18 = (c310) ? 0x9u : 0x8u;
            }
            v35_57 = asuint(fused(s20_14, v6_44, s36_2));
            v42_80 = asuint(fused(s21_11, v38_24, s37_2));
            v43_69 = asuint(fused(s22_11, v32_51, s38_2));
            v4_66 = max(abs(asfloat(v35_57)), abs(asfloat(v42_80)));
            if (c300) {
                v4_66 = vmax(legacy(5.00000048f, max_zero((-0.4f + abs((-0.5f + asfloat(v43_69)))))), v4_66);
            }
            v44_48 = asuint(fused(s25_4, v38_24, s41_3));
            v45_19 = asuint(fused(s24_4, v6_44, s40_3));
            c311 = v4_66 < fused(s17_23, (-s54_3), v3_86);
            v5_39 = max(abs(asfloat(v45_19)), abs(asfloat(v44_48)));
            v50_11 = (c311) ? (0x2u | v46_18) : v46_18;
            v46_19 = asuint(fused(s26_4, v32_51, s42_4));
            if (c300) {
                v5_39 = vmax(legacy(5.00000048f, max_zero((-0.4f + abs((-0.5f + asfloat(v46_19)))))), v5_39);
            }
            v48_9 = asuint(fused(s29_5, v38_24, s45_3));
            v49_5 = asuint(fused(s28_5, v6_44, s44_3));
            c312 = v5_39 < fused(s18_23, (-s54_3), v3_86);
            v47_23 = asuint(fused(s30_5, v32_51, asfloat(s46_3)));
            v6_45 = max(abs(asfloat(v49_5)), abs(asfloat(v48_9)));
            if (c300) {
                v6_45 = vmax(legacy(5.00000048f, max_zero((-0.4f + abs((-0.5f + asfloat(v47_23)))))), v6_45);
            }
            v32_56 = firstbitlow(((c312) ? (0x4u | v50_11) : v50_11));
            c313 = 0x1u == v32_56;
            c314 = 0x2u == v32_56;
            v50_12 = float(int(v32_56));
            c315 = 0x3u == v32_56;
            { s32_6 = asfloat(c_1_0_272_0); s33_6 = asfloat(c_1_0_272_1); s34_5 = asfloat(c_1_0_272_2); s35_6 = asfloat(c_1_0_272_3); }
            { uint2 w = cbv_at_index(e_1_e0, (0x9u + v32_56) * STRIDE_1_e0 + 8u); v33_37 = asfloat(cb_dword(w, 0u)); }
            { uint2 w = cbv_at(e_1_e0, 272u); s20_15 = cb_dword(w, 0u); s21_12 = cb_dword(w, 1u); s22_12 = cb_dword(w, 2u); s23_12 = cb_dword(w, 3u); s24_5 = cb_dword(w, 4u); s25_5 = cb_dword(w, 5u); s26_5 = cb_dword(w, 6u); s27_5 = cb_dword(w, 7u); }
            { uint2 w = cbv_at(e_1_120, 292u); s35_7 = cb_dword(w, 0u); }
            { uint2 w = cbv_at(e_1_e0, 304u); s28_6 = cb_dword(w, 0u); s29_6 = cb_dword(w, 1u); s30_6 = cb_dword(w, 2u); s31_6 = cb_dword(w, 3u); }
            c316 = 0x0u == v32_56;
            v38_27 = v24_4;
            v25_46 = asuint((0.5f + asfloat(((c315) ? v49_5 : ((c314) ? v45_19 : ((c313) ? v35_57 : v25_42))))));
            c317 = s35_7 != 0x0u;
            v28_105 = fused(s34_5, asfloat(v10_5), fused(s32_6, asfloat(v11_11), legacy(s33_6, asfloat(v12_9))));
            v26_84 = asuint(legacy(0.25f, ((0.5f + v50_12) + asfloat(((c315) ? v48_9 : ((c314) ? v44_48 : ((c313) ? v42_80 : v27_105)))))));
            v32_60 = (c315) ? s23_12 : ((c314) ? s22_12 : ((c313) ? s21_12 : s20_15));
            c318 = 0.0f < v28_105;
            v42_86 = v32_60;
            if (c306 && (c316 && c318)) {
                v28_107 = fused(7.0f, (1.0f - abs(v28_105)), 2.0f);
                v38_27 = asuint((v28_107 + asfloat(v24_4)));
                v42_86 = asuint(legacy(v28_107, asfloat(v32_60)));
            }
            v27_111 = asuint(fused((-vmin(fused(legacy(saturate((v28_105 + 1.0f)), (1.0f / s52_3)), asfloat(((c315) ? s27_5 : ((c314) ? s26_5 : ((c313) ? s25_5 : s24_5)))), asfloat(v32_60)), asfloat(((c315) ? s31_6 : ((c314) ? s30_6 : ((c313) ? s29_6 : s28_6)))))), asfloat(v38_27), (fused((-legacy((1.0f / fused((v50_12 + v50_12), saturate(legacy(-0.05f, (-35.0f + asfloat(v34_7)))), 1.0f)), fused(1.5f, abs(med3_f32(legacy(fused((-asfloat(v10_5)), v26_1, fused(asfloat(v11_11), (-v28_1), (-legacy(asfloat(v12_9), v25_1)))), v35_1), legacy(s88_2, -0.5f), v4_57)), asfloat(((c305) ? asuint((vmin(abs(v35_1), v4_57) * 0.5f)) : 0x0u))))), v33_37, asfloat(((c315) ? v47_23 : ((c314) ? v46_19 : ((c313) ? v43_69 : v28_101))))) - asfloat(v42_86))));
            v28_109 = saturate(legacy(1.33333337f, (1.0f - v8_38)));
            { uint2 w = cbv_at(e_1_100, 192u); s16_29 = asfloat(cb_dword(w, 0u)); s17_25 = asfloat(cb_dword(w, 1u)); s18_25 = asfloat(cb_dword(w, 2u)); s19_23 = asfloat(cb_dword(w, 3u)); }
            { uint2 w = cbv_at(e_0_860, 1852u); s42_5 = cb_dword(w, 0u); }
            { uint2 w = cbv_at(e_0_860, 1856u); s28_7 = cb_dword(w, 0u); s29_7 = cb_dword(w, 1u); s30_7 = cb_dword(w, 2u); s31_7 = asfloat(cb_dword(w, 3u)); }
            v35_61 = (v41_37 - s18_25);
            s18_26 = s42_5 & 0x3u;
            c319 = s18_26 != 0u;
            c320 = s18_26 != 0x0u;
            c321 = s31_7 > v35_61;
            if (c320 && c321) {
                v41_38 = s30_7;
                v43_72 = s29_7;
                v45_24 = s28_7;
                s18_27 = s42_5 & 0x8u;
                c322 = s18_27 != 0u;
                c323 = s18_27 != 0x0u;
                { uint2 w = cbv_at(e_0_860, 1840u); s32_7 = cb_dword(w, 0u); s33_7 = cb_dword(w, 1u); s34_6 = cb_dword(w, 2u); s35_8 = asfloat(cb_dword(w, 3u)); }
                v38_28 = s34_6;
                v42_87 = s33_7;
                v44_53 = s32_7;
                if (c323) {
                    v42_88 = (v39_23 - s16_29);
                    v43_73 = (v40_40 - s17_25);
                    { uint2 w = cbv_at(e_0_8a0, 0u); s16_30 = asfloat(cb_dword(w, 0u)); s17_26 = asfloat(cb_dword(w, 1u)); s18_28 = asfloat(cb_dword(w, 2u)); s19_24 = asfloat(cb_dword(w, 3u)); s20_16 = asfloat(cb_dword(w, 4u)); s21_13 = asfloat(cb_dword(w, 5u)); s22_13 = asfloat(cb_dword(w, 6u)); s23_13 = asfloat(cb_dword(w, 7u)); }
                    v47_25 = legacy((v42_88 - s20_16), (1.0f / s22_13));
                    v48_10 = fused((-(v43_73 - s21_13)), (1.0f / s23_13), 1.0f);
                    v49_6 = legacy((v42_88 - s16_30), (1.0f / s18_28));
                    v50_13 = fused((-(v43_73 - s17_26)), (1.0f / s19_24), 1.0f);
                    v46_23 = saturate(legacy(5.00000048f, (-0.8f + vmax(saturate(legacy(abs((fused(-0.5f, s22_13, v42_88) - s20_16)), (1.0f / legacy(s22_13, 0.5f)))), saturate(legacy(abs((fused(-0.5f, s23_13, v43_73) - s21_13)), (1.0f / legacy(s23_13, 0.5f))))))));
                    { float4 t = tex(e_0_4c0).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(v47_25, v48_10), 0.0f); v38_30 = t.x; v39_25 = t.y; v40_45 = t.z; v41_43 = t.w; }
                    v46_25 = legacy(legacy(v46_23, v46_23), ((-2.0f * v46_23) + 3.0f));
                    { float4 t = tex(e_0_380).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(v49_6, v50_13), 0.0f); v42_90 = t.x; v43_75 = t.y; v44_57 = t.z; v45_28 = t.w; }
                    v54_6 = fused(v46_25, (v45_28 - v41_43), v41_43);
                    { float4 t = tex(e_0_720).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(v47_25, v48_10), 0.0f); v38_31 = t.x; v39_26 = t.y; v40_46 = t.z; v41_44 = t.w; }
                    { float4 t = tex(e_0_340).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(v49_6, v50_13), 0.0f); v42_92 = t.x; v43_77 = t.y; v44_59 = t.z; v45_30 = t.w; }
                    v41_45 = fused(v46_25, (v45_30 - v41_44), v41_44);
                    v44_53 = asuint(legacy(fused(v46_25, (v42_90 - v38_30), v38_30), v54_6));
                    v42_87 = asuint(legacy(fused(v46_25, (v43_75 - v39_25), v39_25), v54_6));
                    v38_28 = asuint(legacy(fused(v46_25, (v44_57 - v40_45), v40_45), v54_6));
                    v43_72 = asuint(legacy(fused(v46_25, (v43_77 - v39_26), v39_26), v41_45));
                    v45_24 = asuint(legacy(fused(v46_25, (v42_92 - v38_31), v38_31), v41_45));
                    v41_38 = asuint(legacy(fused(v46_25, (v44_59 - v40_46), v40_46), v41_45));
                }
                s16_31 = s42_5 & 0x28u;
                c324 = s16_31 != 0u;
                c325 = s16_31 == 0x28u;
                if (c325) {
                    v44_53 = asuint(legacy(asfloat(s32_7), asfloat(v44_53)));
                    v42_87 = asuint(legacy(asfloat(s33_7), asfloat(v42_87)));
                    v38_28 = asuint(legacy(asfloat(s34_6), asfloat(v38_28)));
                    v45_24 = asuint(legacy(asfloat(s28_7), asfloat(v45_24)));
                    v43_72 = asuint(legacy(asfloat(s29_7), asfloat(v43_72)));
                    v41_38 = asuint(legacy(asfloat(s30_7), asfloat(v41_38)));
                }
                s16_32 = s42_5 & 0x10u;
                c326 = s16_32 != 0u;
                c327 = s16_32 != 0x0u;
                if (c327) {
                    { uint2 w = cbv_at(e_0_860, 1792u); s16_33 = asfloat(cb_dword(w, 0u)); s17_27 = asfloat(cb_dword(w, 1u)); s18_29 = asfloat(cb_dword(w, 2u)); s19_25 = asfloat(cb_dword(w, 3u)); s20_17 = asfloat(cb_dword(w, 4u)); s21_14 = asfloat(cb_dword(w, 5u)); s22_14 = asfloat(cb_dword(w, 6u)); s23_14 = asfloat(cb_dword(w, 7u)); }
                    v39_28 = (s16_33 - asfloat(v44_53));
                    v40_48 = (s17_27 - asfloat(v42_87));
                    v46_26 = (s18_29 - asfloat(v38_28));
                    v47_27 = (s20_17 - asfloat(v45_24));
                    v48_11 = (s21_14 - asfloat(v43_72));
                    v49_7 = (s22_14 - asfloat(v41_38));
                    v44_53 = asuint(fused(s19_25, v39_28, asfloat(v44_53)));
                    v42_87 = asuint(fused(s19_25, v40_48, asfloat(v42_87)));
                    v38_28 = asuint(fused(s19_25, v46_26, asfloat(v38_28)));
                    v45_24 = asuint(fused(s19_25, v47_27, asfloat(v45_24)));
                    v43_72 = asuint(fused(s19_25, v48_11, asfloat(v43_72)));
                    v41_38 = asuint(fused(s19_25, v49_7, asfloat(v41_38)));
                }
                { uint2 w = cbv_at(e_1_e0, 76u); s16_34 = asfloat(cb_dword(w, 0u)); }
                v28_109 = vmax(v28_109, (1.0f - exp2(legacy(s16_34, legacy(legacy(-1.442695f, ((vmax(asfloat(v43_72), asfloat(v42_87)) + vmax(asfloat(v45_24), asfloat(v44_53))) + vmax(asfloat(v41_38), asfloat(v38_28)))), max_zero(legacy((s31_7 - v35_61), (1.0f / max(0.0001f, (-s70_1))))))))));
            }
            { s16_35 = asfloat(c_1_e0_80_0); s17_28 = asfloat(c_1_e0_80_1); s18_30 = asfloat(c_1_e0_80_2); s19_26 = asfloat(c_1_e0_80_3); s20_18 = asfloat(c_1_e0_80_4); s21_15 = c_1_e0_80_5; s22_15 = c_1_e0_80_6; s23_15 = c_1_e0_80_7; }
            { uint2 w = cbv_at(e_1_e0, 112u); s24_6 = cb_dword(w, 0u); s25_6 = cb_dword(w, 1u); s26_6 = cb_dword(w, 2u); s27_6 = cb_dword(w, 3u); }
            v38_35 = (c315) ? s23_15 : ((c314) ? s22_15 : ((c313) ? s21_15 : s16_27));
            v35_69 = legacy(fused(s17_28, saturate(max(v28_109, v28_109)), s16_35), asfloat(((c315) ? s27_6 : ((c314) ? s26_6 : ((c313) ? s25_6 : s24_6)))));
            v28_112 = 0x3f800000u;
            c328 = 0x0u == (0x8u & v13_1);
            if (c328) {
                { float4 t = tex(e_0_760).Load(int3(uint2(v36_60, v37_23), 0)); v28_112 = asuint(t.x); }
            }
            v30_83 = 0x0u;
            c329 = 0.0f < asfloat(v28_112);
            if (c329) {
                { s12_10 = asfloat(c_1_e0_80_0); s13_10 = asfloat(c_1_e0_80_1); s14_10 = asfloat(c_1_e0_80_2); s15_17 = asfloat(c_1_e0_80_3); s16_36 = asfloat(c_1_e0_80_4); s17_29 = asfloat(c_1_e0_80_5); s18_31 = asfloat(c_1_e0_80_6); s19_27 = asfloat(c_1_e0_80_7); }
                v38_35 = asuint(legacy(fused((s14_10 + -1.0f), asfloat(v28_112), 1.0f), asfloat(v38_35)));
                v30_83 = v28_112;
            }
            c330 = 2.0f > asfloat(v38_35);
            v39_32 = (c315 || c330) ? 0x1u : 0x0u;
            { float4 t = tex(e_0_420).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_420), float2(asfloat(v25_46), asfloat(v26_84))), 0.0f); v28_113 = t.x; }
            if (c317) {
                v36_61 = 0xffffffffu;
                if (!c315 && !c330) {
                    { float4 t = tex(e_0_520).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_520), float2(asfloat(v25_46), asfloat(v26_84))), 0.0f); v36_62 = t.x; v37_24 = t.y; }
                    c331 = asfloat(v27_111) > fused(0.5f, v33_37, v37_24);
                    c332 = !(2.0f < legacy((asfloat(v27_111) - v36_62), v35_69));
                    v36_61 = (c331 || c332) ? 0xffffffffu : 0x0u;
                }
                c333 = 0xffffffffu == v36_61;
                v39_32 = (c333) ? 0x1u : 0x0u;
            }
            { float4 t = float4(tex(e_0_360).SampleCmpLevelZero(SAMPLER_00003092_00c00000_18500000_00000000, float2(fused(s54_3, (v29_68 + v29_68), asfloat(v25_46)), fused(s55_2, legacy(0.5f, v31_73), asfloat(v26_84))), asfloat(v27_111)), 0.0f, 0.0f, 0.0f); v33_41 = t.x; }
            { float4 t = float4(tex(e_0_360).SampleCmpLevelZero(SAMPLER_00003092_00c00000_18500000_00000000, float2(fused(s54_3, (-v31_73), asfloat(v25_46)), fused(s55_2, legacy(0.25f, v29_68), asfloat(v26_84))), asfloat(v27_111)), 0.0f, 0.0f, 0.0f); v36_67 = t.x; }
            { float4 t = float4(tex(e_0_360).SampleCmpLevelZero(SAMPLER_00003092_00c00000_18500000_00000000, float2(fused(s54_3, legacy(0.5f, v29_68), asfloat(v25_46)), fused(s55_2, legacy(-0.125f, v31_73), asfloat(v26_84))), asfloat(v27_111)), 0.0f, 0.0f, 0.0f); v37_27 = t.x; }
            v36_68 = ((v33_41 + v36_67) + v37_27);
            v37_28 = 0x0u;
            v33_43 = asuint(legacy(0.333333343f, v36_68));
            c334 = 0x0u == v39_32;
            if (c334) {
                c335 = 0.0001f <= asfloat(v33_43);
                v39_33 = 0x0u;
                if (!c318 || c335) {
                    v29_69 = legacy(asfloat(v38_35), v29_68);
                    v31_74 = legacy(asfloat(v38_35), v31_73);
                    v38_36 = legacy(s54_3, v29_69);
                    v29_70 = legacy(v29_69, v55_3);
                    v32_61 = legacy(legacy(asfloat(v38_35), (fused(asfloat(v30_83), 0.5f, 0.5f) * 2.0f)), asfloat(v32_60));
                    v37_31 = legacy(s54_3, v31_74);
                    v31_75 = legacy(v31_74, v55_3);
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.0441941731f, fused(0.258819073f, v37_31, (-legacy(0.965925813f, v38_36))), asfloat(v25_46)), fused(0.0441941731f, fused(0.258819073f, v29_70, legacy(0.965925813f, v31_75)), asfloat(v26_84)))), 0.0f); v40_56 = t.x; }
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.0950907245f, fused(0.707106888f, v38_36, (-legacy(0.70710665f, v37_31))), asfloat(v25_46)), fused(0.0950907245f, fused(-0.707106888f, v31_75, (-legacy(0.70710665f, v29_70))), asfloat(v26_84)))), 0.0f); v42_103 = t.x; }
                    c336 = fused(-0.0441941731f, v32_61, asfloat(v27_111)) > v40_56;
                    v41_52 = (c336) ? 0.95580584f : 0.0f;
                    c337 = fused(-0.0950907245f, v32_61, asfloat(v27_111)) > v42_103;
                    v43_83 = (c337) ? 0.90490925f : 0.0f;
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.157518f, fused(0.965925813f, v37_31, (-legacy(0.258819163f, v38_36))), asfloat(v25_46)), fused(0.157518f, fused(0.965925813f, v29_70, legacy(0.258819163f, v31_75)), asfloat(v26_84)))), 0.0f); v42_108 = t.x; }
                    c338 = fused(-0.157518f, v32_61, asfloat(v27_111)) > v42_108;
                    v43_88 = (c338) ? 0.842482f : 0.0f;
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.229639664f, fused(-0.258819431f, v38_36, (-legacy(0.965925694f, v37_31))), asfloat(v25_46)), fused(0.229639664f, fused(0.258819431f, v31_75, (-legacy(0.965925694f, v29_70))), asfloat(v26_84)))), 0.0f); v42_113 = t.x; }
                    c339 = fused(-0.229639664f, v32_61, asfloat(v27_111)) > v42_113;
                    v43_93 = (c339) ? 0.77036035f : 0.0f;
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.310293138f, fused(0.707106829f, v37_31, legacy(0.707106769f, v38_36)), asfloat(v25_46)), fused(0.310293138f, fused(0.707106829f, v29_70, (-legacy(0.707106769f, v31_75))), asfloat(v26_84)))), 0.0f); v42_118 = t.x; }
                    c340 = fused(-0.310293138f, v32_61, asfloat(v27_111)) > v42_118;
                    v43_98 = (c340) ? 0.68970686f : 0.0f;
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.398655891f, fused(-0.965925694f, v38_36, (-legacy(0.258819491f, v37_31))), asfloat(v25_46)), fused(0.398655891f, fused(0.965925694f, v31_75, (-legacy(0.258819491f, v29_70))), asfloat(v26_84)))), 0.0f); v42_123 = t.x; }
                    c341 = fused(-0.398655891f, v32_61, asfloat(v27_111)) > v42_123;
                    v43_103 = (c341) ? 0.6013441f : 0.0f;
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.494105875f, fused(0.96592629f, v38_36, (-legacy(0.258817255f, v37_31))), asfloat(v25_46)), fused(0.494105875f, fused(-0.96592629f, v31_75, (-legacy(0.258817255f, v29_70))), asfloat(v26_84)))), 0.0f); v42_128 = t.x; }
                    c342 = fused(-0.494105875f, v32_61, asfloat(v27_111)) > v42_128;
                    v43_108 = (c342) ? 0.5058941f : 0.0f;
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.596151292f, fused(0.707106531f, v37_31, (-legacy(0.707107067f, v38_36))), asfloat(v25_46)), fused(0.596151292f, fused(0.707106531f, v29_70, legacy(0.707107067f, v31_75)), asfloat(v26_84)))), 0.0f); v42_133 = t.x; }
                    c343 = fused(-0.596151292f, v32_61, asfloat(v27_111)) > v42_133;
                    v43_113 = (c343) ? 0.4038487f : 0.0f;
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.704390585f, fused(0.258819818f, v38_36, (-legacy(0.965925634f, v37_31))), asfloat(v25_46)), fused(0.704390585f, fused(-0.258819818f, v31_75, (-legacy(0.965925634f, v29_70))), asfloat(v26_84)))), 0.0f); v42_138 = t.x; }
                    c344 = fused(-0.704390585f, v32_61, asfloat(v27_111)) > v42_138;
                    v43_118 = (c344) ? 0.2956094f : 0.0f;
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.818487585f, fused(0.965926647f, v37_31, legacy(0.258816f, v38_36)), asfloat(v25_46)), fused(0.818487585f, fused(0.965926647f, v29_70, (-legacy(0.258816f, v31_75))), asfloat(v26_84)))), 0.0f); v42_143 = t.x; }
                    c345 = fused(-0.818487585f, v32_61, asfloat(v27_111)) > v42_143;
                    v43_123 = (c345) ? 0.18151242f : 0.0f;
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(0.938155591f, fused(-0.707105637f, v38_36, (-legacy(0.707107961f, v37_31))), asfloat(v25_46)), fused(0.938155591f, fused(0.707105637f, v31_75, (-legacy(0.707107961f, v29_70))), asfloat(v26_84)))), 0.0f); v42_148 = t.x; }
                    { float4 t = tex(e_0_360).SampleLevel(SAMPLER_00000092_00c00000_14000000_00000000, nudged(tex(e_0_360), float2(fused(1.06314647f, fused(0.258819222f, v37_31, legacy(0.965925753f, v38_36)), asfloat(v25_46)), fused(1.06314647f, fused(0.258819222f, v29_70, (-legacy(0.965925753f, v31_75))), asfloat(v26_84)))), 0.0f); v29_72 = t.x; }
                    c346 = fused(-0.938155591f, v32_61, asfloat(v27_111)) > v42_148;
                    c347 = fused(-1.06314647f, v32_61, asfloat(v27_111)) > v29_72;
                    v43_128 = (c346) ? 0.06184441f : 0.0f;
                    v31_81 = (c347) ? -0.06314647f : 0.0f;
                    v29_73 = (((((((((((v43_83 + v41_52) + v43_88) + v43_93) + v43_98) + v43_103) + v43_108) + v43_113) + v43_118) + v43_123) + v43_128) + v31_81);
                    c348 = (0.0f < v29_73) || (0.0f > v29_73);
                    v29_76 = max(0.031250f, saturate(legacy(asfloat(((c348) ? asuint(legacy(fused((1.0f / max(0.000010f, v29_73)), (-fused(v31_81, v29_72, fused(v43_128, v42_148, fused(v43_123, v42_143, fused(v43_118, v42_138, fused(v43_113, v42_133, fused(v43_108, v42_128, fused(v43_103, v42_123, fused(v43_98, v42_118, fused(v43_93, v42_113, fused(v43_88, v42_108, fused(v43_83, v42_103, legacy(v41_52, v40_56))))))))))))), asfloat(v27_111)), v35_69)) : 0x0u)), (1.0f / asfloat(v38_35)))));
                    v31_86 = legacy(v29_76, v29_76);
                    v31_91 = asuint(legacy(((((((((((((asfloat(((c336) ? 0x0u : asuint(saturate((-0.0009765625f + min(0.00195312488f, v31_86)))))) + asfloat(((c318) ? 0x3a800000u : asuint(legacy(0.000325520843f, v36_68))))) + asfloat(((c337) ? 0x0u : asuint(saturate((-0.00195312488f + min(0.00904224627f, v31_86))))))) + asfloat(((c338) ? 0x0u : asuint(saturate((-0.00904224627f + min(0.0248119198f, v31_86))))))) + asfloat(((c339) ? 0x0u : asuint(saturate((-0.0248119198f + min(0.052734375f, v31_86))))))) + asfloat(((c340) ? 0x0u : asuint(saturate((-0.052734375f + min(0.0962818339f, v31_86))))))) + asfloat(((c341) ? 0x0u : asuint(saturate((-0.0962818339f + min(0.158926517f, v31_86))))))) + asfloat(((c342) ? 0x0u : asuint(saturate((-0.158926517f + min(0.24414061f, v31_86))))))) + asfloat(((c343) ? 0x0u : asuint(saturate((-0.24414061f + min(0.35539636f, v31_86))))))) + asfloat(((c344) ? 0x0u : asuint(saturate((-0.35539636f + min(0.49616611f, v31_86))))))) + asfloat(((c345) ? 0x0u : asuint(saturate((-0.49616611f + min(0.669921935f, v31_86))))))) + asfloat(((c346) ? 0x0u : asuint(saturate((-0.669921935f + min(0.880135894f, v31_86))))))) + asfloat(((c347) ? 0x0u : asuint(saturate((-0.880135894f + min(1.13028038f, v31_86))))))), (1.0f / v31_86)));
                    v31_92 = (c318) ? asuint(legacy(asfloat(v31_91), asfloat(v33_43))) : v31_91;
                    v39_35 = legacy(asfloat(v31_92), asfloat(v31_92));
                    v39_33 = asuint(fused(legacy(saturate(legacy(3.0f, v29_76)), asfloat(v30_83)), fused(v39_35, fused(asfloat(v31_92), -2.0f, 3.0f), (-v39_35)), v39_35));
                }
                v37_28 = 0x1u;
                v33_43 = v39_33;
            }
            v29_79 = 0x3f800000u;
            v30_88 = v29_79;
            v31_93 = v29_79;
            c349 = v28_113 < asfloat(v27_111);
            if (c349) {
                { float4 t = tex(e_0_3e0).SampleLevel(SAMPLER_00000092_00c00000_14500000_00000000, float2(asfloat(v25_46), asfloat(v26_84)), 0.0f); v29_79 = asuint(t.x); v30_88 = asuint(t.y); v31_93 = asuint(t.z); }
            }
            v25_47 = 0x3f800000u;
            v26_85 = 0.0f;
            if (c301) {
                v3_89 = asuint(min(1.0f, vmin(vmin(v3_87, v4_66), v5_39)));
                c350 = uint(int(s49_2)) == 0x3u;
                v3_90 = (c350) ? v3_89 : asuint(vmin(asfloat(v3_89), v6_45));
                s8_21 = 16.666668f;
                v4_69 = saturate(fused(asfloat(v3_90), s8_21, -7.0f));
                v25_47 = asuint(saturate(fused(asfloat(v3_90), s8_21, -6.0f)));
                v26_85 = legacy(v4_69, v4_69);
            }
            v4_70 = asuint(saturate((v26_85 + asfloat(v30_88))));
            v3_83 = asuint(saturate((v26_85 + asfloat(v29_79))));
            v5_40 = asuint(saturate((v26_85 + asfloat(v31_93))));
            v30_75 = asuint(legacy(saturate((v26_85 + 1.0f)), saturate((v26_85 + asfloat(v33_43)))));
        }
        if (!c304) {
            v25_47 = v30_75;
            v5_40 = v3_83;
            v4_70 = v3_83;
            v37_28 = 0x0u;
        }
        c351 = 0x0u != v37_28;
        v6_31 = (c351) ? 0xffffffffu : 0x0u;
        if (c303) {
            { s8_22 = asfloat(c_1_0_272_0); s9_8 = asfloat(c_1_0_272_1); s10_8 = asfloat(c_1_0_272_2); s11_7 = asfloat(c_1_0_272_3); }
            v26_89 = saturate(legacy(5.0f, fused(s10_8, asfloat(v10_5), fused(s8_22, asfloat(v11_11), legacy(s9_8, asfloat(v12_9))))));
            v30_75 = asuint(legacy(saturate(fused((-legacy(v26_89, v26_89)), ((-2.0f * v26_89) + 3.0f), 1.0f)), asfloat(v30_75)));
        }
        c352 = 0.0001f < asfloat(v30_75);
        v8_44 = (c352) ? asuint(legacy(asfloat(v30_75), v8_38)) : v30_75;
        c353 = 0.0001f < asfloat(v8_44);
        if (c353) {
            v25_48 = asuint((1.0f - asfloat(v25_47)));
            if (!c3) {
                v26_92 = (c293) ? 0x0u : v25_48;
                c354 = s74_1 == 0x0u;
                if (c354) {
                    { uint2 w = raw_const(e_0_140, sh_0_140, 1532u); s2_35 = view_dword(w, 0u); s3_28 = view_dword(w, 1u); }
                    v27_116 = legacy(0.333333343f, float((s2_35 + v22_1)));
                    v28_116 = legacy(0.333333343f, float((s3_28 + v21_1)));
                    v29_80 = fract_(v27_116);
                    c355 = v27_116 >= (-v27_116);
                    v29_81 = fract_(v28_116);
                    c356 = v28_116 >= (-v28_116);
                    v27_121 = s50_2 + uint(int(fused(9.0f, ((c356) ? v29_81 : (-v29_81)), legacy(3.0f, ((c355) ? v29_80 : (-v29_80))))));
                    v28_119 = mul_hi_u32(0x38e38e39u, v27_121) >> (0x1u & 31u);
                    v28_121 = v27_121 - ((v28_119 << (0x3u & 31u)) + v28_119);
                    v27_122 = 0.9f;
                    c357 = 0x0u != v28_121;
                    if (c357) {
                        v27_122 = legacy(0.1f, float(bfe_u32(0x18476352u, (0x1cu & ((v28_121 << (0x2u & 31u)) + 0x1cu)), 0x4u) & 0xffu));
                    }
                    v29_82 = asuint(float(v22_1));
                    v27_127 = fused(v27_122, 0.5f, (-trunc(legacy(0.5f, v27_122))));
                    v28_124 = asuint(float(v21_1));
                    v30_89 = sin_turns(v27_127);
                    v27_128 = cos_turns(v27_127);
                    v30_91 = uint(fused(1.05f, v30_89, asfloat(v28_124))) >> (0x1u & 31u);
                    v32_67 = uint(fused(1.05f, v27_128, asfloat(v28_124))) >> (0x1u & 31u);
                    v27_130 = uint(fused(-1.05f, v27_128, asfloat(v29_82))) >> (0x1u & 31u);
                    v31_97 = uint(fused(1.05f, v30_89, asfloat(v29_82))) >> (0x1u & 31u);
                    v28_127 = uint(fused(-1.05f, v30_89, asfloat(v28_124))) >> (0x1u & 31u);
                    v29_85 = uint(fused(1.05f, v27_128, asfloat(v29_82))) >> (0x1u & 31u);
                    { float4 t = tex(e_0_6a0).Load(int3(uint2(v27_130, v30_91), 0)); v33_46 = t.x; }
                    { float4 t = tex(e_0_6a0).Load(int3(uint2(v31_97, v32_67), 0)); v35_85 = t.x; }
                    { float4 t = tex(e_0_6a0).Load(int3(uint2(v29_85, v28_127), 0)); v36_102 = t.x; }
                    { float4 t = tex(e_0_6a0).Load(int3(uint2(v27_130, v28_127), 0)); v37_34 = t.x; }
                    { float4 t = tex(e_0_6e0).Load(int3(uint2(v31_97, v32_67), 0)); v31_98 = asuint(t.x); }
                    { float4 t = tex(e_0_6e0).Load(int3(uint2(v27_130, v30_91), 0)); v30_92 = asuint(t.x); }
                    { float4 t = tex(e_0_6e0).Load(int3(uint2(v29_85, v28_127), 0)); v29_86 = asuint(t.x); }
                    { float4 t = tex(e_0_6e0).Load(int3(uint2(v27_130, v28_127), 0)); v27_131 = asuint(t.x); }
                    { float4 t = tex(e_0_6e0).Load(int3(uint2((v22_1 >> (0x1u & 31u)), (v21_1 >> (0x1u & 31u))), 0)); v21_19 = asuint(t.x); }
                    v27_133 = legacy(0.00392156886f, float(v27_131 & 0xffu));
                    c358 = 0.075f > abs(fused((-abs(asfloat(v34_7))), (1.0f / abs(v33_46)), 1.0f));
                    v28_130 = legacy(0.00392156886f, float(v31_98 & 0xffu));
                    c359 = 0.075f > abs(fused((-abs(asfloat(v34_7))), (1.0f / abs(v35_85)), 1.0f));
                    v32_69 = (c358) ? 1.0f : 0.0f;
                    v35_87 = (c359) ? 1.0f : 0.0f;
                    v22_50 = legacy(0.00392156886f, float(v30_92 & 0xffu));
                    c360 = 0.075f > abs(fused((-abs(asfloat(v34_7))), (1.0f / abs(v36_102)), 1.0f));
                    v34_8 = (c360) ? 1.0f : 0.0f;
                    c361 = 0.075f > abs(fused((-abs(asfloat(v34_7))), (1.0f / abs(v37_34)), 1.0f));
                    v29_88 = legacy(0.00392156886f, float(v29_86 & 0xffu));
                    v30_95 = (c361) ? 1.0f : 0.0f;
                    v22_52 = (((v32_69 + v35_87) + v34_8) + v30_95);
                    v21_21 = legacy(0.00392156886f, float(v21_19 & 0xffu));
                    c362 = 0x1u == (0x1u & (v21_19 >> (0xdu & 31u)));
                    c363 = 0.0f < (((float(bfe_u32(v30_92, 0xdu, 0x1u) & 0xffu) + float(bfe_u32(v31_98, 0xdu, 0x1u) & 0xffu)) + float(bfe_u32(v29_86, 0xdu, 0x1u) & 0xffu)) + float(bfe_u32(v27_131, 0xdu, 0x1u) & 0xffu));
                    c364 = 0.0f == v22_52;
                    v21_24 = (c364) ? ((c362 || c363) ? 0x0u : asuint(legacy(v21_21, v21_21))) : asuint(legacy(fused(legacy(v27_133, v27_133), v30_95, fused(legacy(v29_88, v29_88), v34_8, fused(legacy(v22_50, v22_50), v32_69, legacy(legacy(v28_130, v28_130), v35_87)))), (1.0f / v22_52)));
                    v26_93 = (c362 || c363) ? v21_24 : asuint(saturate((asfloat(v21_24) + asfloat(v26_92))));
                }
            }
            if (c3) {
                v21_25 = v8_44;
            }
            if (!c3 && !c354) {
                { float4 t = tex(e_0_6e0).Load(int3(uint2(v22_1, v21_1), 0)); v21_26 = asuint(t.x); }
                v21_28 = legacy(0.00392156886f, float(v21_26 & 0xffu));
                v26_93 = asuint(saturate(fused(v21_28, v21_28, asfloat(v26_92))));
            }
            if (!c3) {
                v22_54 = asuint(legacy(asfloat(v26_93), asfloat(v8_44)));
                v21_25 = asuint(legacy(asfloat(v26_93), asfloat(v8_44)));
                v8_44 = v22_54;
            }
            c365 = 0.0001f < asfloat(v8_44);
            c366 = 0.0001f < asfloat(v21_25);
            if (c365 || c366) {
                v25_49 = saturate(((asfloat(v25_48) * -2.0f) + 1.0f));
                c367 = 0x1u == (0x3u & v13_1);
                c368 = 0.0f == v25_49;
                { uint2 w = cbv_at(e_1_120, 96u); s16_38 = cb_dword(w, 0u); s17_31 = asfloat(cb_dword(w, 1u)); s18_33 = cb_dword(w, 2u); s19_29 = asfloat(cb_dword(w, 3u)); }
                { uint2 w = cbv_at(e_1_120, 296u); s20_22 = cb_dword(w, 0u); }
                { s12_11 = asfloat(c_1_0_272_0); s13_11 = asfloat(c_1_0_272_1); s14_11 = asfloat(c_1_0_272_2); s15_18 = asfloat(c_1_0_272_3); }
                c369 = 0x1u == (0x1u & (v13_1 >> (0x3u & 31u)));
                v16_15 = fused(s19_29, legacy(asfloat(v11_11), asfloat(v2_7)), v16_7);
                v14_21 = fused(s19_29, legacy(asfloat(v12_9), asfloat(v2_7)), v14_10);
                v15_16 = fused(s19_29, legacy(asfloat(v10_5), asfloat(v2_7)), v15_9);
                c370 = s20_22 != 0x0u;
                if ((c367 ? c368 : (c368 && c369))) {
                    { uint2 w = cbv_at(e_1_120, 184u); s15_19 = cb_dword(w, 0u); }
                    v21_32 = s15_19;
                }
                if ((c367 ? !c368 : (!c368 || !c369))) {
                    { uint2 w = cbv_at(e_1_120, 116u); s15_20 = asfloat(cb_dword(w, 0u)); }
                    v21_32 = asuint(fused(s15_20, v25_49, s17_31));
                }
                if ((c367 ? c368 : (c368 && c369))) {
                    { uint2 w = cbv_at(e_1_120, 152u); s15_21 = cb_dword(w, 0u); }
                    v27_137 = s15_21;
                }
                if ((c367 ? !c368 : (!c368 || !c369))) {
                    { uint2 w = cbv_at(e_1_120, 120u); s15_22 = asfloat(cb_dword(w, 0u)); }
                    v27_137 = asuint(fused(s15_22, v25_49, asfloat(s18_33)));
                }
                { uint2 w = cbv_at(e_1_120, 240u); s16_39 = asfloat(cb_dword(w, 0u)); s17_32 = asfloat(cb_dword(w, 1u)); s18_34 = cb_dword(w, 2u); s19_30 = asfloat(cb_dword(w, 3u)); }
                if ((c367 ? c368 : (c368 && c369))) {
                    v22_57 = s18_34;
                }
                if ((c367 ? !c368 : (!c368 || !c369))) {
                    v22_57 = asuint(fused(s17_32, v25_49, s16_39));
                }
                if ((c367 ? c368 : (c368 && c369))) {
                    { uint2 w = cbv_at(e_1_120, 180u); s15_23 = cb_dword(w, 0u); }
                    v28_136 = s15_23;
                }
                if ((c367 ? !c368 : (!c368 || !c369))) {
                    { uint2 w = cbv_at(e_1_120, 112u); s15_24 = asfloat(cb_dword(w, 0u)); }
                    v28_136 = asuint(fused(s15_24, v25_49, asfloat(s16_38)));
                    if (!c368) {
                        { uint2 w = cbv_at(e_1_120, 256u); s16_40 = asfloat(cb_dword(w, 0u)); s17_33 = asfloat(cb_dword(w, 1u)); s18_35 = asfloat(cb_dword(w, 2u)); s19_31 = asfloat(cb_dword(w, 3u)); }
                        { uint2 w = cbv_at(e_1_120, 272u); s15_25 = asfloat(cb_dword(w, 0u)); }
                        v30_96 = (s18_35 - asfloat(v22_57));
                        v31_104 = (s19_31 - asfloat(v28_136));
                        v32_71 = (s15_25 - asfloat(v27_137));
                        v26_98 = saturate(legacy((asfloat(v2_7) - s16_40), (1.0f / (s17_33 - s16_40))));
                        v26_100 = legacy(legacy(v26_98, v26_98), ((-2.0f * v26_98) + 3.0f));
                        v27_137 = asuint(fused(v32_71, v26_100, asfloat(v27_137)));
                        v28_136 = asuint(fused(v31_104, v26_100, asfloat(v28_136)));
                        v22_57 = asuint(fused(v26_100, v30_96, asfloat(v22_57)));
                    }
                }
                v26_101 = 0x3f666666u;
                if (!c369) {
                    { uint2 w = cbv_at(e_1_120, 276u); s8_23 = cb_dword(w, 0u); }
                    v26_101 = s8_23;
                }
                c371 = 0x1u == (0x1u & (v13_1 >> (0x6u & 31u)));
                if ((c367 ? (c368 || c371) : ((c368 ? (c369 || c371) : c371)))) {
                    v13_28 = fused(v19_8, asfloat(v10_5), fused(v20_7, asfloat(v11_11), legacy(v18_9, asfloat(v12_9))));
                    v13_29 = legacy(v13_28, v13_28);
                    v13_31 = legacy(saturate(fused((-v13_29), v13_29, 1.0f)), fused(0.005f, asfloat(v24_4), 0.005f));
                    v16_15 = fused(v13_31, v20_7, v16_15);
                    v14_21 = fused(v13_31, v18_9, v14_21);
                    v15_16 = fused(v13_31, v19_8, v15_16);
                }
                if ((c367 ? (!c368 && !c371) : ((c368 ? (!c369 && !c371) : !c371)))) {
                    c372 = 0x5u != v23_18;
                    c373 = 0x0u == (0xc20u & v17_3);
                    if (c297 && (c372 && c373)) {
                        v13_33 = legacy(v18_9, asfloat(v12_9));
                    }
                    if (c297 && (c372 && c373)) {
                        v13_35 = fused(v19_8, asfloat(v10_5), fused(v20_7, asfloat(v11_11), v13_33));
                        v13_36 = legacy(v13_35, v13_35);
                        v13_38 = legacy(saturate(fused((-v13_36), v13_36, 1.0f)), fused(0.005f, asfloat(v24_4), 0.005f));
                        v16_15 = fused(v13_38, v20_7, v16_15);
                        v14_21 = fused(v13_38, v18_9, v14_21);
                        v15_16 = fused(v13_38, v19_8, v15_16);
                    }
                }
                v17_26 = legacy(vmax(asfloat(v2_7), asfloat((((c367 ? c368 : (c368 && c369))) ? (0x3ecccccdu) : 0x40200000u))), asfloat(v28_136));
                v13_42 = asuint(sqrt(asfloat(v27_137)));
                { uint2 w = cbv_at(e_1_120, 252u); s8_26 = cb_dword(w, 0u); }
                if (c368) {
                    v19_55 = vmin(asfloat(((c367 || c369) ? (0x3e4ccccdu) : 0x41000000u)), v17_26);
                    v18_50 = s8_26;
                }
                if (!c368) {
                    s0_32 = s8_26 & 0xffffffefu;
                    c374 = s0_32 != 0u;
                    c375 = v25_49 > asfloat(v24_4);
                    v18_50 = (c375) ? s0_32 : s8_26;
                    v19_55 = fused(fused(v17_26, fused(0.65f, v25_49, 1.0f), -8.0f), v25_49, 8.0f);
                }
                c376 = 0x1u < (0xfffffffdu + v23_18);
                v11_17 = 0x3c4ccccdu;
                c377 = -0.0f > fused(s14_11, asfloat(v10_5), fused(s12_11, asfloat(v11_11), legacy(s13_11, asfloat(v12_9))));
                v10_10 = (c377) ? 1.0f : 0.0f;
                if ((c367 ? (!c368 && c376) : ((c368 ? (!c369 && c376) : c376)))) {
                    { uint2 w = cbv_at(e_1_120, 156u); s0_33 = cb_dword(w, 0u); }
                    v11_17 = s0_33;
                }
                v25_50 = (v16_15 - legacy(s12_11, v19_55));
                v17_28 = (v14_21 - legacy(s13_11, v19_55));
                v30_97 = (c370) ? 2.0f : 1.0f;
                v19_58 = (v15_16 - legacy(s14_11, v19_55));
                v12_19 = ((c367 ? c368 : (c368 && c369))) ? (0x3f933333u) : 0x3fa00000u;
                v23_52 = (1.0f / asfloat((((c367 ? c368 : (c368 && c369))) ? (0x40c00000u) : 0x42000000u)));
                { uint2 w = cbv_at(e_1_100, 360u); s30_8 = asfloat(cb_dword(w, 0u)); s31_8 = asfloat(cb_dword(w, 1u)); }
                { uint2 w = cbv_at(e_1_120, 496u); s8_27 = asfloat(cb_dword(w, 0u)); s9_9 = asfloat(cb_dword(w, 1u)); s10_9 = asfloat(cb_dword(w, 2u)); s11_8 = asfloat(cb_dword(w, 3u)); s12_12 = asfloat(cb_dword(w, 4u)); s13_12 = asfloat(cb_dword(w, 5u)); s14_12 = asfloat(cb_dword(w, 6u)); s15_26 = asfloat(cb_dword(w, 7u)); s16_41 = asfloat(cb_dword(w, 8u)); s17_34 = asfloat(cb_dword(w, 9u)); s18_36 = asfloat(cb_dword(w, 10u)); s19_32 = asfloat(cb_dword(w, 11u)); s20_23 = asfloat(cb_dword(w, 12u)); s21_19 = asfloat(cb_dword(w, 13u)); s22_19 = asfloat(cb_dword(w, 14u)); s23_19 = asfloat(cb_dword(w, 15u)); }
                { uint2 w = cbv_at(e_1_100, 376u); s28_8 = asfloat(cb_dword(w, 0u)); s29_8 = asfloat(cb_dword(w, 1u)); }
                { uint2 w = cbv_at(e_1_100, 392u); s8_28 = asfloat(cb_dword(w, 0u)); s9_10 = asfloat(cb_dword(w, 1u)); }
                { uint2 w = cbv_at(e_1_100, 408u); s0_34 = asfloat(cb_dword(w, 0u)); s1_27 = asfloat(cb_dword(w, 1u)); }
                v20_52 = (s23_19 + fused(s19_32, v19_58, fused(s15_26, v17_28, legacy(s11_8, v25_50))));
                v32_72 = (1.0f / v20_52);
                v34_9 = ((((-s21_19) - fused(s17_34, v19_58, fused(s13_12, v17_28, legacy(s9_9, v25_50)))) + v20_52) * 0.5f);
                v20_53 = (((s20_23 + fused(s16_41, v19_58, fused(s12_12, v17_28, legacy(s8_27, v25_50)))) + v20_52) * 0.5f);
                v33_54 = (s0_34 + fused(s8_28, v15_16, fused(s28_8, v14_21, legacy(s30_8, v16_15))));
                v29_96 = legacy((s22_19 + fused(s18_36, v19_58, fused(s14_12, v17_28, legacy(s10_9, v25_50)))), v32_72);
                v19_59 = (1.0f / (s1_27 + fused(s9_10, v15_16, fused(s29_8, v14_21, legacy(s31_8, v16_15)))));
                v25_52 = legacy(fused(v34_9, v32_72, (-v9_1)), v23_52);
                v27_142 = legacy(fused(v20_53, v32_72, (-v7_1)), v23_52);
                v16_19 = 0xffffffffu;
                c378 = 0x1u == (0x1u & (v18_50 >> (0x2u & 31u)));
                v14_23 = legacy(s65_1, v25_52);
                v28_138 = legacy(s64_1, v27_142);
                v15_18 = (c378) ? v22_57 : v21_32;
                v28_139 = legacy(fused(v19_59, (-v33_54), v29_96), v23_52);
                v17_32 = (c378) ? v26_101 : v13_42;
                v14_26 = rsqrt(fused(v28_138, v28_138, legacy(v14_23, v14_23)));
                v7_40 = fused(legacy(v27_142, v30_97), v14_26, v7_1);
                v9_43 = fused(legacy(v25_52, v30_97), v14_26, v9_1);
                v22_59 = fused(legacy(v28_139, v30_97), v14_26, legacy(v33_54, v19_59));
                v14_27 = 1.0f;
                c379 = 0x1u == (0x1u & (v18_50 >> (0x9u & 31u)));
                if (c379) {
                    v14_28 = (v29_96 - v22_59);
                    v14_27 = vmax(abs(v14_28), (v22_59 - v14_28));
                    v16_19 = 0x0u;
                }
                v26_103 = fused(v28_139, asfloat(v24_4), v22_59);
                { uint2 w = cbv_at(e_0_880, 536u); s0_35 = cb_dword(w, 0u); }
                s0_36 = s0_35 << (0x5u & 31u);
                c380 = s0_36 != 0u;
                heap1_1 = s0_36;
                { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v27_142, asfloat(v24_4), v7_40), fused(v25_52, asfloat(v24_4), v9_43))), 0.0f); v29_98 = asuint(t.x); }
                c381 = 0.0f > asfloat(v29_98);
                v30_100 = 0x7fffffffu & v29_98;
                v29_99 = (c381) ? v13_42 : v17_32;
                c382 = 0x0u == (0x20u & v18_50);
                if (c382) {
                    c383 = 0xffffffffu == v16_19;
                    if (c383) {
                        v19_61 = (s51_1 + 1.0f);
                        v19_62 = 0x3f800000u;
                        c384 = (v19_61 - v26_103) < legacy(asfloat(((c381) ? v15_18 : v21_32)), (v19_61 - asfloat(v30_100)));
                        if (c384) {
                            c385 = asfloat(v30_100) < v26_103;
                            v19_62 = asuint(fused(((c385) ? 0.0f : -1.0f), asfloat(v29_99), 1.0f));
                        }
                    }
                    if (!c383) {
                        c386 = abs((fused(v14_27, v23_52, v26_103) - asfloat(v30_100))) < legacy(v14_27, v23_52);
                        v19_62 = (c386) ? asuint((1.0f - asfloat(v29_99))) : 0x3f800000u;
                    }
                    v20_58 = (v7_40 + v27_142);
                    v29_100 = legacy(v27_142, asfloat(v12_19));
                    v26_106 = (v9_43 + v25_52);
                    v30_101 = legacy(v25_52, asfloat(v12_19));
                    v27_143 = (v22_59 + v28_139);
                    v28_140 = legacy(v28_139, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v29_100, asfloat(v24_4), v20_58), fused(v30_101, asfloat(v24_4), v26_106))), 0.0f); v9_45 = asuint(t.x); }
                    v7_42 = legacy(v23_52, asfloat(v12_19));
                    v23_53 = fused(v28_140, asfloat(v24_4), v27_143);
                    c387 = 0.0f > asfloat(v9_45);
                    v22_60 = 0x7fffffffu & v9_45;
                    v9_46 = (c387) ? v13_42 : v17_32;
                    c388 = 0xffffffffu == v16_19;
                    if (c388) {
                        v25_53 = (s51_1 + 1.0f);
                        v31_110 = 0x3f800000u;
                        c389 = (v25_53 - v23_53) < legacy(asfloat(((c387) ? v15_18 : v21_32)), (v25_53 - asfloat(v22_60)));
                        if (c389) {
                            c390 = asfloat(v22_60) < v23_53;
                            v31_110 = asuint(fused(((c390) ? 0.0f : -1.0f), asfloat(v9_46), 1.0f));
                        }
                    }
                    if (!c388) {
                        c391 = abs((fused(v14_27, v7_42, v23_53) - asfloat(v22_60))) < legacy(v14_27, v7_42);
                        v31_110 = (c391) ? asuint((1.0f - asfloat(v9_46))) : 0x3f800000u;
                    }
                    v22_63 = (v26_106 + v30_101);
                    v26_107 = legacy(v30_101, asfloat(v12_19));
                    v9_48 = (v20_58 + v29_100);
                    v25_56 = legacy(v29_100, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v25_56, asfloat(v24_4), v9_48), fused(v26_107, asfloat(v24_4), v22_63))), 0.0f); v29_101 = asuint(t.x); }
                    v23_56 = (v27_143 + v28_140);
                    v27_144 = legacy(v28_140, asfloat(v12_19));
                    v28_141 = legacy(v7_42, asfloat(v12_19));
                    v19_65 = fused(v27_144, asfloat(v24_4), v23_56);
                    c392 = 0.0f > asfloat(v29_101);
                    v29_102 = 0x7fffffffu & v29_101;
                    v7_43 = (c392) ? v13_42 : v17_32;
                    c393 = 0xffffffffu == v16_19;
                    if (c393) {
                        v30_102 = (s51_1 + 1.0f);
                        v31_112 = 0x3f800000u;
                        c394 = (v30_102 - v19_65) < legacy(asfloat(((c392) ? v15_18 : v21_32)), (v30_102 - asfloat(v29_102)));
                        if (c394) {
                            c395 = asfloat(v29_102) < v19_65;
                            v31_112 = asuint(fused(((c395) ? 0.0f : -1.0f), asfloat(v7_43), 1.0f));
                        }
                    }
                    if (!c393) {
                        c396 = abs((fused(v14_27, v28_141, v19_65) - asfloat(v29_102))) < legacy(v14_27, v28_141);
                        v31_112 = (c396) ? asuint((1.0f - asfloat(v7_43))) : 0x3f800000u;
                    }
                    v29_103 = (v9_48 + v25_56);
                    v30_105 = (v22_63 + v26_107);
                    v25_57 = legacy(v25_56, asfloat(v12_19));
                    v26_108 = legacy(v26_107, asfloat(v12_19));
                    v19_69 = legacy(v27_144, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v25_57, asfloat(v24_4), v29_103), fused(v26_108, asfloat(v24_4), v30_105))), 0.0f); v22_64 = asuint(t.x); }
                    v9_50 = (v23_56 + v27_144);
                    v20_61 = legacy(v28_141, asfloat(v12_19));
                    v23_57 = fused(v19_69, asfloat(v24_4), v9_50);
                    c397 = 0.0f > asfloat(v22_64);
                    v28_142 = 0x7fffffffu & v22_64;
                    v22_65 = (c397) ? v13_42 : v17_32;
                    c398 = 0xffffffffu == v16_19;
                    if (c398) {
                        v27_145 = (s51_1 + 1.0f);
                        v27_146 = 0x3f800000u;
                        c399 = (v27_145 - v23_57) < legacy(asfloat(((c397) ? v15_18 : v21_32)), (v27_145 - asfloat(v28_142)));
                        if (c399) {
                            c400 = asfloat(v28_142) < v23_57;
                            v27_146 = asuint(fused(((c400) ? 0.0f : -1.0f), asfloat(v22_65), 1.0f));
                        }
                    }
                    if (!c398) {
                        c401 = abs((fused(v14_27, v20_61, v23_57) - asfloat(v28_142))) < legacy(v14_27, v20_61);
                        v27_146 = (c401) ? asuint((1.0f - asfloat(v22_65))) : 0x3f800000u;
                    }
                    v22_67 = (v29_103 + v25_57);
                    v23_61 = (v30_105 + v26_108);
                    v25_58 = legacy(v25_57, asfloat(v12_19));
                    v26_109 = legacy(v26_108, asfloat(v12_19));
                    v9_51 = (v9_50 + v19_69);
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v25_58, asfloat(v24_4), v22_67), fused(v26_109, asfloat(v24_4), v23_61))), 0.0f); v28_144 = asuint(t.x); }
                    c402 = 0x0u == (0x10u & v18_50);
                    v18_53 = legacy(v19_69, asfloat(v12_19));
                    v19_70 = legacy(v20_61, asfloat(v12_19));
                    c403 = 0.0f > asfloat(v28_144);
                    v28_145 = 0x7fffffffu & v28_144;
                    v29_106 = fused(v18_53, asfloat(v24_4), v9_51);
                    v20_62 = (c403) ? v13_42 : asuint(legacy(((c402 || c403) ? 1.0f : 0.0f), asfloat(v17_32)));
                    c404 = 0xffffffffu == v16_19;
                    if (c404) {
                        v27_148 = (s51_1 + 1.0f);
                        v27_149 = 0x3f800000u;
                        c405 = (v27_148 - v29_106) < legacy(asfloat(((c403) ? v15_18 : v21_32)), (v27_148 - asfloat(v28_145)));
                        if (c405) {
                            c406 = asfloat(v28_145) < v29_106;
                            v27_149 = asuint(fused(asfloat(v20_62), ((c406) ? 0.0f : -1.0f), 1.0f));
                        }
                    }
                    if (!c404) {
                        c407 = abs((fused(v14_27, v19_70, v29_106) - asfloat(v28_145))) < legacy(v14_27, v19_70);
                        v27_149 = (c407) ? asuint((1.0f - asfloat(v20_62))) : 0x3f800000u;
                    }
                    v20_64 = (v22_67 + v25_58);
                    v22_68 = (v23_61 + v26_109);
                    v23_62 = legacy(v25_58, asfloat(v12_19));
                    v25_59 = legacy(v26_109, asfloat(v12_19));
                    v9_52 = (v9_51 + v18_53);
                    v18_54 = legacy(v18_53, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v23_62, asfloat(v24_4), v20_64), fused(v25_59, asfloat(v24_4), v22_68))), 0.0f); v26_111 = asuint(t.x); }
                    v19_71 = legacy(v19_70, asfloat(v12_19));
                    v27_152 = fused(v18_54, asfloat(v24_4), v9_52);
                    c408 = 0.0f > asfloat(v26_111);
                    v29_108 = 0x7fffffffu & v26_111;
                    v28_150 = (c408) ? v13_42 : asuint(legacy(((c402 || c408) ? 1.0f : 0.0f), asfloat(v17_32)));
                    c409 = 0xffffffffu == v16_19;
                    if (c409) {
                        v26_112 = (s51_1 + 1.0f);
                        v26_113 = 0x3f800000u;
                        c410 = (v26_112 - v27_152) < legacy(asfloat(((c408) ? v15_18 : v21_32)), (v26_112 - asfloat(v29_108)));
                        if (c410) {
                            c411 = asfloat(v29_108) < v27_152;
                            v26_113 = asuint(fused(asfloat(v28_150), ((c411) ? 0.0f : -1.0f), 1.0f));
                        }
                    }
                    if (!c409) {
                        c412 = abs((fused(v14_27, v19_71, v27_152) - asfloat(v29_108))) < legacy(v14_27, v19_71);
                        v26_113 = (c412) ? asuint((1.0f - asfloat(v28_150))) : 0x3f800000u;
                    }
                    v20_65 = (v20_64 + v23_62);
                    v22_69 = (v22_68 + v25_59);
                    v23_63 = legacy(v23_62, asfloat(v12_19));
                    v25_60 = legacy(v25_59, asfloat(v12_19));
                    v9_53 = (v9_52 + v18_54);
                    v18_55 = legacy(v18_54, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v23_63, asfloat(v24_4), v20_65), fused(v25_60, asfloat(v24_4), v22_69))), 0.0f); v27_156 = asuint(t.x); }
                    v19_72 = legacy(v19_71, asfloat(v12_19));
                    c413 = 0.0f > asfloat(v27_156);
                    v29_109 = 0x7fffffffu & v27_156;
                    v28_154 = fused(v18_55, asfloat(v24_4), v9_53);
                    v27_157 = (c413) ? v13_42 : asuint(legacy(((c402 || c413) ? 1.0f : 0.0f), asfloat(v17_32)));
                    c414 = 0xffffffffu == v16_19;
                    if (c414) {
                        v26_116 = (s51_1 + 1.0f);
                        v26_117 = 0x3f800000u;
                        c415 = (v26_116 - v28_154) < legacy(asfloat(((c413) ? v15_18 : v21_32)), (v26_116 - asfloat(v29_109)));
                        if (c415) {
                            c416 = asfloat(v29_109) < v28_154;
                            v26_117 = asuint(fused(asfloat(v27_157), ((c416) ? 0.0f : -1.0f), 1.0f));
                        }
                    }
                    if (!c414) {
                        c417 = abs((fused(v14_27, v19_72, v28_154) - asfloat(v29_109))) < legacy(v14_27, v19_72);
                        v26_117 = (c417) ? asuint((1.0f - asfloat(v27_157))) : 0x3f800000u;
                    }
                    v20_66 = (v20_65 + v23_63);
                    v22_70 = (v22_69 + v25_60);
                    v23_64 = legacy(v23_63, asfloat(v12_19));
                    v25_61 = legacy(v25_60, asfloat(v12_19));
                    v9_54 = (v9_53 + v18_55);
                    v18_56 = legacy(v18_55, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v23_64, asfloat(v24_4), v20_66), fused(v25_61, asfloat(v24_4), v22_70))), 0.0f); v27_160 = asuint(t.x); }
                    v19_73 = legacy(v19_72, asfloat(v12_19));
                    v29_110 = fused(v18_56, asfloat(v24_4), v9_54);
                    c418 = 0.0f > asfloat(v27_160);
                    v28_159 = 0x7fffffffu & v27_160;
                    v27_161 = (c418) ? v13_42 : asuint(legacy(((c402 || c418) ? 1.0f : 0.0f), asfloat(v17_32)));
                    c419 = 0xffffffffu == v16_19;
                    if (c419) {
                        v26_120 = (s51_1 + 1.0f);
                        v26_121 = 0x3f800000u;
                        c420 = (v26_120 - v29_110) < legacy(asfloat(((c418) ? v15_18 : v21_32)), (v26_120 - asfloat(v28_159)));
                        if (c420) {
                            c421 = asfloat(v28_159) < v29_110;
                            v26_121 = asuint(fused(asfloat(v27_161), ((c421) ? 0.0f : -1.0f), 1.0f));
                        }
                    }
                    if (!c419) {
                        c422 = abs((fused(v14_27, v19_73, v29_110) - asfloat(v28_159))) < legacy(v14_27, v19_73);
                        v26_121 = (c422) ? asuint((1.0f - asfloat(v27_161))) : 0x3f800000u;
                    }
                    v20_67 = (v20_66 + v23_64);
                    v22_71 = (v22_70 + v25_61);
                    v23_65 = legacy(v23_64, asfloat(v12_19));
                    v25_62 = legacy(v25_61, asfloat(v12_19));
                    v9_55 = (v9_54 + v18_56);
                    v18_57 = legacy(v18_56, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v23_65, asfloat(v24_4), v20_67), fused(v25_62, asfloat(v24_4), v22_71))), 0.0f); v28_162 = asuint(t.x); }
                    v19_74 = legacy(v19_73, asfloat(v12_19));
                    c423 = 0.0f > asfloat(v28_162);
                    v29_112 = 0x7fffffffu & v28_162;
                    v27_165 = fused(v18_57, asfloat(v24_4), v9_55);
                    v26_124 = (c423) ? v13_42 : asuint(legacy(((c402 || c423) ? 1.0f : 0.0f), asfloat(v17_32)));
                    c424 = 0xffffffffu == v16_19;
                    if (c424) {
                        v28_163 = (s51_1 + 1.0f);
                        v28_164 = 0x3f800000u;
                        c425 = (v28_163 - v27_165) < legacy(asfloat(((c423) ? v15_18 : v21_32)), (v28_163 - asfloat(v29_112)));
                        if (c425) {
                            c426 = asfloat(v29_112) < v27_165;
                            v28_164 = asuint(fused(asfloat(v26_124), ((c426) ? 0.0f : -1.0f), 1.0f));
                        }
                    }
                    if (!c424) {
                        c427 = abs((fused(v14_27, v19_74, v27_165) - asfloat(v29_112))) < legacy(v14_27, v19_74);
                        v28_164 = (c427) ? asuint((1.0f - asfloat(v26_124))) : 0x3f800000u;
                    }
                    v22_72 = (v22_71 + v25_62);
                    v25_63 = legacy(v25_62, asfloat(v12_19));
                    v20_68 = (v20_67 + v23_65);
                    v26_126 = legacy(v23_65, asfloat(v12_19));
                    v28_166 = legacy(v19_74, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v26_126, asfloat(v24_4), v20_68), fused(v25_63, asfloat(v24_4), v22_72))), 0.0f); v29_113 = asuint(t.x); }
                    v23_67 = (v9_55 + v18_57);
                    v27_170 = legacy(v18_57, asfloat(v12_19));
                    v19_75 = fused(v27_170, asfloat(v24_4), v23_67);
                    c428 = 0.0f > asfloat(v29_113);
                    v18_58 = 0x7fffffffu & v29_113;
                    v9_57 = (c428) ? v13_42 : asuint(legacy(((c402 || c428) ? 1.0f : 0.0f), asfloat(v17_32)));
                    c429 = 0xffffffffu == v16_19;
                    if (c429) {
                        v29_114 = (s51_1 + 1.0f);
                        v29_115 = 0x3f800000u;
                        c430 = (v29_114 - v19_75) < legacy(asfloat(((c428) ? v15_18 : v21_32)), (v29_114 - asfloat(v18_58)));
                        if (c430) {
                            c431 = asfloat(v18_58) < v19_75;
                            v29_115 = asuint(fused(asfloat(v9_57), ((c431) ? 0.0f : -1.0f), 1.0f));
                        }
                    }
                    if (!c429) {
                        c432 = abs((fused(v14_27, v28_166, v19_75) - asfloat(v18_58))) < legacy(v14_27, v28_166);
                        v29_115 = (c432) ? asuint((1.0f - asfloat(v9_57))) : 0x3f800000u;
                    }
                    v18_61 = (v20_68 + v26_126);
                    v9_59 = (v22_72 + v25_63);
                    v19_77 = legacy(v25_63, asfloat(v12_19));
                    v20_69 = legacy(v26_126, asfloat(v12_19));
                    v23_68 = (v23_67 + v27_170);
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v20_69, asfloat(v24_4), v18_61), fused(v19_77, asfloat(v24_4), v9_59))), 0.0f); v30_123 = asuint(t.x); }
                    v25_65 = legacy(v27_170, asfloat(v12_19));
                    v26_127 = fused(v25_65, asfloat(v24_4), v23_68);
                    c433 = 0.0f > asfloat(v30_123);
                    v7_53 = legacy(v28_166, asfloat(v12_19));
                    v28_167 = 0x7fffffffu & v30_123;
                    v27_172 = (c433) ? v13_42 : asuint(legacy(((c402 || c433) ? 1.0f : 0.0f), asfloat(v17_32)));
                    c434 = 0xffffffffu == v16_19;
                    if (c434) {
                        v29_117 = (s51_1 + 1.0f);
                        v29_118 = 0x3f800000u;
                        c435 = (v29_117 - v26_127) < legacy(asfloat(((c433) ? v15_18 : v21_32)), (v29_117 - asfloat(v28_167)));
                        if (c435) {
                            c436 = asfloat(v28_167) < v26_127;
                            v29_118 = asuint(fused(asfloat(v27_172), ((c436) ? 0.0f : -1.0f), 1.0f));
                        }
                    }
                    if (!c434) {
                        c437 = abs((fused(v14_27, v7_53, v26_127) - asfloat(v28_167))) < legacy(v14_27, v7_53);
                        v29_118 = (c437) ? asuint((1.0f - asfloat(v27_172))) : 0x3f800000u;
                    }
                    v24_5 = legacy(asfloat(v12_19), asfloat(v24_4));
                    v9_60 = (fused(v24_5, v25_65, v25_65) + v23_68);
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2((fused(v24_5, v20_69, v20_69) + v18_61), (fused(v24_5, v19_77, v19_77) + v9_59))), 0.0f); v18_63 = asuint(t.x); }
                    c438 = 0.0f > asfloat(v18_63);
                    v18_64 = 0x7fffffffu & v18_63;
                    v13_43 = (c438) ? v13_42 : asuint(legacy(((c402 || c438) ? 1.0f : 0.0f), asfloat(v17_32)));
                    c439 = 0xffffffffu == v16_19;
                    if (c439) {
                        v7_54 = (s51_1 + 1.0f);
                        v7_55 = 0x3f800000u;
                        c440 = (v7_54 - v9_60) < legacy(asfloat(((c438) ? v15_18 : v21_32)), (v7_54 - asfloat(v18_64)));
                        if (c440) {
                            c441 = asfloat(v18_64) < v9_60;
                            v7_55 = asuint(fused(asfloat(v13_43), ((c441) ? 0.0f : -1.0f), 1.0f));
                        }
                    }
                    if (!c439) {
                        v7_57 = legacy(v7_53, asfloat(v12_19));
                        c442 = abs((fused(v14_27, v7_57, v9_60) - asfloat(v18_64))) < legacy(v14_27, v7_57);
                        v7_55 = (c442) ? asuint((1.0f - asfloat(v13_43))) : 0x3f800000u;
                    }
                    v7_59 = legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(asfloat(v31_110), asfloat(v19_62)), asfloat(v31_112)), asfloat(v27_146)), asfloat(v27_149)), asfloat(v26_113)), asfloat(v26_117)), asfloat(v26_121)), asfloat(v28_164)), asfloat(v29_115)), asfloat(v29_118)), asfloat(v7_55));
                }
                if (!c382) {
                    c443 = 0xffffffffu == v16_19;
                    if (c443) {
                        v18_65 = (s51_1 + 1.0f);
                        v18_66 = 0x3f800000u;
                        c444 = (v18_65 - v26_103) < legacy(asfloat(((c381) ? v15_18 : v21_32)), (v18_65 - asfloat(v30_100)));
                        if (c444) {
                            c445 = asfloat(v30_100) < v26_103;
                            v18_66 = asuint(fused(((c445) ? 0.0f : -1.0f), asfloat(v29_99), 1.0f));
                        }
                    }
                    if (!c443) {
                        c446 = abs((fused(v14_27, v23_52, v26_103) - asfloat(v30_100))) < legacy(v14_27, v23_52);
                        v18_66 = (c446) ? asuint((1.0f - asfloat(v29_99))) : 0x3f800000u;
                    }
                    v26_133 = (v7_40 + v27_142);
                    v27_174 = legacy(v27_142, asfloat(v12_19));
                    v29_121 = (v9_43 + v25_52);
                    v30_126 = legacy(v25_52, asfloat(v12_19));
                    v25_67 = (v22_59 + v28_139);
                    v31_124 = legacy(v28_139, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v27_174, asfloat(v24_4), v26_133), fused(v30_126, asfloat(v24_4), v29_121))), 0.0f); v9_64 = asuint(t.x); }
                    v7_61 = legacy(v23_52, asfloat(v12_19));
                    v22_77 = fused(v31_124, asfloat(v24_4), v25_67);
                    c447 = 0.0f > asfloat(v9_64);
                    v23_69 = 0x7fffffffu & v9_64;
                    v9_65 = (c447) ? v13_42 : v17_32;
                    c448 = 0xffffffffu == v16_19;
                    if (c448) {
                        v28_168 = (s51_1 + 1.0f);
                        v32_88 = 0x3f800000u;
                        c449 = (v28_168 - v22_77) < legacy(asfloat(((c447) ? v15_18 : v21_32)), (v28_168 - asfloat(v23_69)));
                        if (c449) {
                            c450 = asfloat(v23_69) < v22_77;
                            v32_88 = asuint(fused(((c450) ? 0.0f : -1.0f), asfloat(v9_65), 1.0f));
                        }
                    }
                    if (!c448) {
                        c451 = abs((fused(v14_27, v7_61, v22_77) - asfloat(v23_69))) < legacy(v14_27, v7_61);
                        v32_88 = (c451) ? asuint((1.0f - asfloat(v9_65))) : 0x3f800000u;
                    }
                    v9_67 = (v26_133 + v27_174);
                    v22_81 = (v29_121 + v30_126);
                    v26_134 = legacy(v27_174, asfloat(v12_19));
                    v28_171 = legacy(v30_126, asfloat(v12_19));
                    v29_122 = legacy(v31_124, asfloat(v12_19));
                    v30_127 = legacy(v7_61, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v26_134, asfloat(v24_4), v9_67), fused(v28_171, asfloat(v24_4), v22_81))), 0.0f); v27_176 = asuint(t.x); }
                    v23_71 = (v25_67 + v31_124);
                    v7_62 = fused(v29_122, asfloat(v24_4), v23_71);
                    c452 = 0.0f > asfloat(v27_176);
                    v27_177 = 0x7fffffffu & v27_176;
                    v18_69 = (c452) ? v13_42 : v17_32;
                    c453 = 0xffffffffu == v16_19;
                    if (c453) {
                        v31_125 = (s51_1 + 1.0f);
                        v31_126 = 0x3f800000u;
                        c454 = (v31_125 - v7_62) < legacy(asfloat(((c452) ? v15_18 : v21_32)), (v31_125 - asfloat(v27_177)));
                        if (c454) {
                            c455 = asfloat(v27_177) < v7_62;
                            v31_126 = asuint(fused(((c455) ? 0.0f : -1.0f), asfloat(v18_69), 1.0f));
                        }
                    }
                    if (!c453) {
                        c456 = abs((fused(v14_27, v30_127, v7_62) - asfloat(v27_177))) < legacy(v14_27, v30_127);
                        v31_126 = (c456) ? asuint((1.0f - asfloat(v18_69))) : 0x3f800000u;
                    }
                    v7_66 = (v9_67 + v26_134);
                    v27_178 = (v22_81 + v28_171);
                    v9_68 = legacy(v26_134, asfloat(v12_19));
                    v18_71 = legacy(v28_171, asfloat(v12_19));
                    v25_69 = legacy(v30_127, asfloat(v12_19));
                    { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v9_68, asfloat(v24_4), v7_66), fused(v18_71, asfloat(v24_4), v27_178))), 0.0f); v26_136 = asuint(t.x); }
                    v22_83 = (v23_71 + v29_122);
                    v23_72 = legacy(v29_122, asfloat(v12_19));
                    v30_128 = fused(v23_72, asfloat(v24_4), v22_83);
                    c457 = 0.0f > asfloat(v26_136);
                    v31_128 = 0x7fffffffu & v26_136;
                    v26_137 = (c457) ? v13_42 : v17_32;
                    c458 = 0xffffffffu == v16_19;
                    if (c458) {
                        v29_123 = (s51_1 + 1.0f);
                        v29_124 = 0x3f800000u;
                        c459 = (v29_123 - v30_128) < legacy(asfloat(((c457) ? v15_18 : v21_32)), (v29_123 - asfloat(v31_128)));
                        if (c459) {
                            c460 = asfloat(v31_128) < v30_128;
                            v29_124 = asuint(fused(((c460) ? 0.0f : -1.0f), asfloat(v26_137), 1.0f));
                        }
                    }
                    if (!c458) {
                        c461 = abs((fused(v14_27, v25_69, v30_128) - asfloat(v31_128))) < legacy(v14_27, v25_69);
                        v29_124 = (c461) ? asuint((1.0f - asfloat(v26_137))) : 0x3f800000u;
                    }
                    v26_139 = (v7_66 + v9_68);
                    v27_179 = (v27_178 + v18_71);
                    { float4 t = tex(e_0_540).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(tex(e_0_540), float2(fused((legacy(v20_53, v32_72) - v26_139), asfloat(v24_4), v26_139), fused((legacy(v34_9, v32_72) - v27_179), asfloat(v24_4), v27_179))), 0.0f); v7_68 = t.x; }
                    c462 = 0.0f > v7_68;
                    v7_59 = legacy(legacy(legacy(asfloat(v32_88), asfloat(v18_66)), asfloat(v31_126)), asfloat(v29_124));
                }
            }
        }
    }
    if (c0 && (c1 && (c72 && (!c73 && (c353 && ((c365 ? (!c382 && c462) : (c366 && (!c382 && c462))))))))) wave_flags[1u * 4u + (gi >> 6u)] = 1u;
    GroupMemoryBarrierWithGroupSync();
    bool wave_any1 = wave_flags[1u * 4u + (gi >> 6u)] != 0u;
    if (c0 && (c1 && (c72 && (!c73 && (c353 && ((c365 ? !c382 : (c366 && !c382)))))))) {
        if (wave_any1) {
            v29_127 = (asfloat(v12_19) * v9_68);
            v28_173 = (asfloat(v12_19) * v18_71);
            v20_72 = (v22_83 + v23_72);
            v22_84 = (asfloat(v12_19) * v23_72);
            v9_69 = (asfloat(v12_19) * v25_69);
            { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v29_127, asfloat(v24_4), v26_139), fused(v28_173, asfloat(v24_4), v27_179))), 0.0f); v19_85 = asuint(t.x); }
            c463 = 0.0f > asfloat(v19_85);
            v23_73 = 0x7fffffffu & v19_85;
            v18_74 = fused(v22_84, asfloat(v24_4), v20_72);
            v19_86 = (c463) ? v13_42 : asuint(legacy(((c463) ? 1.0f : 0.0f), asfloat(v17_32)));
            c464 = 0xffffffffu == v16_19;
            if (c464) {
                v25_70 = (s51_1 + 1.0f);
                v30_133 = 0x3f800000u;
                c465 = (v25_70 - v18_74) < legacy(asfloat(((c463) ? v15_18 : v21_32)), (v25_70 - asfloat(v23_73)));
                if (c465) {
                    c466 = asfloat(v23_73) < v18_74;
                    v30_133 = asuint(fused(asfloat(v19_86), ((c466) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c464) {
                c467 = abs((fused(v9_69, v14_27, v18_74) - asfloat(v23_73))) < legacy(v9_69, v14_27);
                v30_133 = (c467) ? asuint((1.0f - asfloat(v19_86))) : 0x3f800000u;
            }
            v18_78 = (v26_139 + v29_127);
            v25_73 = (asfloat(v12_19) * v29_127);
            v19_88 = (v27_179 + v28_173);
            v23_74 = (asfloat(v12_19) * v28_173);
            v20_73 = (v20_72 + v22_84);
            v22_85 = (asfloat(v12_19) * v22_84);
            v7_69 = legacy(asfloat(v30_133), v7_59);
            { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v25_73, asfloat(v24_4), v18_78), fused(v23_74, asfloat(v24_4), v19_88))), 0.0f); v26_141 = asuint(t.x); }
            v9_70 = (asfloat(v12_19) * v9_69);
            v29_128 = fused(v22_85, asfloat(v24_4), v20_73);
            c468 = 0.0f > asfloat(v26_141);
            v28_174 = 0x7fffffffu & v26_141;
            v27_183 = (c468) ? v13_42 : asuint(legacy(((c468) ? 1.0f : 0.0f), asfloat(v17_32)));
            c469 = 0xffffffffu == v16_19;
            if (c469) {
                v26_142 = (s51_1 + 1.0f);
                v26_143 = 0x3f800000u;
                c470 = (v26_142 - v29_128) < legacy(asfloat(((c468) ? v15_18 : v21_32)), (v26_142 - asfloat(v28_174)));
                if (c470) {
                    c471 = asfloat(v28_174) < v29_128;
                    v26_143 = asuint(fused(asfloat(v27_183), ((c471) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c469) {
                c472 = abs((fused(v9_70, v14_27, v29_128) - asfloat(v28_174))) < legacy(v9_70, v14_27);
                v26_143 = (c472) ? asuint((1.0f - asfloat(v27_183))) : 0x3f800000u;
            }
            v18_79 = (v18_78 + v25_73);
            v19_89 = (v19_88 + v23_74);
            v25_74 = (asfloat(v12_19) * v25_73);
            v23_75 = (asfloat(v12_19) * v23_74);
            v20_74 = (v20_73 + v22_85);
            v22_86 = (asfloat(v12_19) * v22_85);
            { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v25_74, asfloat(v24_4), v18_79), fused(v23_75, asfloat(v24_4), v19_89))), 0.0f); v27_186 = asuint(t.x); }
            v9_71 = (asfloat(v12_19) * v9_70);
            c473 = 0.0f > asfloat(v27_186);
            v29_130 = 0x7fffffffu & v27_186;
            v28_178 = fused(v22_86, asfloat(v24_4), v20_74);
            v27_187 = (c473) ? v13_42 : asuint(legacy(((c473) ? 1.0f : 0.0f), asfloat(v17_32)));
            c474 = 0xffffffffu == v16_19;
            if (c474) {
                v26_146 = (s51_1 + 1.0f);
                v26_147 = 0x3f800000u;
                c475 = (v26_146 - v28_178) < legacy(asfloat(((c473) ? v15_18 : v21_32)), (v26_146 - asfloat(v29_130)));
                if (c475) {
                    c476 = asfloat(v29_130) < v28_178;
                    v26_147 = asuint(fused(asfloat(v27_187), ((c476) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c474) {
                c477 = abs((fused(v9_71, v14_27, v28_178) - asfloat(v29_130))) < legacy(v9_71, v14_27);
                v26_147 = (c477) ? asuint((1.0f - asfloat(v27_187))) : 0x3f800000u;
            }
            v18_80 = (v18_79 + v25_74);
            v19_90 = (v19_89 + v23_75);
            v25_75 = (asfloat(v12_19) * v25_74);
            v23_76 = (asfloat(v12_19) * v23_75);
            v20_75 = (v20_74 + v22_86);
            v22_87 = (asfloat(v12_19) * v22_86);
            { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v25_75, asfloat(v24_4), v18_80), fused(v23_76, asfloat(v24_4), v19_90))), 0.0f); v28_182 = asuint(t.x); }
            v9_72 = (asfloat(v12_19) * v9_71);
            c478 = 0.0f > asfloat(v28_182);
            v29_131 = 0x7fffffffu & v28_182;
            v27_191 = fused(v22_87, asfloat(v24_4), v20_75);
            v28_183 = (c478) ? v13_42 : asuint(legacy(((c478) ? 1.0f : 0.0f), asfloat(v17_32)));
            c479 = 0xffffffffu == v16_19;
            if (c479) {
                v26_150 = (s51_1 + 1.0f);
                v26_151 = 0x3f800000u;
                c480 = (v26_150 - v27_191) < legacy(asfloat(((c478) ? v15_18 : v21_32)), (v26_150 - asfloat(v29_131)));
                if (c480) {
                    c481 = asfloat(v29_131) < v27_191;
                    v26_151 = asuint(fused(asfloat(v28_183), ((c481) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c479) {
                c482 = abs((fused(v9_72, v14_27, v27_191) - asfloat(v29_131))) < legacy(v9_72, v14_27);
                v26_151 = (c482) ? asuint((1.0f - asfloat(v28_183))) : 0x3f800000u;
            }
            v18_81 = (v18_80 + v25_75);
            v19_91 = (v19_90 + v23_76);
            v25_76 = (asfloat(v12_19) * v25_75);
            v23_77 = (asfloat(v12_19) * v23_76);
            v20_76 = (v20_75 + v22_87);
            v22_88 = (asfloat(v12_19) * v22_87);
            { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v25_76, asfloat(v24_4), v18_81), fused(v23_77, asfloat(v24_4), v19_91))), 0.0f); v27_195 = asuint(t.x); }
            v9_73 = (asfloat(v12_19) * v9_72);
            c483 = 0.0f > asfloat(v27_195);
            v29_132 = 0x7fffffffu & v27_195;
            v28_187 = fused(v22_88, asfloat(v24_4), v20_76);
            v27_196 = (c483) ? v13_42 : asuint(legacy(((c483) ? 1.0f : 0.0f), asfloat(v17_32)));
            c484 = 0xffffffffu == v16_19;
            if (c484) {
                v26_154 = (s51_1 + 1.0f);
                v26_155 = 0x3f800000u;
                c485 = (v26_154 - v28_187) < legacy(asfloat(((c483) ? v15_18 : v21_32)), (v26_154 - asfloat(v29_132)));
                if (c485) {
                    c486 = asfloat(v29_132) < v28_187;
                    v26_155 = asuint(fused(asfloat(v27_196), ((c486) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c484) {
                c487 = abs((fused(v9_73, v14_27, v28_187) - asfloat(v29_132))) < legacy(v9_73, v14_27);
                v26_155 = (c487) ? asuint((1.0f - asfloat(v27_196))) : 0x3f800000u;
            }
            v18_82 = (v18_81 + v25_76);
            v19_92 = (v19_91 + v23_77);
            v25_77 = (asfloat(v12_19) * v25_76);
            v23_78 = (asfloat(v12_19) * v23_77);
            v20_77 = (v20_76 + v22_88);
            v22_89 = (asfloat(v12_19) * v22_88);
            { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v25_77, asfloat(v24_4), v18_82), fused(v23_78, asfloat(v24_4), v19_92))), 0.0f); v27_199 = asuint(t.x); }
            v9_74 = (asfloat(v12_19) * v9_73);
            v29_133 = fused(v22_89, asfloat(v24_4), v20_77);
            c488 = 0.0f > asfloat(v27_199);
            v28_192 = 0x7fffffffu & v27_199;
            v26_158 = (c488) ? v13_42 : asuint(legacy(((c488) ? 1.0f : 0.0f), asfloat(v17_32)));
            c489 = 0xffffffffu == v16_19;
            if (c489) {
                v27_200 = (s51_1 + 1.0f);
                v27_201 = 0x3f800000u;
                c490 = (v27_200 - v29_133) < legacy(asfloat(((c488) ? v15_18 : v21_32)), (v27_200 - asfloat(v28_192)));
                if (c490) {
                    c491 = asfloat(v28_192) < v29_133;
                    v27_201 = asuint(fused(asfloat(v26_158), ((c491) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c489) {
                c492 = abs((fused(v9_74, v14_27, v29_133) - asfloat(v28_192))) < legacy(v9_74, v14_27);
                v27_201 = (c492) ? asuint((1.0f - asfloat(v26_158))) : 0x3f800000u;
            }
            v26_160 = (v18_82 + v25_77);
            v19_93 = (v19_92 + v23_78);
            v25_78 = (asfloat(v12_19) * v25_77);
            v23_79 = (asfloat(v12_19) * v23_78);
            v20_78 = (v20_77 + v22_89);
            v22_90 = (asfloat(v12_19) * v22_89);
            { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused(v25_78, asfloat(v24_4), v26_160), fused(v23_79, asfloat(v24_4), v19_93))), 0.0f); v28_195 = asuint(t.x); }
            v29_135 = fused(v22_90, asfloat(v24_4), v20_78);
            c493 = 0.0f > asfloat(v28_195);
            v28_196 = 0x7fffffffu & v28_195;
            v7_74 = (asfloat(v12_19) * v9_74);
            v27_204 = (c493) ? v13_42 : asuint(legacy(((c493) ? 1.0f : 0.0f), asfloat(v17_32)));
            c494 = 0xffffffffu == v16_19;
            if (c494) {
                v9_75 = (s51_1 + 1.0f);
                v9_76 = 0x3f800000u;
                c495 = (v9_75 - v29_135) < legacy(asfloat(((c493) ? v15_18 : v21_32)), (v9_75 - asfloat(v28_196)));
                if (c495) {
                    c496 = asfloat(v28_196) < v29_135;
                    v9_76 = asuint(fused(asfloat(v27_204), ((c496) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c494) {
                c497 = abs((fused(v7_74, v14_27, v29_135) - asfloat(v28_196))) < legacy(v7_74, v14_27);
                v9_76 = (c497) ? asuint((1.0f - asfloat(v27_204))) : 0x3f800000u;
            }
            { float4 t = heap_tex(heap1_1).SampleLevel(SAMPLER_000001b6_00c00000_14000000_00000000, nudged(heap_tex(heap1_1), float2(fused((asfloat(v12_19) * v25_78), asfloat(v24_4), (v26_160 + v25_78)), fused((asfloat(v12_19) * v23_79), asfloat(v24_4), (v19_93 + v23_79)))), 0.0f); v23_81 = asuint(t.x); }
            v19_97 = fused((asfloat(v12_19) * v22_90), asfloat(v24_4), (v20_78 + v22_90));
            c498 = 0.0f > asfloat(v23_81);
            v17_34 = 0x7fffffffu & v23_81;
            v13_44 = (c498) ? v13_42 : asuint(legacy(((c498) ? 1.0f : 0.0f), asfloat(v17_32)));
            c499 = 0xffffffffu == v16_19;
            if (c499) {
                v18_86 = (s51_1 + 1.0f);
                v7_75 = 0x3f800000u;
                c500 = (v18_86 - v19_97) < legacy(asfloat(((c498) ? v15_18 : v21_32)), (v18_86 - asfloat(v17_34)));
                if (c500) {
                    c501 = asfloat(v17_34) < v19_97;
                    v7_75 = asuint(fused(asfloat(v13_44), ((c501) ? 0.0f : -1.0f), 1.0f));
                }
            }
            if (!c499) {
                v21_33 = (asfloat(v12_19) * v7_74);
                c502 = abs((fused(v21_33, v14_27, v19_97) - asfloat(v17_34))) < legacy(v21_33, v14_27);
                v7_75 = (c502) ? asuint((1.0f - asfloat(v13_44))) : 0x3f800000u;
            }
            v7_59 = legacy(asfloat(v7_75), legacy(asfloat(v9_76), legacy(asfloat(v27_201), legacy(asfloat(v26_155), legacy(asfloat(v26_151), legacy(asfloat(v26_147), legacy(asfloat(v26_143), v7_69)))))));
        }
    }
    if (c0 && (c1 && (c72 && (!c73 && (c353 && (c365 || c366)))))) {
        v9_81 = fused((-1.0f + v7_59), v10_10, 1.0f);
        v8_44 = asuint(legacy(saturate(fused((v7_59 - v9_81), saturate(legacy(asfloat(v11_17), asfloat(v2_7))), v9_81)), asfloat(v8_44)));
    }
    if (c0 && (c1 && (c72 && !c73))) {
        { uint2 w = cbv_at(e_1_120, 88u); s0_53 = asfloat(cb_dword(w, 0u)); }
        v8_30 = asuint(fused(s0_53, (1.0f - asfloat(v8_44)), asfloat(v8_44)));
        v3_29 = asuint(fused(s0_53, (1.0f - asfloat(v3_83)), asfloat(v3_83)));
        v4_24 = asuint(fused(s0_53, (1.0f - asfloat(v4_70)), asfloat(v4_70)));
        v5_12 = asuint(fused(s0_53, (1.0f - asfloat(v5_40)), asfloat(v5_40)));
    }
    if (c0 && c1) {
        v7_79 = asuint(sqrt(asfloat(v8_30)));
        c503 = 0xffffffffu == v6_31;
        rwtex(e_0_7e0)[uint2(v0_2, v1_2)] = asfloat(uint4(v7_79, v7_79, v7_79, v7_79));
        rwtex(e_0_7c0)[uint2(v0_2, v1_2)] = asfloat(uint4(v3_29, v4_24, v5_12, v3_29));
    }
    bool mark = c0 && (c1 && c503);
    if (WaveActiveAnyTrue(mark) && WaveIsFirstLane())
    {
        uint2 wh = raw_const(e_1_80, sh_1_80, 0x44u);                          // 0x7dfc
        uint nx = (uint(asfloat(view_dword(wh, 0u))) + 15u) >> 4u;      // 0x7e08, 0x7e1c, 0x7e24
        uint ny = (uint(asfloat(view_dword(wh, 1u))) + 15u) >> 4u;      // 0x7e0c, 0x7e20, 0x7e28
        uint i = (nx * (s86_1 >> 4u) + (s87_1 >> 4u)) + ((ny * nx) << 1u);  // 0x7df0-0x7e3c
        uint w = typed_rw_x(e_0_780, i) | 0x4000u;                   // 0x7e44, 0x7e54
        typed_rw_store(e_0_780, i, w);                               // 0x7e68
    }
}
