// 191ecaed66eea3b1, compute: the sun's shadow of a tile of 16 x 16 pixels, a pixel a thread. A group is one tile
// of the list the constant at table 1 +0xc0 picks among those whose starts table 1 +0x20 holds; the lists' words
// are at table 0 +0x780, a tile's place in a word's low 16 bits and its flags in the high. Each pixel inside the
// target reads its depth, normal and material from the G-buffer and finds the cascade its position falls in.
// Three comparison taps of the cascade's shadow map give its light; unless the cascade, the light cache or the
// history skips it, a search of 12 taps for blockers sizes a penumbra whose filter gives the light instead. The
// tint of occluders, the fade between cascades, cloud shadows and a march of the screen's depth toward the sun
// for contact shadows follow. The march takes 12 steps at once or, as the view's options ask, 4 and then 8 more
// where any lane of the console wave ends at a marked depth. The square root of the shadow goes to table 0
// +0x7e0 and its colour to +0x7c0; a tile where a pixel ran the penumbra's filter gets bit 14 of its word in the
// third grid of a word a tile at table 0 +0x780.
//
// The console holds the shadow's code twice, after the test that a surface faces the sun and without it, the
// same instructions in another order; here one copy runs for both kinds, the facing test kept for its own. The
// wait on the whole console wave, 64 lanes in thread order, goes through group memory: a word for each kind and
// console wave, cleared before a first barrier and set before a second by any lane whose march needs the 8 more
// steps. Every thread reaches both barriers: a group past the dispatch ends before them, as a whole.
//
// Arithmetic as translations do it: the console's fused multiply-adds go through fused; a legacy product with a
// zero factor is +0; max and min keep the console's sign of zero; a point sample through samplers 2 and 4 moves
// by 1/512 of a texel as translations move it; every other float operation is precise.
//
// Bindings as the translation declares them: user data 7 the groups along X of a folded dispatch, 8 and 9 the
// places of tables 1 and 0 among the tables' lists the host binds at t247 of space 1; both heaps by index, a
// table's view at the slot its list's word names, at most the null slot, and the march's depth at the slot its
// descriptor word names, at most the view of nothing that ends the title slots, as in translations.
//
// interface: user data b0 space0 10 dwords [7:DispatchFold/0/0 8:TableList/1/0 9:TableList/0/0]; constant buffers b space1 []; raw views t space1 [247]; raw views u space1 []; structures t space1 []; ordered views from u0 of spaces []; samplers s0 to s4 space0 [0:00000000/00c00000/18500000/00000000 1:00000092/00c00000/14500000/00000000 2:00000092/00c00000/14000000/00000000 3:00003092/00c00000/18500000/00000000/compare 4:000001b6/00c00000/14000000/00000000]

cbuffer UserData : register(b0, space0) { uint4 user[3]; };
ByteAddressBuffer lists : register(t247, space1);

// The samplers the translation declares: filtered and wrapped, filtered and clamped, by point and clamped, the
// shadow map's comparison, and by point with a border.
SamplerState linear_wrap : register(s0, space0);
SamplerState linear_clamp : register(s1, space0);
SamplerState point_clamp : register(s2, space0);
SamplerComparisonState shadow_compare : register(s3, space0);
SamplerState point_border : register(s4, space0);

// The console's fused multiply-add, compiled apart and linked in, so precise leaves it to the card as a
// translation's.
float fused(float a, float b, float c);

// Rows of a constant view.
struct Rows { uint4 row[4096]; };

static const uint NULL_SLOT = 999999u;
static const uint TITLE_SLOTS = 737855u;
static const uint FOLD_ROW = 65535u;

// The bytes of the records the program strides: objects, their materials, frames, dither words and the
// cascades' rows of the light's constants.
static const uint OBJECT_BYTES = 48u, MATERIAL_BYTES = 32u, FRAME_BYTES = 32u, DITHER_BYTES = 4u, CASCADE_BYTES = 16u;

// A word for each kind of surface, tested for facing the sun or not, and console wave of the group: set when a
// lane of that wave needs the march's 8 more steps.
groupshared uint wave_flags[8];

// The heap slot the tables' lists name for the descriptor at byte `at` of table `table`, 1 or 0, in the
// console's descriptor bytes: the list's word there, at most the null slot.
uint listed_slot(uint table, uint at)
{
    uint list = table == 0u ? user[2].y : user[2].x;
    return min(lists.Load(((list + at) >> 5u) << 2u), NULL_SLOT);
}

// A place in the constant view at heap slot `slot`, at byte `byte`.
uint2 constant_at(uint slot, uint byte) { return uint2(slot, byte); }

// Word `k` from a place in a constant view.
uint constant_dword(uint2 place, uint k)
{
    ConstantBuffer<Rows> rows = ResourceDescriptorHeap[place.x];
    uint byte = place.y + 4u * k;
    uint4 row = rows.row[byte >> 4u];
    uint lane = (byte >> 2u) & 3u;
    return lane == 3u ? row.w : lane == 2u ? row.z : lane == 1u ? row.y : row.x;
}

// The word at byte `byte` of the constant view at heap slot `slot`.
uint constant_word(uint slot, uint byte) { return constant_dword(constant_at(slot, byte), 0u); }

// A place in the raw view at heap slot `slot`, at byte `byte`.
uint2 raw_at(uint slot, uint byte) { return uint2(slot, byte); }

// Word `k` from a place in a raw view.
uint raw_dword(uint2 place,
    uint k) { ByteAddressBuffer view = ResourceDescriptorHeap[place.x]; return view.Load(place.y + 4u * k); }

// The word at byte `byte` of the raw view at heap slot `slot`.
uint raw_word(uint slot, uint byte) { return raw_dword(raw_at(slot, byte), 0u); }

// Element `index` of the typed view at heap slot `slot`, its first channel's bits.
uint element_word(uint slot,
    uint index) { Buffer<float4> view = ResourceDescriptorHeap[slot]; return asuint(view.Load(index).x); }

// Element `index` of the writable typed view at heap slot `slot`, and its store.
uint rw_element_word(uint slot,
    uint index) { RWBuffer<uint> view = ResourceDescriptorHeap[slot]; return view[index]; }
void store_rw_element(uint slot, uint index,
    uint word) { RWBuffer<uint> view = ResourceDescriptorHeap[slot]; view[index] = word; }

// Textures of a heap slot.
Texture2D<float4> texture_at(uint slot) { Texture2D<float4> view = ResourceDescriptorHeap[slot]; return view; }
Texture2DArray<float4> texture_array_at(uint slot) { Texture2DArray<float4> view = ResourceDescriptorHeap[slot];
    return view; }
RWTexture2D<float4> rw_texture_at(uint slot) { RWTexture2D<float4> view = ResourceDescriptorHeap[slot]; return view; }

// The texture whose descriptor word, at its heap byte, is `word`: at most the view of nothing that ends the
// title slots.
Texture2D<float4> word_texture(uint word) { Texture2D<float4> view = ResourceDescriptorHeap[min(word >> 5u,
    TITLE_SLOTS)]; return view; }

// A point sample's place moved by 1/512 of a texel of level 0, as translations move it, so it rounds to the
// texel the console's does.
float2 nudged(Texture2D<float4> view, float2 uv)
{
    uint width, height, levels;
    view.GetDimensions(0u, width, height, levels);
    precise float x = uv.x + 0.001953125f / float(width);
    precise float y = uv.y + 0.001953125f / float(height);
    return float2(x, y);
}

// The console's legacy product: a zero factor gives +0.
float legacy(float a, float b) { precise float product = a * b; return (a == 0.0f || b == 0.0f) ? 0.0f : product; }

// The console's max and min: of two zeros, max is -0 only if both are and min is -0 if either is.
float console_max(float a, float b)
{
    precise float larger = max(a, b);
    uint ia = asuint(a), ib = asuint(b);
    return ((ia | ib) & 0x7fffffffu) == 0u ? asfloat(ia & ib) : larger;
}
float console_min(float a, float b)
{
    precise float smaller = min(a, b);
    uint ia = asuint(a), ib = asuint(b);
    return ((ia | ib) & 0x7fffffffu) == 0u ? asfloat(ia | ib) : smaller;
}

// `x` where it is above 0, else 0.
float max_zero(float x) { precise float kept = x > 0.0f ? x : 0.0f; return kept; }

// Whether `x` is a NaN.
bool is_nan(float x) { return (asuint(x) & 0x7fffffffu) > 0x7f800000u; }

// The console's median of three floats: the least of them if any is a NaN.
float console_median(float a, float b, float c)
{
    precise float lo = min(a, b);
    precise float hi = max(a, b);
    precise float median = max(lo, min(hi, c));
    precise float least = min(lo, c);
    return (is_nan(a) || is_nan(b) || is_nan(c)) ? least : median;
}

// The fraction of `x`, kept below 1 as the console keeps it.
float console_fract(float x) { precise float part = frac(x); return part >= 1.0f ? asfloat(0x3f7fffffu) : part; }

// The sine and cosine of `x` turns, 0 at the half and quarter turns as on the console.
float sin_turns(float x)
{
    precise float part = (x == 0.0f) ? x : x - round(x);
    precise float sine = sin(part * 6.28318548f);
    return abs(part) == 0.5f ? 0.0f : sine;
}
float cos_turns(float x)
{
    precise float part = (x == 0.0f) ? x : x - round(x);
    precise float cosine = cos(part * 6.28318548f);
    return abs(part) == 0.25f ? 0.0f : cosine;
}

// `count` bits of `a` from bit `first`.
uint bits_of(uint a, uint first, uint count)
{
    uint mask = count >= 32u ? 0xffffffffu : ((1u << (count & 31u)) - 1u);
    return (a >> (first & 31u)) & mask;
}

// The median of three signed integers.
uint median_int(uint a, uint b, uint c)
{
    int lo = min(int(a), int(b)), hi = max(int(a), int(b));
    return uint(max(lo, min(hi, int(c))));
}

// The high 32 bits of the 64-bit product of `a` and `b`.
uint high_product(uint a, uint b) { return uint((uint64_t(a) * uint64_t(b)) >> 32u); }

// The flags of each of the 32 materials the G-buffer names by its id.
static const uint MATERIAL_FLAGS[32] = {
    0x0u, 0x1u, 0x4u, 0x2u, 0x40u, 0x10u, 0x80u, 0x8u, 0x1000u, 0x200u, 0x4000u, 0x8000u, 0x18000u, 0x5u, 0x8001u,
        0x18001u,
    0x3u, 0x1001u, 0xcu, 0x2cu, 0xau, 0x422u, 0x622u, 0x240u, 0x8040u, 0x8200u, 0x21000u, 0x21010u, 0x40000u,
        0x2020u, 0x0u, 0x0u,
};

[shader("compute")]
[numthreads(16, 16, 1)]
void main(uint3 group_id : SV_GroupID, uint3 thread : SV_GroupThreadID, uint gi : SV_GroupIndex)
{
    uint march_texture = 0u;
    uint tile_flags = 0u;
    uint tile_top = 0u;
    uint tile_left = 0u;
    precise float back_to_sun_value = 0.0f;
    uint march_thickness = 0u;
    uint march_growth = 0u;
    uint stencil_texel = 0u;
    precise float face_alignment_y = 0.0f;
    uint contact_length_root = 0u;
    precise float march_span = 0.0f;
    uint march_far = 0u;
    uint march_mode = 0u;
    precise float depth_beside = 0.0f;
    uint march_strength = 0u;
    uint march_options = 0u;
    uint step_11_sample = 0u;
    uint split_0_light = 0u;
    precise float split_3_stride_v = 0.0f;
    uint split_4_sample = 0u;
    uint step_0_light = 0u;
    precise float contact_length = 0.0f;
    uint centre_word = 0u;
    uint contact_default_b = 0u;
    uint probe_centre_word = 0u;
    uint contact_light_start = 0u;
    uint contact_far_b = 0u;
    precise float split_3_depth = 0.0f;
    precise float split_3_stride_depth = 0.0f;
    uint split_11_sample = 0u;
    uint noise = 0u;
    uint step_1_sample = 0u;
    precise float split_3_stride_fraction = 0.0f;
    uint blend_far = 0u;
    uint blend_term = 0u;
    uint blend_with_probes = 0u;
    uint step_5_sample = 0u;
    uint step_5_light = 0u;
    uint step_6_light = 0u;
    uint step_7_light = 0u;
    uint split_3_sample = 0u;
    precise float split_4_u = 0.0f;
    uint split_5_sample = 0u;
    uint split_5_light = 0u;
    uint split_6_light = 0u;
    uint split_7_light = 0u;
    uint split_8_light = 0u;
    uint probe_d_word = 0u;
    uint contact_default_a = 0u;
    uint step_3_light = 0u;
    uint step_4_light = 0u;
    precise float split_4_v = 0.0f;
    uint split_6_sample = 0u;
    uint split_7_sample = 0u;
    uint split_8_sample = 0u;
    uint split_9_sample = 0u;
    uint split_9_light = 0u;
    precise float cache_depth = 0.0f;
    uint contact_far_c = 0u;
    uint step_6_sample = 0u;
    uint step_7_sample = 0u;
    uint step_8_sample = 0u;
    uint step_8_light = 0u;
    uint split_10_sample = 0u;
    uint probe_c_word = 0u;
    uint step_0_sample = 0u;
    uint step_2_sample = 0u;
    uint step_4_sample = 0u;
    uint step_9_sample = 0u;
    uint step_9_light = 0u;
    uint step_10_light = 0u;
    uint split_3_light = 0u;
    precise float tap_12_depth = 0.0f;
    precise float material_texel = 0.0f;
    uint view_depth = 0u;
    uint probe_a_word = 0u;
    uint step_10_sample = 0u;
    uint split_4_light = 0u;
    uint probe_b_word = 0u;
    uint step_3_sample = 0u;
    uint split_2_light = 0u;
    uint step_1_light = 0u;
    uint split_1_light = 0u;
    precise float compare_a = 0.0f;
    precise float probe_a_depth = 0.0f;
    uint split_2_sample = 0u;
    precise float cascade_depth_range = 0.0f;
    uint dither_word = 0u;
    precise float probe_b_depth = 0.0f;
    precise float history_depth = 0.0f;
    precise float compare_b = 0.0f;
    precise float probe_c_depth = 0.0f;
    precise float surface_texel_x = 0.0f;
    precise float compare_c = 0.0f;
    uint penumbra_found = 0u;
    precise float probe_d_depth = 0.0f;
    precise float history_spread = 0.0f;
    precise float surface_texel_z = 0.0f;
    precise float terrain_a_x = 0.0f;
    precise float terrain_c_x = 0.0f;
    precise float surface_texel_w = 0.0f;
    precise float terrain_a_y = 0.0f;
    precise float terrain_c_y = 0.0f;
    uint decal_bit_6 = 0u;
    precise uint colour_r = 0u;
    precise float detail_texel_y = 0.0f;
    precise float far_depth_texel = 0.0f;
    uint transmission_found = 0u;
    precise float noise_texel = 0.0f;
    uint object_word = 0u;
    uint object_material_word = 0u;
    precise uint cascade_colour_r = 0u;
    precise float normal_texel_x = 0.0f;
    precise float terrain_a_z = 0.0f;
    precise float terrain_c_z = 0.0f;
    precise float decal_texel_x = 0.0f;
    precise float tap_1_depth = 0.0f;
    precise float normal_texel_y = 0.0f;
    precise float terrain_a_w = 0.0f;
    precise float terrain_c_w = 0.0f;
    precise float decal_texel_y = 0.0f;
    precise float normal_texel_z = 0.0f;
    precise float terrain_b_x = 0.0f;
    precise float terrain_d_x = 0.0f;
    precise float tap_2_depth = 0.0f;
    precise float tap_3_depth = 0.0f;
    uint decal_texel_z = 0u;
    precise float tap_4_depth = 0.0f;
    precise float tap_5_depth = 0.0f;
    precise float tap_6_depth = 0.0f;
    precise float tap_7_depth = 0.0f;
    precise float tap_8_depth = 0.0f;
    precise float tap_9_depth = 0.0f;
    precise float tap_10_depth = 0.0f;
    precise float tap_11_depth = 0.0f;
    precise float normal_texel_w = 0.0f;
    precise float terrain_b_y = 0.0f;
    precise float terrain_d_y = 0.0f;
    uint decal_texel_w = 0u;
    precise float second_texel_x = 0.0f;
    precise float terrain_b_z = 0.0f;
    precise float terrain_d_z = 0.0f;
    uint blend_weight = 0u;
    precise float second_texel_y = 0.0f;
    precise float terrain_b_w = 0.0f;
    precise float terrain_d_w = 0.0f;
    precise float second_texel_z = 0.0f;
    precise float second_texel_w = 0.0f;
    precise float detail_texel_z = 0.0f;
    precise uint colour_g = 0u;
    precise uint cascade_colour_g = 0u;
    uint flags_with_10 = 0u;
    uint flags_chosen = 0u;
    precise float detail_sample_x = 0.0f;
    precise float detail_sample_y = 0.0f;
    precise float frame_a_x = 0.0f;
    precise float frame_a_y = 0.0f;
    precise float frame_a_z = 0.0f;
    precise uint colour_b = 0u;
    uint detail_texel_w = 0u;
    precise uint cascade_colour_b = 0u;
    uint depth_texel = 0u;
    uint mark_word = 0u;
    uint step_11_light = 0u;
    precise float march_light = 0.0f;
    precise float split_end_sample = 0.0f;
    uint split_11_light = 0u;
    uint step_2_light = 0u;
    precise uint shadow = 0u;
    precise uint shadow_with_clouds = 0u;
    precise float depth_below = 0.0f;
    uint split_1_sample = 0u;
    precise float split_3_stride_u = 0.0f;
    uint split_10_light = 0u;
    precise bool shaded_kind = false;
    precise bool tested_for_facing = false;
    precise bool faces_sun = false;
    precise bool shadow_with_clouds_visible = false;
    precise bool option_bit_1_clear = false;
    precise bool shadow_visible_after = false;
    precise bool contact_light_visible = false;
    precise bool march_at_once = false;
    precise bool split_end_marked = false;
    precise bool tile_marked = false;
    uint material_records = listed_slot(0u, 0x60u);
    uint coverage_bits = listed_slot(0u, 0xa0u);
    uint cloud_settings = listed_slot(0u, 0x120u);
    uint shadow_settings = listed_slot(0u, 0x140u);
    uint frame_records = listed_slot(0u, 0x1e0u);
    uint dither_bits = listed_slot(0u, 0x220u);
    uint object_records = listed_slot(0u, 0x260u);
    uint detail_texture = listed_slot(0u, 0x2c0u);
    uint stencil_texture = listed_slot(0u, 0x320u);
    uint terrain_d_texture = listed_slot(0u, 0x340u);
    uint shadow_map = listed_slot(0u, 0x360u);
    uint terrain_b_texture = listed_slot(0u, 0x380u);
    uint material_texture = listed_slot(0u, 0x3c0u);
    uint tint_texture = listed_slot(0u, 0x3e0u);
    uint cache_depth_texture = listed_slot(0u, 0x420u);
    uint detail_gbuffer = listed_slot(0u, 0x440u);
    uint second_gbuffer = listed_slot(0u, 0x480u);
    uint far_depth_texture = listed_slot(0u, 0x4a0u);
    uint terrain_a_texture = listed_slot(0u, 0x4c0u);
    uint cloud_texture = listed_slot(0u, 0x4e0u);
    uint history_texture = listed_slot(0u, 0x520u);
    uint depth_texture = listed_slot(0u, 0x540u);
    uint surface_gbuffer = listed_slot(0u, 0x560u);
    uint noise_texture = listed_slot(0u, 0x5e0u);
    uint normal_gbuffer = listed_slot(0u, 0x680u);
    uint probe_depth_texture = listed_slot(0u, 0x6a0u);
    uint probe_word_texture = listed_slot(0u, 0x6e0u);
    uint terrain_c_texture = listed_slot(0u, 0x720u);
    uint decal_gbuffer = listed_slot(0u, 0x740u);
    uint cache_light_texture = listed_slot(0u, 0x760u);
    uint tile_words = listed_slot(0u, 0x780u);
    uint colour_target = listed_slot(0u, 0x7c0u);
    uint shadow_target = listed_slot(0u, 0x7e0u);
    uint detail_constants = listed_slot(0u, 0x840u);
    uint occluder_constants = listed_slot(0u, 0x860u);
    uint march_constants = listed_slot(0u, 0x880u);
    uint terrain_constants = listed_slot(0u, 0x8a0u);
    uint sun_settings = listed_slot(1u, 0x0u);
    uint tile_list_starts = listed_slot(1u, 0x20u);
    uint target_settings = listed_slot(1u, 0x80u);
    uint tile_list_constants = listed_slot(1u, 0xc0u);
    uint light_constants = listed_slot(1u, 0xe0u);
    uint frame_constants = listed_slot(1u, 0x100u);
    uint view_constants = listed_slot(1u, 0x120u);
    precise float cloud_outside_light = asfloat(raw_word(cloud_settings, 580u));
    precise float cloud_light_offset = asfloat(raw_word(cloud_settings, 584u));
    precise float thickness_scale = asfloat(raw_word(shadow_settings, 308u));
    uint dither_mode = raw_word(shadow_settings, 1324u);
    uint noise_frame = raw_word(shadow_settings, 1520u);
    uint pass_word_1532 = raw_word(shadow_settings, 1532u);
    uint pass_word_1536 = raw_word(shadow_settings, 1536u);
    precise float detail_amplitude = asfloat(constant_word(detail_constants, 56u));
    precise float detail_tiling = asfloat(constant_word(detail_constants, 60u));
    uint flow_edge = constant_word(detail_constants, 64u);
    precise float flow_scale = asfloat(constant_word(detail_constants, 80u));
    precise float flow_strength = asfloat(constant_word(detail_constants, 84u));
    precise float flow_power = asfloat(constant_word(detail_constants, 88u));
    precise float flow_unused = asfloat(constant_word(detail_constants, 92u));
    precise float occluder_word_1792 = asfloat(constant_word(occluder_constants, 1792u));
    precise float occluder_word_1796 = asfloat(constant_word(occluder_constants, 1796u));
    precise float occluder_word_1800 = asfloat(constant_word(occluder_constants, 1800u));
    precise float occluder_word_1804 = asfloat(constant_word(occluder_constants, 1804u));
    precise float occluder_word_1808 = asfloat(constant_word(occluder_constants, 1808u));
    precise float occluder_word_1812 = asfloat(constant_word(occluder_constants, 1812u));
    precise float occluder_word_1816 = asfloat(constant_word(occluder_constants, 1816u));
    precise float occluder_word_1820 = asfloat(constant_word(occluder_constants, 1820u));
    uint occluder_word_1840 = constant_word(occluder_constants, 1840u);
    uint occluder_word_1844 = constant_word(occluder_constants, 1844u);
    uint occluder_word_1848 = constant_word(occluder_constants, 1848u);
    uint occluder_word_1852 = constant_word(occluder_constants, 1852u);
    uint occluder_word_1856 = constant_word(occluder_constants, 1856u);
    uint occluder_word_1860 = constant_word(occluder_constants, 1860u);
    uint occluder_word_1864 = constant_word(occluder_constants, 1864u);
    precise float occluder_word_1868 = asfloat(constant_word(occluder_constants, 1868u));
    uint march_texture_word = constant_word(march_constants, 536u);
    precise float terrain_word_0 = asfloat(constant_word(terrain_constants, 0u));
    precise float terrain_word_4 = asfloat(constant_word(terrain_constants, 4u));
    precise float terrain_word_8 = asfloat(constant_word(terrain_constants, 8u));
    precise float terrain_word_12 = asfloat(constant_word(terrain_constants, 12u));
    precise float terrain_word_16 = asfloat(constant_word(terrain_constants, 16u));
    precise float terrain_word_20 = asfloat(constant_word(terrain_constants, 20u));
    precise float terrain_word_24 = asfloat(constant_word(terrain_constants, 24u));
    precise float terrain_word_28 = asfloat(constant_word(terrain_constants, 28u));
    precise float sun_x = asfloat(raw_word(sun_settings, 272u));
    precise float sun_y = asfloat(raw_word(sun_settings, 276u));
    precise float sun_z = asfloat(raw_word(sun_settings, 280u));
    precise float sun_w = asfloat(raw_word(sun_settings, 284u));
    precise float frame_word_192 = asfloat(constant_word(frame_constants, 192u));
    precise float frame_word_196 = asfloat(constant_word(frame_constants, 196u));
    precise float frame_word_200 = asfloat(constant_word(frame_constants, 200u));
    precise float frame_word_204 = asfloat(constant_word(frame_constants, 204u));
    precise float frame_word_360 = asfloat(constant_word(frame_constants, 360u));
    precise float frame_word_364 = asfloat(constant_word(frame_constants, 364u));
    precise float frame_word_376 = asfloat(constant_word(frame_constants, 376u));
    precise float frame_word_380 = asfloat(constant_word(frame_constants, 380u));
    precise float frame_word_392 = asfloat(constant_word(frame_constants, 392u));
    precise float frame_word_396 = asfloat(constant_word(frame_constants, 396u));
    precise float frame_word_408 = asfloat(constant_word(frame_constants, 408u));
    precise float frame_word_412 = asfloat(constant_word(frame_constants, 412u));
    precise float view_right_x = asfloat(constant_word(view_constants, 0u));
    precise float view_right_y = asfloat(constant_word(view_constants, 4u));
    precise float view_right_z = asfloat(constant_word(view_constants, 8u));
    precise float frustum_x = asfloat(constant_word(view_constants, 12u));
    precise float view_up_x = asfloat(constant_word(view_constants, 16u));
    precise float view_up_y = asfloat(constant_word(view_constants, 20u));
    precise float view_up_z = asfloat(constant_word(view_constants, 24u));
    precise float frustum_y = asfloat(constant_word(view_constants, 28u));
    precise float camera_x = asfloat(constant_word(view_constants, 32u));
    precise float camera_y = asfloat(constant_word(view_constants, 36u));
    precise float camera_z = asfloat(constant_word(view_constants, 40u));
    precise float camera_w = asfloat(constant_word(view_constants, 44u));
    precise float origin_x = asfloat(constant_word(view_constants, 48u));
    precise float origin_y = asfloat(constant_word(view_constants, 52u));
    precise float origin_z = asfloat(constant_word(view_constants, 56u));
    precise float march_bias = asfloat(constant_word(view_constants, 60u));
    precise float jitter_x = asfloat(constant_word(view_constants, 64u));
    precise float jitter_y = asfloat(constant_word(view_constants, 68u));
    precise float shadow_fade = asfloat(constant_word(view_constants, 88u));
    uint view_word_96 = constant_word(view_constants, 96u);
    precise float view_word_100 = asfloat(constant_word(view_constants, 100u));
    uint view_word_104 = constant_word(view_constants, 104u);
    precise float view_word_108 = asfloat(constant_word(view_constants, 108u));
    precise float view_word_112 = asfloat(constant_word(view_constants, 112u));
    precise float view_word_116 = asfloat(constant_word(view_constants, 116u));
    precise float view_word_120 = asfloat(constant_word(view_constants, 120u));
    uint view_word_152 = constant_word(view_constants, 152u);
    uint view_word_156 = constant_word(view_constants, 156u);
    uint view_word_180 = constant_word(view_constants, 180u);
    uint view_word_184 = constant_word(view_constants, 184u);
    precise float view_word_240 = asfloat(constant_word(view_constants, 240u));
    precise float view_word_244 = asfloat(constant_word(view_constants, 244u));
    uint view_word_248 = constant_word(view_constants, 248u);
    uint view_word_252 = constant_word(view_constants, 252u);
    precise float view_word_256 = asfloat(constant_word(view_constants, 256u));
    precise float view_word_260 = asfloat(constant_word(view_constants, 260u));
    precise float view_word_264 = asfloat(constant_word(view_constants, 264u));
    precise float view_word_268 = asfloat(constant_word(view_constants, 268u));
    precise float view_word_272 = asfloat(constant_word(view_constants, 272u));
    uint view_word_276 = constant_word(view_constants, 276u);
    uint shadow_options = constant_word(view_constants, 280u);
    uint view_word_292 = constant_word(view_constants, 292u);
    uint view_word_296 = constant_word(view_constants, 296u);
    precise float view_word_496 = asfloat(constant_word(view_constants, 496u));
    precise float view_word_500 = asfloat(constant_word(view_constants, 500u));
    precise float view_word_504 = asfloat(constant_word(view_constants, 504u));
    precise float view_word_508 = asfloat(constant_word(view_constants, 508u));
    precise float view_word_512 = asfloat(constant_word(view_constants, 512u));
    precise float view_word_516 = asfloat(constant_word(view_constants, 516u));
    precise float view_word_520 = asfloat(constant_word(view_constants, 520u));
    precise float view_word_524 = asfloat(constant_word(view_constants, 524u));
    precise float view_word_528 = asfloat(constant_word(view_constants, 528u));
    precise float view_word_532 = asfloat(constant_word(view_constants, 532u));
    precise float view_word_536 = asfloat(constant_word(view_constants, 536u));
    precise float view_word_540 = asfloat(constant_word(view_constants, 540u));
    precise float view_word_544 = asfloat(constant_word(view_constants, 544u));
    precise float view_word_548 = asfloat(constant_word(view_constants, 548u));
    precise float view_word_552 = asfloat(constant_word(view_constants, 552u));
    precise float view_word_556 = asfloat(constant_word(view_constants, 556u));
    precise float depth_scale = asfloat(raw_word(target_settings, 8u));
    precise float depth_bias = asfloat(raw_word(target_settings, 12u));
    precise float unproject_xx = asfloat(raw_word(target_settings, 16u));
    precise float unproject_xy = asfloat(raw_word(target_settings, 20u));
    precise float unproject_x0 = asfloat(raw_word(target_settings, 24u));
    precise float unproject_yx = asfloat(raw_word(target_settings, 28u));
    precise float unproject_yy = asfloat(raw_word(target_settings, 32u));
    precise float unproject_y0 = asfloat(raw_word(target_settings, 36u));
    precise float unproject_zx = asfloat(raw_word(target_settings, 40u));
    precise float unproject_zy = asfloat(raw_word(target_settings, 44u));
    precise float unproject_z0 = asfloat(raw_word(target_settings, 48u));
    precise float unproject_w = asfloat(raw_word(target_settings, 52u));
    precise float target_width = asfloat(raw_word(target_settings, 68u));
    precise float target_height = asfloat(raw_word(target_settings, 72u));
    precise float width_reciprocal = asfloat(raw_word(target_settings, 76u));
    precise float height_reciprocal = asfloat(raw_word(target_settings, 80u));
    precise float light_m00 = asfloat(constant_word(light_constants, 0u));
    precise float light_m01 = asfloat(constant_word(light_constants, 4u));
    precise float light_m02 = asfloat(constant_word(light_constants, 8u));
    precise float light_m03 = asfloat(constant_word(light_constants, 12u));
    precise float light_m10 = asfloat(constant_word(light_constants, 16u));
    precise float light_m11 = asfloat(constant_word(light_constants, 20u));
    precise float light_m12 = asfloat(constant_word(light_constants, 24u));
    precise float light_m13 = asfloat(constant_word(light_constants, 28u));
    precise float light_m20 = asfloat(constant_word(light_constants, 32u));
    precise float light_m21 = asfloat(constant_word(light_constants, 36u));
    precise float light_m22 = asfloat(constant_word(light_constants, 40u));
    precise float light_m23 = asfloat(constant_word(light_constants, 44u));
    uint cascades_enabled = constant_word(light_constants, 60u);
    precise float far_fade_rate = asfloat(constant_word(light_constants, 76u));
    precise float facing_bias_base = asfloat(constant_word(light_constants, 80u));
    precise float facing_bias_slope = asfloat(constant_word(light_constants, 84u));
    precise float occlusion_floor = asfloat(constant_word(light_constants, 88u));
    precise float shadow_word_92 = asfloat(constant_word(light_constants, 92u));
    uint cascade_0_extent = constant_word(light_constants, 96u);
    uint cascade_1_extent = constant_word(light_constants, 100u);
    uint cascade_2_extent = constant_word(light_constants, 104u);
    uint cascade_3_extent = constant_word(light_constants, 108u);
    uint cascade_0_bias_scale = constant_word(light_constants, 112u);
    uint cascade_1_bias_scale = constant_word(light_constants, 116u);
    uint cascade_2_bias_scale = constant_word(light_constants, 120u);
    uint cascade_3_bias_scale = constant_word(light_constants, 124u);
    uint cascade_blend_enabled = constant_word(light_constants, 136u);
    precise float cascade_count = asfloat(constant_word(light_constants, 140u));
    precise float cascade_0_scale_x = asfloat(constant_word(light_constants, 144u));
    precise float cascade_0_scale_y = asfloat(constant_word(light_constants, 148u));
    precise float cascade_0_scale_z = asfloat(constant_word(light_constants, 152u));
    precise float cascade_0_scale_w = asfloat(constant_word(light_constants, 156u));
    precise float cascade_1_scale_x = asfloat(constant_word(light_constants, 160u));
    precise float cascade_1_scale_y = asfloat(constant_word(light_constants, 164u));
    precise float cascade_1_scale_z = asfloat(constant_word(light_constants, 168u));
    precise float cascade_1_scale_w = asfloat(constant_word(light_constants, 172u));
    precise float cascade_2_scale_x = asfloat(constant_word(light_constants, 176u));
    precise float cascade_2_scale_y = asfloat(constant_word(light_constants, 180u));
    precise float cascade_2_scale_z = asfloat(constant_word(light_constants, 184u));
    precise float cascade_2_scale_w = asfloat(constant_word(light_constants, 188u));
    precise float cascade_3_scale_x = asfloat(constant_word(light_constants, 192u));
    precise float cascade_3_scale_y = asfloat(constant_word(light_constants, 196u));
    precise float cascade_3_scale_z = asfloat(constant_word(light_constants, 200u));
    precise float cascade_3_scale_w = asfloat(constant_word(light_constants, 204u));
    precise float cascade_0_offset_x = asfloat(constant_word(light_constants, 208u));
    precise float cascade_0_offset_y = asfloat(constant_word(light_constants, 212u));
    precise float cascade_0_offset_z = asfloat(constant_word(light_constants, 216u));
    precise float cascade_0_offset_w = asfloat(constant_word(light_constants, 220u));
    precise float cascade_1_offset_x = asfloat(constant_word(light_constants, 224u));
    precise float cascade_1_offset_y = asfloat(constant_word(light_constants, 228u));
    precise float cascade_1_offset_z = asfloat(constant_word(light_constants, 232u));
    precise float cascade_1_offset_w = asfloat(constant_word(light_constants, 236u));
    precise float cascade_2_offset_x = asfloat(constant_word(light_constants, 240u));
    precise float cascade_2_offset_y = asfloat(constant_word(light_constants, 244u));
    precise float cascade_2_offset_z = asfloat(constant_word(light_constants, 248u));
    precise float cascade_2_offset_w = asfloat(constant_word(light_constants, 252u));
    precise float cascade_3_offset_x = asfloat(constant_word(light_constants, 256u));
    precise float cascade_3_offset_y = asfloat(constant_word(light_constants, 260u));
    uint cascade_3_offset_z = constant_word(light_constants, 264u);
    precise float cascade_3_offset_w = asfloat(constant_word(light_constants, 268u));
    uint cascade_0_bias = constant_word(light_constants, 272u);
    uint cascade_1_bias = constant_word(light_constants, 276u);
    uint cascade_2_bias = constant_word(light_constants, 280u);
    uint cascade_3_bias = constant_word(light_constants, 284u);
    uint cascade_0_slope_bias = constant_word(light_constants, 288u);
    uint cascade_1_slope_bias = constant_word(light_constants, 292u);
    uint cascade_2_slope_bias = constant_word(light_constants, 296u);
    uint cascade_3_slope_bias = constant_word(light_constants, 300u);
    uint cascade_0_bias_limit = constant_word(light_constants, 304u);
    uint cascade_1_bias_limit = constant_word(light_constants, 308u);
    uint cascade_2_bias_limit = constant_word(light_constants, 312u);
    uint cascade_3_bias_limit = constant_word(light_constants, 316u);
    precise float bias_range = asfloat(constant_word(light_constants, 336u));
    precise float shadow_word_340 = asfloat(constant_word(light_constants, 340u));
    precise float filter_radius_u = asfloat(constant_word(light_constants, 344u));
    precise float filter_radius_v = asfloat(constant_word(light_constants, 348u));
    uint depth_fade_enabled = constant_word(light_constants, 452u);
    precise float cloud_row_u_x = asfloat(constant_word(light_constants, 528u));
    precise float cloud_row_u_y = asfloat(constant_word(light_constants, 532u));
    precise float cloud_row_u_z = asfloat(constant_word(light_constants, 536u));
    precise float cloud_row_u_w = asfloat(constant_word(light_constants, 540u));
    precise float cloud_row_v_x = asfloat(constant_word(light_constants, 544u));
    precise float cloud_row_v_y = asfloat(constant_word(light_constants, 548u));
    precise float cloud_row_v_z = asfloat(constant_word(light_constants, 552u));
    precise float cloud_row_v_w = asfloat(constant_word(light_constants, 556u));
    precise float cloud_row_h_x = asfloat(constant_word(light_constants, 560u));
    precise float cloud_row_h_y = asfloat(constant_word(light_constants, 564u));
    precise float cloud_row_h_z = asfloat(constant_word(light_constants, 568u));
    precise float cloud_row_h_w = asfloat(constant_word(light_constants, 572u));
    {
        uint asked = user[1].w;
        uint rows = asked == 0u ? 1u : (asked + (FOLD_ROW - 1u)) / FOLD_ROW;
        uint across = (asked + rows - 1u) / rows;
        uint folded = (group_id.y % rows) * across + group_id.x;
        uint group = asked == 0u ? group_id.x : folded;
        if (asked != 0u && folded >= asked) return;
        uint k = (constant_word(tile_list_constants, 0u) & 31u) << 3u;
        uint tile = rw_element_word(tile_words, raw_word(tile_list_starts, k) + group);
        tile_left = (tile & 0xffu) << 4u;
        tile_top = ((tile >> 8u) & 0xffu) << 4u;
        tile_flags = tile >> 16u;
    }
    if (gi < 8u) wave_flags[gi] = 0u;
    GroupMemoryBarrierWithGroupSync();

    uint pixel_x = tile_left + (thread.x);
    uint pixel_y = tile_top + (thread.y);
    precise bool inside_x = target_width > float(pixel_x);
    precise bool inside_y = target_height > float(pixel_y);
    if (inside_x && inside_y) {
        precise float pixel_column = float(int(pixel_x));
        precise float pixel_row = float(int(pixel_y));
        uint texel_x = uint(pixel_column);
        uint texel_y = uint(pixel_row);
        precise float screen_u = legacy(width_reciprocal, (0.5f + pixel_column));
        uint tile_flags_2004 = tile_flags & 0x2004u;
        precise bool with_tile_flags_2004 = tile_flags_2004 != 0u;
        precise bool without_tile_flags_2004 = tile_flags_2004 == 0x0u;
        precise float screen_v = legacy(height_reciprocal, (0.5f + pixel_row));

        {
            float4 texel = texture_at(normal_gbuffer).Load(int3(uint2(texel_x, texel_y), 0));
            normal_texel_x = texel.x;
            normal_texel_y = texel.y;
            normal_texel_z = texel.z;
            normal_texel_w = texel.w;
        }

        {
            float4 texel = texture_at(material_texture).Load(int3(uint2(texel_x, texel_y), 0));
            material_texel = texel.w;
        }
        {
            float4 texel = texture_at(surface_gbuffer).Load(int3(uint2(texel_x, texel_y), 0));
            surface_texel_x = texel.x;
            surface_texel_z = texel.z;
            surface_texel_w = texel.w;
        }
        {
            float4 texel = texture_at(depth_texture).Load(int3(uint2(texel_x, texel_y), 0));
            depth_texel = asuint(texel.x);
        }

        {
            float4 texel = texture_at(stencil_texture).Load(int3(uint2(texel_x, texel_y), 0));
            stencil_texel = asuint(texel.y);
        }
        {
            float4 texel = texture_at(detail_gbuffer).Load(int3(uint2(texel_x, texel_y), 0));
            detail_texel_y = texel.y;
            detail_texel_z = texel.z;
            detail_texel_w = asuint(texel.w);
        }
        uint tile_flag_8 = tile_flags & 0x8u;
        precise bool with_tile_flag_8 = tile_flag_8 != 0u;
        precise bool without_tile_flag_8 = tile_flag_8 == 0x0u;
        precise float ndc_x = legacy(frustum_x, (jitter_x + fused(screen_u, 2.0f, -1.0f)));
        precise float ndc_y = legacy(frustum_y, (jitter_y + fused(screen_v, -2.0f, 1.0f)));
        precise float ray_x = (fused(view_up_x, ndc_y, legacy(view_right_x, ndc_x)) - camera_x);
        precise float ray_y = (fused(view_up_y, ndc_y, legacy(view_right_y, ndc_x)) - camera_y);
        precise float ray_z = (fused(view_up_z, ndc_y, legacy(view_right_z, ndc_x)) - camera_z);
        precise float light_ray_x = fused(light_m20, ray_z, fused(light_m10, ray_y, legacy(light_m00, ray_x)));
        precise float light_ray_y = fused(light_m21, ray_z, fused(light_m11, ray_y, legacy(light_m01, ray_x)));
        precise float light_ray_z = fused(light_m22, ray_z, fused(light_m12, ray_y, legacy(light_m02, ray_x)));
        uint octahedral_low_bits = (uint(legacy(255.0f, normal_texel_z)) << (0x8u & 31u)) | uint(legacy(255.0f,
            normal_texel_y));
        precise float octahedral_x = fused(0.000488400517f, float((0xfffu & octahedral_low_bits)), -1.0f);
        precise float octahedral_y = fused(0.000488400517f, float(bits_of(((uint(legacy(255.0f,
            normal_texel_w)) << (0x10u & 31u)) | octahedral_low_bits), 0xcu, 0xcu)), -1.0f);
        precise bool octahedral_y_positive = 0.0f <= octahedral_y;
        precise float octahedral_z = ((1.0f - abs(octahedral_x)) - abs(octahedral_y));
        precise float octahedral_fold = saturate(max((-octahedral_z), (-octahedral_z)));
        precise bool octahedral_x_positive = 0.0f <= octahedral_x;
        precise float unscaled_normal_y = (((octahedral_y_positive)
            ? (-octahedral_fold) : octahedral_fold) + octahedral_y);
        precise float unscaled_normal_x = (((octahedral_x_positive)
            ? (-octahedral_fold) : octahedral_fold) + octahedral_x);
        uint material_flags = 0x0u;
        precise float thickness = legacy(thickness_scale, legacy(fused(surface_texel_x, 5.759042f, -2.879521f),
            abs(fused(surface_texel_x, 2.0f, -1.0f))));
        uint object_index = (uint(legacy(255.0f, surface_texel_w)) << (0x8u & 31u)) | uint(legacy(255.0f,
            surface_texel_z));
        precise float normal_scale = rsqrt(fused(octahedral_z, octahedral_z, fused(unscaled_normal_x,
            unscaled_normal_x, legacy(unscaled_normal_y, unscaled_normal_y))));
        uint material_id = 0x1fu & uint(legacy(255.0f, material_texel));
        uint normal_x = asuint(legacy(unscaled_normal_x, normal_scale));
        uint normal_y = asuint(legacy(unscaled_normal_y, normal_scale));
        uint normal_z = asuint(legacy(normal_scale, octahedral_z));
        material_flags = MATERIAL_FLAGS[material_id];
        precise float last_column = (target_width + -1.0f);
        precise float texel_column = float(int(texel_x));
        precise float last_row = (target_height + -1.0f);
        uint transmission = detail_texel_w;
        uint last_column_index = uint(int(last_column));
        precise bool at_last_column = texel_column == last_column;
        uint last_row_index = uint(int(last_row));
        uint column_step = (at_last_column) ? 0xffffffffu : 0x1u;
        precise float pixel_ndc_x = fused(((texel_column + 0.5f) * 2.0f), width_reciprocal, -1.0f);
        {
            float4 texel = texture_at(depth_texture).Load(int3(uint2(median_int((column_step + texel_x), 0x0u,
                last_column_index), median_int(texel_y, 0x0u, last_row_index)), 0));
            depth_beside = texel.x;
        }
        precise float texel_row = float(int(texel_y));
        precise bool at_last_row = texel_row == last_row;
        uint row_step = (at_last_row) ? 0xffffffffu : 0x1u;
        precise bool steps_differ = column_step != row_step;
        {
            float4 texel = texture_at(depth_texture).Load(int3(uint2(median_int(texel_x, 0x0u, last_column_index),
                median_int((row_step + texel_y), 0x0u, last_row_index)), 0));
            depth_below = texel.x;
        }
        precise float pixel_ndc_y = fused((-((texel_row + 0.5f) * 2.0f)), height_reciprocal, 1.0f);

        precise float depth_base = (depth_bias + 1.0f);
        precise float below_ndc_y = fused((-(asfloat(asuint(float(int(row_step)))) * 2.0f)), height_reciprocal,
            pixel_ndc_y);
        precise float beside_ndc_x = fused((asfloat(asuint(float(int(column_step)))) * 2.0f), width_reciprocal,
            pixel_ndc_x);
        view_depth = asuint(legacy(depth_scale, (1.0f / (depth_base - asfloat((0x7fffffffu & depth_texel))))));
        precise float depth_ray_y = legacy(asfloat(view_depth), ray_y);
        precise float depth_ray_z = legacy(asfloat(view_depth), ray_z);
        precise float depth_ray_x = legacy(asfloat(view_depth), ray_x);
        precise float beside_view_depth = legacy(depth_scale, (1.0f / (depth_base - abs(depth_beside))));
        precise float beside_dx = fused(fused(unproject_xx, beside_ndc_x, fused(unproject_xy, pixel_ndc_y,
            unproject_x0)), beside_view_depth, (-depth_ray_x));
        precise float beside_dy = fused(fused(unproject_yx, beside_ndc_x, fused(unproject_yy, pixel_ndc_y,
            unproject_y0)), beside_view_depth, (-depth_ray_y));
        precise float beside_dz = fused(fused(unproject_zx, beside_ndc_x, fused(pixel_ndc_y, unproject_zy,
            unproject_z0)), beside_view_depth, (-depth_ray_z));
        precise float below_view_depth = legacy(depth_scale, (1.0f / (depth_base - abs(depth_below))));
        precise float below_dz = fused(fused(unproject_zx, pixel_ndc_x, fused(below_ndc_y, unproject_zy,
            unproject_z0)), below_view_depth, (-depth_ray_z));
        precise float below_dx = fused(fused(unproject_xx, pixel_ndc_x, fused(unproject_xy, below_ndc_y,
            unproject_x0)), below_view_depth, (-depth_ray_x));
        precise float below_dy = fused(fused(unproject_yx, pixel_ndc_x, fused(unproject_yy, below_ndc_y,
            unproject_y0)), below_view_depth, (-depth_ray_y));
        precise float face_cross_y = fused(below_dy, beside_dz, (-legacy(below_dz, beside_dy)));
        precise float face_cross_x = fused(below_dz, beside_dx, (-legacy(below_dx, beside_dz)));
        precise float face_cross_z = fused(below_dx, beside_dy, (-legacy(below_dy, beside_dx)));
        uint normal_texel_rest = asuint((1.0f - normal_texel_x));
        precise float face_scale = legacy(rsqrt(fused(face_cross_z, face_cross_z, fused(face_cross_y, face_cross_y,
            legacy(face_cross_x, face_cross_x)))), ((steps_differ) ? -1.0f : 1.0f));
        precise float face_x = legacy(face_scale, face_cross_x);
        precise float face_y = legacy(face_scale, face_cross_y);
        precise float face_z = legacy(face_scale, face_cross_z);
        precise float face_rsq = rsqrt(fused(face_z, face_z, fused(face_y, face_y, legacy(face_x, face_x))));
        precise float face_normal_y = legacy(face_y, face_rsq);
        precise float face_normal_x = legacy(face_x, face_rsq);
        precise float face_normal_z = legacy(face_z, face_rsq);
        precise bool without_flag_80 = 0x0u == (0x80u & material_flags);
        if (without_flag_80) {
            precise bool without_flags_2400 = 0x0u == (0x2400u & material_flags);
            if (without_flags_2400) {
                transmission_found = 0x0u;
                precise bool not_flags_5 = 0x5u != (0x5u & material_flags);
                if (not_flags_5) {
                    precise bool with_flags_8001 = 0x8001u == (0x8001u & material_flags);
                    precise bool with_flags_3 = 0x3u == (0x3u & material_flags);
                    precise bool with_flags_1001 = 0x1001u == (0x1001u & material_flags);
                    transmission_found = 0x0u;
                    if (!with_flags_8001 && (!with_flags_3 && !with_flags_1001)) {
                        precise bool with_flags_c = 0xcu == (0xcu & material_flags);
                        if (with_flags_c) {
                            precise bool detail_w_positive = 0.0f < asfloat(detail_texel_w);
                            flags_with_10 = (detail_w_positive) ? (0x10u | material_flags) : material_flags;
                        }
                        if (!with_flags_c) {
                            precise bool with_flags_a = 0xau == (0xau & material_flags);
                            if (with_flags_a) {
                                precise bool detail_w_positive_a = 0.0f < asfloat(detail_texel_w);
                                flags_with_10 = (detail_w_positive_a) ? (0x10u | material_flags) : material_flags;
                            }
                            if (!with_flags_a) {
                                uint transmission_choice = 0x0u;
                                precise bool not_flags_8040 = 0x8040u != (0x8040u & material_flags);
                                if (not_flags_8040) {
                                    precise bool without_flag_1000 = 0x0u == (0x1000u & material_flags);
                                    if (without_flag_1000) {
                                        precise bool without_flag_10 = 0x0u == (0x10u & material_flags);
                                        if (without_flag_10) {
                                            transmission_choice = 0x0u;
                                            flags_chosen = material_flags;
                                            precise bool without_flags_4201 = 0x0u == (0x4201u & material_flags);
                                            if (without_flags_4201) {
                                                precise bool any_material_flags = 0x0u != material_flags;
                                                precise bool detail_w_positive_b = 0.0f < asfloat(detail_texel_w);
                                                transmission_choice = (any_material_flags
                                                    && detail_w_positive_b) ? detail_texel_w : 0x0u;
                                                flags_chosen = (any_material_flags
                                                    && detail_w_positive_b)
                                                    ? (0x10u | material_flags) : material_flags;
                                            }
                                        }
                                        if (!without_flag_10) {
                                            precise bool material_27 = 0x1bu == material_id;
                                            if (material_27) {
                                                transmission = asuint(legacy(0.0666666701f,
                                                    float(bits_of(uint(legacy(255.0f, asfloat(detail_texel_w))),
                                                    0x4u, 0x4u) & 0xffu)));
                                            }
                                            flags_chosen = material_flags;
                                            transmission_choice = transmission;
                                        }
                                    }
                                    if (!without_flag_1000) {
                                        transmission_choice = 0x0u;
                                        precise bool with_flags_20010 = 0x20010u == (0x20010u & material_flags);
                                        if (with_flags_20010) {
                                            transmission_choice = asuint(legacy(0.0666666701f,
                                                float(bits_of(uint(legacy(255.0f, asfloat(detail_texel_w))), 0x4u,
                                                0x4u) & 0xffu)));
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
                uint coverage_index = uint(fused(target_width, float(texel_y), float(texel_x)));
                {
                    float4 texel = texture_at(second_gbuffer).Load(int3(uint2(texel_x, texel_y), 0));
                    second_texel_x = texel.x;
                    second_texel_y = texel.y;
                    second_texel_z = texel.z;
                    second_texel_w = texel.w;
                }
                {
                    float4 texel = texture_at(decal_gbuffer).Load(int3(uint2(texel_x, texel_y), 0));
                    decal_texel_x = texel.x;
                    decal_texel_y = texel.y;
                    decal_texel_z = asuint(texel.z);
                    decal_texel_w = asuint(texel.w);
                }
                uint coverage_bit = (0x1u << (coverage_index & 31u)) & element_word(coverage_bits,
                    (coverage_index >> (0x5u & 31u)));
                uint second_octahedral_bits = (uint(legacy(255.0f,
                    second_texel_y)) << (0x8u & 31u)) | uint(legacy(255.0f, second_texel_x));
                precise float second_octahedral_x = fused(0.000488400517f, float((0xfffu & second_octahedral_bits)),
                    -1.0f);
                precise float second_octahedral_y = fused(0.000488400517f, float(bits_of(((uint(legacy(255.0f,
                    second_texel_z)) << (0x10u & 31u)) | second_octahedral_bits), 0xcu, 0xcu)), -1.0f);
                precise bool second_octahedral_y_positive = 0.0f <= second_octahedral_y;
                precise float second_octahedral_z = ((1.0f - abs(second_octahedral_x)) - abs(second_octahedral_y));
                precise float second_octahedral_fold = saturate(max((-second_octahedral_z), (-second_octahedral_z)));
                precise bool second_octahedral_x_positive = 0.0f <= second_octahedral_x;
                precise float second_unscaled_y = (((second_octahedral_y_positive)
                    ? (-second_octahedral_fold) : second_octahedral_fold) + second_octahedral_y);
                precise float second_unscaled_x = (((second_octahedral_x_positive)
                    ? (-second_octahedral_fold) : second_octahedral_fold) + second_octahedral_x);
                precise float second_scale = rsqrt(fused(second_octahedral_z, second_octahedral_z,
                    fused(second_unscaled_x, second_unscaled_x, legacy(second_unscaled_y, second_unscaled_y))));
                uint second_weight = asuint((1.0f - second_texel_w));
                precise float second_normal_x = legacy(second_unscaled_x, second_scale);
                precise float second_normal_y = legacy(second_unscaled_y, second_scale);
                precise float second_normal_z = legacy(second_scale, second_octahedral_z);
                precise bool without_flag_2000 = 0x0u == (0x2000u & material_flags);
                if (without_flag_2000) {
                    blend_weight = 0x0u;
                    decal_bit_6 = 0x0u;
                    precise bool with_flag_400 = 0x1u == (0x1u & (material_flags >> (0xau & 31u)));
                    if (with_flag_400) {
                        uint binormal_c = 0x0u;
                        uint binormal_a = 0x3f800000u;
                        uint decal_byte_y = uint(legacy(255.0f, decal_texel_y));
                        uint frame_b_y = binormal_c;
                        uint frame_b_z = binormal_a;
                        decal_bit_6 = bits_of(uint(legacy(255.0f, surface_texel_x)), 0x6u, 0x1u);
                        uint frame_b_x = binormal_c;
                        uint binormal_b = binormal_c;
                        uint tangent_y = binormal_c;
                        uint tangent_x = binormal_a;
                        uint record_index = ((decal_byte_y << (0x8u & 31u)) & 0x700u) | uint(legacy(255.0f,
                            decal_texel_x));
                        uint tangent_z = binormal_c;
                        uint detail_normal_z = normal_z;
                        uint detail_normal_y = normal_y;
                        uint detail_normal_x = normal_x;
                        precise bool decal_bit_3_clear = 0x0u == (0x8u & decal_byte_y);
                        uint detail_strength = (decal_bit_3_clear) ? decal_texel_z : 0x0u;
                        precise bool has_record = 0x7ffu != record_index;
                        if (has_record) {
                            detail_normal_z = normal_z;
                            detail_normal_y = normal_y;
                            detail_normal_x = normal_x;
                            {
                                uint2 place = raw_at(frame_records, record_index * FRAME_BYTES + 0u);
                                frame_a_x = asfloat(raw_dword(place, 0u));
                                frame_a_y = asfloat(raw_dword(place, 1u));
                                frame_a_z = asfloat(raw_dword(place, 2u));
                            }
                            {
                                uint2 place = raw_at(frame_records, record_index * FRAME_BYTES + 12u);
                                frame_b_x = raw_dword(place, 0u);
                                frame_b_y = raw_dword(place, 1u);
                                frame_b_z = raw_dword(place, 2u);
                            }
                            precise float frame_dot = fused(frame_a_z, asfloat(frame_b_z), fused(frame_a_x,
                                asfloat(frame_b_x), legacy(frame_a_y, asfloat(frame_b_y))));
                            precise float tangent_raw_y = fused(asfloat(frame_b_y), (-frame_dot), frame_a_y);
                            precise float tangent_raw_x = fused(asfloat(frame_b_x), (-frame_dot), frame_a_x);
                            precise float tangent_raw_z = fused(asfloat(frame_b_z), (-frame_dot), frame_a_z);
                            precise float tangent_rsq = rsqrt(fused(tangent_raw_z, tangent_raw_z,
                                fused(tangent_raw_x, tangent_raw_x, legacy(tangent_raw_y, tangent_raw_y))));
                            tangent_x = asuint(legacy(tangent_raw_x, tangent_rsq));
                            tangent_y = asuint(legacy(tangent_raw_y, tangent_rsq));
                            tangent_z = asuint(legacy(tangent_raw_z, tangent_rsq));
                            precise float binormal_raw_a = fused(asfloat(frame_b_x), frame_a_z,
                                (-legacy(asfloat(frame_b_z), frame_a_x)));
                            precise float binormal_raw_b = fused(asfloat(frame_b_z), frame_a_y,
                                (-legacy(asfloat(frame_b_y), frame_a_z)));
                            precise float binormal_raw_c = fused(asfloat(frame_b_y), frame_a_x,
                                (-legacy(asfloat(frame_b_x), frame_a_y)));
                            precise float binormal_rsq = rsqrt(fused(binormal_raw_c, binormal_raw_c,
                                fused(binormal_raw_b, binormal_raw_b, legacy(binormal_raw_a, binormal_raw_a))));
                            binormal_b = asuint(legacy(binormal_raw_b, binormal_rsq));
                            binormal_a = asuint(legacy(binormal_raw_a, binormal_rsq));
                            binormal_c = asuint(legacy(binormal_raw_c, binormal_rsq));
                            precise bool detail_partial = 1.0f > asfloat(decal_texel_z);
                            if (detail_partial) {
                                precise float detail_fade = (1.0f - asfloat(decal_texel_z));
                                {
                                    float4 texel = texture_at(detail_texture).SampleLevel(linear_wrap,
                                        float2(legacy(detail_tiling, detail_texel_y), legacy(detail_tiling,
                                        detail_texel_z)), 0.0f);
                                    detail_sample_x = texel.x;
                                    detail_sample_y = texel.y;
                                }
                                precise float detail_offset_y = legacy(detail_amplitude, fused(detail_sample_y,
                                    2.0f, -1.0f));
                                precise float detail_offset_x = legacy(detail_amplitude, fused(detail_sample_x,
                                    2.0f, -1.0f));
                                precise float detail_raw_y = fused(fused(detail_offset_x, asfloat(tangent_y),
                                    legacy(detail_offset_y, asfloat(binormal_a))), detail_fade, asfloat(normal_y));
                                precise float detail_raw_x = fused(fused(detail_offset_x, asfloat(tangent_x),
                                    legacy(detail_offset_y, asfloat(binormal_b))), detail_fade, asfloat(normal_x));
                                precise float detail_raw_z = fused(fused(detail_offset_x, asfloat(tangent_z),
                                    legacy(detail_offset_y, asfloat(binormal_c))), detail_fade, asfloat(normal_z));
                                precise float detail_rsq = rsqrt(fused(detail_raw_z, detail_raw_z,
                                    fused(detail_raw_x, detail_raw_x, legacy(detail_raw_y, detail_raw_y))));
                                detail_normal_x = asuint(legacy(detail_raw_x, detail_rsq));
                                detail_normal_y = asuint(legacy(detail_raw_y, detail_rsq));
                                detail_normal_z = asuint(legacy(detail_raw_z, detail_rsq));
                            }
                        }
                        precise bool has_record_after = 0x7ffu != record_index;
                        precise bool detail_visible = 0.0196078438f < asfloat(detail_strength);
                        precise float mixed_y = fused((second_normal_y - asfloat(detail_normal_y)),
                            asfloat(second_weight), asfloat(detail_normal_y));
                        precise float mixed_x = fused((second_normal_x - asfloat(detail_normal_x)),
                            asfloat(second_weight), asfloat(detail_normal_x));
                        precise float mixed_z = fused((second_normal_z - asfloat(detail_normal_z)),
                            asfloat(second_weight), asfloat(detail_normal_z));
                        uint flags_with_1 = 0x1u | material_flags;
                        precise float mixed_rsq = rsqrt(fused(mixed_z, mixed_z, fused(mixed_x, mixed_x,
                            legacy(mixed_y, mixed_y))));
                        second_normal_x = legacy(mixed_rsq, mixed_x);
                        second_normal_y = legacy(mixed_rsq, mixed_y);
                        second_normal_z = legacy(mixed_rsq, mixed_z);
                        if (has_record_after && detail_visible) {
                            precise float flow_v = fused(detail_texel_z, 2.0f, -1.0f);
                            precise float flow_u = fused(detail_texel_y, 2.0f, -1.0f);

                            flags_with_1 = 0x805u | material_flags;

                            precise float flow_b = fused(asfloat(binormal_a), flow_v, legacy(asfloat(tangent_y),
                                flow_u));
                            precise float flow_c = fused(asfloat(binormal_b), flow_v, legacy(asfloat(tangent_x),
                                flow_u));
                            precise float flow_a = fused(asfloat(binormal_c), flow_v, legacy(asfloat(tangent_z),
                                flow_u));
                            precise float flow_rsq = rsqrt(fused(flow_a, flow_a, fused(flow_c, flow_c,
                                legacy(flow_b, flow_b))));
                            precise float flow_bend_c = fused((-flow_c), flow_rsq, (-asfloat(frame_b_x)));
                            precise float flow_falloff = exp2(legacy(flow_power, log2(saturate(legacy(flow_scale,
                                sqrt(fused(flow_u, flow_u, legacy(flow_v, flow_v))))))));
                            precise float flow_bend_a = fused((-flow_a), flow_rsq, (-asfloat(frame_b_z)));
                            precise float flow_bend_b = fused((-flow_b), flow_rsq, (-asfloat(frame_b_y)));
                            precise float bent_c = fused((-flow_falloff), legacy(flow_strength, flow_bend_c),
                                fused(flow_strength, flow_bend_c, asfloat(frame_b_x)));
                            precise float bent_a = fused((-flow_falloff), legacy(flow_strength, flow_bend_a),
                                fused(flow_strength, flow_bend_a, asfloat(frame_b_z)));
                            precise float bent_b = fused((-flow_falloff), legacy(flow_strength, flow_bend_b),
                                fused(flow_strength, flow_bend_b, asfloat(frame_b_y)));
                            normal_texel_rest = flow_edge;
                            precise float bent_rsq = rsqrt(fused(bent_a, bent_a, fused(bent_c, bent_c,
                                legacy(bent_b, bent_b))));
                            precise float flowed_y = fused(fused(bent_b, bent_rsq, (-asfloat(normal_y))),
                                asfloat(detail_strength), asfloat(normal_y));
                            precise float flowed_x = fused(fused(bent_c, bent_rsq, (-asfloat(normal_x))),
                                asfloat(detail_strength), asfloat(normal_x));
                            precise float flowed_z = fused(fused(bent_a, bent_rsq, (-asfloat(normal_z))),
                                asfloat(detail_strength), asfloat(normal_z));
                            precise float flowed_rsq = rsqrt(fused(flowed_z, flowed_z, fused(flowed_x, flowed_x,
                                legacy(flowed_y, flowed_y))));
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
                    precise bool covered = 0x0u != coverage_bit;
                    material_flags = 0x10u | material_flags;
                    decal_bit_6 = 0x0u;
                    uint coverage_weight = (covered) ? second_weight : 0x0u;
                    precise bool decal_or_covered = 0x0u != ((uint(legacy(255.0f,
                        decal_texel_x)) & 0x80u) | coverage_bit);
                    if (decal_or_covered) {
                        decal_bit_6 = bits_of(uint(legacy(255.0f, surface_texel_x)), 0x6u, 0x1u);
                    }
                    blend_weight = 0x0u;
                    if (covered) {
                        blend_weight = second_weight;
                        precise float covered_y = fused(asfloat(coverage_weight),
                            (second_normal_y - asfloat(normal_y)), asfloat(normal_y));
                        precise float covered_x = fused(asfloat(coverage_weight),
                            (second_normal_x - asfloat(normal_x)), asfloat(normal_x));
                        precise float covered_z = fused(asfloat(coverage_weight),
                            (second_normal_z - asfloat(normal_z)), asfloat(normal_z));
                        precise float covered_rsq = rsqrt(fused(covered_z, covered_z, fused(covered_x, covered_x,
                            legacy(covered_y, covered_y))));
                        second_normal_x = legacy(covered_rsq, covered_x);
                        second_normal_y = legacy(covered_rsq, covered_y);
                        second_normal_z = legacy(covered_rsq, covered_z);
                    }
                    thickness = 0.0f;
                    transmission_found = decal_texel_w;
                }
                precise bool decal_bit_6_set = 0x0u != decal_bit_6;
                precise bool flag_400_or_covered = 0x0u != ((material_flags & 0x400u) | coverage_bit);
                if (decal_bit_6_set && flag_400_or_covered) {
                    precise float blended_y = fused(asfloat(blend_weight), (second_normal_y - asfloat(normal_y)),
                        asfloat(normal_y));
                    precise float blended_x = fused(asfloat(blend_weight), (second_normal_x - asfloat(normal_x)),
                        asfloat(normal_x));
                    precise float blended_z = fused(asfloat(blend_weight), (second_normal_z - asfloat(normal_z)),
                        asfloat(normal_z));
                    precise float blended_rsq = rsqrt(fused(blended_z, blended_z, fused(blended_x, blended_x,
                        legacy(blended_y, blended_y))));
                    normal_x = asuint(legacy(blended_rsq, blended_x));
                    normal_y = asuint(legacy(blended_rsq, blended_y));
                    normal_z = asuint(legacy(blended_rsq, blended_z));
                }
            }
            transmission = transmission_found;
        }
        colour_r = 0x0u;
        uint stencil_kind = 0x7u & stencil_texel;
        mark_word = 0x0u;
        colour_g = colour_r;
        colour_b = colour_r;
        shadow = colour_r;
        shaded_kind = 0x7u != stencil_kind;
        if (shaded_kind) {
            tested_for_facing = 0x0u == (0x490u & material_flags);
            if (tested_for_facing) {
                mark_word = 0x0u;
                colour_r = 0x0u;
                colour_g = colour_r;
                colour_b = colour_r;
                shadow = colour_r;
                faces_sun = 0.0f <= (0.01f + fused((-asfloat(normal_z)), sun_z, fused(asfloat(normal_x), (-sun_x),
                    (-legacy(sun_y, asfloat(normal_y))))));
            }
            if (!tested_for_facing || faces_sun) {
                {
                    float4 texel = texture_at(far_depth_texture).Load(int3(uint2(texel_x, texel_y), 0));
                    far_depth_texel = texel.x;
                }

                precise bool without_normal_rest = 0.0f == asfloat(normal_texel_rest);
                precise float cloud_light = 1.0f;

                precise bool with_flag_40 = 0x1u == (0x1u & (material_flags >> (0x6u & 31u)));
                uint options_shifted = shadow_options >> (0x1u & 31u);
                precise bool options_above_bit_0 = options_shifted != 0u;
                uint option_bit_1 = 0x1u & options_shifted;
                precise bool with_option_bit_1 = option_bit_1 != 0u;
                precise bool option_bit_1_set = option_bit_1 == 0x1u;
                uint receiver_depth = (without_normal_rest && with_flag_40) ? asuint(legacy(depth_scale,
                    (1.0f / (depth_base - far_depth_texel)))) : view_depth;
                precise float world_x = fused(asfloat(receiver_depth), ray_x, origin_x);
                precise float world_y = fused(asfloat(receiver_depth), ray_y, origin_y);
                precise float world_z = fused(asfloat(receiver_depth), ray_z, origin_z);
                if (!without_tile_flag_8) {
                    uint cloud_texel_x = 0x0u;
                    precise float cloud_edge_fade = 1.0f;

                    precise float cloud_u = (cloud_row_u_w + fused(cloud_row_u_z, world_z, fused(cloud_row_u_y,
                        world_y, legacy(cloud_row_u_x, world_x))));
                    precise float cloud_v = (cloud_row_v_w + fused(cloud_row_v_z, world_z, fused(cloud_row_v_y,
                        world_y, legacy(cloud_row_v_x, world_x))));
                    uint cloud_ndc_u = asuint(fused(cloud_u, 2.0f, -1.0f));
                    uint cloud_ndc_v = asuint(fused(cloud_v, 2.0f, -1.0f));
                    precise bool cloud_inside_u = abs(asfloat(cloud_ndc_u)) <= 1.0f;
                    precise bool cloud_inside_v = abs(asfloat(cloud_ndc_v)) <= 1.0f;
                    uint cloud_texel_y = cloud_texel_x;
                    uint cloud_texel_z = cloud_texel_x;
                    if (cloud_inside_u && cloud_inside_v) {
                        {
                            float4 texel = texture_at(cloud_texture).SampleLevel(linear_clamp, float2(cloud_u,
                                cloud_v), 1.0f);
                            cloud_texel_x = asuint(texel.x);
                            cloud_texel_y = asuint(texel.y);
                            cloud_texel_z = asuint(texel.z);
                        }
                        cloud_edge_fade = saturate(legacy(10.0f,
                            (-0.9f + console_max(asfloat((0x7fffffffu & cloud_ndc_u)),
                            asfloat((0x7fffffffu & cloud_ndc_v))))));
                    }
                    precise float cloud_transmittance = saturate((exp2(legacy(-1.442695f,
                        console_min(asfloat(cloud_texel_z), max_zero(fused(asfloat(cloud_texel_y),
                        (cloud_row_h_w + fused(cloud_row_h_z, world_z, fused(cloud_row_h_y, world_y,
                        legacy(cloud_row_h_x, world_x)))), (-asfloat(cloud_texel_x))))))) + cloud_light_offset));
                    cloud_light = fused((cloud_outside_light - cloud_transmittance), cloud_edge_fade,
                        cloud_transmittance);
                }
                uint option_bit_1_masked = shadow_options & 0x2u;
                precise bool with_option_bit_1_masked = option_bit_1_masked != 0u;
                uint pixel_column_index = uint(int(pixel_column));
                uint pixel_row_index = uint(int(pixel_row));
                uint receiver_kind_bit = 0x0u;
                precise float light_x = legacy(asfloat(receiver_depth), light_ray_x);
                precise bool has_transmission = 0.0f < asfloat(transmission);
                precise bool stencil_kind_0 = 0x0u == stencil_kind;
                precise float light_y = legacy(asfloat(receiver_depth), light_ray_y);
                precise float light_z = legacy(asfloat(receiver_depth), light_ray_z);

                {
                    float4 texel = texture_array_at(noise_texture).Load(int4(uint3((0x3fu & pixel_column_index),
                        (0x3fu & pixel_row_index), receiver_kind_bit), 0));
                    noise_texel = texel.x;
                }
                uint noise_frame_index = noise_frame & 0x3fu;
                precise bool noise_frame_nonzero = noise_frame_index != 0u;

                precise bool with_depth_fade = depth_fade_enabled != 0x0u;
                precise bool with_cascade_blend = cascade_blend_enabled != 0x0u;
                noise = asuint(console_fract(fused(0.618034f, float(noise_frame_index & 0xffu), noise_texel)));
                precise float noise_turns = (asfloat(noise) - trunc(asfloat(noise)));
                precise float noise_sin = sin_turns(noise_turns);
                precise float noise_cos = cos_turns(noise_turns);
                uint record_bit_20 = receiver_kind_bit;
                if (has_transmission && stencil_kind_0) {
                    {
                        uint2 place = raw_at(object_records, object_index * OBJECT_BYTES + 12u);
                        object_word = raw_dword(place, 0u);
                    }
                    {
                        uint2 place = raw_at(material_records, (object_word >> (0x10u & 31u)) * MATERIAL_BYTES + 24u);
                        object_material_word = raw_dword(place, 0u);
                    }
                    record_bit_20 = bits_of(object_material_word, 0x14u, 0x1u);
                    precise bool object_kind_2 = 0x200000u == (0x300000u & object_material_word);
                    receiver_kind_bit = (object_kind_2) ? 0x1u : 0x0u;
                }
                precise bool with_record_bit_20 = 0x0u != record_bit_20;
                uint cascade_shadow = 0x0u;
                cascade_colour_r = 0x3f800000u;

                precise bool with_cascades = cascades_enabled != 0x0u;
                if (with_cascades) {
                    precise bool not_material_6 = 0x6u != material_id;

                    precise bool receiver_kind_set = 0x0u != receiver_kind_bit;
                    precise float half_thickness_scale = legacy(thickness_scale, 0.5f);
                    precise float border_noise = fused((-light_m23), asfloat(noise), 0.5f);
                    precise float quarter_filter_radius_v = legacy(0.25f, filter_radius_v);

                    uint cascade_0_u = asuint(fused(cascade_0_scale_x, light_x, cascade_0_offset_x));
                    uint cascade_0_v = asuint(fused(cascade_0_scale_y, light_y, cascade_0_offset_y));
                    uint cascade_0_depth = asuint(fused(cascade_0_scale_z, light_z, cascade_0_offset_z));
                    precise float cascade_0_reach = max(abs(asfloat(cascade_0_u)), abs(asfloat(cascade_0_v)));
                    if (with_depth_fade) {
                        cascade_0_reach = console_max(legacy(5.00000048f,
                            max_zero((-0.4f + abs((-0.5f + asfloat(cascade_0_depth)))))), cascade_0_reach);
                    }
                    uint cascade_bits_0 = 0x8u;
                    precise bool inside_cascade_0 = cascade_0_reach < fused(asfloat(cascade_0_extent),
                        (-filter_radius_u), border_noise);
                    if (inside_cascade_0) {
                        uint dither_hit = 0xffffffffu;

                        precise bool dither_not_one = dither_mode != 0x3f800000u;
                        if (dither_not_one) {
                            uint pixel_index = (uint(target_width) * pixel_row_index) + pixel_column_index;
                            {
                                uint2 place = raw_at(dither_bits, (pixel_index >> (0x5u & 31u)) * DITHER_BYTES + 0u);
                                dither_word = raw_dword(place, 0u);
                            }
                            precise bool dither_bit_set = 0x0u != ((0x1u << (pixel_index & 31u)) & dither_word);
                            dither_hit = (dither_bit_set) ? 0xffffffffu : 0x0u;
                        }
                        precise bool dithered = 0xffffffffu == dither_hit;
                        cascade_bits_0 = (dithered) ? 0x9u : 0x8u;
                    }
                    uint cascade_1_u = asuint(fused(cascade_1_scale_x, light_x, cascade_1_offset_x));
                    uint cascade_1_v = asuint(fused(cascade_1_scale_y, light_y, cascade_1_offset_y));
                    uint cascade_1_depth = asuint(fused(cascade_1_scale_z, light_z, cascade_1_offset_z));
                    precise float cascade_1_reach = max(abs(asfloat(cascade_1_u)), abs(asfloat(cascade_1_v)));
                    if (with_depth_fade) {
                        cascade_1_reach = console_max(legacy(5.00000048f,
                            max_zero((-0.4f + abs((-0.5f + asfloat(cascade_1_depth)))))), cascade_1_reach);
                    }
                    uint cascade_2_v = asuint(fused(cascade_2_scale_y, light_y, cascade_2_offset_y));
                    uint cascade_2_u = asuint(fused(cascade_2_scale_x, light_x, cascade_2_offset_x));
                    precise bool inside_cascade_1 = cascade_1_reach < fused(asfloat(cascade_1_extent),
                        (-filter_radius_u), border_noise);
                    precise float cascade_2_reach = max(abs(asfloat(cascade_2_u)), abs(asfloat(cascade_2_v)));
                    uint cascade_bits_1 = (inside_cascade_1) ? (0x2u | cascade_bits_0) : cascade_bits_0;
                    uint cascade_2_depth = asuint(fused(cascade_2_scale_z, light_z, cascade_2_offset_z));
                    if (with_depth_fade) {
                        cascade_2_reach = console_max(legacy(5.00000048f,
                            max_zero((-0.4f + abs((-0.5f + asfloat(cascade_2_depth)))))), cascade_2_reach);
                    }
                    uint cascade_3_v = asuint(fused(cascade_3_scale_y, light_y, cascade_3_offset_y));
                    uint cascade_3_u = asuint(fused(cascade_3_scale_x, light_x, cascade_3_offset_x));
                    precise bool inside_cascade_2 = cascade_2_reach < fused(asfloat(cascade_2_extent),
                        (-filter_radius_u), border_noise);
                    uint cascade_3_depth = asuint(fused(cascade_3_scale_z, light_z, asfloat(cascade_3_offset_z)));
                    precise float cascade_3_reach = max(abs(asfloat(cascade_3_u)), abs(asfloat(cascade_3_v)));
                    if (with_depth_fade) {
                        cascade_3_reach = console_max(legacy(5.00000048f,
                            max_zero((-0.4f + abs((-0.5f + asfloat(cascade_3_depth)))))), cascade_3_reach);
                    }
                    uint cascade = firstbitlow(((inside_cascade_2) ? (0x4u | cascade_bits_1) : cascade_bits_1));
                    precise bool cascade_is_1 = 0x1u == cascade;
                    precise bool cascade_is_2 = 0x2u == cascade;
                    precise float cascade_float = float(int(cascade));
                    precise bool cascade_is_3 = 0x3u == cascade;

                    {
                        uint2 place = constant_at(light_constants, (0x9u + cascade) * CASCADE_BYTES + 8u);
                        cascade_depth_range = asfloat(constant_dword(place, 0u));
                    }

                    precise bool cascade_is_0 = 0x0u == cascade;
                    uint bias_noise = noise;
                    uint shadow_u = asuint((0.5f + asfloat(((cascade_is_3) ? cascade_3_u : ((cascade_is_2)
                        ? cascade_2_u : ((cascade_is_1) ? cascade_1_u : cascade_0_u))))));
                    precise bool with_view_word_292 = view_word_292 != 0x0u;
                    precise float sun_facing = fused(sun_z, asfloat(normal_z), fused(sun_x, asfloat(normal_x),
                        legacy(sun_y, asfloat(normal_y))));
                    uint shadow_v = asuint(legacy(0.25f,
                        ((0.5f + cascade_float) + asfloat(((cascade_is_3) ? cascade_3_v : ((cascade_is_2)
                        ? cascade_2_v : ((cascade_is_1) ? cascade_1_v : cascade_0_v)))))));
                    uint cascade_bias = (cascade_is_3) ? cascade_3_bias : ((cascade_is_2)
                        ? cascade_2_bias : ((cascade_is_1) ? cascade_1_bias : cascade_0_bias));
                    precise bool faces_sun_any = 0.0f < sun_facing;
                    uint scaled_bias = cascade_bias;
                    if (receiver_kind_set && (cascade_is_0 && faces_sun_any)) {
                        precise float facing_bias_factor = fused(7.0f, (1.0f - abs(sun_facing)), 2.0f);
                        bias_noise = asuint((facing_bias_factor + asfloat(noise)));
                        scaled_bias = asuint(legacy(facing_bias_factor, asfloat(cascade_bias)));
                    }
                    uint shadow_depth = asuint(fused((-console_min(fused(legacy(saturate((sun_facing + 1.0f)),
                        (1.0f / bias_range)),
                        asfloat(((cascade_is_3) ? cascade_3_slope_bias : ((cascade_is_2)
                        ? cascade_2_slope_bias : ((cascade_is_1) ? cascade_1_slope_bias : cascade_0_slope_bias)))),
                        asfloat(cascade_bias)),
                        asfloat(((cascade_is_3) ? cascade_3_bias_limit : ((cascade_is_2)
                        ? cascade_2_bias_limit : ((cascade_is_1)
                        ? cascade_1_bias_limit : cascade_0_bias_limit)))))), asfloat(bias_noise),
                        (fused((-legacy((1.0f / fused((cascade_float + cascade_float), saturate(legacy(-0.05f,
                        (-35.0f + asfloat(receiver_depth)))), 1.0f)), fused(1.5f,
                        abs(console_median(legacy(fused((-asfloat(normal_z)), ray_z, fused(asfloat(normal_x),
                        (-ray_x), (-legacy(asfloat(normal_y), ray_y)))), thickness), legacy(thickness_scale, -0.5f),
                        half_thickness_scale)), asfloat(((not_material_6) ? asuint((console_min(abs(thickness),
                        half_thickness_scale) * 0.5f)) : 0x0u))))), cascade_depth_range,
                        asfloat(((cascade_is_3) ? cascade_3_depth : ((cascade_is_2)
                        ? cascade_2_depth : ((cascade_is_1)
                        ? cascade_1_depth : cascade_0_depth))))) - asfloat(scaled_bias))));
                    precise float cloud_shade = saturate(legacy(1.33333337f, (1.0f - cloud_light)));

                    precise float height_above_frame = (world_z - frame_word_200);
                    uint occluder_mode_bits = occluder_word_1852 & 0x3u;
                    precise bool with_occluder_mode = occluder_mode_bits != 0u;
                    precise bool occluder_mode_on = occluder_mode_bits != 0x0u;
                    precise bool below_occluder_top = occluder_word_1868 > height_above_frame;
                    if (occluder_mode_on && below_occluder_top) {
                        uint occluder_tint_b = occluder_word_1864;
                        uint occluder_tint_g = occluder_word_1860;
                        uint occluder_tint_r = occluder_word_1856;
                        uint occluder_flag_8 = occluder_word_1852 & 0x8u;
                        precise bool with_occluder_flag_8 = occluder_flag_8 != 0u;
                        precise bool occluder_flag_8_on = occluder_flag_8 != 0x0u;

                        uint occluder_base_b = occluder_word_1848;
                        uint occluder_base_g = occluder_word_1844;
                        uint occluder_base_r = occluder_word_1840;
                        if (occluder_flag_8_on) {
                            precise float terrain_x = (world_x - frame_word_192);
                            precise float terrain_y = (world_y - frame_word_196);

                            precise float terrain_a_u = legacy((terrain_x - terrain_word_16),
                                (1.0f / terrain_word_24));
                            precise float terrain_a_v = fused((-(terrain_y - terrain_word_20)),
                                (1.0f / terrain_word_28), 1.0f);
                            precise float terrain_b_u = legacy((terrain_x - terrain_word_0), (1.0f / terrain_word_8));
                            precise float terrain_b_v = fused((-(terrain_y - terrain_word_4)),
                                (1.0f / terrain_word_12), 1.0f);
                            precise float terrain_blend_raw = saturate(legacy(5.00000048f,
                                (-0.8f + console_max(saturate(legacy(abs((fused(-0.5f, terrain_word_24,
                                terrain_x) - terrain_word_16)), (1.0f / legacy(terrain_word_24, 0.5f)))),
                                saturate(legacy(abs((fused(-0.5f, terrain_word_28, terrain_y) - terrain_word_20)),
                                (1.0f / legacy(terrain_word_28, 0.5f))))))));
                            {
                                float4 texel = texture_at(terrain_a_texture).SampleLevel(linear_clamp,
                                    float2(terrain_a_u, terrain_a_v), 0.0f);
                                terrain_a_x = texel.x;
                                terrain_a_y = texel.y;
                                terrain_a_z = texel.z;
                                terrain_a_w = texel.w;
                            }
                            precise float terrain_blend = legacy(legacy(terrain_blend_raw, terrain_blend_raw),
                                ((-2.0f * terrain_blend_raw) + 3.0f));
                            {
                                float4 texel = texture_at(terrain_b_texture).SampleLevel(linear_clamp,
                                    float2(terrain_b_u, terrain_b_v), 0.0f);
                                terrain_b_x = texel.x;
                                terrain_b_y = texel.y;
                                terrain_b_z = texel.z;
                                terrain_b_w = texel.w;
                            }
                            precise float terrain_mix_w = fused(terrain_blend, (terrain_b_w - terrain_a_w),
                                terrain_a_w);
                            {
                                float4 texel = texture_at(terrain_c_texture).SampleLevel(linear_clamp,
                                    float2(terrain_a_u, terrain_a_v), 0.0f);
                                terrain_c_x = texel.x;
                                terrain_c_y = texel.y;
                                terrain_c_z = texel.z;
                                terrain_c_w = texel.w;
                            }
                            {
                                float4 texel = texture_at(terrain_d_texture).SampleLevel(linear_clamp,
                                    float2(terrain_b_u, terrain_b_v), 0.0f);
                                terrain_d_x = texel.x;
                                terrain_d_y = texel.y;
                                terrain_d_z = texel.z;
                                terrain_d_w = texel.w;
                            }
                            precise float terrain_mix_cd_w = fused(terrain_blend, (terrain_d_w - terrain_c_w),
                                terrain_c_w);
                            occluder_base_r = asuint(legacy(fused(terrain_blend, (terrain_b_x - terrain_a_x),
                                terrain_a_x), terrain_mix_w));
                            occluder_base_g = asuint(legacy(fused(terrain_blend, (terrain_b_y - terrain_a_y),
                                terrain_a_y), terrain_mix_w));
                            occluder_base_b = asuint(legacy(fused(terrain_blend, (terrain_b_z - terrain_a_z),
                                terrain_a_z), terrain_mix_w));
                            occluder_tint_g = asuint(legacy(fused(terrain_blend, (terrain_d_y - terrain_c_y),
                                terrain_c_y), terrain_mix_cd_w));
                            occluder_tint_r = asuint(legacy(fused(terrain_blend, (terrain_d_x - terrain_c_x),
                                terrain_c_x), terrain_mix_cd_w));
                            occluder_tint_b = asuint(legacy(fused(terrain_blend, (terrain_d_z - terrain_c_z),
                                terrain_c_z), terrain_mix_cd_w));
                        }
                        uint occluder_flags_28 = occluder_word_1852 & 0x28u;
                        precise bool with_occluder_flags_28 = occluder_flags_28 != 0u;
                        precise bool occluder_flags_28_on = occluder_flags_28 == 0x28u;
                        if (occluder_flags_28_on) {
                            occluder_base_r = asuint(legacy(asfloat(occluder_word_1840), asfloat(occluder_base_r)));
                            occluder_base_g = asuint(legacy(asfloat(occluder_word_1844), asfloat(occluder_base_g)));
                            occluder_base_b = asuint(legacy(asfloat(occluder_word_1848), asfloat(occluder_base_b)));
                            occluder_tint_r = asuint(legacy(asfloat(occluder_word_1856), asfloat(occluder_tint_r)));
                            occluder_tint_g = asuint(legacy(asfloat(occluder_word_1860), asfloat(occluder_tint_g)));
                            occluder_tint_b = asuint(legacy(asfloat(occluder_word_1864), asfloat(occluder_tint_b)));
                        }
                        uint occluder_flag_10 = occluder_word_1852 & 0x10u;
                        precise bool with_occluder_flag_10 = occluder_flag_10 != 0u;
                        precise bool occluder_flag_10_on = occluder_flag_10 != 0x0u;
                        if (occluder_flag_10_on) {
                            precise float occluder_rise_r = (occluder_word_1792 - asfloat(occluder_base_r));
                            precise float occluder_rise_g = (occluder_word_1796 - asfloat(occluder_base_g));
                            precise float occluder_rise_b = (occluder_word_1800 - asfloat(occluder_base_b));
                            precise float occluder_drop_r = (occluder_word_1808 - asfloat(occluder_tint_r));
                            precise float occluder_drop_g = (occluder_word_1812 - asfloat(occluder_tint_g));
                            precise float occluder_drop_b = (occluder_word_1816 - asfloat(occluder_tint_b));
                            occluder_base_r = asuint(fused(occluder_word_1804, occluder_rise_r,
                                asfloat(occluder_base_r)));
                            occluder_base_g = asuint(fused(occluder_word_1804, occluder_rise_g,
                                asfloat(occluder_base_g)));
                            occluder_base_b = asuint(fused(occluder_word_1804, occluder_rise_b,
                                asfloat(occluder_base_b)));
                            occluder_tint_r = asuint(fused(occluder_word_1804, occluder_drop_r,
                                asfloat(occluder_tint_r)));
                            occluder_tint_g = asuint(fused(occluder_word_1804, occluder_drop_g,
                                asfloat(occluder_tint_g)));
                            occluder_tint_b = asuint(fused(occluder_word_1804, occluder_drop_b,
                                asfloat(occluder_tint_b)));
                        }

                        cloud_shade = console_max(cloud_shade, (1.0f - exp2(legacy(far_fade_rate,
                            legacy(legacy(-1.442695f, ((console_max(asfloat(occluder_tint_g),
                            asfloat(occluder_base_g)) + console_max(asfloat(occluder_tint_r),
                            asfloat(occluder_base_r))) + console_max(asfloat(occluder_tint_b),
                            asfloat(occluder_base_b)))), max_zero(legacy((occluder_word_1868 - height_above_frame),
                            (1.0f / max(0.0001f, (-light_m22))))))))));
                    }

                    uint cascade_extent = (cascade_is_3) ? cascade_3_extent : ((cascade_is_2)
                        ? cascade_2_extent : ((cascade_is_1) ? cascade_1_extent : cascade_0_extent));
                    precise float blocker_bias = legacy(fused(facing_bias_slope, saturate(max(cloud_shade,
                        cloud_shade)), facing_bias_base),
                        asfloat(((cascade_is_3) ? cascade_3_bias_scale : ((cascade_is_2)
                        ? cascade_2_bias_scale : ((cascade_is_1) ? cascade_1_bias_scale : cascade_0_bias_scale)))));
                    uint cache_light = 0x3f800000u;
                    precise bool stencil_bit_3_clear = 0x0u == (0x8u & stencil_texel);
                    if (stencil_bit_3_clear) {
                        {
                            float4 texel = texture_at(cache_light_texture).Load(int3(uint2(pixel_column_index,
                                pixel_row_index), 0));
                            cache_light = asuint(texel.x);
                        }
                    }
                    uint cache_term = 0x0u;
                    precise bool cache_lit = 0.0f < asfloat(cache_light);
                    if (cache_lit) {
                        cascade_extent = asuint(legacy(fused((occlusion_floor + -1.0f), asfloat(cache_light), 1.0f),
                            asfloat(cascade_extent)));
                        cache_term = cache_light;
                    }
                    precise bool small_extent = 2.0f > asfloat(cascade_extent);
                    uint filter_skipped = (cascade_is_3 || small_extent) ? 0x1u : 0x0u;
                    {
                        float4 texel = texture_at(cache_depth_texture).SampleLevel(point_clamp,
                            nudged(texture_at(cache_depth_texture), float2(asfloat(shadow_u), asfloat(shadow_v))),
                            0.0f);
                        cache_depth = texel.x;
                    }
                    if (with_view_word_292) {
                        uint cache_rejects = 0xffffffffu;
                        if (!cascade_is_3 && !small_extent) {
                            {
                                float4 texel = texture_at(history_texture).SampleLevel(point_clamp,
                                    nudged(texture_at(history_texture), float2(asfloat(shadow_u),
                                    asfloat(shadow_v))), 0.0f);
                                history_depth = texel.x;
                                history_spread = texel.y;
                            }
                            precise bool beyond_history = asfloat(shadow_depth) > fused(0.5f, cascade_depth_range,
                                history_spread);
                            precise bool near_history = !(2.0f < legacy((asfloat(shadow_depth) - history_depth),
                                blocker_bias));
                            cache_rejects = (beyond_history || near_history) ? 0xffffffffu : 0x0u;
                        }
                        precise bool cache_rejected = 0xffffffffu == cache_rejects;
                        filter_skipped = (cache_rejected) ? 0x1u : 0x0u;
                    }
                    {
                        float4 texel = float4(texture_at(shadow_map).SampleCmpLevelZero(shadow_compare,
                            float2(fused(filter_radius_u, (noise_sin + noise_sin), asfloat(shadow_u)),
                            fused(filter_radius_v, legacy(0.5f, noise_cos), asfloat(shadow_v))),
                            asfloat(shadow_depth)), 0.0f, 0.0f, 0.0f);
                        compare_a = texel.x;
                    }
                    {
                        float4 texel = float4(texture_at(shadow_map).SampleCmpLevelZero(shadow_compare,
                            float2(fused(filter_radius_u, (-noise_cos), asfloat(shadow_u)), fused(filter_radius_v,
                            legacy(0.25f, noise_sin), asfloat(shadow_v))), asfloat(shadow_depth)), 0.0f, 0.0f, 0.0f);
                        compare_b = texel.x;
                    }
                    {
                        float4 texel = float4(texture_at(shadow_map).SampleCmpLevelZero(shadow_compare,
                            float2(fused(filter_radius_u, legacy(0.5f, noise_sin), asfloat(shadow_u)),
                            fused(filter_radius_v, legacy(-0.125f, noise_cos), asfloat(shadow_v))),
                            asfloat(shadow_depth)), 0.0f, 0.0f, 0.0f);
                        compare_c = texel.x;
                    }
                    precise float compare_sum = ((compare_a + compare_b) + compare_c);
                    penumbra_found = 0x0u;
                    uint pcf_light = asuint(legacy(0.333333343f, compare_sum));
                    precise bool filter_runs = 0x0u == filter_skipped;
                    if (filter_runs) {
                        precise bool lit_enough = 0.0001f <= asfloat(pcf_light);
                        uint penumbra_light = 0x0u;
                        if (!faces_sun_any || lit_enough) {
                            precise float disc_sin_scaled = legacy(asfloat(cascade_extent), noise_sin);
                            precise float disc_cos_scaled = legacy(asfloat(cascade_extent), noise_cos);
                            precise float disc_offset_sin = legacy(filter_radius_u, disc_sin_scaled);
                            precise float disc_quarter_sin = legacy(disc_sin_scaled, quarter_filter_radius_v);
                            precise float blocker_slope = legacy(legacy(asfloat(cascade_extent),
                                (fused(asfloat(cache_term), 0.5f, 0.5f) * 2.0f)), asfloat(cascade_bias));
                            precise float disc_offset_cos = legacy(filter_radius_u, disc_cos_scaled);
                            precise float disc_quarter_cos = legacy(disc_cos_scaled, quarter_filter_radius_v);
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.0441941731f, fused(0.258819073f,
                                    disc_offset_cos, (-legacy(0.965925813f, disc_offset_sin))), asfloat(shadow_u)),
                                    fused(0.0441941731f, fused(0.258819073f, disc_quarter_sin, legacy(0.965925813f,
                                    disc_quarter_cos)), asfloat(shadow_v)))), 0.0f);
                                tap_1_depth = texel.x;
                            }
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.0950907245f, fused(0.707106888f,
                                    disc_offset_sin, (-legacy(0.70710665f, disc_offset_cos))), asfloat(shadow_u)),
                                    fused(0.0950907245f, fused(-0.707106888f, disc_quarter_cos,
                                    (-legacy(0.70710665f, disc_quarter_sin))), asfloat(shadow_v)))), 0.0f);
                                tap_2_depth = texel.x;
                            }
                            precise bool tap_1_blocks = fused(-0.0441941731f, blocker_slope,
                                asfloat(shadow_depth)) > tap_1_depth;
                            precise float tap_1_weight = (tap_1_blocks) ? 0.95580584f : 0.0f;
                            precise bool tap_2_blocks = fused(-0.0950907245f, blocker_slope,
                                asfloat(shadow_depth)) > tap_2_depth;
                            precise float tap_2_weight = (tap_2_blocks) ? 0.90490925f : 0.0f;
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.157518f, fused(0.965925813f,
                                    disc_offset_cos, (-legacy(0.258819163f, disc_offset_sin))), asfloat(shadow_u)),
                                    fused(0.157518f, fused(0.965925813f, disc_quarter_sin, legacy(0.258819163f,
                                    disc_quarter_cos)), asfloat(shadow_v)))), 0.0f);
                                tap_3_depth = texel.x;
                            }
                            precise bool tap_3_blocks = fused(-0.157518f, blocker_slope,
                                asfloat(shadow_depth)) > tap_3_depth;
                            precise float tap_3_weight = (tap_3_blocks) ? 0.842482f : 0.0f;
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.229639664f, fused(-0.258819431f,
                                    disc_offset_sin, (-legacy(0.965925694f, disc_offset_cos))), asfloat(shadow_u)),
                                    fused(0.229639664f, fused(0.258819431f, disc_quarter_cos, (-legacy(0.965925694f,
                                    disc_quarter_sin))), asfloat(shadow_v)))), 0.0f);
                                tap_4_depth = texel.x;
                            }
                            precise bool tap_4_blocks = fused(-0.229639664f, blocker_slope,
                                asfloat(shadow_depth)) > tap_4_depth;
                            precise float tap_4_weight = (tap_4_blocks) ? 0.77036035f : 0.0f;
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.310293138f, fused(0.707106829f,
                                    disc_offset_cos, legacy(0.707106769f, disc_offset_sin)), asfloat(shadow_u)),
                                    fused(0.310293138f, fused(0.707106829f, disc_quarter_sin, (-legacy(0.707106769f,
                                    disc_quarter_cos))), asfloat(shadow_v)))), 0.0f);
                                tap_5_depth = texel.x;
                            }
                            precise bool tap_5_blocks = fused(-0.310293138f, blocker_slope,
                                asfloat(shadow_depth)) > tap_5_depth;
                            precise float tap_5_weight = (tap_5_blocks) ? 0.68970686f : 0.0f;
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.398655891f, fused(-0.965925694f,
                                    disc_offset_sin, (-legacy(0.258819491f, disc_offset_cos))), asfloat(shadow_u)),
                                    fused(0.398655891f, fused(0.965925694f, disc_quarter_cos, (-legacy(0.258819491f,
                                    disc_quarter_sin))), asfloat(shadow_v)))), 0.0f);
                                tap_6_depth = texel.x;
                            }
                            precise bool tap_6_blocks = fused(-0.398655891f, blocker_slope,
                                asfloat(shadow_depth)) > tap_6_depth;
                            precise float tap_6_weight = (tap_6_blocks) ? 0.6013441f : 0.0f;
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.494105875f, fused(0.96592629f,
                                    disc_offset_sin, (-legacy(0.258817255f, disc_offset_cos))), asfloat(shadow_u)),
                                    fused(0.494105875f, fused(-0.96592629f, disc_quarter_cos, (-legacy(0.258817255f,
                                    disc_quarter_sin))), asfloat(shadow_v)))), 0.0f);
                                tap_7_depth = texel.x;
                            }
                            precise bool tap_7_blocks = fused(-0.494105875f, blocker_slope,
                                asfloat(shadow_depth)) > tap_7_depth;
                            precise float tap_7_weight = (tap_7_blocks) ? 0.5058941f : 0.0f;
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.596151292f, fused(0.707106531f,
                                    disc_offset_cos, (-legacy(0.707107067f, disc_offset_sin))), asfloat(shadow_u)),
                                    fused(0.596151292f, fused(0.707106531f, disc_quarter_sin, legacy(0.707107067f,
                                    disc_quarter_cos)), asfloat(shadow_v)))), 0.0f);
                                tap_8_depth = texel.x;
                            }
                            precise bool tap_8_blocks = fused(-0.596151292f, blocker_slope,
                                asfloat(shadow_depth)) > tap_8_depth;
                            precise float tap_8_weight = (tap_8_blocks) ? 0.4038487f : 0.0f;
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.704390585f, fused(0.258819818f,
                                    disc_offset_sin, (-legacy(0.965925634f, disc_offset_cos))), asfloat(shadow_u)),
                                    fused(0.704390585f, fused(-0.258819818f, disc_quarter_cos,
                                    (-legacy(0.965925634f, disc_quarter_sin))), asfloat(shadow_v)))), 0.0f);
                                tap_9_depth = texel.x;
                            }
                            precise bool tap_9_blocks = fused(-0.704390585f, blocker_slope,
                                asfloat(shadow_depth)) > tap_9_depth;
                            precise float tap_9_weight = (tap_9_blocks) ? 0.2956094f : 0.0f;
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.818487585f, fused(0.965926647f,
                                    disc_offset_cos, legacy(0.258816f, disc_offset_sin)), asfloat(shadow_u)),
                                    fused(0.818487585f, fused(0.965926647f, disc_quarter_sin, (-legacy(0.258816f,
                                    disc_quarter_cos))), asfloat(shadow_v)))), 0.0f);
                                tap_10_depth = texel.x;
                            }
                            precise bool tap_10_blocks = fused(-0.818487585f, blocker_slope,
                                asfloat(shadow_depth)) > tap_10_depth;
                            precise float tap_10_weight = (tap_10_blocks) ? 0.18151242f : 0.0f;
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(0.938155591f, fused(-0.707105637f,
                                    disc_offset_sin, (-legacy(0.707107961f, disc_offset_cos))), asfloat(shadow_u)),
                                    fused(0.938155591f, fused(0.707105637f, disc_quarter_cos, (-legacy(0.707107961f,
                                    disc_quarter_sin))), asfloat(shadow_v)))), 0.0f);
                                tap_11_depth = texel.x;
                            }
                            {
                                float4 texel = texture_at(shadow_map).SampleLevel(point_clamp,
                                    nudged(texture_at(shadow_map), float2(fused(1.06314647f, fused(0.258819222f,
                                    disc_offset_cos, legacy(0.965925753f, disc_offset_sin)), asfloat(shadow_u)),
                                    fused(1.06314647f, fused(0.258819222f, disc_quarter_sin, (-legacy(0.965925753f,
                                    disc_quarter_cos))), asfloat(shadow_v)))), 0.0f);
                                tap_12_depth = texel.x;
                            }
                            precise bool tap_11_blocks = fused(-0.938155591f, blocker_slope,
                                asfloat(shadow_depth)) > tap_11_depth;
                            precise bool tap_12_blocks = fused(-1.06314647f, blocker_slope,
                                asfloat(shadow_depth)) > tap_12_depth;
                            precise float tap_11_weight = (tap_11_blocks) ? 0.06184441f : 0.0f;
                            precise float tap_12_weight = (tap_12_blocks) ? -0.06314647f : 0.0f;
                            precise float blocker_weight = (((((((((((tap_2_weight + tap_1_weight) + tap_3_weight)
                                + tap_4_weight) + tap_5_weight) + tap_6_weight) + tap_7_weight) + tap_8_weight)
                                + tap_9_weight) + tap_10_weight) + tap_11_weight) + tap_12_weight);
                            precise bool blocker_weight_nonzero = (0.0f < blocker_weight) || (0.0f > blocker_weight);
                            precise float penumbra_width = max(0.031250f,
                                saturate(legacy(asfloat(((blocker_weight_nonzero)
                                ? asuint(legacy(fused((1.0f / max(0.000010f, blocker_weight)),
                                (-fused(tap_12_weight, tap_12_depth, fused(tap_11_weight, tap_11_depth,
                                fused(tap_10_weight, tap_10_depth, fused(tap_9_weight, tap_9_depth,
                                fused(tap_8_weight, tap_8_depth, fused(tap_7_weight, tap_7_depth,
                                fused(tap_6_weight, tap_6_depth, fused(tap_5_weight, tap_5_depth,
                                fused(tap_4_weight, tap_4_depth, fused(tap_3_weight, tap_3_depth,
                                fused(tap_2_weight, tap_2_depth, legacy(tap_1_weight, tap_1_depth))))))))))))),
                                asfloat(shadow_depth)), blocker_bias)) : 0x0u)), (1.0f / asfloat(cascade_extent)))));
                            precise float penumbra_width_squared = legacy(penumbra_width, penumbra_width);
                            uint penumbra_sum = asuint(legacy(((((((((((((asfloat(((tap_1_blocks)
                                ? 0x0u : asuint(saturate((-0.0009765625f + min(0.00195312488f,
                                penumbra_width_squared)))))) + asfloat(((faces_sun_any)
                                ? 0x3a800000u : asuint(legacy(0.000325520843f,
                                compare_sum))))) + asfloat(((tap_2_blocks)
                                ? 0x0u : asuint(saturate((-0.00195312488f + min(0.00904224627f,
                                penumbra_width_squared))))))) + asfloat(((tap_3_blocks)
                                ? 0x0u : asuint(saturate((-0.00904224627f + min(0.0248119198f,
                                penumbra_width_squared))))))) + asfloat(((tap_4_blocks)
                                ? 0x0u : asuint(saturate((-0.0248119198f + min(0.052734375f,
                                penumbra_width_squared))))))) + asfloat(((tap_5_blocks)
                                ? 0x0u : asuint(saturate((-0.052734375f + min(0.0962818339f,
                                penumbra_width_squared))))))) + asfloat(((tap_6_blocks)
                                ? 0x0u : asuint(saturate((-0.0962818339f + min(0.158926517f,
                                penumbra_width_squared))))))) + asfloat(((tap_7_blocks)
                                ? 0x0u : asuint(saturate((-0.158926517f + min(0.24414061f,
                                penumbra_width_squared))))))) + asfloat(((tap_8_blocks)
                                ? 0x0u : asuint(saturate((-0.24414061f + min(0.35539636f,
                                penumbra_width_squared))))))) + asfloat(((tap_9_blocks)
                                ? 0x0u : asuint(saturate((-0.35539636f + min(0.49616611f,
                                penumbra_width_squared))))))) + asfloat(((tap_10_blocks)
                                ? 0x0u : asuint(saturate((-0.49616611f + min(0.669921935f,
                                penumbra_width_squared))))))) + asfloat(((tap_11_blocks)
                                ? 0x0u : asuint(saturate((-0.669921935f + min(0.880135894f,
                                penumbra_width_squared))))))) + asfloat(((tap_12_blocks)
                                ? 0x0u : asuint(saturate((-0.880135894f + min(1.13028038f,
                                penumbra_width_squared))))))), (1.0f / penumbra_width_squared)));
                            uint penumbra_scaled = (faces_sun_any) ? asuint(legacy(asfloat(penumbra_sum),
                                asfloat(pcf_light))) : penumbra_sum;
                            precise float penumbra_squared = legacy(asfloat(penumbra_scaled),
                                asfloat(penumbra_scaled));
                            penumbra_light = asuint(fused(legacy(saturate(legacy(3.0f, penumbra_width)),
                                asfloat(cache_term)), fused(penumbra_squared, fused(asfloat(penumbra_scaled), -2.0f,
                                3.0f), (-penumbra_squared)), penumbra_squared));
                        }
                        penumbra_found = 0x1u;
                        pcf_light = penumbra_light;
                    }
                    uint tint_r = 0x3f800000u;
                    uint tint_g = tint_r;
                    uint tint_b = tint_r;
                    precise bool cache_nearer = cache_depth < asfloat(shadow_depth);
                    if (cache_nearer) {
                        {
                            float4 texel = texture_at(tint_texture).SampleLevel(linear_clamp,
                                float2(asfloat(shadow_u), asfloat(shadow_v)), 0.0f);
                            tint_r = asuint(texel.x);
                            tint_g = asuint(texel.y);
                            tint_b = asuint(texel.z);
                        }
                    }
                    blend_far = 0x3f800000u;
                    precise float blend_fade = 0.0f;
                    if (with_cascade_blend) {
                        uint cascade_reach_least = asuint(min(1.0f, console_min(console_min(cascade_0_reach,
                            cascade_1_reach), cascade_2_reach)));
                        precise bool cascade_count_3 = uint(int(cascade_count)) == 0x3u;
                        uint cascade_reach_last = (cascade_count_3)
                            ? cascade_reach_least : asuint(console_min(asfloat(cascade_reach_least),
                            cascade_3_reach));
                        precise float blend_scale = 16.666668f;
                        precise float blend_near = saturate(fused(asfloat(cascade_reach_last), blend_scale, -7.0f));
                        blend_far = asuint(saturate(fused(asfloat(cascade_reach_last), blend_scale, -6.0f)));
                        blend_fade = legacy(blend_near, blend_near);
                    }
                    cascade_colour_g = asuint(saturate((blend_fade + asfloat(tint_g))));
                    cascade_colour_r = asuint(saturate((blend_fade + asfloat(tint_r))));
                    cascade_colour_b = asuint(saturate((blend_fade + asfloat(tint_b))));
                    cascade_shadow = asuint(legacy(saturate((blend_fade + 1.0f)),
                        saturate((blend_fade + asfloat(pcf_light)))));
                }
                if (!with_cascades) {
                    blend_far = cascade_shadow;
                    cascade_colour_b = cascade_colour_r;
                    cascade_colour_g = cascade_colour_r;
                    penumbra_found = 0x0u;
                }
                precise bool penumbra_was_found = 0x0u != penumbra_found;
                mark_word = (penumbra_was_found) ? 0xffffffffu : 0x0u;
                if (with_record_bit_20) {
                    precise float sun_facing_light = saturate(legacy(5.0f, fused(sun_z, asfloat(normal_z),
                        fused(sun_x, asfloat(normal_x), legacy(sun_y, asfloat(normal_y))))));
                    cascade_shadow = asuint(legacy(saturate(fused((-legacy(sun_facing_light, sun_facing_light)),
                        ((-2.0f * sun_facing_light) + 3.0f), 1.0f)), asfloat(cascade_shadow)));
                }
                precise bool shadow_visible = 0.0001f < asfloat(cascade_shadow);
                shadow_with_clouds = (shadow_visible) ? asuint(legacy(asfloat(cascade_shadow),
                    cloud_light)) : cascade_shadow;
                shadow_with_clouds_visible = 0.0001f < asfloat(shadow_with_clouds);
                if (shadow_with_clouds_visible) {
                    uint blend_rest = asuint((1.0f - asfloat(blend_far)));
                    if (!without_tile_flags_2004) {
                        blend_term = (option_bit_1_set) ? 0x0u : blend_rest;
                        option_bit_1_clear = option_bit_1_masked == 0x0u;
                        if (option_bit_1_clear) {
                            precise float dither_column_third = legacy(0.333333343f,
                                float((pass_word_1532 + texel_x)));
                            precise float dither_row_third = legacy(0.333333343f, float((pass_word_1536 + texel_y)));
                            precise float dither_column_fraction = console_fract(dither_column_third);
                            precise bool dither_column_positive = dither_column_third >= (-dither_column_third);
                            precise float dither_row_fraction = console_fract(dither_row_third);
                            precise bool dither_row_positive = dither_row_third >= (-dither_row_third);
                            uint dither_cell = noise_frame + uint(int(fused(9.0f,
                                ((dither_row_positive) ? dither_row_fraction : (-dither_row_fraction)), legacy(3.0f,
                                ((dither_column_positive) ? dither_column_fraction : (-dither_column_fraction))))));
                            uint dither_cell_ninth = high_product(0x38e38e39u, dither_cell) >> (0x1u & 31u);
                            uint dither_cell_rest = dither_cell - ((dither_cell_ninth << (0x3u & 31u))
                                + dither_cell_ninth);
                            precise float dither_angle_scale = 0.9f;
                            precise bool dither_cell_nonzero = 0x0u != dither_cell_rest;
                            if (dither_cell_nonzero) {
                                dither_angle_scale = legacy(0.1f, float(bits_of(0x18476352u,
                                    (0x1cu & ((dither_cell_rest << (0x2u & 31u)) + 0x1cu)), 0x4u) & 0xffu));
                            }
                            uint texel_column_float = asuint(float(texel_x));
                            precise float dither_angle = fused(dither_angle_scale, 0.5f, (-trunc(legacy(0.5f,
                                dither_angle_scale))));
                            uint texel_row_float = asuint(float(texel_y));
                            precise float dither_sin = sin_turns(dither_angle);
                            precise float dither_cos = cos_turns(dither_angle);
                            uint probe_a_y = uint(fused(1.05f, dither_sin, asfloat(texel_row_float))) >> (0x1u & 31u);
                            uint probe_b_y = uint(fused(1.05f, dither_cos, asfloat(texel_row_float))) >> (0x1u & 31u);
                            uint probe_a_x = uint(fused(-1.05f, dither_cos,
                                asfloat(texel_column_float))) >> (0x1u & 31u);
                            uint probe_b_x = uint(fused(1.05f, dither_sin,
                                asfloat(texel_column_float))) >> (0x1u & 31u);
                            uint probe_c_y = uint(fused(-1.05f, dither_sin,
                                asfloat(texel_row_float))) >> (0x1u & 31u);
                            uint probe_c_x = uint(fused(1.05f, dither_cos,
                                asfloat(texel_column_float))) >> (0x1u & 31u);
                            {
                                float4 texel = texture_at(probe_depth_texture).Load(int3(uint2(probe_a_x,
                                    probe_a_y), 0));
                                probe_a_depth = texel.x;
                            }
                            {
                                float4 texel = texture_at(probe_depth_texture).Load(int3(uint2(probe_b_x,
                                    probe_b_y), 0));
                                probe_b_depth = texel.x;
                            }
                            {
                                float4 texel = texture_at(probe_depth_texture).Load(int3(uint2(probe_c_x,
                                    probe_c_y), 0));
                                probe_c_depth = texel.x;
                            }
                            {
                                float4 texel = texture_at(probe_depth_texture).Load(int3(uint2(probe_a_x,
                                    probe_c_y), 0));
                                probe_d_depth = texel.x;
                            }
                            {
                                float4 texel = texture_at(probe_word_texture).Load(int3(uint2(probe_b_x, probe_b_y),
                                    0));
                                probe_b_word = asuint(texel.x);
                            }
                            {
                                float4 texel = texture_at(probe_word_texture).Load(int3(uint2(probe_a_x, probe_a_y),
                                    0));
                                probe_a_word = asuint(texel.x);
                            }
                            {
                                float4 texel = texture_at(probe_word_texture).Load(int3(uint2(probe_c_x, probe_c_y),
                                    0));
                                probe_c_word = asuint(texel.x);
                            }
                            {
                                float4 texel = texture_at(probe_word_texture).Load(int3(uint2(probe_a_x, probe_c_y),
                                    0));
                                probe_d_word = asuint(texel.x);
                            }
                            {
                                float4 texel = texture_at(probe_word_texture).Load(int3(uint2((texel_x >> (0x1u &
                                    31u)), (texel_y >> (0x1u & 31u))), 0));
                                probe_centre_word = asuint(texel.x);
                            }
                            precise float probe_d_value = legacy(0.00392156886f, float(probe_d_word & 0xffu));
                            precise bool probe_a_near = 0.075f > abs(fused((-abs(asfloat(receiver_depth))),
                                (1.0f / abs(probe_a_depth)), 1.0f));
                            precise float probe_b_value = legacy(0.00392156886f, float(probe_b_word & 0xffu));
                            precise bool probe_b_near = 0.075f > abs(fused((-abs(asfloat(receiver_depth))),
                                (1.0f / abs(probe_b_depth)), 1.0f));
                            precise float probe_a_count = (probe_a_near) ? 1.0f : 0.0f;
                            precise float probe_b_count = (probe_b_near) ? 1.0f : 0.0f;
                            precise float probe_a_value = legacy(0.00392156886f, float(probe_a_word & 0xffu));
                            precise bool probe_c_near = 0.075f > abs(fused((-abs(asfloat(receiver_depth))),
                                (1.0f / abs(probe_c_depth)), 1.0f));
                            precise float probe_c_count = (probe_c_near) ? 1.0f : 0.0f;
                            precise bool probe_d_near = 0.075f > abs(fused((-abs(asfloat(receiver_depth))),
                                (1.0f / abs(probe_d_depth)), 1.0f));
                            precise float probe_c_value = legacy(0.00392156886f, float(probe_c_word & 0xffu));
                            precise float probe_d_count = (probe_d_near) ? 1.0f : 0.0f;
                            precise float probe_count = (((probe_a_count + probe_b_count) + probe_c_count)
                                + probe_d_count);
                            precise float probe_centre_value = legacy(0.00392156886f,
                                float(probe_centre_word & 0xffu));
                            precise bool probe_centre_bit_13 = 0x1u == (0x1u & (probe_centre_word >> (0xdu & 31u)));
                            precise bool probes_bit_13 = 0.0f < (((float(bits_of(probe_a_word, 0xdu,
                                0x1u) & 0xffu) + float(bits_of(probe_b_word, 0xdu,
                                0x1u) & 0xffu)) + float(bits_of(probe_c_word, 0xdu,
                                0x1u) & 0xffu)) + float(bits_of(probe_d_word, 0xdu, 0x1u) & 0xffu));
                            precise bool no_probe_near = 0.0f == probe_count;
                            uint probe_occlusion = (no_probe_near) ? ((probe_centre_bit_13
                                || probes_bit_13) ? 0x0u : asuint(legacy(probe_centre_value,
                                probe_centre_value))) : asuint(legacy(fused(legacy(probe_d_value, probe_d_value),
                                probe_d_count, fused(legacy(probe_c_value, probe_c_value), probe_c_count,
                                fused(legacy(probe_a_value, probe_a_value), probe_a_count,
                                legacy(legacy(probe_b_value, probe_b_value), probe_b_count)))),
                                (1.0f / probe_count)));
                            blend_with_probes = (probe_centre_bit_13
                                || probes_bit_13) ? probe_occlusion
                                : asuint(saturate((asfloat(probe_occlusion) + asfloat(blend_term))));
                        }
                    }
                    if (without_tile_flags_2004) {
                        contact_light_start = shadow_with_clouds;
                    }
                    if (!without_tile_flags_2004 && !option_bit_1_clear) {
                        {
                            float4 texel = texture_at(probe_word_texture).Load(int3(uint2(texel_x, texel_y), 0));
                            centre_word = asuint(texel.x);
                        }
                        precise float centre_value = legacy(0.00392156886f, float(centre_word & 0xffu));
                        blend_with_probes = asuint(saturate(fused(centre_value, centre_value, asfloat(blend_term))));
                    }
                    if (!without_tile_flags_2004) {
                        uint contact_light_scaled = asuint(legacy(asfloat(blend_with_probes),
                            asfloat(shadow_with_clouds)));
                        contact_light_start = asuint(legacy(asfloat(blend_with_probes), asfloat(shadow_with_clouds)));
                        shadow_with_clouds = contact_light_scaled;
                    }
                    shadow_visible_after = 0.0001f < asfloat(shadow_with_clouds);
                    contact_light_visible = 0.0001f < asfloat(contact_light_start);
                    if (shadow_visible_after || contact_light_visible) {
                        precise float contact_blend = saturate(((asfloat(blend_rest) * -2.0f) + 1.0f));
                        precise bool stencil_low_bits_1 = 0x1u == (0x3u & stencil_texel);
                        precise bool contact_blend_zero = 0.0f == contact_blend;

                        precise bool stencil_bit_3 = 0x1u == (0x1u & (stencil_texel >> (0x3u & 31u)));
                        precise float contact_start_x = fused(view_word_108, legacy(asfloat(normal_x),
                            asfloat(view_depth)), depth_ray_x);
                        precise float contact_start_y = fused(view_word_108, legacy(asfloat(normal_y),
                            asfloat(view_depth)), depth_ray_y);
                        precise float contact_start_z = fused(view_word_108, legacy(asfloat(normal_z),
                            asfloat(view_depth)), depth_ray_z);
                        precise bool with_view_word_296 = view_word_296 != 0x0u;
                        if ((stencil_low_bits_1 ? contact_blend_zero : (contact_blend_zero && stencil_bit_3))) {
                            contact_default_b = view_word_184;
                        }
                        if ((stencil_low_bits_1 ? !contact_blend_zero : (!contact_blend_zero || !stencil_bit_3))) {
                            contact_default_b = asuint(fused(view_word_116, contact_blend, view_word_100));
                        }
                        if ((stencil_low_bits_1 ? contact_blend_zero : (contact_blend_zero && stencil_bit_3))) {
                            contact_default_a = view_word_152;
                        }
                        if ((stencil_low_bits_1 ? !contact_blend_zero : (!contact_blend_zero || !stencil_bit_3))) {
                            contact_default_a = asuint(fused(view_word_120, contact_blend, asfloat(view_word_104)));
                        }

                        if ((stencil_low_bits_1 ? contact_blend_zero : (contact_blend_zero && stencil_bit_3))) {
                            contact_far_b = view_word_248;
                        }
                        if ((stencil_low_bits_1 ? !contact_blend_zero : (!contact_blend_zero || !stencil_bit_3))) {
                            contact_far_b = asuint(fused(view_word_244, contact_blend, view_word_240));
                        }
                        if ((stencil_low_bits_1 ? contact_blend_zero : (contact_blend_zero && stencil_bit_3))) {
                            contact_far_c = view_word_180;
                        }
                        if ((stencil_low_bits_1 ? !contact_blend_zero : (!contact_blend_zero || !stencil_bit_3))) {
                            contact_far_c = asuint(fused(view_word_112, contact_blend, asfloat(view_word_96)));
                            if (!contact_blend_zero) {
                                precise float contact_range_b = (view_word_264 - asfloat(contact_far_b));
                                precise float contact_range_c = (view_word_268 - asfloat(contact_far_c));
                                precise float contact_range_a = (view_word_272 - asfloat(contact_default_a));
                                precise float contact_depth_fade_raw = saturate(legacy((asfloat(view_depth)
                                    - view_word_256), (1.0f / (view_word_260 - view_word_256))));
                                precise float contact_depth_fade = legacy(legacy(contact_depth_fade_raw,
                                    contact_depth_fade_raw), ((-2.0f * contact_depth_fade_raw) + 3.0f));
                                contact_default_a = asuint(fused(contact_range_a, contact_depth_fade,
                                    asfloat(contact_default_a)));
                                contact_far_c = asuint(fused(contact_range_c, contact_depth_fade,
                                    asfloat(contact_far_c)));
                                contact_far_b = asuint(fused(contact_depth_fade, contact_range_b,
                                    asfloat(contact_far_b)));
                            }
                        }
                        uint contact_falloff = 0x3f666666u;
                        if (!stencil_bit_3) {
                            contact_falloff = view_word_276;
                        }
                        precise bool stencil_bit_6 = 0x1u == (0x1u & (stencil_texel >> (0x6u & 31u)));
                        if ((stencil_low_bits_1 ? (contact_blend_zero
                            || stencil_bit_6) : ((contact_blend_zero ? (stencil_bit_3
                            || stencil_bit_6) : stencil_bit_6)))) {
                            precise float face_alignment = fused(face_normal_z, asfloat(normal_z),
                                fused(face_normal_y, asfloat(normal_x), legacy(face_normal_x, asfloat(normal_y))));
                            precise float face_alignment_squared = legacy(face_alignment, face_alignment);
                            precise float slope_offset = legacy(saturate(fused((-face_alignment_squared),
                                face_alignment_squared, 1.0f)), fused(0.005f, asfloat(noise), 0.005f));
                            contact_start_x = fused(slope_offset, face_normal_y, contact_start_x);
                            contact_start_y = fused(slope_offset, face_normal_x, contact_start_y);
                            contact_start_z = fused(slope_offset, face_normal_z, contact_start_z);
                        }
                        if ((stencil_low_bits_1 ? (!contact_blend_zero
                            && !stencil_bit_6) : ((contact_blend_zero ? (!stencil_bit_3
                            && !stencil_bit_6) : !stencil_bit_6)))) {
                            precise bool not_stencil_kind_5 = 0x5u != stencil_kind;
                            precise bool without_flags_c20 = 0x0u == (0xc20u & material_flags);
                            if (has_transmission && (not_stencil_kind_5 && without_flags_c20)) {
                                face_alignment_y = legacy(face_normal_x, asfloat(normal_y));
                            }
                            if (has_transmission && (not_stencil_kind_5 && without_flags_c20)) {
                                precise float face_alignment_b = fused(face_normal_z, asfloat(normal_z),
                                    fused(face_normal_y, asfloat(normal_x), face_alignment_y));
                                precise float face_alignment_b_squared = legacy(face_alignment_b, face_alignment_b);
                                precise float slope_offset_b = legacy(saturate(fused((-face_alignment_b_squared),
                                    face_alignment_b_squared, 1.0f)), fused(0.005f, asfloat(noise), 0.005f));
                                contact_start_x = fused(slope_offset_b, face_normal_y, contact_start_x);
                                contact_start_y = fused(slope_offset_b, face_normal_x, contact_start_y);
                                contact_start_z = fused(slope_offset_b, face_normal_z, contact_start_z);
                            }
                        }
                        precise float contact_length_raw = legacy(console_max(asfloat(view_depth),
                            asfloat((((stencil_low_bits_1 ? contact_blend_zero : (contact_blend_zero
                            && stencil_bit_3))) ? (0x3ecccccdu) : 0x40200000u))), asfloat(contact_far_c));
                        contact_length_root = asuint(sqrt(asfloat(contact_default_a)));

                        if (contact_blend_zero) {
                            contact_length = console_min(asfloat(((stencil_low_bits_1
                                || stencil_bit_3) ? (0x3e4ccccdu) : 0x41000000u)), contact_length_raw);
                            march_options = view_word_252;
                        }
                        if (!contact_blend_zero) {
                            uint march_options_without_10 = view_word_252 & 0xffffffefu;
                            precise bool march_options_left = march_options_without_10 != 0u;
                            precise bool blend_past_noise = contact_blend > asfloat(noise);
                            march_options = (blend_past_noise) ? march_options_without_10 : view_word_252;
                            contact_length = fused(fused(contact_length_raw, fused(0.65f, contact_blend, 1.0f),
                                -8.0f), contact_blend, 8.0f);
                        }
                        precise bool stencil_kind_beyond_2 = 0x1u < (0xfffffffdu + stencil_kind);
                        march_thickness = 0x3c4ccccdu;
                        precise bool back_to_sun = -0.0f > fused(sun_z, asfloat(normal_z), fused(sun_x,
                            asfloat(normal_x), legacy(sun_y, asfloat(normal_y))));
                        back_to_sun_value = (back_to_sun) ? 1.0f : 0.0f;
                        if ((stencil_low_bits_1 ? (!contact_blend_zero
                            && stencil_kind_beyond_2) : ((contact_blend_zero ? (!stencil_bit_3
                            && stencil_kind_beyond_2) : stencil_kind_beyond_2)))) {
                            march_thickness = view_word_156;
                        }
                        precise float contact_end_x = (contact_start_x - legacy(sun_x, contact_length));
                        precise float contact_end_y = (contact_start_y - legacy(sun_y, contact_length));
                        precise float march_scale = (with_view_word_296) ? 2.0f : 1.0f;
                        precise float contact_end_z = (contact_start_z - legacy(sun_z, contact_length));
                        march_growth = ((stencil_low_bits_1 ? contact_blend_zero : (contact_blend_zero
                            && stencil_bit_3))) ? (0x3f933333u) : 0x3fa00000u;
                        precise float step_0_stride_fraction = (1.0f / asfloat((((stencil_low_bits_1
                            ? contact_blend_zero : (contact_blend_zero
                            && stencil_bit_3))) ? (0x40c00000u) : 0x42000000u)));

                        precise float contact_end_w = (view_word_556 + fused(view_word_540, contact_end_z,
                            fused(view_word_524, contact_end_y, legacy(view_word_508, contact_end_x))));
                        precise float contact_end_w_reciprocal = (1.0f / contact_end_w);
                        precise float contact_end_v = ((((-view_word_548) - fused(view_word_532, contact_end_z,
                            fused(view_word_516, contact_end_y, legacy(view_word_500,
                            contact_end_x)))) + contact_end_w) * 0.5f);
                        precise float contact_end_u = (((view_word_544 + fused(view_word_528, contact_end_z,
                            fused(view_word_512, contact_end_y, legacy(view_word_496,
                            contact_end_x)))) + contact_end_w) * 0.5f);
                        precise float contact_start_depth = (frame_word_408 + fused(frame_word_392, contact_start_z,
                            fused(frame_word_376, contact_start_y, legacy(frame_word_360, contact_start_x))));
                        march_mode = 0xffffffffu;
                        precise float contact_start_w_reciprocal = (1.0f / (frame_word_412 + fused(frame_word_396,
                            contact_start_z, fused(frame_word_380, contact_start_y, legacy(frame_word_364,
                            contact_start_x)))));
                        precise float step_0_stride_v = legacy(fused(contact_end_v, contact_end_w_reciprocal,
                            (-screen_v)), step_0_stride_fraction);
                        precise float step_0_stride_u = legacy(fused(contact_end_u, contact_end_w_reciprocal,
                            (-screen_u)), step_0_stride_fraction);
                        precise float contact_end_depth = legacy((view_word_552 + fused(view_word_536,
                            contact_end_z, fused(view_word_520, contact_end_y, legacy(view_word_504,
                            contact_end_x)))), contact_end_w_reciprocal);
                        precise bool march_option_bit_2 = 0x1u == (0x1u & (march_options >> (0x2u & 31u)));
                        precise float step_0_stride_v_pixels = legacy(target_height, step_0_stride_v);
                        precise float step_0_stride_u_pixels = legacy(target_width, step_0_stride_u);
                        march_far = (march_option_bit_2) ? contact_far_b : contact_default_b;
                        precise float step_0_stride_depth = legacy(fused(contact_start_w_reciprocal,
                            (-contact_start_depth), contact_end_depth), step_0_stride_fraction);
                        march_strength = (march_option_bit_2) ? contact_falloff : contact_length_root;
                        precise float march_pixel_scale = rsqrt(fused(step_0_stride_u_pixels,
                            step_0_stride_u_pixels, legacy(step_0_stride_v_pixels, step_0_stride_v_pixels)));
                        precise float step_0_u = fused(legacy(step_0_stride_u, march_scale), march_pixel_scale,
                            screen_u);
                        precise float step_0_v = fused(legacy(step_0_stride_v, march_scale), march_pixel_scale,
                            screen_v);
                        precise float step_0_depth = fused(legacy(step_0_stride_depth, march_scale),
                            march_pixel_scale, legacy(contact_start_depth, contact_start_w_reciprocal));
                        march_span = 1.0f;
                        precise bool march_option_bit_9 = 0x1u == (0x1u & (march_options >> (0x9u & 31u)));
                        if (march_option_bit_9) {
                            precise float march_depth_extent = (contact_end_depth - step_0_depth);
                            march_span = console_max(abs(march_depth_extent), (step_0_depth - march_depth_extent));
                            march_mode = 0x0u;
                        }
                        precise float step_0_ray_depth = fused(step_0_stride_depth, asfloat(noise), step_0_depth);

                        uint march_texture_slot = march_texture_word << (0x5u & 31u);
                        precise bool march_texture_bound = march_texture_slot != 0u;
                        march_texture = march_texture_slot;
                        {
                            float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                nudged(word_texture(march_texture), float2(fused(step_0_stride_u, asfloat(noise),
                                step_0_u), fused(step_0_stride_v, asfloat(noise), step_0_v))), 0.0f);
                            step_0_sample = asuint(texel.x);
                        }
                        precise bool step_0_marked = 0.0f > asfloat(step_0_sample);
                        uint step_0_scene_depth = 0x7fffffffu & step_0_sample;
                        uint step_0_strength = (step_0_marked) ? contact_length_root : march_strength;
                        march_at_once = 0x0u == (0x20u & march_options);
                        if (march_at_once) {
                            precise bool step_0_ranged = 0xffffffffu == march_mode;
                            if (step_0_ranged) {
                                precise float step_0_reach = (march_bias + 1.0f);
                                step_0_light = 0x3f800000u;
                                precise bool step_0_near = (step_0_reach
                                    - step_0_ray_depth) < legacy(asfloat(((step_0_marked)
                                    ? march_far : contact_default_b)), (step_0_reach - asfloat(step_0_scene_depth)));
                                if (step_0_near) {
                                    precise bool step_0_in_front = asfloat(step_0_scene_depth) < step_0_ray_depth;
                                    step_0_light = asuint(fused(((step_0_in_front) ? 0.0f : -1.0f),
                                        asfloat(step_0_strength), 1.0f));
                                }
                            }
                            if (!step_0_ranged) {
                                precise bool step_0_inside = abs((fused(march_span, step_0_stride_fraction,
                                    step_0_ray_depth) - asfloat(step_0_scene_depth))) < legacy(march_span,
                                    step_0_stride_fraction);
                                step_0_light = (step_0_inside)
                                    ? asuint((1.0f - asfloat(step_0_strength))) : 0x3f800000u;
                            }
                            precise float step_1_u = (step_0_u + step_0_stride_u);
                            precise float step_1_stride_u = legacy(step_0_stride_u, asfloat(march_growth));
                            precise float step_1_v = (step_0_v + step_0_stride_v);
                            precise float step_1_stride_v = legacy(step_0_stride_v, asfloat(march_growth));
                            precise float step_1_depth = (step_0_depth + step_0_stride_depth);
                            precise float step_1_stride_depth = legacy(step_0_stride_depth, asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(step_1_stride_u,
                                    asfloat(noise), step_1_u), fused(step_1_stride_v, asfloat(noise), step_1_v))),
                                    0.0f);
                                step_1_sample = asuint(texel.x);
                            }
                            precise float step_1_stride_fraction = legacy(step_0_stride_fraction,
                                asfloat(march_growth));
                            precise float step_1_ray_depth = fused(step_1_stride_depth, asfloat(noise), step_1_depth);
                            precise bool step_1_marked = 0.0f > asfloat(step_1_sample);
                            uint step_1_scene_depth = 0x7fffffffu & step_1_sample;
                            uint step_1_strength = (step_1_marked) ? contact_length_root : march_strength;
                            precise bool step_1_ranged = 0xffffffffu == march_mode;
                            if (step_1_ranged) {
                                precise float step_1_reach = (march_bias + 1.0f);
                                step_1_light = 0x3f800000u;
                                precise bool step_1_near = (step_1_reach
                                    - step_1_ray_depth) < legacy(asfloat(((step_1_marked)
                                    ? march_far : contact_default_b)), (step_1_reach - asfloat(step_1_scene_depth)));
                                if (step_1_near) {
                                    precise bool step_1_in_front = asfloat(step_1_scene_depth) < step_1_ray_depth;
                                    step_1_light = asuint(fused(((step_1_in_front) ? 0.0f : -1.0f),
                                        asfloat(step_1_strength), 1.0f));
                                }
                            }
                            if (!step_1_ranged) {
                                precise bool step_1_inside = abs((fused(march_span, step_1_stride_fraction,
                                    step_1_ray_depth) - asfloat(step_1_scene_depth))) < legacy(march_span,
                                    step_1_stride_fraction);
                                step_1_light = (step_1_inside)
                                    ? asuint((1.0f - asfloat(step_1_strength))) : 0x3f800000u;
                            }
                            precise float step_2_v = (step_1_v + step_1_stride_v);
                            precise float step_2_stride_v = legacy(step_1_stride_v, asfloat(march_growth));
                            precise float step_2_u = (step_1_u + step_1_stride_u);
                            precise float step_2_stride_u = legacy(step_1_stride_u, asfloat(march_growth));
                            precise float step_2_stride_fraction = legacy(step_1_stride_fraction,
                                asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(step_2_stride_u,
                                    asfloat(noise), step_2_u), fused(step_2_stride_v, asfloat(noise), step_2_v))),
                                    0.0f);
                                step_2_sample = asuint(texel.x);
                            }
                            precise float step_2_depth = (step_1_depth + step_1_stride_depth);
                            precise float step_2_stride_depth = legacy(step_1_stride_depth, asfloat(march_growth));
                            precise float step_2_ray_depth = fused(step_2_stride_depth, asfloat(noise), step_2_depth);
                            precise bool step_2_marked = 0.0f > asfloat(step_2_sample);
                            uint step_2_scene_depth = 0x7fffffffu & step_2_sample;
                            uint step_2_strength = (step_2_marked) ? contact_length_root : march_strength;
                            precise bool step_2_ranged = 0xffffffffu == march_mode;
                            if (step_2_ranged) {
                                precise float step_2_reach = (march_bias + 1.0f);
                                step_2_light = 0x3f800000u;
                                precise bool step_2_near = (step_2_reach
                                    - step_2_ray_depth) < legacy(asfloat(((step_2_marked)
                                    ? march_far : contact_default_b)), (step_2_reach - asfloat(step_2_scene_depth)));
                                if (step_2_near) {
                                    precise bool step_2_in_front = asfloat(step_2_scene_depth) < step_2_ray_depth;
                                    step_2_light = asuint(fused(((step_2_in_front) ? 0.0f : -1.0f),
                                        asfloat(step_2_strength), 1.0f));
                                }
                            }
                            if (!step_2_ranged) {
                                precise bool step_2_inside = abs((fused(march_span, step_2_stride_fraction,
                                    step_2_ray_depth) - asfloat(step_2_scene_depth))) < legacy(march_span,
                                    step_2_stride_fraction);
                                step_2_light = (step_2_inside)
                                    ? asuint((1.0f - asfloat(step_2_strength))) : 0x3f800000u;
                            }
                            precise float step_3_u = (step_2_u + step_2_stride_u);
                            precise float step_3_v = (step_2_v + step_2_stride_v);
                            precise float step_3_stride_u = legacy(step_2_stride_u, asfloat(march_growth));
                            precise float step_3_stride_v = legacy(step_2_stride_v, asfloat(march_growth));
                            precise float step_3_stride_fraction = legacy(step_2_stride_fraction,
                                asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(step_3_stride_u,
                                    asfloat(noise), step_3_u), fused(step_3_stride_v, asfloat(noise), step_3_v))),
                                    0.0f);
                                step_3_sample = asuint(texel.x);
                            }
                            precise float step_3_depth = (step_2_depth + step_2_stride_depth);
                            precise float step_3_stride_depth = legacy(step_2_stride_depth, asfloat(march_growth));
                            precise float step_3_ray_depth = fused(step_3_stride_depth, asfloat(noise), step_3_depth);
                            precise bool step_3_marked = 0.0f > asfloat(step_3_sample);
                            uint step_3_scene_depth = 0x7fffffffu & step_3_sample;
                            uint step_3_strength = (step_3_marked) ? contact_length_root : march_strength;
                            precise bool step_3_ranged = 0xffffffffu == march_mode;
                            if (step_3_ranged) {
                                precise float step_3_reach = (march_bias + 1.0f);
                                step_3_light = 0x3f800000u;
                                precise bool step_3_near = (step_3_reach
                                    - step_3_ray_depth) < legacy(asfloat(((step_3_marked)
                                    ? march_far : contact_default_b)), (step_3_reach - asfloat(step_3_scene_depth)));
                                if (step_3_near) {
                                    precise bool step_3_in_front = asfloat(step_3_scene_depth) < step_3_ray_depth;
                                    step_3_light = asuint(fused(((step_3_in_front) ? 0.0f : -1.0f),
                                        asfloat(step_3_strength), 1.0f));
                                }
                            }
                            if (!step_3_ranged) {
                                precise bool step_3_inside = abs((fused(march_span, step_3_stride_fraction,
                                    step_3_ray_depth) - asfloat(step_3_scene_depth))) < legacy(march_span,
                                    step_3_stride_fraction);
                                step_3_light = (step_3_inside)
                                    ? asuint((1.0f - asfloat(step_3_strength))) : 0x3f800000u;
                            }
                            precise float step_4_u = (step_3_u + step_3_stride_u);
                            precise float step_4_v = (step_3_v + step_3_stride_v);
                            precise float step_4_stride_u = legacy(step_3_stride_u, asfloat(march_growth));
                            precise float step_4_stride_v = legacy(step_3_stride_v, asfloat(march_growth));
                            precise float step_4_depth = (step_3_depth + step_3_stride_depth);
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(step_4_stride_u,
                                    asfloat(noise), step_4_u), fused(step_4_stride_v, asfloat(noise), step_4_v))),
                                    0.0f);
                                step_4_sample = asuint(texel.x);
                            }
                            precise bool march_option_bit_4_clear = 0x0u == (0x10u & march_options);
                            precise float step_4_stride_depth = legacy(step_3_stride_depth, asfloat(march_growth));
                            precise float step_4_stride_fraction = legacy(step_3_stride_fraction,
                                asfloat(march_growth));
                            precise bool step_4_marked = 0.0f > asfloat(step_4_sample);
                            uint step_4_scene_depth = 0x7fffffffu & step_4_sample;
                            precise float step_4_ray_depth = fused(step_4_stride_depth, asfloat(noise), step_4_depth);
                            uint step_4_strength = (step_4_marked)
                                ? contact_length_root : asuint(legacy(((march_option_bit_4_clear
                                || step_4_marked) ? 1.0f : 0.0f), asfloat(march_strength)));
                            precise bool step_4_ranged = 0xffffffffu == march_mode;
                            if (step_4_ranged) {
                                precise float step_4_reach = (march_bias + 1.0f);
                                step_4_light = 0x3f800000u;
                                precise bool step_4_near = (step_4_reach
                                    - step_4_ray_depth) < legacy(asfloat(((step_4_marked)
                                    ? march_far : contact_default_b)), (step_4_reach - asfloat(step_4_scene_depth)));
                                if (step_4_near) {
                                    precise bool step_4_in_front = asfloat(step_4_scene_depth) < step_4_ray_depth;
                                    step_4_light = asuint(fused(asfloat(step_4_strength),
                                        ((step_4_in_front) ? 0.0f : -1.0f), 1.0f));
                                }
                            }
                            if (!step_4_ranged) {
                                precise bool step_4_inside = abs((fused(march_span, step_4_stride_fraction,
                                    step_4_ray_depth) - asfloat(step_4_scene_depth))) < legacy(march_span,
                                    step_4_stride_fraction);
                                step_4_light = (step_4_inside)
                                    ? asuint((1.0f - asfloat(step_4_strength))) : 0x3f800000u;
                            }
                            precise float step_5_u = (step_4_u + step_4_stride_u);
                            precise float step_5_v = (step_4_v + step_4_stride_v);
                            precise float step_5_stride_u = legacy(step_4_stride_u, asfloat(march_growth));
                            precise float step_5_stride_v = legacy(step_4_stride_v, asfloat(march_growth));
                            precise float step_5_depth = (step_4_depth + step_4_stride_depth);
                            precise float step_5_stride_depth = legacy(step_4_stride_depth, asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(step_5_stride_u,
                                    asfloat(noise), step_5_u), fused(step_5_stride_v, asfloat(noise), step_5_v))),
                                    0.0f);
                                step_5_sample = asuint(texel.x);
                            }
                            precise float step_5_stride_fraction = legacy(step_4_stride_fraction,
                                asfloat(march_growth));
                            precise float step_5_ray_depth = fused(step_5_stride_depth, asfloat(noise), step_5_depth);
                            precise bool step_5_marked = 0.0f > asfloat(step_5_sample);
                            uint step_5_scene_depth = 0x7fffffffu & step_5_sample;
                            uint step_5_strength = (step_5_marked)
                                ? contact_length_root : asuint(legacy(((march_option_bit_4_clear
                                || step_5_marked) ? 1.0f : 0.0f), asfloat(march_strength)));
                            precise bool step_5_ranged = 0xffffffffu == march_mode;
                            if (step_5_ranged) {
                                precise float step_5_reach = (march_bias + 1.0f);
                                step_5_light = 0x3f800000u;
                                precise bool step_5_near = (step_5_reach
                                    - step_5_ray_depth) < legacy(asfloat(((step_5_marked)
                                    ? march_far : contact_default_b)), (step_5_reach - asfloat(step_5_scene_depth)));
                                if (step_5_near) {
                                    precise bool step_5_in_front = asfloat(step_5_scene_depth) < step_5_ray_depth;
                                    step_5_light = asuint(fused(asfloat(step_5_strength),
                                        ((step_5_in_front) ? 0.0f : -1.0f), 1.0f));
                                }
                            }
                            if (!step_5_ranged) {
                                precise bool step_5_inside = abs((fused(march_span, step_5_stride_fraction,
                                    step_5_ray_depth) - asfloat(step_5_scene_depth))) < legacy(march_span,
                                    step_5_stride_fraction);
                                step_5_light = (step_5_inside)
                                    ? asuint((1.0f - asfloat(step_5_strength))) : 0x3f800000u;
                            }
                            precise float step_6_u = (step_5_u + step_5_stride_u);
                            precise float step_6_v = (step_5_v + step_5_stride_v);
                            precise float step_6_stride_u = legacy(step_5_stride_u, asfloat(march_growth));
                            precise float step_6_stride_v = legacy(step_5_stride_v, asfloat(march_growth));
                            precise float step_6_depth = (step_5_depth + step_5_stride_depth);
                            precise float step_6_stride_depth = legacy(step_5_stride_depth, asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(step_6_stride_u,
                                    asfloat(noise), step_6_u), fused(step_6_stride_v, asfloat(noise), step_6_v))),
                                    0.0f);
                                step_6_sample = asuint(texel.x);
                            }
                            precise float step_6_stride_fraction = legacy(step_5_stride_fraction,
                                asfloat(march_growth));
                            precise bool step_6_marked = 0.0f > asfloat(step_6_sample);
                            uint step_6_scene_depth = 0x7fffffffu & step_6_sample;
                            precise float step_6_ray_depth = fused(step_6_stride_depth, asfloat(noise), step_6_depth);
                            uint step_6_strength = (step_6_marked)
                                ? contact_length_root : asuint(legacy(((march_option_bit_4_clear
                                || step_6_marked) ? 1.0f : 0.0f), asfloat(march_strength)));
                            precise bool step_6_ranged = 0xffffffffu == march_mode;
                            if (step_6_ranged) {
                                precise float step_6_reach = (march_bias + 1.0f);
                                step_6_light = 0x3f800000u;
                                precise bool step_6_near = (step_6_reach
                                    - step_6_ray_depth) < legacy(asfloat(((step_6_marked)
                                    ? march_far : contact_default_b)), (step_6_reach - asfloat(step_6_scene_depth)));
                                if (step_6_near) {
                                    precise bool step_6_in_front = asfloat(step_6_scene_depth) < step_6_ray_depth;
                                    step_6_light = asuint(fused(asfloat(step_6_strength),
                                        ((step_6_in_front) ? 0.0f : -1.0f), 1.0f));
                                }
                            }
                            if (!step_6_ranged) {
                                precise bool step_6_inside = abs((fused(march_span, step_6_stride_fraction,
                                    step_6_ray_depth) - asfloat(step_6_scene_depth))) < legacy(march_span,
                                    step_6_stride_fraction);
                                step_6_light = (step_6_inside)
                                    ? asuint((1.0f - asfloat(step_6_strength))) : 0x3f800000u;
                            }
                            precise float step_7_u = (step_6_u + step_6_stride_u);
                            precise float step_7_v = (step_6_v + step_6_stride_v);
                            precise float step_7_stride_u = legacy(step_6_stride_u, asfloat(march_growth));
                            precise float step_7_stride_v = legacy(step_6_stride_v, asfloat(march_growth));
                            precise float step_7_depth = (step_6_depth + step_6_stride_depth);
                            precise float step_7_stride_depth = legacy(step_6_stride_depth, asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(step_7_stride_u,
                                    asfloat(noise), step_7_u), fused(step_7_stride_v, asfloat(noise), step_7_v))),
                                    0.0f);
                                step_7_sample = asuint(texel.x);
                            }
                            precise float step_7_stride_fraction = legacy(step_6_stride_fraction,
                                asfloat(march_growth));
                            precise bool step_7_marked = 0.0f > asfloat(step_7_sample);
                            uint step_7_scene_depth = 0x7fffffffu & step_7_sample;
                            precise float step_7_ray_depth = fused(step_7_stride_depth, asfloat(noise), step_7_depth);
                            uint step_7_strength = (step_7_marked)
                                ? contact_length_root : asuint(legacy(((march_option_bit_4_clear
                                || step_7_marked) ? 1.0f : 0.0f), asfloat(march_strength)));
                            precise bool step_7_ranged = 0xffffffffu == march_mode;
                            if (step_7_ranged) {
                                precise float step_7_reach = (march_bias + 1.0f);
                                step_7_light = 0x3f800000u;
                                precise bool step_7_near = (step_7_reach
                                    - step_7_ray_depth) < legacy(asfloat(((step_7_marked)
                                    ? march_far : contact_default_b)), (step_7_reach - asfloat(step_7_scene_depth)));
                                if (step_7_near) {
                                    precise bool step_7_in_front = asfloat(step_7_scene_depth) < step_7_ray_depth;
                                    step_7_light = asuint(fused(asfloat(step_7_strength),
                                        ((step_7_in_front) ? 0.0f : -1.0f), 1.0f));
                                }
                            }
                            if (!step_7_ranged) {
                                precise bool step_7_inside = abs((fused(march_span, step_7_stride_fraction,
                                    step_7_ray_depth) - asfloat(step_7_scene_depth))) < legacy(march_span,
                                    step_7_stride_fraction);
                                step_7_light = (step_7_inside)
                                    ? asuint((1.0f - asfloat(step_7_strength))) : 0x3f800000u;
                            }
                            precise float step_8_u = (step_7_u + step_7_stride_u);
                            precise float step_8_v = (step_7_v + step_7_stride_v);
                            precise float step_8_stride_u = legacy(step_7_stride_u, asfloat(march_growth));
                            precise float step_8_stride_v = legacy(step_7_stride_v, asfloat(march_growth));
                            precise float step_8_depth = (step_7_depth + step_7_stride_depth);
                            precise float step_8_stride_depth = legacy(step_7_stride_depth, asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(step_8_stride_u,
                                    asfloat(noise), step_8_u), fused(step_8_stride_v, asfloat(noise), step_8_v))),
                                    0.0f);
                                step_8_sample = asuint(texel.x);
                            }
                            precise float step_8_stride_fraction = legacy(step_7_stride_fraction,
                                asfloat(march_growth));
                            precise bool step_8_marked = 0.0f > asfloat(step_8_sample);
                            uint step_8_scene_depth = 0x7fffffffu & step_8_sample;
                            precise float step_8_ray_depth = fused(step_8_stride_depth, asfloat(noise), step_8_depth);
                            uint step_8_strength = (step_8_marked)
                                ? contact_length_root : asuint(legacy(((march_option_bit_4_clear
                                || step_8_marked) ? 1.0f : 0.0f), asfloat(march_strength)));
                            precise bool step_8_ranged = 0xffffffffu == march_mode;
                            if (step_8_ranged) {
                                precise float step_8_reach = (march_bias + 1.0f);
                                step_8_light = 0x3f800000u;
                                precise bool step_8_near = (step_8_reach
                                    - step_8_ray_depth) < legacy(asfloat(((step_8_marked)
                                    ? march_far : contact_default_b)), (step_8_reach - asfloat(step_8_scene_depth)));
                                if (step_8_near) {
                                    precise bool step_8_in_front = asfloat(step_8_scene_depth) < step_8_ray_depth;
                                    step_8_light = asuint(fused(asfloat(step_8_strength),
                                        ((step_8_in_front) ? 0.0f : -1.0f), 1.0f));
                                }
                            }
                            if (!step_8_ranged) {
                                precise bool step_8_inside = abs((fused(march_span, step_8_stride_fraction,
                                    step_8_ray_depth) - asfloat(step_8_scene_depth))) < legacy(march_span,
                                    step_8_stride_fraction);
                                step_8_light = (step_8_inside)
                                    ? asuint((1.0f - asfloat(step_8_strength))) : 0x3f800000u;
                            }
                            precise float step_9_v = (step_8_v + step_8_stride_v);
                            precise float step_9_stride_v = legacy(step_8_stride_v, asfloat(march_growth));
                            precise float step_9_u = (step_8_u + step_8_stride_u);
                            precise float step_9_stride_u = legacy(step_8_stride_u, asfloat(march_growth));
                            precise float step_9_stride_fraction = legacy(step_8_stride_fraction,
                                asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(step_9_stride_u,
                                    asfloat(noise), step_9_u), fused(step_9_stride_v, asfloat(noise), step_9_v))),
                                    0.0f);
                                step_9_sample = asuint(texel.x);
                            }
                            precise float step_9_depth = (step_8_depth + step_8_stride_depth);
                            precise float step_9_stride_depth = legacy(step_8_stride_depth, asfloat(march_growth));
                            precise float step_9_ray_depth = fused(step_9_stride_depth, asfloat(noise), step_9_depth);
                            precise bool step_9_marked = 0.0f > asfloat(step_9_sample);
                            uint step_9_scene_depth = 0x7fffffffu & step_9_sample;
                            uint step_9_strength = (step_9_marked)
                                ? contact_length_root : asuint(legacy(((march_option_bit_4_clear
                                || step_9_marked) ? 1.0f : 0.0f), asfloat(march_strength)));
                            precise bool step_9_ranged = 0xffffffffu == march_mode;
                            if (step_9_ranged) {
                                precise float step_9_reach = (march_bias + 1.0f);
                                step_9_light = 0x3f800000u;
                                precise bool step_9_near = (step_9_reach
                                    - step_9_ray_depth) < legacy(asfloat(((step_9_marked)
                                    ? march_far : contact_default_b)), (step_9_reach - asfloat(step_9_scene_depth)));
                                if (step_9_near) {
                                    precise bool step_9_in_front = asfloat(step_9_scene_depth) < step_9_ray_depth;
                                    step_9_light = asuint(fused(asfloat(step_9_strength),
                                        ((step_9_in_front) ? 0.0f : -1.0f), 1.0f));
                                }
                            }
                            if (!step_9_ranged) {
                                precise bool step_9_inside = abs((fused(march_span, step_9_stride_fraction,
                                    step_9_ray_depth) - asfloat(step_9_scene_depth))) < legacy(march_span,
                                    step_9_stride_fraction);
                                step_9_light = (step_9_inside)
                                    ? asuint((1.0f - asfloat(step_9_strength))) : 0x3f800000u;
                            }
                            precise float step_10_u = (step_9_u + step_9_stride_u);
                            precise float step_10_v = (step_9_v + step_9_stride_v);
                            precise float step_10_stride_v = legacy(step_9_stride_v, asfloat(march_growth));
                            precise float step_10_stride_u = legacy(step_9_stride_u, asfloat(march_growth));
                            precise float step_10_depth = (step_9_depth + step_9_stride_depth);
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(step_10_stride_u,
                                    asfloat(noise), step_10_u), fused(step_10_stride_v, asfloat(noise),
                                    step_10_v))), 0.0f);
                                step_10_sample = asuint(texel.x);
                            }
                            precise float step_10_stride_depth = legacy(step_9_stride_depth, asfloat(march_growth));
                            precise float step_10_ray_depth = fused(step_10_stride_depth, asfloat(noise),
                                step_10_depth);
                            precise bool step_10_marked = 0.0f > asfloat(step_10_sample);
                            precise float step_10_stride_fraction = legacy(step_9_stride_fraction,
                                asfloat(march_growth));
                            uint step_10_scene_depth = 0x7fffffffu & step_10_sample;
                            uint step_10_strength = (step_10_marked)
                                ? contact_length_root : asuint(legacy(((march_option_bit_4_clear
                                || step_10_marked) ? 1.0f : 0.0f), asfloat(march_strength)));
                            precise bool step_10_ranged = 0xffffffffu == march_mode;
                            if (step_10_ranged) {
                                precise float step_10_reach = (march_bias + 1.0f);
                                step_10_light = 0x3f800000u;
                                precise bool step_10_near = (step_10_reach
                                    - step_10_ray_depth) < legacy(asfloat(((step_10_marked)
                                    ? march_far : contact_default_b)),
                                    (step_10_reach - asfloat(step_10_scene_depth)));
                                if (step_10_near) {
                                    precise bool step_10_in_front = asfloat(step_10_scene_depth) < step_10_ray_depth;
                                    step_10_light = asuint(fused(asfloat(step_10_strength),
                                        ((step_10_in_front) ? 0.0f : -1.0f), 1.0f));
                                }
                            }
                            if (!step_10_ranged) {
                                precise bool step_10_inside = abs((fused(march_span, step_10_stride_fraction,
                                    step_10_ray_depth) - asfloat(step_10_scene_depth))) < legacy(march_span,
                                    step_10_stride_fraction);
                                step_10_light = (step_10_inside)
                                    ? asuint((1.0f - asfloat(step_10_strength))) : 0x3f800000u;
                            }
                            precise float march_growth_noise = legacy(asfloat(march_growth), asfloat(noise));
                            precise float step_11_ray_depth = (fused(march_growth_noise, step_10_stride_depth,
                                step_10_stride_depth) + step_10_depth);
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2((fused(march_growth_noise,
                                    step_10_stride_u, step_10_stride_u) + step_10_u), (fused(march_growth_noise,
                                    step_10_stride_v, step_10_stride_v) + step_10_v))), 0.0f);
                                step_11_sample = asuint(texel.x);
                            }
                            precise bool step_11_marked = 0.0f > asfloat(step_11_sample);
                            uint step_11_scene_depth = 0x7fffffffu & step_11_sample;
                            uint step_11_strength = (step_11_marked)
                                ? contact_length_root : asuint(legacy(((march_option_bit_4_clear
                                || step_11_marked) ? 1.0f : 0.0f), asfloat(march_strength)));
                            precise bool step_11_ranged = 0xffffffffu == march_mode;
                            if (step_11_ranged) {
                                precise float step_11_reach = (march_bias + 1.0f);
                                step_11_light = 0x3f800000u;
                                precise bool step_11_near = (step_11_reach
                                    - step_11_ray_depth) < legacy(asfloat(((step_11_marked)
                                    ? march_far : contact_default_b)),
                                    (step_11_reach - asfloat(step_11_scene_depth)));
                                if (step_11_near) {
                                    precise bool step_11_in_front = asfloat(step_11_scene_depth) < step_11_ray_depth;
                                    step_11_light = asuint(fused(asfloat(step_11_strength),
                                        ((step_11_in_front) ? 0.0f : -1.0f), 1.0f));
                                }
                            }
                            if (!step_11_ranged) {
                                precise float step_11_stride_fraction = legacy(step_10_stride_fraction,
                                    asfloat(march_growth));
                                precise bool step_11_inside = abs((fused(march_span, step_11_stride_fraction,
                                    step_11_ray_depth) - asfloat(step_11_scene_depth))) < legacy(march_span,
                                    step_11_stride_fraction);
                                step_11_light = (step_11_inside)
                                    ? asuint((1.0f - asfloat(step_11_strength))) : 0x3f800000u;
                            }
                            march_light = legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(legacy(asfloat(step_1_light), asfloat(step_0_light)), asfloat(step_2_light)), asfloat(step_3_light)), asfloat(step_4_light)), asfloat(step_5_light)), asfloat(step_6_light)), asfloat(step_7_light)), asfloat(step_8_light)), asfloat(step_9_light)), asfloat(step_10_light)), asfloat(step_11_light));
                        }
                        if (!march_at_once) {
                            precise bool split_0_ranged = 0xffffffffu == march_mode;
                            if (split_0_ranged) {
                                precise float split_0_reach = (march_bias + 1.0f);
                                split_0_light = 0x3f800000u;
                                precise bool split_0_near = (split_0_reach
                                    - step_0_ray_depth) < legacy(asfloat(((step_0_marked)
                                    ? march_far : contact_default_b)), (split_0_reach - asfloat(step_0_scene_depth)));
                                if (split_0_near) {
                                    precise bool split_0_in_front = asfloat(step_0_scene_depth) < step_0_ray_depth;
                                    split_0_light = asuint(fused(((split_0_in_front) ? 0.0f : -1.0f),
                                        asfloat(step_0_strength), 1.0f));
                                }
                            }
                            if (!split_0_ranged) {
                                precise bool split_0_inside = abs((fused(march_span, step_0_stride_fraction,
                                    step_0_ray_depth) - asfloat(step_0_scene_depth))) < legacy(march_span,
                                    step_0_stride_fraction);
                                split_0_light = (split_0_inside)
                                    ? asuint((1.0f - asfloat(step_0_strength))) : 0x3f800000u;
                            }
                            precise float split_1_u = (step_0_u + step_0_stride_u);
                            precise float split_1_stride_u = legacy(step_0_stride_u, asfloat(march_growth));
                            precise float split_1_v = (step_0_v + step_0_stride_v);
                            precise float split_1_stride_v = legacy(step_0_stride_v, asfloat(march_growth));
                            precise float split_1_depth = (step_0_depth + step_0_stride_depth);
                            precise float split_1_stride_depth = legacy(step_0_stride_depth, asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(split_1_stride_u,
                                    asfloat(noise), split_1_u), fused(split_1_stride_v, asfloat(noise),
                                    split_1_v))), 0.0f);
                                split_1_sample = asuint(texel.x);
                            }
                            precise float split_1_stride_fraction = legacy(step_0_stride_fraction,
                                asfloat(march_growth));
                            precise float split_1_ray_depth = fused(split_1_stride_depth, asfloat(noise),
                                split_1_depth);
                            precise bool split_1_marked = 0.0f > asfloat(split_1_sample);
                            uint split_1_scene_depth = 0x7fffffffu & split_1_sample;
                            uint split_1_strength = (split_1_marked) ? contact_length_root : march_strength;
                            precise bool split_1_ranged = 0xffffffffu == march_mode;
                            if (split_1_ranged) {
                                precise float split_1_reach = (march_bias + 1.0f);
                                split_1_light = 0x3f800000u;
                                precise bool split_1_near = (split_1_reach
                                    - split_1_ray_depth) < legacy(asfloat(((split_1_marked)
                                    ? march_far : contact_default_b)),
                                    (split_1_reach - asfloat(split_1_scene_depth)));
                                if (split_1_near) {
                                    precise bool split_1_in_front = asfloat(split_1_scene_depth) < split_1_ray_depth;
                                    split_1_light = asuint(fused(((split_1_in_front) ? 0.0f : -1.0f),
                                        asfloat(split_1_strength), 1.0f));
                                }
                            }
                            if (!split_1_ranged) {
                                precise bool split_1_inside = abs((fused(march_span, split_1_stride_fraction,
                                    split_1_ray_depth) - asfloat(split_1_scene_depth))) < legacy(march_span,
                                    split_1_stride_fraction);
                                split_1_light = (split_1_inside)
                                    ? asuint((1.0f - asfloat(split_1_strength))) : 0x3f800000u;
                            }
                            precise float split_2_u = (split_1_u + split_1_stride_u);
                            precise float split_2_v = (split_1_v + split_1_stride_v);
                            precise float split_2_stride_u = legacy(split_1_stride_u, asfloat(march_growth));
                            precise float split_2_stride_v = legacy(split_1_stride_v, asfloat(march_growth));
                            precise float split_2_stride_depth = legacy(split_1_stride_depth, asfloat(march_growth));
                            precise float split_2_stride_fraction = legacy(split_1_stride_fraction,
                                asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(split_2_stride_u,
                                    asfloat(noise), split_2_u), fused(split_2_stride_v, asfloat(noise),
                                    split_2_v))), 0.0f);
                                split_2_sample = asuint(texel.x);
                            }
                            precise float split_2_depth = (split_1_depth + split_1_stride_depth);
                            precise float split_2_ray_depth = fused(split_2_stride_depth, asfloat(noise),
                                split_2_depth);
                            precise bool split_2_marked = 0.0f > asfloat(split_2_sample);
                            uint split_2_scene_depth = 0x7fffffffu & split_2_sample;
                            uint split_2_strength = (split_2_marked) ? contact_length_root : march_strength;
                            precise bool split_2_ranged = 0xffffffffu == march_mode;
                            if (split_2_ranged) {
                                precise float split_2_reach = (march_bias + 1.0f);
                                split_2_light = 0x3f800000u;
                                precise bool split_2_near = (split_2_reach
                                    - split_2_ray_depth) < legacy(asfloat(((split_2_marked)
                                    ? march_far : contact_default_b)),
                                    (split_2_reach - asfloat(split_2_scene_depth)));
                                if (split_2_near) {
                                    precise bool split_2_in_front = asfloat(split_2_scene_depth) < split_2_ray_depth;
                                    split_2_light = asuint(fused(((split_2_in_front) ? 0.0f : -1.0f),
                                        asfloat(split_2_strength), 1.0f));
                                }
                            }
                            if (!split_2_ranged) {
                                precise bool split_2_inside = abs((fused(march_span, split_2_stride_fraction,
                                    split_2_ray_depth) - asfloat(split_2_scene_depth))) < legacy(march_span,
                                    split_2_stride_fraction);
                                split_2_light = (split_2_inside)
                                    ? asuint((1.0f - asfloat(split_2_strength))) : 0x3f800000u;
                            }
                            precise float split_3_u = (split_2_u + split_2_stride_u);
                            precise float split_3_v = (split_2_v + split_2_stride_v);
                            split_3_stride_u = legacy(split_2_stride_u, asfloat(march_growth));
                            split_3_stride_v = legacy(split_2_stride_v, asfloat(march_growth));
                            split_3_stride_fraction = legacy(split_2_stride_fraction, asfloat(march_growth));
                            {
                                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                                    nudged(word_texture(march_texture), float2(fused(split_3_stride_u,
                                    asfloat(noise), split_3_u), fused(split_3_stride_v, asfloat(noise),
                                    split_3_v))), 0.0f);
                                split_3_sample = asuint(texel.x);
                            }
                            split_3_depth = (split_2_depth + split_2_stride_depth);
                            split_3_stride_depth = legacy(split_2_stride_depth, asfloat(march_growth));
                            precise float split_3_ray_depth = fused(split_3_stride_depth, asfloat(noise),
                                split_3_depth);
                            precise bool split_3_marked = 0.0f > asfloat(split_3_sample);
                            uint split_3_scene_depth = 0x7fffffffu & split_3_sample;
                            uint split_3_strength = (split_3_marked) ? contact_length_root : march_strength;
                            precise bool split_3_ranged = 0xffffffffu == march_mode;
                            if (split_3_ranged) {
                                precise float split_3_reach = (march_bias + 1.0f);
                                split_3_light = 0x3f800000u;
                                precise bool split_3_near = (split_3_reach
                                    - split_3_ray_depth) < legacy(asfloat(((split_3_marked)
                                    ? march_far : contact_default_b)),
                                    (split_3_reach - asfloat(split_3_scene_depth)));
                                if (split_3_near) {
                                    precise bool split_3_in_front = asfloat(split_3_scene_depth) < split_3_ray_depth;
                                    split_3_light = asuint(fused(((split_3_in_front) ? 0.0f : -1.0f),
                                        asfloat(split_3_strength), 1.0f));
                                }
                            }
                            if (!split_3_ranged) {
                                precise bool split_3_inside = abs((fused(march_span, split_3_stride_fraction,
                                    split_3_ray_depth) - asfloat(split_3_scene_depth))) < legacy(march_span,
                                    split_3_stride_fraction);
                                split_3_light = (split_3_inside)
                                    ? asuint((1.0f - asfloat(split_3_strength))) : 0x3f800000u;
                            }
                            split_4_u = (split_3_u + split_3_stride_u);
                            split_4_v = (split_3_v + split_3_stride_v);
                            {
                                float4 texel = texture_at(depth_texture).SampleLevel(point_border,
                                    nudged(texture_at(depth_texture), float2(fused((legacy(contact_end_u,
                                    contact_end_w_reciprocal) - split_4_u), asfloat(noise), split_4_u),
                                    fused((legacy(contact_end_v, contact_end_w_reciprocal) - split_4_v),
                                    asfloat(noise), split_4_v))), 0.0f);
                                split_end_sample = texel.x;
                            }
                            split_end_marked = 0.0f > split_end_sample;
                            march_light = legacy(legacy(legacy(asfloat(split_1_light), asfloat(split_0_light)),
                                asfloat(split_2_light)), asfloat(split_3_light));
                        }
                    }
                }
            }
        }
    }
    if (inside_x && (inside_y && (shaded_kind && ((!tested_for_facing || faces_sun)
        && ((shadow_with_clouds_visible && ((shadow_visible_after ? (!march_at_once
        && split_end_marked) : (contact_light_visible && (!march_at_once
        && split_end_marked)))))))))) wave_flags[(tested_for_facing ? 0u : 1u) * 4u + (gi >> 6u)] = 1u;
    GroupMemoryBarrierWithGroupSync();
    bool wave_takes_more = wave_flags[(tested_for_facing ? 0u : 1u) * 4u + (gi >> 6u)] != 0u;
    if (inside_x && (inside_y && (shaded_kind && ((!tested_for_facing || faces_sun)
        && ((shadow_with_clouds_visible && ((shadow_visible_after ? !march_at_once : (contact_light_visible
        && !march_at_once))))))))) {
        if (wave_takes_more) {
            precise float split_4_stride_u = (asfloat(march_growth) * split_3_stride_u);
            precise float split_4_stride_v = (asfloat(march_growth) * split_3_stride_v);
            precise float split_4_depth = (split_3_depth + split_3_stride_depth);
            precise float split_4_stride_depth = (asfloat(march_growth) * split_3_stride_depth);
            precise float split_4_stride_fraction = (asfloat(march_growth) * split_3_stride_fraction);
            {
                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                    nudged(word_texture(march_texture), float2(fused(split_4_stride_u, asfloat(noise), split_4_u),
                    fused(split_4_stride_v, asfloat(noise), split_4_v))), 0.0f);
                split_4_sample = asuint(texel.x);
            }
            precise bool split_4_marked = 0.0f > asfloat(split_4_sample);
            uint split_4_scene_depth = 0x7fffffffu & split_4_sample;
            precise float split_4_ray_depth = fused(split_4_stride_depth, asfloat(noise), split_4_depth);
            uint split_4_strength = (split_4_marked) ? contact_length_root : asuint(legacy(((split_4_marked)
                ? 1.0f : 0.0f), asfloat(march_strength)));
            precise bool split_4_ranged = 0xffffffffu == march_mode;
            if (split_4_ranged) {
                precise float split_4_reach = (march_bias + 1.0f);
                split_4_light = 0x3f800000u;
                precise bool split_4_near = (split_4_reach - split_4_ray_depth) < legacy(asfloat(((split_4_marked)
                    ? march_far : contact_default_b)), (split_4_reach - asfloat(split_4_scene_depth)));
                if (split_4_near) {
                    precise bool split_4_in_front = asfloat(split_4_scene_depth) < split_4_ray_depth;
                    split_4_light = asuint(fused(asfloat(split_4_strength), ((split_4_in_front) ? 0.0f : -1.0f),
                        1.0f));
                }
            }
            if (!split_4_ranged) {
                precise bool split_4_inside = abs((fused(split_4_stride_fraction, march_span,
                    split_4_ray_depth) - asfloat(split_4_scene_depth))) < legacy(split_4_stride_fraction, march_span);
                split_4_light = (split_4_inside) ? asuint((1.0f - asfloat(split_4_strength))) : 0x3f800000u;
            }
            precise float split_5_u = (split_4_u + split_4_stride_u);
            precise float split_5_stride_u = (asfloat(march_growth) * split_4_stride_u);
            precise float split_5_v = (split_4_v + split_4_stride_v);
            precise float split_5_stride_v = (asfloat(march_growth) * split_4_stride_v);
            precise float split_5_depth = (split_4_depth + split_4_stride_depth);
            precise float split_5_stride_depth = (asfloat(march_growth) * split_4_stride_depth);
            precise float split_light_to_4 = legacy(asfloat(split_4_light), march_light);
            {
                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                    nudged(word_texture(march_texture), float2(fused(split_5_stride_u, asfloat(noise), split_5_u),
                    fused(split_5_stride_v, asfloat(noise), split_5_v))), 0.0f);
                split_5_sample = asuint(texel.x);
            }
            precise float split_5_stride_fraction = (asfloat(march_growth) * split_4_stride_fraction);
            precise float split_5_ray_depth = fused(split_5_stride_depth, asfloat(noise), split_5_depth);
            precise bool split_5_marked = 0.0f > asfloat(split_5_sample);
            uint split_5_scene_depth = 0x7fffffffu & split_5_sample;
            uint split_5_strength = (split_5_marked) ? contact_length_root : asuint(legacy(((split_5_marked)
                ? 1.0f : 0.0f), asfloat(march_strength)));
            precise bool split_5_ranged = 0xffffffffu == march_mode;
            if (split_5_ranged) {
                precise float split_5_reach = (march_bias + 1.0f);
                split_5_light = 0x3f800000u;
                precise bool split_5_near = (split_5_reach - split_5_ray_depth) < legacy(asfloat(((split_5_marked)
                    ? march_far : contact_default_b)), (split_5_reach - asfloat(split_5_scene_depth)));
                if (split_5_near) {
                    precise bool split_5_in_front = asfloat(split_5_scene_depth) < split_5_ray_depth;
                    split_5_light = asuint(fused(asfloat(split_5_strength), ((split_5_in_front) ? 0.0f : -1.0f),
                        1.0f));
                }
            }
            if (!split_5_ranged) {
                precise bool split_5_inside = abs((fused(split_5_stride_fraction, march_span,
                    split_5_ray_depth) - asfloat(split_5_scene_depth))) < legacy(split_5_stride_fraction, march_span);
                split_5_light = (split_5_inside) ? asuint((1.0f - asfloat(split_5_strength))) : 0x3f800000u;
            }
            precise float split_6_u = (split_5_u + split_5_stride_u);
            precise float split_6_v = (split_5_v + split_5_stride_v);
            precise float split_6_stride_u = (asfloat(march_growth) * split_5_stride_u);
            precise float split_6_stride_v = (asfloat(march_growth) * split_5_stride_v);
            precise float split_6_depth = (split_5_depth + split_5_stride_depth);
            precise float split_6_stride_depth = (asfloat(march_growth) * split_5_stride_depth);
            {
                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                    nudged(word_texture(march_texture), float2(fused(split_6_stride_u, asfloat(noise), split_6_u),
                    fused(split_6_stride_v, asfloat(noise), split_6_v))), 0.0f);
                split_6_sample = asuint(texel.x);
            }
            precise float split_6_stride_fraction = (asfloat(march_growth) * split_5_stride_fraction);
            precise bool split_6_marked = 0.0f > asfloat(split_6_sample);
            uint split_6_scene_depth = 0x7fffffffu & split_6_sample;
            precise float split_6_ray_depth = fused(split_6_stride_depth, asfloat(noise), split_6_depth);
            uint split_6_strength = (split_6_marked) ? contact_length_root : asuint(legacy(((split_6_marked)
                ? 1.0f : 0.0f), asfloat(march_strength)));
            precise bool split_6_ranged = 0xffffffffu == march_mode;
            if (split_6_ranged) {
                precise float split_6_reach = (march_bias + 1.0f);
                split_6_light = 0x3f800000u;
                precise bool split_6_near = (split_6_reach - split_6_ray_depth) < legacy(asfloat(((split_6_marked)
                    ? march_far : contact_default_b)), (split_6_reach - asfloat(split_6_scene_depth)));
                if (split_6_near) {
                    precise bool split_6_in_front = asfloat(split_6_scene_depth) < split_6_ray_depth;
                    split_6_light = asuint(fused(asfloat(split_6_strength), ((split_6_in_front) ? 0.0f : -1.0f),
                        1.0f));
                }
            }
            if (!split_6_ranged) {
                precise bool split_6_inside = abs((fused(split_6_stride_fraction, march_span,
                    split_6_ray_depth) - asfloat(split_6_scene_depth))) < legacy(split_6_stride_fraction, march_span);
                split_6_light = (split_6_inside) ? asuint((1.0f - asfloat(split_6_strength))) : 0x3f800000u;
            }
            precise float split_7_u = (split_6_u + split_6_stride_u);
            precise float split_7_v = (split_6_v + split_6_stride_v);
            precise float split_7_stride_u = (asfloat(march_growth) * split_6_stride_u);
            precise float split_7_stride_v = (asfloat(march_growth) * split_6_stride_v);
            precise float split_7_depth = (split_6_depth + split_6_stride_depth);
            precise float split_7_stride_depth = (asfloat(march_growth) * split_6_stride_depth);
            {
                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                    nudged(word_texture(march_texture), float2(fused(split_7_stride_u, asfloat(noise), split_7_u),
                    fused(split_7_stride_v, asfloat(noise), split_7_v))), 0.0f);
                split_7_sample = asuint(texel.x);
            }
            precise float split_7_stride_fraction = (asfloat(march_growth) * split_6_stride_fraction);
            precise float split_7_ray_depth = fused(split_7_stride_depth, asfloat(noise), split_7_depth);
            precise bool split_7_marked = 0.0f > asfloat(split_7_sample);
            uint split_7_scene_depth = 0x7fffffffu & split_7_sample;
            uint split_7_strength = (split_7_marked) ? contact_length_root : asuint(legacy(((split_7_marked)
                ? 1.0f : 0.0f), asfloat(march_strength)));
            precise bool split_7_ranged = 0xffffffffu == march_mode;
            if (split_7_ranged) {
                precise float split_7_reach = (march_bias + 1.0f);
                split_7_light = 0x3f800000u;
                precise bool split_7_near = (split_7_reach - split_7_ray_depth) < legacy(asfloat(((split_7_marked)
                    ? march_far : contact_default_b)), (split_7_reach - asfloat(split_7_scene_depth)));
                if (split_7_near) {
                    precise bool split_7_in_front = asfloat(split_7_scene_depth) < split_7_ray_depth;
                    split_7_light = asuint(fused(asfloat(split_7_strength), ((split_7_in_front) ? 0.0f : -1.0f),
                        1.0f));
                }
            }
            if (!split_7_ranged) {
                precise bool split_7_inside = abs((fused(split_7_stride_fraction, march_span,
                    split_7_ray_depth) - asfloat(split_7_scene_depth))) < legacy(split_7_stride_fraction, march_span);
                split_7_light = (split_7_inside) ? asuint((1.0f - asfloat(split_7_strength))) : 0x3f800000u;
            }
            precise float split_8_u = (split_7_u + split_7_stride_u);
            precise float split_8_v = (split_7_v + split_7_stride_v);
            precise float split_8_stride_u = (asfloat(march_growth) * split_7_stride_u);
            precise float split_8_stride_v = (asfloat(march_growth) * split_7_stride_v);
            precise float split_8_depth = (split_7_depth + split_7_stride_depth);
            precise float split_8_stride_depth = (asfloat(march_growth) * split_7_stride_depth);
            {
                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                    nudged(word_texture(march_texture), float2(fused(split_8_stride_u, asfloat(noise), split_8_u),
                    fused(split_8_stride_v, asfloat(noise), split_8_v))), 0.0f);
                split_8_sample = asuint(texel.x);
            }
            precise float split_8_stride_fraction = (asfloat(march_growth) * split_7_stride_fraction);
            precise bool split_8_marked = 0.0f > asfloat(split_8_sample);
            uint split_8_scene_depth = 0x7fffffffu & split_8_sample;
            precise float split_8_ray_depth = fused(split_8_stride_depth, asfloat(noise), split_8_depth);
            uint split_8_strength = (split_8_marked) ? contact_length_root : asuint(legacy(((split_8_marked)
                ? 1.0f : 0.0f), asfloat(march_strength)));
            precise bool split_8_ranged = 0xffffffffu == march_mode;
            if (split_8_ranged) {
                precise float split_8_reach = (march_bias + 1.0f);
                split_8_light = 0x3f800000u;
                precise bool split_8_near = (split_8_reach - split_8_ray_depth) < legacy(asfloat(((split_8_marked)
                    ? march_far : contact_default_b)), (split_8_reach - asfloat(split_8_scene_depth)));
                if (split_8_near) {
                    precise bool split_8_in_front = asfloat(split_8_scene_depth) < split_8_ray_depth;
                    split_8_light = asuint(fused(asfloat(split_8_strength), ((split_8_in_front) ? 0.0f : -1.0f),
                        1.0f));
                }
            }
            if (!split_8_ranged) {
                precise bool split_8_inside = abs((fused(split_8_stride_fraction, march_span,
                    split_8_ray_depth) - asfloat(split_8_scene_depth))) < legacy(split_8_stride_fraction, march_span);
                split_8_light = (split_8_inside) ? asuint((1.0f - asfloat(split_8_strength))) : 0x3f800000u;
            }
            precise float split_9_u = (split_8_u + split_8_stride_u);
            precise float split_9_v = (split_8_v + split_8_stride_v);
            precise float split_9_stride_u = (asfloat(march_growth) * split_8_stride_u);
            precise float split_9_stride_v = (asfloat(march_growth) * split_8_stride_v);
            precise float split_9_depth = (split_8_depth + split_8_stride_depth);
            precise float split_9_stride_depth = (asfloat(march_growth) * split_8_stride_depth);
            {
                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                    nudged(word_texture(march_texture), float2(fused(split_9_stride_u, asfloat(noise), split_9_u),
                    fused(split_9_stride_v, asfloat(noise), split_9_v))), 0.0f);
                split_9_sample = asuint(texel.x);
            }
            precise float split_9_stride_fraction = (asfloat(march_growth) * split_8_stride_fraction);
            precise float split_9_ray_depth = fused(split_9_stride_depth, asfloat(noise), split_9_depth);
            precise bool split_9_marked = 0.0f > asfloat(split_9_sample);
            uint split_9_scene_depth = 0x7fffffffu & split_9_sample;
            uint split_9_strength = (split_9_marked) ? contact_length_root : asuint(legacy(((split_9_marked)
                ? 1.0f : 0.0f), asfloat(march_strength)));
            precise bool split_9_ranged = 0xffffffffu == march_mode;
            if (split_9_ranged) {
                precise float split_9_reach = (march_bias + 1.0f);
                split_9_light = 0x3f800000u;
                precise bool split_9_near = (split_9_reach - split_9_ray_depth) < legacy(asfloat(((split_9_marked)
                    ? march_far : contact_default_b)), (split_9_reach - asfloat(split_9_scene_depth)));
                if (split_9_near) {
                    precise bool split_9_in_front = asfloat(split_9_scene_depth) < split_9_ray_depth;
                    split_9_light = asuint(fused(asfloat(split_9_strength), ((split_9_in_front) ? 0.0f : -1.0f),
                        1.0f));
                }
            }
            if (!split_9_ranged) {
                precise bool split_9_inside = abs((fused(split_9_stride_fraction, march_span,
                    split_9_ray_depth) - asfloat(split_9_scene_depth))) < legacy(split_9_stride_fraction, march_span);
                split_9_light = (split_9_inside) ? asuint((1.0f - asfloat(split_9_strength))) : 0x3f800000u;
            }
            precise float split_10_u = (split_9_u + split_9_stride_u);
            precise float split_10_v = (split_9_v + split_9_stride_v);
            precise float split_10_stride_u = (asfloat(march_growth) * split_9_stride_u);
            precise float split_10_stride_v = (asfloat(march_growth) * split_9_stride_v);
            precise float split_10_depth = (split_9_depth + split_9_stride_depth);
            precise float split_10_stride_depth = (asfloat(march_growth) * split_9_stride_depth);
            {
                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                    nudged(word_texture(march_texture), float2(fused(split_10_stride_u, asfloat(noise), split_10_u),
                    fused(split_10_stride_v, asfloat(noise), split_10_v))), 0.0f);
                split_10_sample = asuint(texel.x);
            }
            precise bool split_10_marked = 0.0f > asfloat(split_10_sample);
            uint split_10_scene_depth = 0x7fffffffu & split_10_sample;
            precise float split_10_stride_fraction = (asfloat(march_growth) * split_9_stride_fraction);
            precise float split_10_ray_depth = fused(split_10_stride_depth, asfloat(noise), split_10_depth);
            uint split_10_strength = (split_10_marked) ? contact_length_root : asuint(legacy(((split_10_marked)
                ? 1.0f : 0.0f), asfloat(march_strength)));
            precise bool split_10_ranged = 0xffffffffu == march_mode;
            if (split_10_ranged) {
                precise float split_10_reach = (march_bias + 1.0f);
                split_10_light = 0x3f800000u;
                precise bool split_10_near = (split_10_reach
                    - split_10_ray_depth) < legacy(asfloat(((split_10_marked) ? march_far : contact_default_b)),
                    (split_10_reach - asfloat(split_10_scene_depth)));
                if (split_10_near) {
                    precise bool split_10_in_front = asfloat(split_10_scene_depth) < split_10_ray_depth;
                    split_10_light = asuint(fused(asfloat(split_10_strength), ((split_10_in_front) ? 0.0f : -1.0f),
                        1.0f));
                }
            }
            if (!split_10_ranged) {
                precise bool split_10_inside = abs((fused(split_10_stride_fraction, march_span,
                    split_10_ray_depth) - asfloat(split_10_scene_depth))) < legacy(split_10_stride_fraction,
                    march_span);
                split_10_light = (split_10_inside) ? asuint((1.0f - asfloat(split_10_strength))) : 0x3f800000u;
            }
            {
                float4 texel = word_texture(march_texture).SampleLevel(point_border,
                    nudged(word_texture(march_texture), float2(fused((asfloat(march_growth) * split_10_stride_u),
                    asfloat(noise), (split_10_u + split_10_stride_u)),
                    fused((asfloat(march_growth) * split_10_stride_v), asfloat(noise),
                    (split_10_v + split_10_stride_v)))), 0.0f);
                split_11_sample = asuint(texel.x);
            }
            precise float split_11_ray_depth = fused((asfloat(march_growth) * split_10_stride_depth),
                asfloat(noise), (split_10_depth + split_10_stride_depth));
            precise bool split_11_marked = 0.0f > asfloat(split_11_sample);
            uint split_11_scene_depth = 0x7fffffffu & split_11_sample;
            uint split_11_strength = (split_11_marked) ? contact_length_root : asuint(legacy(((split_11_marked)
                ? 1.0f : 0.0f), asfloat(march_strength)));
            precise bool split_11_ranged = 0xffffffffu == march_mode;
            if (split_11_ranged) {
                precise float split_11_reach = (march_bias + 1.0f);
                split_11_light = 0x3f800000u;
                precise bool split_11_near = (split_11_reach
                    - split_11_ray_depth) < legacy(asfloat(((split_11_marked) ? march_far : contact_default_b)),
                    (split_11_reach - asfloat(split_11_scene_depth)));
                if (split_11_near) {
                    precise bool split_11_in_front = asfloat(split_11_scene_depth) < split_11_ray_depth;
                    split_11_light = asuint(fused(asfloat(split_11_strength), ((split_11_in_front) ? 0.0f : -1.0f),
                        1.0f));
                }
            }
            if (!split_11_ranged) {
                precise float split_11_stride_fraction = (asfloat(march_growth) * split_10_stride_fraction);
                precise bool split_11_inside = abs((fused(split_11_stride_fraction, march_span,
                    split_11_ray_depth) - asfloat(split_11_scene_depth))) < legacy(split_11_stride_fraction,
                    march_span);
                split_11_light = (split_11_inside) ? asuint((1.0f - asfloat(split_11_strength))) : 0x3f800000u;
            }
            march_light = legacy(asfloat(split_11_light), legacy(asfloat(split_10_light),
                legacy(asfloat(split_9_light), legacy(asfloat(split_8_light), legacy(asfloat(split_7_light),
                legacy(asfloat(split_6_light), legacy(asfloat(split_5_light), split_light_to_4)))))));
        }
    }
    if (inside_x && (inside_y && (shaded_kind && ((!tested_for_facing || faces_sun)
        && ((shadow_with_clouds_visible && (shadow_visible_after || contact_light_visible))))))) {
        precise float near_contact_light = fused((-1.0f + march_light), back_to_sun_value, 1.0f);
        shadow_with_clouds = asuint(legacy(saturate(fused((march_light - near_contact_light),
            saturate(legacy(asfloat(march_thickness), asfloat(view_depth))), near_contact_light)),
            asfloat(shadow_with_clouds)));
    }
    if (inside_x && (inside_y && (shaded_kind && (!tested_for_facing || faces_sun)))) {
        shadow = asuint(fused(shadow_fade, (1.0f - asfloat(shadow_with_clouds)), asfloat(shadow_with_clouds)));
        colour_r = asuint(fused(shadow_fade, (1.0f - asfloat(cascade_colour_r)), asfloat(cascade_colour_r)));
        colour_g = asuint(fused(shadow_fade, (1.0f - asfloat(cascade_colour_g)), asfloat(cascade_colour_g)));
        colour_b = asuint(fused(shadow_fade, (1.0f - asfloat(cascade_colour_b)), asfloat(cascade_colour_b)));
    }
    if (inside_x && inside_y) {
        uint shadow_root = asuint(sqrt(asfloat(shadow)));
        tile_marked = 0xffffffffu == mark_word;
        rw_texture_at(shadow_target)[uint2(pixel_x, pixel_y)] = asfloat(uint4(shadow_root, shadow_root, shadow_root,
            shadow_root));
        rw_texture_at(colour_target)[uint2(pixel_x, pixel_y)] = asfloat(uint4(colour_r, colour_g, colour_b,
            colour_r));
    }
    bool mark = inside_x && (inside_y && tile_marked);
    if (WaveActiveAnyTrue(mark) && WaveIsFirstLane()) {
        uint2 target_size = raw_at(target_settings, 0x44u);
        uint tiles_across = (uint(asfloat(raw_dword(target_size, 0u))) + 15u) >> 4u;
        uint tiles_down = (uint(asfloat(raw_dword(target_size, 1u))) + 15u) >> 4u;
        uint tile_mark = (tiles_across * (tile_top >> 4u) + (tile_left >> 4u)) + ((tiles_down * tiles_across) << 1u);
        uint marked_word = rw_element_word(tile_words, tile_mark) | 0x4000u;
        store_rw_element(tile_words, tile_mark, marked_word);
    }
}
