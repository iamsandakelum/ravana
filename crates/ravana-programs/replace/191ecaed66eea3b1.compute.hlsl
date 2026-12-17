// 191ecaed66eea3b1, compute: the sun tiled cascade shadow renderer, a host thread a console lane (work in progress: the shadow part not yet named).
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

// The flags of each of the 32 materials the G-buffer names by its id.
static const uint MATERIAL_FLAGS[32] = {
    0x0u, 0x1u, 0x4u, 0x2u, 0x40u, 0x10u, 0x80u, 0x8u, 0x1000u, 0x200u, 0x4000u, 0x8000u, 0x18000u, 0x5u, 0x8001u, 0x18001u,
    0x3u, 0x1001u, 0xcu, 0x2cu, 0xau, 0x422u, 0x622u, 0x240u, 0x8040u, 0x8200u, 0x21000u, 0x21010u, 0x40000u, 0x2020u, 0x0u, 0x0u,
};

[shader("compute")]
[numthreads(16, 16, 1)]
void main(uint3 group_id : SV_GroupID, uint3 thread : SV_GroupThreadID, uint gi : SV_GroupIndex)
{
    uint heap0_1 = 0u;
    precise float camera_x = 0.0f;
    precise float s0_10 = 0.0f;
    uint s0_11 = 0u;
    uint s0_12 = 0u;
    precise float unproject_zx = 0.0f;
    precise float s0_29 = 0.0f;
    precise float flow_scale = 0.0f;
    precise float sun_x = 0.0f;
    precise float s0_6 = 0.0f;
    uint s0_8 = 0u;
    uint s0_9 = 0u;
    precise float light_m02 = 0.0f;
    precise float unproject_xx = 0.0f;
    uint flow_edge = 0u;
    precise float s10_4 = 0.0f;
    precise float s10_5 = 0.0f;
    precise float s10_6 = 0.0f;
    precise float light_m03 = 0.0f;
    precise float unproject_xy = 0.0f;
    precise float s11_3 = 0.0f;
    precise float s11_4 = 0.0f;
    precise float s11_5 = 0.0f;
    precise float light_m10 = 0.0f;
    precise float unproject_x0 = 0.0f;
    precise float s12_3 = 0.0f;
    precise float s12_4 = 0.0f;
    precise float s12_5 = 0.0f;
    precise float s12_6 = 0.0f;
    precise float s12_7 = 0.0f;
    precise float light_m11 = 0.0f;
    precise float unproject_yx = 0.0f;
    precise float s13_3 = 0.0f;
    precise float s13_4 = 0.0f;
    precise float s13_5 = 0.0f;
    precise float s13_6 = 0.0f;
    precise float s13_7 = 0.0f;
    precise float light_m12 = 0.0f;
    precise float unproject_yy = 0.0f;
    precise float s14_3 = 0.0f;
    precise float s14_4 = 0.0f;
    precise float s14_5 = 0.0f;
    precise float s14_6 = 0.0f;
    precise float s14_7 = 0.0f;
    precise float light_m13 = 0.0f;
    precise float s15_10 = 0.0f;
    uint s15_11 = 0u;
    precise float s15_12 = 0.0f;
    precise float s15_13 = 0.0f;
    precise float s15_14 = 0.0f;
    precise float unproject_y0 = 0.0f;
    precise float s15_3 = 0.0f;
    precise float s15_4 = 0.0f;
    precise float s15_5 = 0.0f;
    precise float s15_6 = 0.0f;
    uint s15_7 = 0u;
    precise float s15_8 = 0.0f;
    uint s15_9 = 0u;
    precise float view_right_x = 0.0f;
    precise float s16_10 = 0.0f;
    precise float s16_11 = 0.0f;
    precise float s16_12 = 0.0f;
    uint s16_14 = 0u;
    precise float s16_15 = 0.0f;
    precise float s16_16 = 0.0f;
    precise float s16_17 = 0.0f;
    precise float s16_2 = 0.0f;
    uint s16_3 = 0u;
    precise float s16_4 = 0.0f;
    precise float s16_5 = 0.0f;
    precise float s16_6 = 0.0f;
    uint s16_7 = 0u;
    uint s16_8 = 0u;
    precise float s16_9 = 0.0f;
    precise float view_right_y = 0.0f;
    precise float s17_11 = 0.0f;
    precise float s17_12 = 0.0f;
    precise float s17_13 = 0.0f;
    precise float s17_14 = 0.0f;
    precise float s17_2 = 0.0f;
    precise float s17_3 = 0.0f;
    precise float s17_4 = 0.0f;
    precise float s17_5 = 0.0f;
    precise float s17_6 = 0.0f;
    precise float s17_7 = 0.0f;
    precise float s17_8 = 0.0f;
    precise float s17_9 = 0.0f;
    precise float view_right_z = 0.0f;
    precise float s18_10 = 0.0f;
    uint s18_12 = 0u;
    uint s18_13 = 0u;
    precise float s18_14 = 0.0f;
    precise float s18_15 = 0.0f;
    precise float s18_2 = 0.0f;
    precise float s18_3 = 0.0f;
    precise float s18_4 = 0.0f;
    uint s18_5 = 0u;
    uint s18_6 = 0u;
    precise float s18_7 = 0.0f;
    precise float s18_8 = 0.0f;
    precise float s18_9 = 0.0f;
    precise float frustum_x = 0.0f;
    precise float s19_10 = 0.0f;
    precise float s19_11 = 0.0f;
    precise float s19_12 = 0.0f;
    precise float s19_13 = 0.0f;
    precise float s19_2 = 0.0f;
    precise float s19_3 = 0.0f;
    precise float s19_4 = 0.0f;
    precise float s19_5 = 0.0f;
    precise float s19_6 = 0.0f;
    precise float s19_7 = 0.0f;
    precise float s19_8 = 0.0f;
    precise float camera_y = 0.0f;
    precise float unproject_zy = 0.0f;
    precise float flow_strength = 0.0f;
    precise float sun_y = 0.0f;
    precise float s1_6 = 0.0f;
    precise float s1_8 = 0.0f;
    precise float view_up_x = 0.0f;
    uint s20_11 = 0u;
    precise float s20_12 = 0.0f;
    uint shadow_options = 0u;
    precise float s20_3 = 0.0f;
    uint s20_4 = 0u;
    precise float s20_5 = 0.0f;
    precise float s20_6 = 0.0f;
    precise float s20_7 = 0.0f;
    precise float view_up_y = 0.0f;
    precise float s21_10 = 0.0f;
    precise float s21_2 = 0.0f;
    uint s21_3 = 0u;
    precise float s21_4 = 0.0f;
    precise float s21_5 = 0.0f;
    uint s21_6 = 0u;
    precise float view_up_z = 0.0f;
    precise float s22_10 = 0.0f;
    precise float s22_2 = 0.0f;
    uint s22_3 = 0u;
    precise float s22_4 = 0.0f;
    precise float s22_5 = 0.0f;
    uint s22_6 = 0u;
    precise float frustum_y = 0.0f;
    precise float s23_10 = 0.0f;
    precise float s23_2 = 0.0f;
    uint s23_3 = 0u;
    precise float s23_4 = 0.0f;
    precise float s23_5 = 0.0f;
    uint s23_6 = 0u;
    precise float s24_1 = 0.0f;
    uint s24_2 = 0u;
    uint s24_3 = 0u;
    precise float s25_1 = 0.0f;
    uint s25_2 = 0u;
    uint s25_3 = 0u;
    precise float s26_1 = 0.0f;
    uint s26_2 = 0u;
    uint s26_3 = 0u;
    precise float s27_1 = 0.0f;
    uint s27_2 = 0u;
    uint s27_3 = 0u;
    precise float s28_1 = 0.0f;
    uint s28_2 = 0u;
    uint s28_3 = 0u;
    precise float s28_4 = 0.0f;
    precise float s29_1 = 0.0f;
    uint s29_2 = 0u;
    uint s29_3 = 0u;
    precise float s29_4 = 0.0f;
    precise float camera_z = 0.0f;
    uint s2_10 = 0u;
    uint s2_11 = 0u;
    uint s2_12 = 0u;
    precise float unproject_z0 = 0.0f;
    precise float flow_power = 0.0f;
    precise float sun_z = 0.0f;
    uint s2_6 = 0u;
    uint s2_7 = 0u;
    precise float s2_8 = 0.0f;
    precise float s30_1 = 0.0f;
    uint s30_2 = 0u;
    uint s30_3 = 0u;
    precise float s30_4 = 0.0f;
    precise float s31_1 = 0.0f;
    uint s31_2 = 0u;
    precise float s31_3 = 0.0f;
    precise float s31_4 = 0.0f;
    precise float detail_amplitude = 0.0f;
    precise float s32_2 = 0.0f;
    precise float s32_3 = 0.0f;
    uint s32_4 = 0u;
    precise float detail_tiling = 0.0f;
    precise float s33_2 = 0.0f;
    precise float s33_3 = 0.0f;
    uint s33_4 = 0u;
    precise float s34_1 = 0.0f;
    precise float s34_2 = 0.0f;
    uint s34_3 = 0u;
    precise float s35_1 = 0.0f;
    precise float s35_2 = 0.0f;
    uint s35_3 = 0u;
    precise float s35_4 = 0.0f;
    precise float s36_1 = 0.0f;
    precise float s37_1 = 0.0f;
    precise float s38_1 = 0.0f;
    precise float s39_1 = 0.0f;
    precise float camera_w = 0.0f;
    uint tile_flag_8 = 0u;
    precise float unproject_w = 0.0f;
    precise float flow_unused = 0.0f;
    precise float sun_w = 0.0f;
    precise float s3_7 = 0.0f;
    uint s3_9 = 0u;
    precise float s40_1 = 0.0f;
    precise float s41_1 = 0.0f;
    precise float s42_1 = 0.0f;
    uint s42_2 = 0u;
    precise float s43_1 = 0.0f;
    precise float s44_1 = 0.0f;
    precise float s45_1 = 0.0f;
    uint s46_1 = 0u;
    precise float s47_1 = 0.0f;
    precise float origin_x = 0.0f;
    uint s52_2 = 0u;
    precise float origin_y = 0.0f;
    precise float s53_2 = 0.0f;
    precise float origin_z = 0.0f;
    uint s54_2 = 0u;
    precise float march_bias = 0.0f;
    precise float s56_1 = 0.0f;
    precise float s57_1 = 0.0f;
    precise float s58_1 = 0.0f;
    precise float s59_1 = 0.0f;
    precise float target_width = 0.0f;
    precise float target_height = 0.0f;
    precise float width_reciprocal = 0.0f;
    precise float height_reciprocal = 0.0f;
    precise float light_m20 = 0.0f;
    precise float light_m21 = 0.0f;
    precise float light_m22 = 0.0f;
    precise float light_m23 = 0.0f;
    precise float jitter_x = 0.0f;
    precise float jitter_y = 0.0f;
    uint tile_flags = 0u;
    uint tile_top = 0u;
    uint tile_left = 0u;
    uint tile_flags_2004 = 0u;
    precise float thickness_scale = 0.0f;
    uint s89_1 = 0u;
    precise float light_m00 = 0.0f;
    uint s8_10 = 0u;
    uint s8_13 = 0u;
    precise float s8_14 = 0.0f;
    precise float s8_15 = 0.0f;
    precise float depth_scale = 0.0f;
    precise float far_depth_scale = 0.0f;
    precise float s8_4 = 0.0f;
    uint s8_5 = 0u;
    uint s8_6 = 0u;
    precise float s8_8 = 0.0f;
    precise float s8_9 = 0.0f;
    precise float light_m01 = 0.0f;
    precise float depth_bias = 0.0f;
    precise float s9_3 = 0.0f;
    precise float s9_4 = 0.0f;
    precise float s9_5 = 0.0f;
    precise float s9_6 = 0.0f;
    uint pixel_x = 0u;
    precise float ndc_y = 0.0f;
    uint normal_z = 0u;
    precise float flowed_z = 0.0f;
    precise float blended_z = 0.0f;
    precise float v10_8 = 0.0f;
    uint normal_x = 0u;
    precise float flowed_x = 0.0f;
    precise float blended_x = 0.0f;
    uint v11_15 = 0u;
    uint octahedral_low_bits = 0u;
    precise float octahedral_x = 0.0f;
    precise float flowed_y = 0.0f;
    precise float blended_y = 0.0f;
    uint v12_13 = 0u;
    precise float octahedral_y = 0.0f;
    uint normal_y = 0u;
    uint stencil_texel = 0u;
    precise float v13_11 = 0.0f;
    precise float v13_13 = 0.0f;
    precise float v13_14 = 0.0f;
    precise float v13_16 = 0.0f;
    uint v13_20 = 0u;
    uint v13_21 = 0u;
    uint v13_22 = 0u;
    precise float v13_6 = 0.0f;
    precise float v13_7 = 0.0f;
    precise float v13_9 = 0.0f;
    precise float depth_ray_y = 0.0f;
    precise float v14_11 = 0.0f;
    precise float v14_13 = 0.0f;
    precise float v14_16 = 0.0f;
    precise float v14_17 = 0.0f;
    precise float v14_18 = 0.0f;
    precise float last_row = 0.0f;
    precise float pixel_ndc_y = 0.0f;
    precise float below_ndc_y = 0.0f;
    precise float v15_10 = 0.0f;
    uint v15_12 = 0u;
    uint last_row_index = 0u;
    precise float beside_ndc_x = 0.0f;
    precise float depth_ray_z = 0.0f;
    uint v16_12 = 0u;
    precise float depth_beside = 0.0f;
    precise float depth_ray_x = 0.0f;
    precise float v16_8 = 0.0f;
    precise float octahedral_fold = 0.0f;
    precise float flowed_rsq = 0.0f;
    precise float v17_15 = 0.0f;
    precise float v17_17 = 0.0f;
    uint v17_21 = 0u;
    uint v17_23 = 0u;
    uint material_flags = 0u;
    precise float flow_c = 0.0f;
    precise float flow_bend_c = 0.0f;
    precise float flow_bend_b = 0.0f;
    uint v18_12 = 0u;
    precise float v18_15 = 0.0f;
    precise float v18_16 = 0.0f;
    precise float v18_17 = 0.0f;
    precise float v18_18 = 0.0f;
    precise float v18_19 = 0.0f;
    precise float normal_scale = 0.0f;
    uint v18_20 = 0u;
    precise float v18_23 = 0.0f;
    uint v18_25 = 0u;
    uint v18_26 = 0u;
    precise float v18_27 = 0.0f;
    uint v18_28 = 0u;
    uint column_step = 0u;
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
    precise float face_y = 0.0f;
    precise float face_normal_x = 0.0f;
    precise float unscaled_normal_y = 0.0f;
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
    precise float texel_row = 0.0f;
    precise float v19_31 = 0.0f;
    precise float v19_40 = 0.0f;
    precise float v19_44 = 0.0f;
    precise float v19_45 = 0.0f;
    precise float v19_46 = 0.0f;
    precise float v19_47 = 0.0f;
    precise float v19_48 = 0.0f;
    precise float v19_49 = 0.0f;
    precise float v19_53 = 0.0f;
    precise float beside_dx = 0.0f;
    precise float face_normal_z = 0.0f;
    precise float v19_9 = 0.0f;
    uint pixel_y = 0u;
    precise float octahedral_z = 0.0f;
    precise float v20_16 = 0.0f;
    precise float v20_17 = 0.0f;
    precise float v20_22 = 0.0f;
    precise float v20_25 = 0.0f;
    uint v20_26 = 0u;
    precise float v20_28 = 0.0f;
    precise float v20_29 = 0.0f;
    uint row_step = 0u;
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
    precise float face_normal_y = 0.0f;
    uint texel_y = 0u;
    uint v21_10 = 0u;
    precise float v21_12 = 0.0f;
    uint v21_16 = 0u;
    precise float v21_17 = 0.0f;
    uint v21_3 = 0u;
    precise float v21_5 = 0.0f;
    uint v21_8 = 0u;
    uint v21_9 = 0u;
    uint texel_x = 0u;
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
    precise float v22_6 = 0.0f;
    precise float v22_8 = 0.0f;
    uint last_column_index = 0u;
    precise float second_octahedral_fold = 0.0f;
    uint second_weight = 0u;
    uint stencil_kind = 0u;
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
    precise float beside_dy = 0.0f;
    precise float v23_40 = 0.0f;
    uint v23_41 = 0u;
    precise float v23_42 = 0.0f;
    precise float v23_43 = 0.0f;
    precise float v23_44 = 0.0f;
    precise float v23_45 = 0.0f;
    precise float v23_46 = 0.0f;
    precise float v23_47 = 0.0f;
    uint v23_49 = 0u;
    precise float face_scale = 0.0f;
    precise float face_rsq = 0.0f;
    precise float pixel_column = 0.0f;
    uint v24_2 = 0u;
    precise float v24_3 = 0.0f;
    precise float ray_y = 0.0f;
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
    uint v25_6 = 0u;
    uint v25_7 = 0u;
    uint v25_8 = 0u;
    precise float v25_9 = 0.0f;
    precise float ray_z = 0.0f;
    uint v26_12 = 0u;
    uint v26_13 = 0u;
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
    precise float v26_9 = 0.0f;
    uint material_id = 0u;
    precise float v27_102 = 0.0f;
    precise float v27_13 = 0.0f;
    uint v27_18 = 0u;
    precise float v27_19 = 0.0f;
    uint v27_2 = 0u;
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
    precise float ray_x = 0.0f;
    precise float v28_10 = 0.0f;
    uint v28_13 = 0u;
    precise float v28_14 = 0.0f;
    precise float v28_17 = 0.0f;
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
    precise float pixel_row = 0.0f;
    precise float v29_10 = 0.0f;
    uint v29_13 = 0u;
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
    precise float v29_7 = 0.0f;
    precise float material_texel = 0.0f;
    uint view_depth = 0u;
    uint object_index = 0u;
    uint v30_10 = 0u;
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
    precise float v31_12 = 0.0f;
    precise float v31_17 = 0.0f;
    uint v31_22 = 0u;
    uint v31_23 = 0u;
    uint v31_24 = 0u;
    uint v31_28 = 0u;
    uint v31_29 = 0u;
    precise float light_ray_x = 0.0f;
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
    uint v32_13 = 0u;
    precise float v32_14 = 0.0f;
    uint v32_20 = 0u;
    precise float v32_22 = 0.0f;
    precise float v32_24 = 0.0f;
    precise float v32_25 = 0.0f;
    uint v32_28 = 0u;
    precise float light_ray_y = 0.0f;
    precise float v32_4 = 0.0f;
    uint v32_40 = 0u;
    uint v32_9 = 0u;
    precise float v33_11 = 0.0f;
    uint v33_13 = 0u;
    precise float v33_16 = 0.0f;
    precise float v33_24 = 0.0f;
    precise float light_ray_z = 0.0f;
    uint v33_31 = 0u;
    precise float v33_7 = 0.0f;
    precise float depth_base = 0.0f;
    uint v34_2 = 0u;
    precise float v34_3 = 0.0f;
    precise float v34_4 = 0.0f;
    precise float thickness = 0.0f;
    uint v35_15 = 0u;
    uint v35_16 = 0u;
    precise float v35_20 = 0.0f;
    precise float v35_28 = 0.0f;
    precise float v35_44 = 0.0f;
    precise float v35_46 = 0.0f;
    uint detail_strength = 0u;
    precise float flow_falloff = 0.0f;
    precise float v36_12 = 0.0f;
    uint v36_13 = 0u;
    uint v36_14 = 0u;
    precise float v36_15 = 0.0f;
    precise float v36_20 = 0.0f;
    precise float v36_21 = 0.0f;
    precise float below_dz = 0.0f;
    uint normal_texel_rest = 0u;
    precise float v36_55 = 0.0f;
    precise float surface_texel_x = 0.0f;
    precise float v37_12 = 0.0f;
    uint v37_13 = 0u;
    precise float v37_16 = 0.0f;
    precise float v37_19 = 0.0f;
    uint record_index = 0u;
    uint flags_with_1 = 0u;
    precise float v37_7 = 0.0f;
    uint v37_8 = 0u;
    precise float v37_9 = 0.0f;
    precise float surface_texel_z = 0.0f;
    uint v38_11 = 0u;
    uint v38_12 = 0u;
    precise float v38_14 = 0.0f;
    precise float v38_15 = 0.0f;
    uint v38_19 = 0u;
    uint transmission = 0u;
    precise float v38_20 = 0.0f;
    precise float second_unscaled_y = 0.0f;
    precise float second_normal_y = 0.0f;
    precise float v38_8 = 0.0f;
    precise float surface_texel_w = 0.0f;
    precise float v39_10 = 0.0f;
    precise float v39_12 = 0.0f;
    precise float v39_13 = 0.0f;
    precise float v39_15 = 0.0f;
    uint v39_19 = 0u;
    uint v39_20 = 0u;
    precise float v39_22 = 0.0f;
    precise float below_dx = 0.0f;
    uint decal_bit_6 = 0u;
    uint transmission_choice = 0u;
    precise float flow_u = 0.0f;
    precise float flow_a = 0.0f;
    precise float flow_bend_a = 0.0f;
    precise float bent_rsq = 0.0f;
    uint coverage_weight = 0u;
    precise float covered_z = 0.0f;
    uint colour_r = 0u;
    precise float detail_texel_y = 0.0f;
    precise float far_depth_texel = 0.0f;
    uint v3_37 = 0u;
    uint transmission_found = 0u;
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
    precise float normal_texel_x = 0.0f;
    precise float v40_11 = 0.0f;
    precise float v40_16 = 0.0f;
    precise float v40_17 = 0.0f;
    precise float v40_19 = 0.0f;
    precise float decal_texel_x = 0.0f;
    precise float v40_27 = 0.0f;
    uint decal_byte_y = 0u;
    uint tangent_z = 0u;
    precise float frame_dot = 0.0f;
    precise float tangent_raw_z = 0.0f;
    precise float normal_texel_y = 0.0f;
    precise float binormal_raw_b = 0.0f;
    precise float v41_11 = 0.0f;
    uint v41_12 = 0u;
    precise float v41_17 = 0.0f;
    precise float v41_18 = 0.0f;
    precise float v41_19 = 0.0f;
    precise float v41_26 = 0.0f;
    precise float face_cross_y = 0.0f;
    precise float decal_texel_y = 0.0f;
    uint binormal_c = 0u;
    precise float tangent_raw_y = 0.0f;
    precise float normal_texel_z = 0.0f;
    uint v42_10 = 0u;
    uint v42_16 = 0u;
    uint v42_17 = 0u;
    precise float v42_18 = 0.0f;
    precise float v42_20 = 0.0f;
    precise float v42_22 = 0.0f;
    precise float v42_33 = 0.0f;
    precise float v42_38 = 0.0f;
    uint decal_texel_z = 0u;
    precise float v42_43 = 0.0f;
    precise float v42_48 = 0.0f;
    precise float detail_fade = 0.0f;
    precise float v42_53 = 0.0f;
    precise float v42_58 = 0.0f;
    precise float detail_raw_z = 0.0f;
    precise float v42_63 = 0.0f;
    precise float v42_68 = 0.0f;
    precise float v42_73 = 0.0f;
    precise float v42_78 = 0.0f;
    precise float flow_b = 0.0f;
    precise float normal_texel_w = 0.0f;
    uint v43_11 = 0u;
    precise float v43_12 = 0.0f;
    precise float v43_14 = 0.0f;
    precise float v43_16 = 0.0f;
    uint decal_texel_w = 0u;
    precise float v43_22 = 0.0f;
    precise float v43_27 = 0.0f;
    precise float v43_32 = 0.0f;
    precise float v43_37 = 0.0f;
    uint frame_b_x = 0u;
    precise float v43_42 = 0.0f;
    precise float v43_47 = 0.0f;
    precise float v43_52 = 0.0f;
    precise float v43_57 = 0.0f;
    precise float bent_c = 0.0f;
    precise float v43_62 = 0.0f;
    precise float v43_67 = 0.0f;
    uint v43_8 = 0u;
    precise float second_texel_x = 0.0f;
    uint v44_11 = 0u;
    uint v44_16 = 0u;
    precise float second_octahedral_z = 0.0f;
    precise float v44_20 = 0.0f;
    precise float v44_22 = 0.0f;
    uint blend_weight = 0u;
    uint frame_b_y = 0u;
    precise float bent_b = 0.0f;
    precise float second_texel_y = 0.0f;
    uint v45_11 = 0u;
    precise float v45_15 = 0.0f;
    precise float v45_17 = 0.0f;
    precise float second_scale = 0.0f;
    uint frame_b_z = 0u;
    precise float bent_a = 0.0f;
    uint v45_6 = 0u;
    precise float second_texel_z = 0.0f;
    uint v46_10 = 0u;
    precise float v46_14 = 0.0f;
    precise float v46_16 = 0.0f;
    precise float v46_17 = 0.0f;
    uint tangent_y = 0u;
    uint v46_9 = 0u;
    precise float second_texel_w = 0.0f;
    uint v47_12 = 0u;
    precise float v47_14 = 0.0f;
    precise float v47_16 = 0.0f;
    uint binormal_a = 0u;
    precise float tangent_raw_x = 0.0f;
    precise float binormal_raw_a = 0.0f;
    uint binormal_b = 0u;
    precise float tangent_rsq = 0.0f;
    uint v48_6 = 0u;
    precise float v48_7 = 0.0f;
    precise float v48_8 = 0.0f;
    uint tangent_x = 0u;
    uint v49_2 = 0u;
    precise float v49_3 = 0.0f;
    precise float v49_4 = 0.0f;
    precise float flow_v = 0.0f;
    precise float flow_rsq = 0.0f;
    precise float detail_texel_z = 0.0f;
    precise float covered_y = 0.0f;
    uint colour_g = 0u;
    uint v4_30 = 0u;
    uint v4_31 = 0u;
    uint v4_32 = 0u;
    precise float v4_34 = 0.0f;
    uint v4_37 = 0u;
    uint v4_40 = 0u;
    precise float v4_43 = 0.0f;
    precise float v4_46 = 0.0f;
    uint v4_47 = 0u;
    uint flags_with_10 = 0u;
    uint flags_chosen = 0u;
    uint detail_normal_z = 0u;
    precise float v50_10 = 0.0f;
    precise float detail_sample_x = 0.0f;
    precise float detail_offset_x = 0.0f;
    precise float detail_raw_x = 0.0f;
    precise float mixed_z = 0.0f;
    uint v50_8 = 0u;
    precise float v50_9 = 0.0f;
    uint detail_normal_y = 0u;
    precise float detail_sample_y = 0.0f;
    precise float detail_offset_y = 0.0f;
    precise float mixed_y = 0.0f;
    uint detail_normal_x = 0u;
    precise float mixed_x = 0.0f;
    precise float frame_a_x = 0.0f;
    precise float binormal_raw_c = 0.0f;
    precise float detail_rsq = 0.0f;
    precise float frame_a_y = 0.0f;
    precise float binormal_rsq = 0.0f;
    precise float detail_raw_y = 0.0f;
    precise float v54_5 = 0.0f;
    precise float frame_a_z = 0.0f;
    precise float v55_2 = 0.0f;
    precise float blended_rsq = 0.0f;
    uint colour_b = 0u;
    uint v5_16 = 0u;
    uint v5_17 = 0u;
    uint detail_texel_w = 0u;
    precise float v5_25 = 0.0f;
    uint v5_26 = 0u;
    uint coverage_index = 0u;
    uint coverage_bit = 0u;
    uint depth_texel = 0u;
    precise float face_cross_x = 0.0f;
    precise float face_x = 0.0f;
    uint second_octahedral_bits = 0u;
    precise float second_octahedral_x = 0.0f;
    precise float second_unscaled_x = 0.0f;
    precise float second_normal_z = 0.0f;
    precise float mixed_rsq = 0.0f;
    precise float texel_column = 0.0f;
    precise float covered_rsq = 0.0f;
    uint mark_word = 0u;
    precise float v6_37 = 0.0f;
    precise float v6_38 = 0.0f;
    precise float pixel_ndc_x = 0.0f;
    precise float beside_view_depth = 0.0f;
    precise float beside_dz = 0.0f;
    precise float screen_u = 0.0f;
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
    precise float v7_5 = 0.0f;
    uint v7_6 = 0u;
    uint v7_79 = 0u;
    precise float below_view_depth = 0.0f;
    precise float below_dy = 0.0f;
    precise float face_cross_z = 0.0f;
    precise float face_z = 0.0f;
    precise float second_octahedral_y = 0.0f;
    precise float second_normal_x = 0.0f;
    precise float covered_x = 0.0f;
    precise float ndc_x = 0.0f;
    uint shadow = 0u;
    precise float cloud_light = 0.0f;
    precise float v8_32 = 0.0f;
    precise float v8_35 = 0.0f;
    uint v8_37 = 0u;
    precise float unscaled_normal_x = 0.0f;
    precise float last_column = 0.0f;
    precise float depth_below = 0.0f;
    precise float screen_v = 0.0f;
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
    precise float v9_7 = 0.0f;
    precise float v9_9 = 0.0f;
    precise bool inside_x = false;
    precise bool inside_y = false;
    precise bool with_tile_flags_2004 = false;
    precise bool without_tile_flags_2004 = false;
    precise bool with_tile_flag_8 = false;
    precise bool without_tile_flag_8 = false;
    precise bool octahedral_y_positive = false;
    precise bool octahedral_x_positive = false;
    precise bool at_last_column = false;
    precise bool at_last_row = false;
    precise bool steps_differ = false;
    precise bool without_flag_80 = false;
    precise bool without_flags_2400 = false;
    precise bool not_flags_5 = false;
    precise bool with_flags_8001 = false;
    precise bool with_flags_3 = false;
    precise bool with_flags_1001 = false;
    precise bool with_flags_c = false;
    precise bool detail_w_positive = false;
    precise bool with_flags_a = false;
    precise bool detail_w_positive_a = false;
    precise bool not_flags_8040 = false;
    precise bool without_flag_1000 = false;
    precise bool without_flag_10 = false;
    precise bool without_flags_4201 = false;
    precise bool any_material_flags = false;
    precise bool detail_w_positive_b = false;
    precise bool material_27 = false;
    precise bool with_flags_20010 = false;
    precise bool second_octahedral_y_positive = false;
    precise bool second_octahedral_x_positive = false;
    precise bool without_flag_2000 = false;
    precise bool with_flag_400 = false;
    precise bool decal_bit_3_clear = false;
    precise bool has_record = false;
    precise bool detail_partial = false;
    precise bool has_record_after = false;
    precise bool detail_visible = false;
    precise bool covered = false;
    precise bool decal_or_covered = false;
    precise bool decal_bit_6_set = false;
    precise bool flag_400_or_covered = false;
    precise bool shaded_kind = false;
    precise bool tested_for_facing = false;
    precise bool faces_sun = false;
    precise bool without_normal_rest = false;
    precise bool with_flag_40 = false;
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
        tile_left = (tile & 0xffu) << 4u;
        tile_top = ((tile >> 8u) & 0xffu) << 4u;
        tile_flags = tile >> 16u;
    }
    if (gi < 8u) wave_flags[gi] = 0u;
    GroupMemoryBarrierWithGroupSync();
    { uint2 w = raw_const(e_1_80, sh_1_80, 68u); target_width = asfloat(view_dword(w, 0u)); target_height = asfloat(view_dword(w, 1u)); width_reciprocal = asfloat(view_dword(w, 2u)); height_reciprocal = asfloat(view_dword(w, 3u)); }
    pixel_x = tile_left + (thread.x);
    pixel_y = tile_top + (thread.y);
    inside_x = target_width > float(pixel_x);
    inside_y = target_height > float(pixel_y);
    if (inside_x && inside_y) {
        pixel_column = float(int(pixel_x));
        pixel_row = float(int(pixel_y));
        texel_x = uint(pixel_column);
        texel_y = uint(pixel_row);
        screen_u = legacy(width_reciprocal, (0.5f + pixel_column));
        tile_flags_2004 = tile_flags & 0x2004u;
        with_tile_flags_2004 = tile_flags_2004 != 0u;
        without_tile_flags_2004 = tile_flags_2004 == 0x0u;
        screen_v = legacy(height_reciprocal, (0.5f + pixel_row));
        { uint2 w = cbv_at(e_1_e0, 32u); light_m20 = asfloat(cb_dword(w, 0u)); light_m21 = asfloat(cb_dword(w, 1u)); light_m22 = asfloat(cb_dword(w, 2u)); light_m23 = asfloat(cb_dword(w, 3u)); }
        { float4 t = tex(e_0_680).Load(int3(uint2(texel_x, texel_y), 0)); normal_texel_x = t.x; normal_texel_y = t.y; normal_texel_z = t.z; normal_texel_w = t.w; }
        { uint2 w = cbv_at(e_1_120, 32u); camera_x = asfloat(cb_dword(w, 0u)); camera_y = asfloat(cb_dword(w, 1u)); camera_z = asfloat(cb_dword(w, 2u)); camera_w = asfloat(cb_dword(w, 3u)); }
        { uint2 w = cbv_at(e_1_120, 64u); jitter_x = asfloat(cb_dword(w, 0u)); jitter_y = asfloat(cb_dword(w, 1u)); }
        { float4 t = tex(e_0_3c0).Load(int3(uint2(texel_x, texel_y), 0)); material_texel = t.w; }
        { float4 t = tex(e_0_560).Load(int3(uint2(texel_x, texel_y), 0)); surface_texel_x = t.x; surface_texel_z = t.z; surface_texel_w = t.w; }
        { float4 t = tex(e_0_540).Load(int3(uint2(texel_x, texel_y), 0)); depth_texel = asuint(t.x); }
        { uint2 w = cbv_at(e_1_120, 0u); view_right_x = asfloat(cb_dword(w, 0u)); view_right_y = asfloat(cb_dword(w, 1u)); view_right_z = asfloat(cb_dword(w, 2u)); frustum_x = asfloat(cb_dword(w, 3u)); view_up_x = asfloat(cb_dword(w, 4u)); view_up_y = asfloat(cb_dword(w, 5u)); view_up_z = asfloat(cb_dword(w, 6u)); frustum_y = asfloat(cb_dword(w, 7u)); }
        { uint2 w = cbv_at(e_1_e0, 0u); light_m00 = asfloat(cb_dword(w, 0u)); light_m01 = asfloat(cb_dword(w, 1u)); light_m02 = asfloat(cb_dword(w, 2u)); light_m03 = asfloat(cb_dword(w, 3u)); light_m10 = asfloat(cb_dword(w, 4u)); light_m11 = asfloat(cb_dword(w, 5u)); light_m12 = asfloat(cb_dword(w, 6u)); light_m13 = asfloat(cb_dword(w, 7u)); }
        { uint2 w = raw_const(e_0_140, sh_0_140, 308u); thickness_scale = asfloat(view_dword(w, 0u)); }
        { float4 t = tex(e_0_320).Load(int3(uint2(texel_x, texel_y), 0)); stencil_texel = asuint(t.y); }
        { float4 t = tex(e_0_440).Load(int3(uint2(texel_x, texel_y), 0)); detail_texel_y = t.y; detail_texel_z = t.z; detail_texel_w = asuint(t.w); }
        tile_flag_8 = tile_flags & 0x8u;
        with_tile_flag_8 = tile_flag_8 != 0u;
        without_tile_flag_8 = tile_flag_8 == 0x0u;
        ndc_x = legacy(frustum_x, (jitter_x + fused(screen_u, 2.0f, -1.0f)));
        ndc_y = legacy(frustum_y, (jitter_y + fused(screen_v, -2.0f, 1.0f)));
        ray_x = (fused(view_up_x, ndc_y, legacy(view_right_x, ndc_x)) - camera_x);
        ray_y = (fused(view_up_y, ndc_y, legacy(view_right_y, ndc_x)) - camera_y);
        ray_z = (fused(view_up_z, ndc_y, legacy(view_right_z, ndc_x)) - camera_z);
        light_ray_x = fused(light_m20, ray_z, fused(light_m10, ray_y, legacy(light_m00, ray_x)));
        light_ray_y = fused(light_m21, ray_z, fused(light_m11, ray_y, legacy(light_m01, ray_x)));
        light_ray_z = fused(light_m22, ray_z, fused(light_m12, ray_y, legacy(light_m02, ray_x)));
        octahedral_low_bits = (uint(legacy(255.0f, normal_texel_z)) << (0x8u & 31u)) | uint(legacy(255.0f, normal_texel_y));
        octahedral_x = fused(0.000488400517f, float((0xfffu & octahedral_low_bits)), -1.0f);
        octahedral_y = fused(0.000488400517f, float(bfe_u32(((uint(legacy(255.0f, normal_texel_w)) << (0x10u & 31u)) | octahedral_low_bits), 0xcu, 0xcu)), -1.0f);
        octahedral_y_positive = 0.0f <= octahedral_y;
        octahedral_z = ((1.0f - abs(octahedral_x)) - abs(octahedral_y));
        octahedral_fold = saturate(max((-octahedral_z), (-octahedral_z)));
        octahedral_x_positive = 0.0f <= octahedral_x;
        unscaled_normal_y = (((octahedral_y_positive) ? (-octahedral_fold) : octahedral_fold) + octahedral_y);
        unscaled_normal_x = (((octahedral_x_positive) ? (-octahedral_fold) : octahedral_fold) + octahedral_x);
        material_flags = 0x0u;
        thickness = legacy(thickness_scale, legacy(fused(surface_texel_x, 5.759042f, -2.879521f), abs(fused(surface_texel_x, 2.0f, -1.0f))));
        object_index = (uint(legacy(255.0f, surface_texel_w)) << (0x8u & 31u)) | uint(legacy(255.0f, surface_texel_z));
        normal_scale = rsqrt(fused(octahedral_z, octahedral_z, fused(unscaled_normal_x, unscaled_normal_x, legacy(unscaled_normal_y, unscaled_normal_y))));
        material_id = 0x1fu & uint(legacy(255.0f, material_texel));
        normal_x = asuint(legacy(unscaled_normal_x, normal_scale));
        normal_y = asuint(legacy(unscaled_normal_y, normal_scale));
        normal_z = asuint(legacy(normal_scale, octahedral_z));
        material_flags = MATERIAL_FLAGS[material_id];
        last_column = (target_width + -1.0f);
        texel_column = float(int(texel_x));
        last_row = (target_height + -1.0f);
        transmission = detail_texel_w;
        last_column_index = uint(int(last_column));
        at_last_column = texel_column == last_column;
        last_row_index = uint(int(last_row));
        column_step = (at_last_column) ? 0xffffffffu : 0x1u;
        pixel_ndc_x = fused(((texel_column + 0.5f) * 2.0f), width_reciprocal, -1.0f);
        { float4 t = tex(e_0_540).Load(int3(uint2(med3_i32((column_step + texel_x), 0x0u, last_column_index), med3_i32(texel_y, 0x0u, last_row_index)), 0)); depth_beside = t.x; }
        texel_row = float(int(texel_y));
        at_last_row = texel_row == last_row;
        row_step = (at_last_row) ? 0xffffffffu : 0x1u;
        steps_differ = column_step != row_step;
        { float4 t = tex(e_0_540).Load(int3(uint2(med3_i32(texel_x, 0x0u, last_column_index), med3_i32((row_step + texel_y), 0x0u, last_row_index)), 0)); depth_below = t.x; }
        pixel_ndc_y = fused((-((texel_row + 0.5f) * 2.0f)), height_reciprocal, 1.0f);
        { uint2 w = raw_const(e_1_80, sh_1_80, 8u); depth_scale = asfloat(view_dword(w, 0u)); depth_bias = asfloat(view_dword(w, 1u)); unproject_xx = asfloat(view_dword(w, 2u)); unproject_xy = asfloat(view_dword(w, 3u)); unproject_x0 = asfloat(view_dword(w, 4u)); unproject_yx = asfloat(view_dword(w, 5u)); unproject_yy = asfloat(view_dword(w, 6u)); unproject_y0 = asfloat(view_dword(w, 7u)); }
        { uint2 w = raw_const(e_1_80, sh_1_80, 40u); unproject_zx = asfloat(view_dword(w, 0u)); unproject_zy = asfloat(view_dword(w, 1u)); unproject_z0 = asfloat(view_dword(w, 2u)); unproject_w = asfloat(view_dword(w, 3u)); }
        depth_base = (depth_bias + 1.0f);
        below_ndc_y = fused((-(asfloat(asuint(float(int(row_step)))) * 2.0f)), height_reciprocal, pixel_ndc_y);
        beside_ndc_x = fused((asfloat(asuint(float(int(column_step)))) * 2.0f), width_reciprocal, pixel_ndc_x);
        view_depth = asuint(legacy(depth_scale, (1.0f / (depth_base - asfloat((0x7fffffffu & depth_texel))))));
        depth_ray_y = legacy(asfloat(view_depth), ray_y);
        depth_ray_z = legacy(asfloat(view_depth), ray_z);
        depth_ray_x = legacy(asfloat(view_depth), ray_x);
        beside_view_depth = legacy(depth_scale, (1.0f / (depth_base - abs(depth_beside))));
        beside_dx = fused(fused(unproject_xx, beside_ndc_x, fused(unproject_xy, pixel_ndc_y, unproject_x0)), beside_view_depth, (-depth_ray_x));
        beside_dy = fused(fused(unproject_yx, beside_ndc_x, fused(unproject_yy, pixel_ndc_y, unproject_y0)), beside_view_depth, (-depth_ray_y));
        beside_dz = fused(fused(unproject_zx, beside_ndc_x, fused(pixel_ndc_y, unproject_zy, unproject_z0)), beside_view_depth, (-depth_ray_z));
        below_view_depth = legacy(depth_scale, (1.0f / (depth_base - abs(depth_below))));
        below_dz = fused(fused(unproject_zx, pixel_ndc_x, fused(below_ndc_y, unproject_zy, unproject_z0)), below_view_depth, (-depth_ray_z));
        below_dx = fused(fused(unproject_xx, pixel_ndc_x, fused(unproject_xy, below_ndc_y, unproject_x0)), below_view_depth, (-depth_ray_x));
        below_dy = fused(fused(unproject_yx, pixel_ndc_x, fused(unproject_yy, below_ndc_y, unproject_y0)), below_view_depth, (-depth_ray_y));
        face_cross_y = fused(below_dy, beside_dz, (-legacy(below_dz, beside_dy)));
        face_cross_x = fused(below_dz, beside_dx, (-legacy(below_dx, beside_dz)));
        face_cross_z = fused(below_dx, beside_dy, (-legacy(below_dy, beside_dx)));
        normal_texel_rest = asuint((1.0f - normal_texel_x));
        face_scale = legacy(rsqrt(fused(face_cross_z, face_cross_z, fused(face_cross_y, face_cross_y, legacy(face_cross_x, face_cross_x)))), ((steps_differ) ? -1.0f : 1.0f));
        face_x = legacy(face_scale, face_cross_x);
        face_y = legacy(face_scale, face_cross_y);
        face_z = legacy(face_scale, face_cross_z);
        face_rsq = rsqrt(fused(face_z, face_z, fused(face_y, face_y, legacy(face_x, face_x))));
        face_normal_y = legacy(face_y, face_rsq);
        face_normal_x = legacy(face_x, face_rsq);
        face_normal_z = legacy(face_z, face_rsq);
        without_flag_80 = 0x0u == (0x80u & material_flags);
        if (without_flag_80) {
            without_flags_2400 = 0x0u == (0x2400u & material_flags);
            if (without_flags_2400) {
                transmission_found = 0x0u;
                not_flags_5 = 0x5u != (0x5u & material_flags);
                if (not_flags_5) {
                    with_flags_8001 = 0x8001u == (0x8001u & material_flags);
                    with_flags_3 = 0x3u == (0x3u & material_flags);
                    with_flags_1001 = 0x1001u == (0x1001u & material_flags);
                    transmission_found = 0x0u;
                    if (!with_flags_8001 && (!with_flags_3 && !with_flags_1001)) {
                        with_flags_c = 0xcu == (0xcu & material_flags);
                        if (with_flags_c) {
                            detail_w_positive = 0.0f < asfloat(detail_texel_w);
                            flags_with_10 = (detail_w_positive) ? (0x10u | material_flags) : material_flags;
                        }
                        if (!with_flags_c) {
                            with_flags_a = 0xau == (0xau & material_flags);
                            if (with_flags_a) {
                                detail_w_positive_a = 0.0f < asfloat(detail_texel_w);
                                flags_with_10 = (detail_w_positive_a) ? (0x10u | material_flags) : material_flags;
                            }
                            if (!with_flags_a) {
                                transmission_choice = 0x0u;
                                not_flags_8040 = 0x8040u != (0x8040u & material_flags);
                                if (not_flags_8040) {
                                    without_flag_1000 = 0x0u == (0x1000u & material_flags);
                                    if (without_flag_1000) {
                                        without_flag_10 = 0x0u == (0x10u & material_flags);
                                        if (without_flag_10) {
                                            transmission_choice = 0x0u;
                                            flags_chosen = material_flags;
                                            without_flags_4201 = 0x0u == (0x4201u & material_flags);
                                            if (without_flags_4201) {
                                                any_material_flags = 0x0u != material_flags;
                                                detail_w_positive_b = 0.0f < asfloat(detail_texel_w);
                                                transmission_choice = (any_material_flags && detail_w_positive_b) ? detail_texel_w : 0x0u;
                                                flags_chosen = (any_material_flags && detail_w_positive_b) ? (0x10u | material_flags) : material_flags;
                                            }
                                        }
                                        if (!without_flag_10) {
                                            material_27 = 0x1bu == material_id;
                                            if (material_27) {
                                                transmission = asuint(legacy(0.0666666701f, float(bfe_u32(uint(legacy(255.0f, asfloat(detail_texel_w))), 0x4u, 0x4u) & 0xffu)));
                                            }
                                            flags_chosen = material_flags;
                                            transmission_choice = transmission;
                                        }
                                    }
                                    if (!without_flag_1000) {
                                        transmission_choice = 0x0u;
                                        with_flags_20010 = 0x20010u == (0x20010u & material_flags);
                                        if (with_flags_20010) {
                                            transmission_choice = asuint(legacy(0.0666666701f, float(bfe_u32(uint(legacy(255.0f, asfloat(detail_texel_w))), 0x4u, 0x4u) & 0xffu)));
                                        }
                                        flags_chosen = material_flags;
                                    }
                                    material_flags = flags_chosen;
                                }
                                flags_with_10 = material_flags;
                                transmission = transmission_choice;
                            }
                        }
                        material_flags = flags_with_10;
                        transmission_found = transmission;
                    }
                }
            }
            if (!without_flags_2400) {
                coverage_index = uint(fused(target_width, float(texel_y), float(texel_x)));
                { float4 t = tex(e_0_480).Load(int3(uint2(texel_x, texel_y), 0)); second_texel_x = t.x; second_texel_y = t.y; second_texel_z = t.z; second_texel_w = t.w; }
                { float4 t = tex(e_0_740).Load(int3(uint2(texel_x, texel_y), 0)); decal_texel_x = t.x; decal_texel_y = t.y; decal_texel_z = asuint(t.z); decal_texel_w = asuint(t.w); }
                coverage_bit = (0x1u << (coverage_index & 31u)) & typed_x(e_0_a0, (coverage_index >> (0x5u & 31u)));
                second_octahedral_bits = (uint(legacy(255.0f, second_texel_y)) << (0x8u & 31u)) | uint(legacy(255.0f, second_texel_x));
                second_octahedral_x = fused(0.000488400517f, float((0xfffu & second_octahedral_bits)), -1.0f);
                second_octahedral_y = fused(0.000488400517f, float(bfe_u32(((uint(legacy(255.0f, second_texel_z)) << (0x10u & 31u)) | second_octahedral_bits), 0xcu, 0xcu)), -1.0f);
                second_octahedral_y_positive = 0.0f <= second_octahedral_y;
                second_octahedral_z = ((1.0f - abs(second_octahedral_x)) - abs(second_octahedral_y));
                second_octahedral_fold = saturate(max((-second_octahedral_z), (-second_octahedral_z)));
                second_octahedral_x_positive = 0.0f <= second_octahedral_x;
                second_unscaled_y = (((second_octahedral_y_positive) ? (-second_octahedral_fold) : second_octahedral_fold) + second_octahedral_y);
                second_unscaled_x = (((second_octahedral_x_positive) ? (-second_octahedral_fold) : second_octahedral_fold) + second_octahedral_x);
                second_scale = rsqrt(fused(second_octahedral_z, second_octahedral_z, fused(second_unscaled_x, second_unscaled_x, legacy(second_unscaled_y, second_unscaled_y))));
                second_weight = asuint((1.0f - second_texel_w));
                second_normal_x = legacy(second_unscaled_x, second_scale);
                second_normal_y = legacy(second_unscaled_y, second_scale);
                second_normal_z = legacy(second_scale, second_octahedral_z);
                without_flag_2000 = 0x0u == (0x2000u & material_flags);
                if (without_flag_2000) {
                    blend_weight = 0x0u;
                    decal_bit_6 = 0x0u;
                    with_flag_400 = 0x1u == (0x1u & (material_flags >> (0xau & 31u)));
                    if (with_flag_400) {
                        binormal_c = 0x0u;
                        binormal_a = 0x3f800000u;
                        decal_byte_y = uint(legacy(255.0f, decal_texel_y));
                        frame_b_y = binormal_c;
                        frame_b_z = binormal_a;
                        decal_bit_6 = bfe_u32(uint(legacy(255.0f, surface_texel_x)), 0x6u, 0x1u);
                        frame_b_x = binormal_c;
                        binormal_b = binormal_c;
                        tangent_y = binormal_c;
                        tangent_x = binormal_a;
                        record_index = ((decal_byte_y << (0x8u & 31u)) & 0x700u) | uint(legacy(255.0f, decal_texel_x));
                        tangent_z = binormal_c;
                        detail_normal_z = normal_z;
                        detail_normal_y = normal_y;
                        detail_normal_x = normal_x;
                        decal_bit_3_clear = 0x0u == (0x8u & decal_byte_y);
                        detail_strength = (decal_bit_3_clear) ? decal_texel_z : 0x0u;
                        has_record = 0x7ffu != record_index;
                        if (has_record) {
                            detail_normal_z = normal_z;
                            detail_normal_y = normal_y;
                            detail_normal_x = normal_x;
                            { uint2 w = raw_at(e_0_1e0, sh_0_1e0, record_index * STRIDE_0_1e0 + 0u); frame_a_x = asfloat(view_dword(w, 0u)); frame_a_y = asfloat(view_dword(w, 1u)); frame_a_z = asfloat(view_dword(w, 2u)); }
                            { uint2 w = raw_at(e_0_1e0, sh_0_1e0, record_index * STRIDE_0_1e0 + 12u); frame_b_x = view_dword(w, 0u); frame_b_y = view_dword(w, 1u); frame_b_z = view_dword(w, 2u); }
                            frame_dot = fused(frame_a_z, asfloat(frame_b_z), fused(frame_a_x, asfloat(frame_b_x), legacy(frame_a_y, asfloat(frame_b_y))));
                            tangent_raw_y = fused(asfloat(frame_b_y), (-frame_dot), frame_a_y);
                            tangent_raw_x = fused(asfloat(frame_b_x), (-frame_dot), frame_a_x);
                            tangent_raw_z = fused(asfloat(frame_b_z), (-frame_dot), frame_a_z);
                            tangent_rsq = rsqrt(fused(tangent_raw_z, tangent_raw_z, fused(tangent_raw_x, tangent_raw_x, legacy(tangent_raw_y, tangent_raw_y))));
                            tangent_x = asuint(legacy(tangent_raw_x, tangent_rsq));
                            tangent_y = asuint(legacy(tangent_raw_y, tangent_rsq));
                            tangent_z = asuint(legacy(tangent_raw_z, tangent_rsq));
                            binormal_raw_a = fused(asfloat(frame_b_x), frame_a_z, (-legacy(asfloat(frame_b_z), frame_a_x)));
                            binormal_raw_b = fused(asfloat(frame_b_z), frame_a_y, (-legacy(asfloat(frame_b_y), frame_a_z)));
                            binormal_raw_c = fused(asfloat(frame_b_y), frame_a_x, (-legacy(asfloat(frame_b_x), frame_a_y)));
                            binormal_rsq = rsqrt(fused(binormal_raw_c, binormal_raw_c, fused(binormal_raw_b, binormal_raw_b, legacy(binormal_raw_a, binormal_raw_a))));
                            binormal_b = asuint(legacy(binormal_raw_b, binormal_rsq));
                            binormal_a = asuint(legacy(binormal_raw_a, binormal_rsq));
                            binormal_c = asuint(legacy(binormal_raw_c, binormal_rsq));
                            detail_partial = 1.0f > asfloat(decal_texel_z);
                            if (detail_partial) {
                                { uint2 w = cbv_at(e_0_840, 56u); detail_amplitude = asfloat(cb_dword(w, 0u)); detail_tiling = asfloat(cb_dword(w, 1u)); }
                                detail_fade = (1.0f - asfloat(decal_texel_z));
                                { float4 t = tex(e_0_2c0).SampleLevel(SAMPLER_00000000_00c00000_18500000_00000000, float2(legacy(detail_tiling, detail_texel_y), legacy(detail_tiling, detail_texel_z)), 0.0f); detail_sample_x = t.x; detail_sample_y = t.y; }
                                detail_offset_y = legacy(detail_amplitude, fused(detail_sample_y, 2.0f, -1.0f));
                                detail_offset_x = legacy(detail_amplitude, fused(detail_sample_x, 2.0f, -1.0f));
                                detail_raw_y = fused(fused(detail_offset_x, asfloat(tangent_y), legacy(detail_offset_y, asfloat(binormal_a))), detail_fade, asfloat(normal_y));
                                detail_raw_x = fused(fused(detail_offset_x, asfloat(tangent_x), legacy(detail_offset_y, asfloat(binormal_b))), detail_fade, asfloat(normal_x));
                                detail_raw_z = fused(fused(detail_offset_x, asfloat(tangent_z), legacy(detail_offset_y, asfloat(binormal_c))), detail_fade, asfloat(normal_z));
                                detail_rsq = rsqrt(fused(detail_raw_z, detail_raw_z, fused(detail_raw_x, detail_raw_x, legacy(detail_raw_y, detail_raw_y))));
                                detail_normal_x = asuint(legacy(detail_raw_x, detail_rsq));
                                detail_normal_y = asuint(legacy(detail_raw_y, detail_rsq));
                                detail_normal_z = asuint(legacy(detail_raw_z, detail_rsq));
                            }
                        }
                        has_record_after = 0x7ffu != record_index;
                        detail_visible = 0.0196078438f < asfloat(detail_strength);
                        mixed_y = fused((second_normal_y - asfloat(detail_normal_y)), asfloat(second_weight), asfloat(detail_normal_y));
                        mixed_x = fused((second_normal_x - asfloat(detail_normal_x)), asfloat(second_weight), asfloat(detail_normal_x));
                        mixed_z = fused((second_normal_z - asfloat(detail_normal_z)), asfloat(second_weight), asfloat(detail_normal_z));
                        flags_with_1 = 0x1u | material_flags;
                        mixed_rsq = rsqrt(fused(mixed_z, mixed_z, fused(mixed_x, mixed_x, legacy(mixed_y, mixed_y))));
                        second_normal_x = legacy(mixed_rsq, mixed_x);
                        second_normal_y = legacy(mixed_rsq, mixed_y);
                        second_normal_z = legacy(mixed_rsq, mixed_z);
                        if (has_record_after && detail_visible) {
                            flow_v = fused(detail_texel_z, 2.0f, -1.0f);
                            flow_u = fused(detail_texel_y, 2.0f, -1.0f);
                            { uint2 w = cbv_at(e_0_840, 80u); flow_scale = asfloat(cb_dword(w, 0u)); flow_strength = asfloat(cb_dword(w, 1u)); flow_power = asfloat(cb_dword(w, 2u)); flow_unused = asfloat(cb_dword(w, 3u)); }
                            flags_with_1 = 0x805u | material_flags;
                            { uint2 w = cbv_at(e_0_840, 64u); flow_edge = cb_dword(w, 0u); }
                            flow_b = fused(asfloat(binormal_a), flow_v, legacy(asfloat(tangent_y), flow_u));
                            flow_c = fused(asfloat(binormal_b), flow_v, legacy(asfloat(tangent_x), flow_u));
                            flow_a = fused(asfloat(binormal_c), flow_v, legacy(asfloat(tangent_z), flow_u));
                            flow_rsq = rsqrt(fused(flow_a, flow_a, fused(flow_c, flow_c, legacy(flow_b, flow_b))));
                            flow_bend_c = fused((-flow_c), flow_rsq, (-asfloat(frame_b_x)));
                            flow_falloff = exp2(legacy(flow_power, log2(saturate(legacy(flow_scale, sqrt(fused(flow_u, flow_u, legacy(flow_v, flow_v))))))));
                            flow_bend_a = fused((-flow_a), flow_rsq, (-asfloat(frame_b_z)));
                            flow_bend_b = fused((-flow_b), flow_rsq, (-asfloat(frame_b_y)));
                            bent_c = fused((-flow_falloff), legacy(flow_strength, flow_bend_c), fused(flow_strength, flow_bend_c, asfloat(frame_b_x)));
                            bent_a = fused((-flow_falloff), legacy(flow_strength, flow_bend_a), fused(flow_strength, flow_bend_a, asfloat(frame_b_z)));
                            bent_b = fused((-flow_falloff), legacy(flow_strength, flow_bend_b), fused(flow_strength, flow_bend_b, asfloat(frame_b_y)));
                            normal_texel_rest = flow_edge;
                            bent_rsq = rsqrt(fused(bent_a, bent_a, fused(bent_c, bent_c, legacy(bent_b, bent_b))));
                            flowed_y = fused(fused(bent_b, bent_rsq, (-asfloat(normal_y))), asfloat(detail_strength), asfloat(normal_y));
                            flowed_x = fused(fused(bent_c, bent_rsq, (-asfloat(normal_x))), asfloat(detail_strength), asfloat(normal_x));
                            flowed_z = fused(fused(bent_a, bent_rsq, (-asfloat(normal_z))), asfloat(detail_strength), asfloat(normal_z));
                            flowed_rsq = rsqrt(fused(flowed_z, flowed_z, fused(flowed_x, flowed_x, legacy(flowed_y, flowed_y))));
                            normal_x = asuint(legacy(flowed_x, flowed_rsq));
                            normal_y = asuint(legacy(flowed_y, flowed_rsq));
                            normal_z = asuint(legacy(flowed_z, flowed_rsq));
                        }
                        material_flags = flags_with_1;
                        blend_weight = second_weight;
                        thickness = 0.0f;
                    }
                    transmission_found = 0x0u;
                }
                if (!without_flag_2000) {
                    covered = 0x0u != coverage_bit;
                    material_flags = 0x10u | material_flags;
                    decal_bit_6 = 0x0u;
                    coverage_weight = (covered) ? second_weight : 0x0u;
                    decal_or_covered = 0x0u != ((uint(legacy(255.0f, decal_texel_x)) & 0x80u) | coverage_bit);
                    if (decal_or_covered) {
                        decal_bit_6 = bfe_u32(uint(legacy(255.0f, surface_texel_x)), 0x6u, 0x1u);
                    }
                    blend_weight = 0x0u;
                    if (covered) {
                        blend_weight = second_weight;
                        covered_y = fused(asfloat(coverage_weight), (second_normal_y - asfloat(normal_y)), asfloat(normal_y));
                        covered_x = fused(asfloat(coverage_weight), (second_normal_x - asfloat(normal_x)), asfloat(normal_x));
                        covered_z = fused(asfloat(coverage_weight), (second_normal_z - asfloat(normal_z)), asfloat(normal_z));
                        covered_rsq = rsqrt(fused(covered_z, covered_z, fused(covered_x, covered_x, legacy(covered_y, covered_y))));
                        second_normal_x = legacy(covered_rsq, covered_x);
                        second_normal_y = legacy(covered_rsq, covered_y);
                        second_normal_z = legacy(covered_rsq, covered_z);
                    }
                    thickness = 0.0f;
                    transmission_found = decal_texel_w;
                }
                decal_bit_6_set = 0x0u != decal_bit_6;
                flag_400_or_covered = 0x0u != ((material_flags & 0x400u) | coverage_bit);
                if (decal_bit_6_set && flag_400_or_covered) {
                    blended_y = fused(asfloat(blend_weight), (second_normal_y - asfloat(normal_y)), asfloat(normal_y));
                    blended_x = fused(asfloat(blend_weight), (second_normal_x - asfloat(normal_x)), asfloat(normal_x));
                    blended_z = fused(asfloat(blend_weight), (second_normal_z - asfloat(normal_z)), asfloat(normal_z));
                    blended_rsq = rsqrt(fused(blended_z, blended_z, fused(blended_x, blended_x, legacy(blended_y, blended_y))));
                    normal_x = asuint(legacy(blended_rsq, blended_x));
                    normal_y = asuint(legacy(blended_rsq, blended_y));
                    normal_z = asuint(legacy(blended_rsq, blended_z));
                }
            }
            transmission = transmission_found;
        }
        colour_r = 0x0u;
        stencil_kind = 0x7u & stencil_texel;
        mark_word = 0x0u;
        colour_g = colour_r;
        colour_b = colour_r;
        shadow = colour_r;
        shaded_kind = 0x7u != stencil_kind;
        if (shaded_kind) {
            tested_for_facing = 0x0u == (0x490u & material_flags);
            if (tested_for_facing) {
                { sun_x = asfloat(c_1_0_272_0); sun_y = asfloat(c_1_0_272_1); sun_z = asfloat(c_1_0_272_2); sun_w = asfloat(c_1_0_272_3); }
                mark_word = 0x0u;
                colour_r = 0x0u;
                colour_g = colour_r;
                colour_b = colour_r;
                shadow = colour_r;
                faces_sun = 0.0f <= (0.01f + fused((-asfloat(normal_z)), sun_z, fused(asfloat(normal_x), (-sun_x), (-legacy(sun_y, asfloat(normal_y))))));
            }
            if (!tested_for_facing || faces_sun) {
                { float4 t = tex(e_0_4a0).Load(int3(uint2(texel_x, texel_y), 0)); far_depth_texel = t.x; }
                { uint2 w = raw_const(e_1_80, sh_1_80, 8u); far_depth_scale = asfloat(view_dword(w, 0u)); }
                without_normal_rest = 0.0f == asfloat(normal_texel_rest);
                cloud_light = 1.0f;
                { uint2 w = cbv_at(e_1_120, 280u); shadow_options = cb_dword(w, 0u); }
                { uint2 w = cbv_at(e_1_120, 48u); origin_x = asfloat(cb_dword(w, 0u)); origin_y = asfloat(cb_dword(w, 1u)); origin_z = asfloat(cb_dword(w, 2u)); march_bias = asfloat(cb_dword(w, 3u)); }
                with_flag_40 = 0x1u == (0x1u & (material_flags >> (0x6u & 31u)));
                s2_6 = shadow_options >> (0x1u & 31u);
                c77 = s2_6 != 0u;
                s2_7 = 0x1u & s2_6;
                c78 = s2_7 != 0u;
                c79 = s2_7 == 0x1u;
                v34_2 = (without_normal_rest && with_flag_40) ? asuint(legacy(far_depth_scale, (1.0f / (depth_base - far_depth_texel)))) : view_depth;
                v39_10 = fused(asfloat(v34_2), ray_x, origin_x);
                v40_11 = fused(asfloat(v34_2), ray_y, origin_y);
                v41_11 = fused(asfloat(v34_2), ray_z, origin_z);
                if (!without_tile_flag_8) {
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
                    cloud_light = fused((s16_2 - v8_35), v37_7, v8_35);
                }
                s89_1 = shadow_options & 0x2u;
                c82 = s89_1 != 0u;
                v36_13 = uint(int(pixel_column));
                v37_8 = uint(int(pixel_row));
                v4_32 = 0x0u;
                v6_37 = legacy(asfloat(v34_2), light_ray_x);
                c83 = 0.0f < asfloat(transmission);
                c84 = 0x0u == stencil_kind;
                v38_8 = legacy(asfloat(v34_2), light_ray_y);
                v32_4 = legacy(asfloat(v34_2), light_ray_z);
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
                    { uint2 w = raw_at(e_0_260, sh_0_260, object_index * STRIDE_0_260 + 12u); v3_51 = view_dword(w, 0u); }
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
                    c91 = 0x6u != material_id;
                    { s12_4 = asfloat(c_1_e0_80_0); s13_4 = asfloat(c_1_e0_80_1); s14_4 = asfloat(c_1_e0_80_2); s15_4 = asfloat(c_1_e0_80_3); s16_3 = c_1_e0_80_4; s17_3 = asfloat(c_1_e0_80_5); s18_2 = asfloat(c_1_e0_80_6); s19_2 = asfloat(c_1_e0_80_7); }
                    { uint2 w = cbv_at(e_1_e0, 336u); s56_1 = asfloat(cb_dword(w, 0u)); s57_1 = asfloat(cb_dword(w, 1u)); s58_1 = asfloat(cb_dword(w, 2u)); s59_1 = asfloat(cb_dword(w, 3u)); }
                    c92 = 0x0u != v4_32;
                    v4_34 = legacy(thickness_scale, 0.5f);
                    v3_57 = fused((-light_m23), asfloat(v24_2), 0.5f);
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
                            v4_40 = (uint(target_width) * v37_8) + v36_13;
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
                    v28_6 = fused(s34_2, asfloat(normal_z), fused(s32_3, asfloat(normal_x), legacy(s33_3, asfloat(normal_y))));
                    v26_4 = asuint(legacy(0.25f, ((0.5f + v50_9) + asfloat(((c101) ? v48_6 : ((c100) ? v44_11 : ((c99) ? v42_10 : v27_2)))))));
                    v32_13 = (c101) ? s23_3 : ((c100) ? s22_3 : ((c99) ? s21_3 : s20_4));
                    c104 = 0.0f < v28_6;
                    v42_16 = v32_13;
                    if (c92 && (c102 && c104)) {
                        v28_8 = fused(7.0f, (1.0f - abs(v28_6)), 2.0f);
                        v38_11 = asuint((v28_8 + asfloat(v24_2)));
                        v42_16 = asuint(legacy(v28_8, asfloat(v32_13)));
                    }
                    v27_8 = asuint(fused((-vmin(fused(legacy(saturate((v28_6 + 1.0f)), (1.0f / s56_1)), asfloat(((c101) ? s27_2 : ((c100) ? s26_2 : ((c99) ? s25_2 : s24_2)))), asfloat(v32_13)), asfloat(((c101) ? s31_2 : ((c100) ? s30_2 : ((c99) ? s29_2 : s28_2)))))), asfloat(v38_11), (fused((-legacy((1.0f / fused((v50_9 + v50_9), saturate(legacy(-0.05f, (-35.0f + asfloat(v34_2)))), 1.0f)), fused(1.5f, abs(med3_f32(legacy(fused((-asfloat(normal_z)), ray_z, fused(asfloat(normal_x), (-ray_x), (-legacy(asfloat(normal_y), ray_y)))), thickness), legacy(thickness_scale, -0.5f), v4_34)), asfloat(((c91) ? asuint((vmin(abs(thickness), v4_34) * 0.5f)) : 0x0u))))), v33_7, asfloat(((c101) ? v47_12 : ((c100) ? v46_10 : ((c99) ? v43_8 : v28_2))))) - asfloat(v42_16))));
                    v28_10 = saturate(legacy(1.33333337f, (1.0f - cloud_light)));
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
                        v28_10 = vmax(v28_10, (1.0f - exp2(legacy(s16_10, legacy(legacy(-1.442695f, ((vmax(asfloat(v43_11), asfloat(v42_17)) + vmax(asfloat(v45_11), asfloat(v44_16))) + vmax(asfloat(v41_12), asfloat(v38_12)))), max_zero(legacy((s31_3 - v35_20), (1.0f / max(0.0001f, (-light_m22))))))))));
                    }
                    { s16_11 = asfloat(c_1_e0_80_0); s17_8 = asfloat(c_1_e0_80_1); s18_9 = asfloat(c_1_e0_80_2); s19_7 = asfloat(c_1_e0_80_3); s20_7 = asfloat(c_1_e0_80_4); s21_6 = c_1_e0_80_5; s22_6 = c_1_e0_80_6; s23_6 = c_1_e0_80_7; }
                    { uint2 w = cbv_at(e_1_e0, 112u); s24_3 = cb_dword(w, 0u); s25_3 = cb_dword(w, 1u); s26_3 = cb_dword(w, 2u); s27_3 = cb_dword(w, 3u); }
                    v38_19 = (c101) ? s23_6 : ((c100) ? s22_6 : ((c99) ? s21_6 : s16_3));
                    v35_28 = legacy(fused(s17_8, saturate(max(v28_10, v28_10)), s16_11), asfloat(((c101) ? s27_3 : ((c100) ? s26_3 : ((c99) ? s25_3 : s24_3)))));
                    v28_13 = 0x3f800000u;
                    c114 = 0x0u == (0x8u & stencil_texel);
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
                mark_word = (c137) ? 0xffffffffu : 0x0u;
                if (c89) {
                    { s8_9 = asfloat(c_1_0_272_0); s9_4 = asfloat(c_1_0_272_1); s10_5 = asfloat(c_1_0_272_2); s11_4 = asfloat(c_1_0_272_3); }
                    v26_9 = saturate(legacy(5.0f, fused(s10_5, asfloat(normal_z), fused(s8_9, asfloat(normal_x), legacy(s9_4, asfloat(normal_y))))));
                    v30_2 = asuint(legacy(saturate(fused((-legacy(v26_9, v26_9)), ((-2.0f * v26_9) + 3.0f), 1.0f)), asfloat(v30_2)));
                }
                c138 = 0.0001f < asfloat(v30_2);
                v8_37 = (c138) ? asuint(legacy(asfloat(v30_2), cloud_light)) : v30_2;
                c139 = 0.0001f < asfloat(v8_37);
                if (c139) {
                    v25_8 = asuint((1.0f - asfloat(v25_7)));
                    if (!without_tile_flags_2004) {
                        v26_12 = (c79) ? 0x0u : v25_8;
                        c140 = s89_1 == 0x0u;
                        if (c140) {
                            { uint2 w = raw_const(e_0_140, sh_0_140, 1532u); s2_12 = view_dword(w, 0u); s3_9 = view_dword(w, 1u); }
                            v27_13 = legacy(0.333333343f, float((s2_12 + texel_x)));
                            v28_17 = legacy(0.333333343f, float((s3_9 + texel_y)));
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
                            v29_16 = asuint(float(texel_x));
                            v27_24 = fused(v27_19, 0.5f, (-trunc(legacy(0.5f, v27_19))));
                            v28_25 = asuint(float(texel_y));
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
                            { float4 t = tex(e_0_6e0).Load(int3(uint2((texel_x >> (0x1u & 31u)), (texel_y >> (0x1u & 31u))), 0)); v21_3 = asuint(t.x); }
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
                    if (without_tile_flags_2004) {
                        v21_9 = v8_37;
                    }
                    if (!without_tile_flags_2004 && !c140) {
                        { float4 t = tex(e_0_6e0).Load(int3(uint2(texel_x, texel_y), 0)); v21_10 = asuint(t.x); }
                        v21_12 = legacy(0.00392156886f, float(v21_10 & 0xffu));
                        v26_13 = asuint(saturate(fused(v21_12, v21_12, asfloat(v26_12))));
                    }
                    if (!without_tile_flags_2004) {
                        v22_10 = asuint(legacy(asfloat(v26_13), asfloat(v8_37)));
                        v21_9 = asuint(legacy(asfloat(v26_13), asfloat(v8_37)));
                        v8_37 = v22_10;
                    }
                    c151 = 0.0001f < asfloat(v8_37);
                    c152 = 0.0001f < asfloat(v21_9);
                    if (c151 || c152) {
                        v25_9 = saturate(((asfloat(v25_8) * -2.0f) + 1.0f));
                        c153 = 0x1u == (0x3u & stencil_texel);
                        c154 = 0.0f == v25_9;
                        { uint2 w = cbv_at(e_1_120, 96u); s16_14 = cb_dword(w, 0u); s17_11 = asfloat(cb_dword(w, 1u)); s18_12 = cb_dword(w, 2u); s19_10 = asfloat(cb_dword(w, 3u)); }
                        { uint2 w = cbv_at(e_1_120, 296u); s20_11 = cb_dword(w, 0u); }
                        { s12_6 = asfloat(c_1_0_272_0); s13_6 = asfloat(c_1_0_272_1); s14_6 = asfloat(c_1_0_272_2); s15_6 = asfloat(c_1_0_272_3); }
                        c155 = 0x1u == (0x1u & (stencil_texel >> (0x3u & 31u)));
                        v16_8 = fused(s19_10, legacy(asfloat(normal_x), asfloat(view_depth)), depth_ray_x);
                        v14_11 = fused(s19_10, legacy(asfloat(normal_y), asfloat(view_depth)), depth_ray_y);
                        v15_10 = fused(s19_10, legacy(asfloat(normal_z), asfloat(view_depth)), depth_ray_z);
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
                                v26_18 = saturate(legacy((asfloat(view_depth) - s16_16), (1.0f / (s17_13 - s16_16))));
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
                        c157 = 0x1u == (0x1u & (stencil_texel >> (0x6u & 31u)));
                        if ((c153 ? (c154 || c157) : ((c154 ? (c155 || c157) : c157)))) {
                            v13_6 = fused(face_normal_z, asfloat(normal_z), fused(face_normal_y, asfloat(normal_x), legacy(face_normal_x, asfloat(normal_y))));
                            v13_7 = legacy(v13_6, v13_6);
                            v13_9 = legacy(saturate(fused((-v13_7), v13_7, 1.0f)), fused(0.005f, asfloat(v24_2), 0.005f));
                            v16_8 = fused(v13_9, face_normal_y, v16_8);
                            v14_11 = fused(v13_9, face_normal_x, v14_11);
                            v15_10 = fused(v13_9, face_normal_z, v15_10);
                        }
                        if ((c153 ? (!c154 && !c157) : ((c154 ? (!c155 && !c157) : !c157)))) {
                            c158 = 0x5u != stencil_kind;
                            c159 = 0x0u == (0xc20u & material_flags);
                            if (c83 && (c158 && c159)) {
                                v13_11 = legacy(face_normal_x, asfloat(normal_y));
                            }
                            if (c83 && (c158 && c159)) {
                                v13_13 = fused(face_normal_z, asfloat(normal_z), fused(face_normal_y, asfloat(normal_x), v13_11));
                                v13_14 = legacy(v13_13, v13_13);
                                v13_16 = legacy(saturate(fused((-v13_14), v13_14, 1.0f)), fused(0.005f, asfloat(v24_2), 0.005f));
                                v16_8 = fused(v13_16, face_normal_y, v16_8);
                                v14_11 = fused(v13_16, face_normal_x, v14_11);
                                v15_10 = fused(v13_16, face_normal_z, v15_10);
                            }
                        }
                        v17_15 = legacy(vmax(asfloat(view_depth), asfloat((((c153 ? c154 : (c154 && c155))) ? (0x3ecccccdu) : 0x40200000u))), asfloat(v28_37));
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
                        c162 = 0x1u < (0xfffffffdu + stencil_kind);
                        v11_15 = 0x3c4ccccdu;
                        c163 = -0.0f > fused(s14_6, asfloat(normal_z), fused(s12_6, asfloat(normal_x), legacy(s13_6, asfloat(normal_y))));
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
                        v25_12 = legacy(fused(v34_4, v32_25, (-screen_v)), v23_21);
                        v27_39 = legacy(fused(v20_17, v32_25, (-screen_u)), v23_21);
                        v28_39 = legacy((s22_10 + fused(s18_15, v19_12, fused(s14_7, v17_17, legacy(s10_6, v25_10)))), v32_25);
                        c164 = 0x1u == (0x1u & (v18_12 >> (0x2u & 31u)));
                        v14_13 = legacy(target_height, v25_12);
                        v31_40 = legacy(target_width, v27_39);
                        v15_12 = (c164) ? v22_13 : v21_16;
                        v22_14 = legacy(fused(v19_13, (-v33_24), v28_39), v23_21);
                        v17_21 = (c164) ? v26_21 : v13_20;
                        v14_16 = rsqrt(fused(v31_40, v31_40, legacy(v14_13, v14_13)));
                        v7_2 = fused(legacy(v27_39, v29_27), v14_16, screen_u);
                        v9_2 = fused(legacy(v25_12, v29_27), v14_16, screen_v);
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
                                v19_15 = (march_bias + 1.0f);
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
                                v25_14 = (march_bias + 1.0f);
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
                                v7_5 = (march_bias + 1.0f);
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
                                v27_42 = (march_bias + 1.0f);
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
                                v27_45 = (march_bias + 1.0f);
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
                                v26_31 = (march_bias + 1.0f);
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
                                v26_35 = (march_bias + 1.0f);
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
                                v26_39 = (march_bias + 1.0f);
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
                                v28_66 = (march_bias + 1.0f);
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
                                v29_45 = (march_bias + 1.0f);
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
                                v29_48 = (march_bias + 1.0f);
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
                                v7_17 = (march_bias + 1.0f);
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
                                v18_27 = (march_bias + 1.0f);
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
                                v26_50 = (march_bias + 1.0f);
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
                                v31_60 = (march_bias + 1.0f);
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
                                v29_54 = (march_bias + 1.0f);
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
    if (inside_x && (inside_y && (shaded_kind && ((!tested_for_facing || faces_sun) && ((c139 && ((c151 ? (!c168 && c248) : (c152 && (!c168 && c248)))))))))) wave_flags[(tested_for_facing ? 0u : 1u) * 4u + (gi >> 6u)] = 1u;
    GroupMemoryBarrierWithGroupSync();
    bool wave_any0 = wave_flags[(tested_for_facing ? 0u : 1u) * 4u + (gi >> 6u)] != 0u;
    if (inside_x && (inside_y && (shaded_kind && ((!tested_for_facing || faces_sun) && ((c139 && ((c151 ? !c168 : (c152 && !c168))))))))) {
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
                v25_31 = (march_bias + 1.0f);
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
                v26_61 = (march_bias + 1.0f);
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
                v26_65 = (march_bias + 1.0f);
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
                v26_69 = (march_bias + 1.0f);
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
                v26_73 = (march_bias + 1.0f);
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
                v27_98 = (march_bias + 1.0f);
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
                v9_34 = (march_bias + 1.0f);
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
                v18_47 = (march_bias + 1.0f);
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
    if (inside_x && (inside_y && (shaded_kind && ((!tested_for_facing || faces_sun) && ((c139 && (c151 || c152))))))) {
        v9_40 = fused((-1.0f + v7_22), v10_8, 1.0f);
        v8_37 = asuint(legacy(saturate(fused((v7_22 - v9_40), saturate(legacy(asfloat(v11_15), asfloat(view_depth))), v9_40)), asfloat(v8_37)));
    }
    if (inside_x && (inside_y && (shaded_kind && (!tested_for_facing || faces_sun)))) {
        { uint2 w = cbv_at(e_1_120, 88u); s0_29 = asfloat(cb_dword(w, 0u)); }
        shadow = asuint(fused(s0_29, (1.0f - asfloat(v8_37)), asfloat(v8_37)));
        colour_r = asuint(fused(s0_29, (1.0f - asfloat(v3_54)), asfloat(v3_54)));
        colour_g = asuint(fused(s0_29, (1.0f - asfloat(v4_47)), asfloat(v4_47)));
        colour_b = asuint(fused(s0_29, (1.0f - asfloat(v5_26)), asfloat(v5_26)));
    }
    if (inside_x && inside_y) {
        v7_79 = asuint(sqrt(asfloat(shadow)));
        c503 = 0xffffffffu == mark_word;
        rwtex(e_0_7e0)[uint2(pixel_x, pixel_y)] = asfloat(uint4(v7_79, v7_79, v7_79, v7_79));
        rwtex(e_0_7c0)[uint2(pixel_x, pixel_y)] = asfloat(uint4(colour_r, colour_g, colour_b, colour_r));
    }
    bool mark = inside_x && (inside_y && c503);
    if (WaveActiveAnyTrue(mark) && WaveIsFirstLane())
    {
        uint2 wh = raw_const(e_1_80, sh_1_80, 0x44u);                          // 0x7dfc
        uint nx = (uint(asfloat(view_dword(wh, 0u))) + 15u) >> 4u;      // 0x7e08, 0x7e1c, 0x7e24
        uint ny = (uint(asfloat(view_dword(wh, 1u))) + 15u) >> 4u;      // 0x7e0c, 0x7e20, 0x7e28
        uint i = (nx * (tile_top >> 4u) + (tile_left >> 4u)) + ((ny * nx) << 1u);  // 0x7df0-0x7e3c
        uint w = typed_rw_x(e_0_780, i) | 0x4000u;                   // 0x7e44, 0x7e54
        typed_rw_store(e_0_780, i, w);                               // 0x7e68
    }
}
