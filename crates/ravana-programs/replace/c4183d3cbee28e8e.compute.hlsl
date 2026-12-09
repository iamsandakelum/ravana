// c4183d3cbee28e8e, compute: projected decals resolved onto the visibility buffer, vectorized. A group is
// one 8 x 8 tile, taken from the end of the classified list, and one console wave: thread t is lane t,
// lanes 4k to 4k+3 a 2 x 2 quad. Each pixel rebuilds its triangle from the visibility texel and walks
// its own decals: those its view's mask for its mask set and the tile's mask both hold, lowest first, a
// decal a round; a round that finds a word spent moves to the next of four, and the fourth ends the walk.
// Six G-buffer targets are blended in place.
//
// The console wave meets in each round: when every pixel inside the target is in the loop on the element
// the first lane in the loop is on, the round samples with the quad's coarse derivatives, else at level 0.
// Each lane's walk is fixed by its own mask words, so the rounds' verdicts are made before the loop: the
// first lane's words cross at one barrier, each lane ands a bit a round into group memory, and a second
// barrier publishes them. Quad neighbours' positions and view vectors are read each round from those of
// them working on a decal inside its box, zero from the others, as the console's swizzles read; turned
// normals cross at a third barrier after the loop, zero from a lane outside the loop. A neighbour's
// coordinate a derivative takes is made here from its own decal for the round where it works inside that
// decal's box, else from the sampling lane's decal at its position.
//
// Bindings as the translation declares them: user data 8 the groups along X of a folded dispatch, 9 and 10
// the places of tables 1 and 0 among the tables' lists the host binds at t247 of space 1; the immediate
// sampler s0; both heaps by index, a table's view at the slot its list's word names, at most the null
// slot, and a loaded descriptor word's at the word, where a title slot at or past those the card's heap
// keeps reads the view of nothing that ends them, as in translations.
//
// interface: user data b0 space0 11 dwords [8:DispatchFold/0/0 9:TableList/1/0 10:TableList/0/0]; constant buffers b space1 []; raw views t space1 [247]; raw views u space1 []; structures t space1 []; ordered views from u0 of spaces []; samplers s0 to s0 space0 [0:00000092/00c00000/14500000/00000000]

cbuffer UserData : register(b0, space0) { uint4 user[3]; };
ByteAddressBuffer lists : register(t247, space1);

// The console's fused multiply-add, compiled apart and linked in, so precise leaves it to the
// card as a translation's.
float fused(float a, float b, float c);

SamplerState decal_sampler : register(s0, space0);

static const uint NULL_SLOT = 999999u;
static const uint TITLE_SLOTS = 737855u;
static const uint FOLD_ROW = 65535u;
static const float BYTE_UNIT = asfloat(0x3b808081u);
static const float CODE_UNIT = asfloat(0x3a000801u);

static const uint VIEW_BYTES = 1472u;
static const uint DECAL_BYTES = 420u;
static const uint PART_BYTES = 0x5cu;

// Heap slots of the views the program reads, from the two tables.
struct Slots
{
    uint class_records, tints, decals, frame, materials, key_views, views, instances, boxes, depth, objects;
    uint pass, visibility, tile_masks, tiles, rows;
    uint target_code, target_reflect, target_signed, target_shade, target_normal, target_colour;
};

static Slots slots;

// The heap slot the tables' lists name for the descriptor at byte `at` of the table whose list starts at
// byte `list` of the lists, both in the console's descriptor bytes: the list's word there, at most the null
// slot.
uint listed_slot(uint list, uint at) { return min(lists.Load(((list + at) >> 5u) << 2u), NULL_SLOT); }

// The heap slot of a descriptor word the program loads, its heap byte `word << 5`: at most the view of
// nothing that ends the title slots the card's heap keeps.
uint word_slot(uint word)
{
    uint index = (word << 5u) >> 5u;
    return min(index, TITLE_SLOTS);
}

// Fills `slots` from the tables' lists.
void read_slots()
{
    uint first = user[2].z, second = user[2].y;
    slots.class_records = listed_slot(first, 0x20u);
    slots.tints = listed_slot(first, 0x180u);
    slots.decals = listed_slot(first, 0x220u);
    slots.frame = listed_slot(first, 0x2e0u);
    slots.materials = listed_slot(first, 0x300u);
    slots.key_views = listed_slot(first, 0x3c0u);
    slots.views = listed_slot(first, 0x500u);
    slots.instances = listed_slot(first, 0x560u);
    slots.boxes = listed_slot(first, 0x760u);
    slots.depth = listed_slot(first, 0x940u);
    slots.objects = listed_slot(first, 0xd80u);
    slots.pass = listed_slot(second, 0x40u);
    slots.visibility = listed_slot(second, 0x60u);
    slots.tile_masks = listed_slot(second, 0x80u);
    slots.tiles = listed_slot(second, 0xa0u);
    slots.target_code = listed_slot(second, 0xc0u);
    slots.target_reflect = listed_slot(second, 0xe0u);
    slots.target_signed = listed_slot(second, 0x100u);
    slots.target_shade = listed_slot(second, 0x120u);
    slots.target_normal = listed_slot(second, 0x140u);
    slots.target_colour = listed_slot(second, 0x160u);
    slots.rows = listed_slot(second, 0x1a0u);
}

// Views of a heap slot, typed as the translation types them.
ByteAddressBuffer bytes_at(uint slot) { ByteAddressBuffer view = ResourceDescriptorHeap[slot]; return view; }
ByteAddressBuffer lane_bytes_at(uint slot) { ByteAddressBuffer view = ResourceDescriptorHeap[NonUniformResourceIndex(slot)]; return view; }
RWByteAddressBuffer rw_bytes_at(uint slot) { RWByteAddressBuffer view = ResourceDescriptorHeap[slot]; return view; }
Buffer<float4> lane_elements_at(uint slot) { Buffer<float4> view = ResourceDescriptorHeap[NonUniformResourceIndex(slot)]; return view; }
Texture2D<float4> lane_texture_at(uint slot) { Texture2D<float4> view = ResourceDescriptorHeap[NonUniformResourceIndex(slot)]; return view; }
Texture2D<float4> texture_at(uint slot) { Texture2D<float4> view = ResourceDescriptorHeap[slot]; return view; }
RWTexture2D<float4> target_at(uint slot) { RWTexture2D<float4> view = ResourceDescriptorHeap[slot]; return view; }

// Rows of a constant view.
struct Rows { uint4 row[4096]; };

// Row `row` of the constant view at `slot`.
uint4 row_of(uint slot, uint row) { ConstantBuffer<Rows> rows = ResourceDescriptorHeap[slot]; return rows.row[row]; }

// Words and floats of a raw view.
uint word_at(uint slot, uint at) { return bytes_at(slot).Load(at); }
uint2 words2_at(uint slot, uint at) { return bytes_at(slot).Load2(at); }
uint3 words3_at(uint slot, uint at) { return bytes_at(slot).Load3(at); }
uint4 words4_at(uint slot, uint at) { return bytes_at(slot).Load4(at); }
float float_at(uint slot, uint at) { return asfloat(bytes_at(slot).Load(at)); }
float3 floats3_at(uint slot, uint at) { return asfloat(bytes_at(slot).Load3(at)); }

// The console's legacy product: zero times anything is +0.
float legacy(float a, float b) { precise float product = a * b; return (a == 0.0f || b == 0.0f) ? 0.0f : product; }

// The half float in the low or the high 16 bits of `word`.
float low_half(uint word) { return f16tof32(word & 0xffffu); }
float high_half(uint word) { return f16tof32(word >> 16u); }

// Byte `k` of `word` as a float.
float byte_float(uint word, uint k) { return float((word >> (8u * k)) & 0xffu); }

// Word `k` of four.
uint pick(uint4 words, uint k) { return k == 3u ? words.w : k == 2u ? words.z : k == 1u ? words.y : words.x; }

// The unit vector the octahedral pair `x`, `y` in [-1, 1] codes.
float3 from_octahedral(precise float x, precise float y)
{
    precise float z = (1.0f - abs(x)) - abs(y);
    precise float fold = saturate(-z);
    precise float y_folded = ((0.0f <= y) ? -fold : fold) + y;
    precise float x_folded = ((0.0f <= x) ? -fold : fold) + x;
    precise float length2 = fused(z, z, fused(x_folded, x_folded, y_folded * y_folded));
    precise float scale = rsqrt(length2);
    precise float3 unit = float3(legacy(x_folded, scale), legacy(y_folded, scale), legacy(scale, z));
    return unit;
}

// The corners of face `face` of the object whose index descriptor word is `word`: three entries
// a triangle of a typed buffer; for a negative word, a packed buffer of a header, a dword a triangle (its
// group and three 7-bit offsets), a base a group and 16-bit indices.
uint3 corners_of(uint word, uint face)
{
    uint slot = word_slot(word);
    if (int(word) >= 0) {
        Buffer<float4> entries = lane_elements_at(slot);
        uint first = 3u * face;
        return uint3(asuint(entries.Load(first).x), asuint(entries.Load(first + 1u).x), asuint(entries.Load(first + 2u).x));
    }
    ByteAddressBuffer packed = lane_bytes_at(slot);
    uint2 header = packed.Load2(0u);
    uint triangles = ((header.x << 4u) & 0x1ffff0u) | 12u;
    uint entry = packed.Load(triangles + (face << 2u));
    uint2 group = packed.Load2(((entry >> 17u) & 0x7ff0u) + 12u);
    uint base = triangles + (header.y << 2u) + ((((group.x << 2u) & 0x10000u) | (group.y & 0xffffu)) << 1u);
    uint3 at = base + uint3((entry << 1u) & 0xfeu, (entry >> 6u) & 0xfeu, (entry >> 13u) & 0xfeu);
    uint3 corners;
    [unroll] for (uint k = 0u; k < 3u; k++) {
        uint pair = packed.Load(at[k] & 0x7ffffffcu);
        corners[k] = ((at[k] >> 1u) & 1u) == 1u ? (pair >> 16u) : (pair & 0xffffu);
    }
    return corners;
}

// An object's vertex streams: the words for positions, the coverage value and normals, each a format in
// bits 0-4, a stride and an offset; and for quantised positions a base, an axis order and a scale.
struct Streams
{
    uint slot;
    uint position, coverage, normal;
    float3 base;
    uint order;
    float3 scale;
};

// The streams of the object whose vertex descriptor word is `word`.
Streams streams_of(uint word)
{
    Streams streams;
    streams.slot = word_slot(word);
    ByteAddressBuffer layout = lane_bytes_at(streams.slot);
    streams.position = layout.Load(0u);
    streams.coverage = layout.Load(4u);
    streams.normal = layout.Load(8u);
    streams.base = 0.0f;
    streams.order = 0u;
    streams.scale = 0.0f;
    if ((streams.position & 31u) == 2u) {
        uint4 quantised = layout.Load4(96u);
        streams.base = asfloat(quantised.xyz);
        streams.order = quantised.w;
        streams.scale = asfloat(layout.Load3(112u));
    }
    return streams;
}

// The byte of vertex `vertex` in the stream whose word is `stream`.
uint stream_byte(uint stream, uint vertex) { return ((stream >> 3u) & 60u) * vertex + ((stream >> 7u) & 0x1fffffcu); }

// Vertex `vertex`'s position: three floats, or 24, 24 and 16 bits each scaled and moved, ordered by the
// axis order and reversed; zero for any other format.
float3 position_of(Streams streams, uint vertex)
{
    uint format = streams.position & 31u;
    uint at = stream_byte(streams.position, vertex);
    ByteAddressBuffer data = lane_bytes_at(streams.slot);
    if (format == 3u) return asfloat(data.Load3(at));
    if (format != 2u) return float3(0.0f, 0.0f, 0.0f);
    uint2 bits = data.Load2(at);
    precise float x = fused(float(bits.x >> 8u), streams.scale.x, streams.base.x);
    precise float y = fused(float((bits.x & 0xffu) | ((bits.y & 0xffffu) << 8u)), streams.scale.y, streams.base.y);
    precise float z = fused(float(bits.y >> 16u), streams.scale.z, streams.base.z);
    precise float3 ordered = float3(x, y, z);
    if (streams.order == 1u) ordered = float3(x, z, y);
    else if (streams.order != 0u) ordered = float3(z, y, x);
    return ordered.zyx;
}

// Vertex `vertex`'s normal: octahedral from 10:10 bits for a negative word, else 8:8; three signed
// 10-bit units; zero for any other format.
float3 normal_of(Streams streams, uint vertex)
{
    uint format = streams.normal & 31u;
    if (format != 1u && format != 7u) return float3(0.0f, 0.0f, 0.0f);
    uint bits = lane_bytes_at(streams.slot).Load(stream_byte(streams.normal, vertex));
    const float ten = asfloat(0x3b002008u);
    const float eight = asfloat(0x3c008081u);
    if (format == 7u) {
        precise float3 units = float3(fused(ten, float(bits & 0x3ffu), -1.0f), fused(ten, float((bits >> 10u) & 0x3ffu), -1.0f),
                                      fused(ten, float((bits >> 20u) & 0x3ffu), -1.0f));
        return units;
    }
    if (int(bits) < 0)
        return from_octahedral(fused(ten, float(bits & 0x3ffu), -1.0f), fused(ten, float((bits >> 10u) & 0x3ffu), -1.0f));
    return from_octahedral(fused(eight, float(bits & 0xffu), -1.0f), fused(eight, float((bits >> 8u) & 0xffu), -1.0f));
}

// Vertex `vertex`'s coverage: byte 3 in units of 1/255, or the float 12 bytes on; zero otherwise.
float coverage_of(Streams streams, uint vertex)
{
    uint format = streams.coverage & 31u;
    uint at = stream_byte(streams.coverage, vertex);
    if (format == 6u) return BYTE_UNIT * float(lane_bytes_at(streams.slot).Load(at) >> 24u);
    if (format == 4u) return asfloat(lane_bytes_at(streams.slot).Load(at + 12u));
    return 0.0f;
}

// sRGB to linear.
float linear_of(precise float c)
{
    precise float result;
    if (asfloat(0x3d25aee6u) < c)
        result = exp2(legacy(asfloat(0x4019999au), log2(legacy(asfloat(0x3f72a76fu), c + asfloat(0x3d6147aeu)))));
    else
        result = legacy(asfloat(0x3d9e8391u), c);
    return result;
}

// Linear to sRGB.
float srgb_of(precise float c)
{
    precise float result;
    if (asfloat(0x3b4d2e1cu) < c)
        result = fused(exp2(legacy(asfloat(0x3ed55555u), log2(c))), asfloat(0x3f870a3du), asfloat(0xbd6147aeu));
    else
        result = legacy(asfloat(0x414eb852u), c);
    return result;
}

// A lane's marks in group memory: inside the target, its position made, its view vector made, in the
// decal loop.
static const uint MARK_INSIDE = 1u;
static const uint MARK_POSITION = 2u;
static const uint MARK_VIEW = 4u;
static const uint MARK_LOOP = 8u;

// The rounds a walk takes at most: 128 decals and four moves.
static const uint MOST_ROUNDS = 132u;

groupshared float3 shared_position[64];
groupshared float3 shared_view[64];
groupshared float3 shared_turned[64];
groupshared uint3 shared_key[64];
groupshared uint4 shared_walk[64];
groupshared uint shared_marks[64];
groupshared uint shared_rounds[5];

// What a pixel brings into the decal loop.
struct Pixel
{
    bool inside, has_view, has_position, in_loop, blends;
    uint lane;
    uint2 at;
    uint quad;
    uint4 tile_mask;
    uint3 key;
    float coverage;
    float4 colour;
    float3 position;
    float3 view;
    float3 seen_normal;
    float3 surface_normal;
    float3 stored_normal;
    float3 inverse_tint;
    float3 colour_less_tint;
    float3 position_x, position_y;
    float3 view_dx, view_dy;
};

// What a lane's own view gives its walk: the view, the part's byte, the byte of the view's weight for the
// mask set, 1 unless the part is 1, the words of the walk (the view's decal mask for the set and the
// tile's), and the view's first decal.
struct Choice
{
    uint view;
    uint part;
    uint weight_at;
    float not_first_part;
    uint4 walk;
    uint first_decal;
};

// What the decals blend, in order: the colour, its keep, two values, their keep, the smallest keep, the
// normal and its keep.
struct Blend
{
    float3 colour;
    float colour_keep;
    float value_a, value_b;
    float values_keep;
    float least;
    float3 normal;
    float normal_keep;
};

// A decal's box: its centre and the inverse of its radius.
struct Box { float3 centre; float inverse; };

// The squared distance of `p` from the centre of `box`, in radii.
float box_distance(Box box, float3 p)
{
    precise float dy = legacy(p.y - box.centre.y, box.inverse);
    precise float dx = legacy(p.x - box.centre.x, box.inverse);
    precise float dz = legacy(p.z - box.centre.z, box.inverse);
    precise float distance = fused(dz, dz, fused(dx, dx, dy * dy));
    return distance;
}

// A decal's projection: its origin, its two axes and their scales.
struct Projection { float3 origin, u, v; float u_scale, v_scale; };

// The decal coordinates of `p`, clamped to the decal.
float2 project(Projection frame, float3 p)
{
    precise float rx = p.x - frame.origin.x, ry = p.y - frame.origin.y, rz = p.z - frame.origin.z;
    precise float along_u = fused(frame.u.z, rz, fused(frame.u.x, rx, legacy(frame.u.y, ry)));
    precise float along_v = fused(frame.v.z, -rz, -fused(frame.v.x, rx, legacy(frame.v.y, ry)));
    precise float2 uv = float2(saturate(legacy(along_u, frame.u_scale)), saturate(legacy(frame.v_scale, along_v)));
    return uv;
}

// The texture coordinate of `uv` in the atlas tile at `tile`, scaled by `scale`.
float2 tile_coordinate(float2 uv, float2 tile, float2 scale)
{
    precise float2 coordinate = float2(legacy(scale.x, uv.x + tile.x), legacy(scale.y, uv.y + tile.y));
    return coordinate;
}

// The words of a decal's part.
struct Part { uint3 d; uint3 a; uint4 b; uint4 c; };

// The part at `at` of the decal record at `record`.
Part part_of(uint record, uint at)
{
    Part part;
    part.d = words3_at(slots.decals, record + 0xd0u + at);
    part.a = words3_at(slots.decals, record + 0xa0u + at);
    part.b = words4_at(slots.decals, record + 0xb0u + at);
    part.c = words4_at(slots.decals, record + 0xc0u + at);
    return part;
}

// A decal's box for the view at `view_record`: the cell its box word picks in the view's grid.
Box box_of(Choice choice, uint record, Part part)
{
    precise float3 grid_origin = floats3_at(slots.views, choice.view * VIEW_BYTES + 128u);
    precise float3 grid_extent = floats3_at(slots.views, choice.view * VIEW_BYTES + 144u);
    float column = float_at(slots.decals, record);
    precise float radius_scale = float_at(slots.decals, record + 12u);
    uint cell = asuint(texture_at(slots.boxes).Load(int3(int(column), int(choice.view), 0)).x);
    precise float inverse = 1.0f / fused(low_half(part.c.x), radius_scale, 0.0f);
    precise float step_x = legacy(asfloat(0x3a001002u), grid_extent.x);
    precise float step_z = legacy(asfloat(0x3a001002u), grid_extent.z);
    precise float step_y = legacy(asfloat(0x3a802008u), grid_extent.y);
    precise float cell_y = float((cell >> 11u) & 0x3ffu) + 0.5f;
    precise float cell_x = float(cell >> 21u) + 0.5f;
    precise float cell_z = float(cell & 0x7ffu) + 0.5f;
    precise float centre_y = fused(step_y, cell_y, grid_origin.y);
    precise float centre_x = fused(step_x, cell_x, grid_origin.x);
    precise float centre_z = fused(step_z, cell_z, grid_origin.z);
    Box box;
    box.centre = float3(centre_x, centre_y, centre_z);
    box.inverse = inverse;
    return box;
}

// A decal's projection about the box `box`, placed by the words of its part at `at`.
Projection projection_of(uint record, uint at, Box box)
{
    precise float3 u = floats3_at(slots.decals, record + 32u);
    precise float4 placing = asfloat(words4_at(slots.decals, record + 0xdcu + at));
    precise float3 v = floats3_at(slots.decals, record + 48u);
    precise float origin_y = fused(placing.x, v.y, fused(-placing.y, u.y, box.centre.y));
    precise float origin_x = fused(placing.x, v.x, fused(-placing.y, u.x, box.centre.x));
    precise float origin_z = fused(placing.x, v.z, fused(-placing.y, u.z, box.centre.z));
    Projection frame;
    frame.origin = float3(origin_x, origin_y, origin_z);
    frame.u = u;
    frame.v = v;
    frame.u_scale = placing.z;
    frame.v_scale = placing.w;
    return frame;
}

// How the decal coordinates change from the pixel to its neighbours at +x and +y: (du, dv) each.
void coordinate_steps(Projection frame, Pixel p, float2 uv, out float2 step_x, out float2 step_y)
{
    precise float ax = p.position_x.x - frame.origin.x, ay = p.position_x.y - frame.origin.y, az = p.position_x.z - frame.origin.z;
    precise float bx = p.position_y.x - frame.origin.x, by = p.position_y.y - frame.origin.y, bz = p.position_y.z - frame.origin.z;
    precise float u_across = fused(frame.u.z, az, fused(frame.u.x, ax, legacy(frame.u.y, ay)));
    precise float v_across = fused(frame.v.z, az, fused(frame.v.x, ax, legacy(frame.v.y, ay)));
    precise float u_down = fused(frame.u.z, bz, fused(frame.u.x, bx, legacy(frame.u.y, by)));
    precise float v_down = fused(frame.v.z, bz, fused(frame.v.x, bx, legacy(frame.v.y, by)));
    precise float du_across = fused(u_across, frame.u_scale, -uv.x);
    precise float dv_across = fused(-frame.v_scale, v_across, -uv.y);
    precise float du_down = fused(u_down, frame.u_scale, -uv.x);
    precise float dv_down = fused(-frame.v_scale, v_down, -uv.y);
    step_x = float2(du_across, dv_across);
    step_y = float2(du_down, dv_down);
}

// The decal's unit normal at the pixel, in the order the blend keeps it, from its normal map's two
// channels `map` in the frame the view vector's changes and the decal coordinates' steps make about the
// visibility normal, its bend `bump` and its weight `coverage`.
float3 decal_normal(Pixel p, float2 map, float2 step_x, float2 step_y, float bump, float coverage)
{
    precise float ny = fused(map.y, 2.0f, -1.0f);
    precise float3 n = p.seen_normal;
    precise float ax = p.view_dx.x, ay = p.view_dx.y, az = p.view_dx.z;
    precise float bx = p.view_dy.x, by = p.view_dy.y, bz = p.view_dy.z;
    precise float az_nz = legacy(az, n.z);
    precise float bx_nx = legacy(bx, n.x);
    precise float ax_ny = legacy(ax, n.y);
    precise float by_nz = legacy(by, n.z);
    precise float e0 = fused(ax, n.x, -az_nz);
    precise float e1 = fused(bz, n.z, -bx_nx);
    precise float bz_ny = legacy(bz, n.y);
    precise float t0 = legacy(e0, step_y.x);
    precise float s0 = legacy(e0, step_y.y);
    precise float e2 = fused(ay, n.z, -ax_ny);
    precise float ay_nx = legacy(ay, n.x);
    precise float e3 = fused(bx, n.y, -by_nz);
    t0 = fused(e1, step_x.x, t0);
    s0 = fused(e1, step_x.y, s0);
    precise float e4 = fused(by, n.x, -bz_ny);
    precise float e5 = fused(az, n.y, -ay_nx);
    precise float s1 = legacy(e2, step_y.y);
    precise float t1 = legacy(e2, step_y.x);
    precise float t2 = legacy(e5, step_y.x);
    precise float s2 = legacy(e5, step_y.y);
    t1 = fused(e3, step_x.x, t1);
    precise float t_length = t0 * t0;
    s1 = fused(e3, step_x.y, s1);
    precise float s_length = s0 * s0;
    s2 = fused(e4, step_x.y, s2);
    t2 = fused(e4, step_x.x, t2);
    t_length = fused(t1, t1, t_length);
    precise float rest = fused(-ny, ny, 1.0f);
    s_length = fused(s1, s1, s_length);
    precise float nx = fused(map.x, 2.0f, -1.0f);
    precise float y_part = fused(ny, bump, 0.0f);
    t_length = fused(t2, t2, t_length);
    s_length = fused(s2, s2, s_length);
    rest = fused(-nx, nx, rest);
    precise float x_part = fused(nx, bump, 0.0f);
    precise float longer = max(t_length, s_length);
    precise float rest_floor = max(asfloat(0x38d1b717u), rest);
    precise float tx = legacy(t0, x_part);
    precise float ty = legacy(t1, x_part);
    precise float tz = legacy(t2, x_part);
    precise float frame_scale = rsqrt(longer);
    precise float up = sqrt(rest_floor);
    if (isinf(frame_scale)) frame_scale = 0.0f;
    up = legacy(up, coverage);
    tx = legacy(tx, frame_scale);
    precise float sx = legacy(frame_scale, s0);
    up = max(asfloat(0x38d1b717u), up);
    precise float ty_scaled = legacy(ty, frame_scale);
    precise float sy = legacy(frame_scale, s1);
    tx = fused(y_part, sx, tx);
    tz = legacy(tz, frame_scale);
    precise float sz = legacy(frame_scale, s2);
    ty_scaled = fused(y_part, sy, ty_scaled);
    tx = fused(up, n.y, tx);
    tz = fused(y_part, sz, tz);
    ty_scaled = fused(up, n.x, ty_scaled);
    precise float normal_length = tx * tx;
    tz = fused(up, n.z, tz);
    normal_length = fused(ty_scaled, ty_scaled, normal_length);
    normal_length = fused(tz, tz, normal_length);
    precise float scale = rsqrt(normal_length);
    precise float3 unit = float3(legacy(scale, tz), legacy(scale, ty_scaled), legacy(scale, tx));
    return unit;
}

// What a lane's view gives it: its view record's first decal and its decal mask for the mask set, anded
// with the tile's mask `tile_mask`, and its part, from its key `key` (view, mask set, part).
Choice choice_of(uint3 key, uint4 tile_mask)
{
    uint record = key.x * VIEW_BYTES;
    Choice choice;
    choice.view = key.x;
    choice.part = PART_BYTES * key.z;
    choice.weight_at = (key.y << 2u) + 0xc0u;
    choice.not_first_part = key.z != 1u ? 1.0f : 0.0f;
    choice.walk = words4_at(slots.views, record + (key.y << 4u) + 448u) & tile_mask;
    choice.first_decal = word_at(slots.views, record + 160u);
    return choice;
}

// What a walk does in a round.
static const uint STEP_DECAL = 0u;
static const uint STEP_MOVE = 1u;
static const uint STEP_GONE = 2u;

// What the walk over the words `walk` does in round `round`: applies the decal of element 32 w + b, b
// the round's bit of word w; moves on from word w, the element then 32 w - 1; or has ended.
uint walk_at(uint4 walk, uint round, out uint element)
{
    uint left = round;
    [unroll] for (uint word = 0u; word < 4u; word++) {
        uint bits = pick(walk, word);
        uint count = countbits(bits);
        if (left < count) {
            [loop] for (uint skipped = 0u; skipped < left; skipped++) bits &= bits - 1u;
            element = (word << 5u) + firstbitlow(bits);
            return STEP_DECAL;
        }
        if (left == count) {
            element = (word << 5u) - 1u;
            return STEP_MOVE;
        }
        left -= count + 1u;
    }
    element = 0u;
    return STEP_GONE;
}

// The element of a walk at word `word` with the bits `bits` left: 32 w + its lowest bit, or 32 w - 1
// once the word is spent.
uint element_of(uint word, uint bits)
{
    return bits != 0u ? (word << 5u) + firstbitlow(bits) : (word << 5u) - 1u;
}

// A walk's word and the bits left of it, taken one round on over the words `walk`.
void walk_on(uint4 walk, inout uint word, inout uint bits)
{
    if (bits != 0u) {
        bits &= bits - 1u;
        return;
    }
    word++;
    bits = word < 4u ? pick(walk, word) : 0u;
}

// The bits of the rounds a lane inside the target allows to be uniform: those where it is in the loop
// beside lane 0 on lane 0's element; none for a lane outside the loop, whose being inside already keeps
// every round from it.
void judge_rounds(Pixel p, uint lane)
{
    uint judged[5] = { 0u, 0u, 0u, 0u, 0u };
    if (p.in_loop && (shared_marks[0] & MARK_LOOP) != 0u) {
        uint4 mine = shared_walk[lane], first = shared_walk[0];
        uint own_word = 0u, own_bits = mine.x, first_word = 0u, first_bits = first.x;
        [loop] for (uint round = 0u; round < MOST_ROUNDS; round++) {
            if (own_word > 3u || first_word > 3u) break;
            if (element_of(own_word, own_bits) == element_of(first_word, first_bits))
                judged[round >> 5u] |= 1u << (round & 31u);
            walk_on(mine, own_word, own_bits);
            walk_on(first, first_word, first_bits);
        }
    }
    if (!p.inside) return;
    [unroll] for (uint word = 0u; word < 5u; word++) InterlockedAnd(shared_rounds[word], judged[word]);
}

// Whether round `round` is uniform: every pixel inside the target in the loop on the element of the
// first lane in it.
bool uniform_round(uint round) { return ((shared_rounds[round >> 5u] >> (round & 31u)) & 1u) != 0u; }

// A decal's samples from its record: the words of its material's textures and their layouts, the tiles,
// whether its masks are in atlas tiles, and the colour's tile and scale.
struct Atlas
{
    uint3 textures;
    uint4 more;
    uint tiles;
    bool atlased;
    float2 colour_at, colour_scale;
    float2 mask_scale;
    uint mask_shift, mask_bits;
};

// The samples' layout of the decal record at `record` for the part at `at`.
Atlas atlas_of(uint record, uint at)
{
    Atlas atlas;
    uint material = word_at(slots.decals, record + 0x90u + at);
    atlas.textures = words3_at(slots.materials, material * 32u);
    atlas.more = words4_at(slots.materials, material * 32u + 16u);
    atlas.tiles = word_at(slots.decals, record + 0x98u + at);
    atlas.atlased = (word_at(slots.decals, record + 0x94u + at) & 1u) == 0u;
    uint colour_layout = atlas.more.z, mask_layout = atlas.more.w;
    uint colour_tile = atlas.tiles & 0xffu, colour_shift = colour_layout & 31u;
    atlas.colour_at = float2(float(colour_tile & ((1u << colour_shift) - 1u)), float(colour_tile >> colour_shift));
    precise float2 colour_scale = float2(BYTE_UNIT * byte_float(colour_layout, 2u), BYTE_UNIT * byte_float(colour_layout, 3u));
    atlas.colour_scale = colour_scale;
    atlas.mask_shift = mask_layout & 31u;
    atlas.mask_bits = (1u << atlas.mask_shift) - 1u;
    precise float2 mask_scale = float2(BYTE_UNIT * byte_float(mask_layout, 2u), BYTE_UNIT * byte_float(mask_layout, 3u));
    atlas.mask_scale = mask_scale;
    return atlas;
}

// The atlas tile of the mask in byte `byte` of the tiles word.
float2 mask_tile(Atlas atlas, uint byte)
{
    uint tile = (atlas.tiles >> (8u * byte)) & 0xffu;
    return float2(float(tile & atlas.mask_bits), float(tile >> atlas.mask_shift));
}

// What a lane's registers hold at each of a round's samples: the colour's coordinate, which the detail,
// map and cover samples take too, the first mask's, the second's and the fade's; and whether its
// position is inside the round's decal box.
struct Held
{
    bool inside;
    float2 colour, first, second, fade;
};

// The cell word the decal record at `record` picks in the view's grid.
uint cell_of(Choice choice, uint record)
{
    float column = float_at(slots.decals, record);
    return asuint(texture_at(slots.boxes).Load(int3(int(column), int(choice.view), 0)).x);
}

// A decal as a round works on it: its record and part's byte, the part's words, its box, the cell its
// box takes, its projection and its samples' layout.
struct Decal
{
    uint record, at;
    Part part;
    Box box;
    uint cell;
    Projection frame;
    Atlas atlas;
};

// The decal of element `element` for the walk `choice`.
Decal decal_of(Choice choice, uint element)
{
    Decal decal;
    decal.record = (element + choice.first_decal) * DECAL_BYTES;
    decal.at = choice.part;
    decal.part = part_of(decal.record, decal.at);
    decal.box = box_of(choice, decal.record, decal.part);
    decal.cell = cell_of(choice, decal.record);
    decal.frame = projection_of(decal.record, decal.at, decal.box);
    decal.atlas = atlas_of(decal.record, decal.at);
    return decal;
}

// What a quad lane gives the round's exchanges: whether it works on a decal inside its box, so the
// console's swizzles read its registers rather than zero; whether that decal is the sampling lane's, or
// else its element; and its position.
struct Neighbour
{
    bool active, same;
    uint element;
    float3 position;
};

// What a lane at `position` on `decal` holds at the round's samples: inside the box, its own
// coordinates; outside it, those `mine`, the sampling lane's decal, projects at its position, where the
// console's registers hold what the round's head wrote, world positions and raw words whose gradients
// black out the ground's tiles at render widths that are no multiple of 128; a mask it skips as the
// record has no atlas, what the head left there. `corner` and `below` are the positions the swizzles
// give from the quad's lanes 0 and 2.
Held held_at(Decal decal, Decal mine, float3 position, float3 corner, float3 below)
{
    Held held;
    held.inside = 1.0f > box_distance(decal.box, position);
    Decal made = mine;
    if (held.inside) made = decal;
    precise float dx = legacy(position.x - made.box.centre.x, made.box.inverse);
    precise float cell_z = float(made.cell & 0x7ffu);
    held.first = float2(dx, cell_z);
    held.fade = float2(asfloat(made.atlas.tiles), asfloat(made.part.b.z));
    precise float2 uv = project(made.frame, position);
    held.colour = tile_coordinate(uv, made.atlas.colour_at, made.atlas.colour_scale);
    held.second = tile_coordinate(uv, mask_tile(made.atlas, 2u), made.atlas.mask_scale);
    if (made.atlas.atlased) {
        held.first = tile_coordinate(uv, mask_tile(made.atlas, 1u), made.atlas.mask_scale);
        held.fade = tile_coordinate(uv, mask_tile(made.atlas, 3u), made.atlas.mask_scale);
        return held;
    }
    precise float3 down = (below - corner) + position;
    precise float bx = down.x - made.frame.origin.x, by = down.y - made.frame.origin.y, bz = down.z - made.frame.origin.z;
    precise float v_down = fused(made.frame.v.z, bz, fused(made.frame.v.x, bx, legacy(made.frame.v.y, by)));
    held.first = float2(v_down, made.frame.v.z);
    return held;
}

// What quad lane `lane` gives round `round` of the lane sampling, which works on `mine`, element
// `element` of its walk `choice`: a lane outside the loop, moving to its next word or past its last
// gives nothing; one on the same view, part and element works on `mine`; any other on its own decal.
Neighbour neighbour_of(uint lane, uint round, uint element, Choice choice, Decal mine)
{
    Neighbour made;
    made.active = false;
    made.same = true;
    made.element = element;
    made.position = shared_position[lane];
    if ((shared_marks[lane] & MARK_LOOP) == 0u) return made;
    if (walk_at(shared_walk[lane], round, made.element) != STEP_DECAL) return made;
    uint3 key = shared_key[lane];
    made.same = made.element == element && key.x == choice.view && PART_BYTES * key.z == choice.part;
    Box box = mine.box;
    if (!made.same) box = decal_of(choice_of(key, shared_walk[lane]), made.element).box;
    made.active = 1.0f > box_distance(box, made.position);
    return made;
}

// What quad lane `lane`, described by `neighbour`, holds at a uniform round's samples, the sampling lane
// working on `mine`; zeros from a lane giving nothing, whose registers the round never wrote.
Held neighbour_held(uint lane, Neighbour neighbour, Decal mine, float3 corner, float3 below)
{
    if ((shared_marks[lane] & MARK_LOOP) == 0u) return (Held)0;
    if (neighbour.same) return held_at(mine, mine, neighbour.position, corner, below);
    Decal decal = decal_of(choice_of(shared_key[lane], shared_walk[lane]), neighbour.element);
    return held_at(decal, mine, neighbour.position, corner, below);
}

// A sample of the texture of descriptor word `word` at `coordinate`: with the quad's coarse derivatives
// from its lanes' coordinates `corner`, `across` and `down` in a uniform round, else at level 0.
float4 sample_decal(uint word, float2 coordinate, bool alike, float2 corner, float2 across, float2 down)
{
    Texture2D<float4> texture = lane_texture_at(word_slot(word));
    [branch] if (alike) {
        precise float2 step_x = across - corner;
        precise float2 step_y = down - corner;
        return texture.SampleGrad(decal_sampler, coordinate, step_x, step_y);
    }
    return texture.SampleLevel(decal_sampler, coordinate, 0.0f);
}

// The decal of element `element` of round `round` at pixel `p`, the lane's walk being `choice`,
// blended into `blend` where its box holds the position; `alike` says the round is uniform.
void apply_decal(Choice choice, Pixel p, uint element, uint round, bool alike, inout Blend blend)
{
    Decal mine = decal_of(choice, element);
    uint record = mine.record;
    uint at = mine.at;
    Part part = mine.part;
    Box box = mine.box;
    Atlas atlas = mine.atlas;
    precise float distance = box_distance(box, p.position);
    if (!(1.0f > distance)) return;

    Neighbour n0 = neighbour_of(p.quad, round, element, choice, mine);
    Neighbour n1 = neighbour_of(p.quad + 1u, round, element, choice, mine);
    Neighbour n2 = neighbour_of(p.quad + 2u, round, element, choice, mine);
    bool from0 = p.quad == p.lane || n0.active;
    bool from1 = p.quad + 1u == p.lane || n1.active;
    bool from2 = p.quad + 2u == p.lane || n2.active;
    const float3 none = float3(0.0f, 0.0f, 0.0f);
    precise float3 q0 = from0 ? shared_position[p.quad] : none;
    precise float3 q1 = from1 ? shared_position[p.quad + 1u] : none;
    precise float3 q2 = from2 ? shared_position[p.quad + 2u] : none;
    precise float3 position_x = (q1 - q0) + p.position, position_y = (q2 - q0) + p.position;
    p.position_x = position_x;
    p.position_y = position_y;
    precise float3 w0 = from0 ? shared_view[p.quad] : none;
    precise float3 w1 = from1 ? shared_view[p.quad + 1u] : none;
    precise float3 w2 = from2 ? shared_view[p.quad + 2u] : none;
    precise float3 view_dx = w1 - w0, view_dy = w2 - w0;
    p.view_dx = view_dx;
    p.view_dy = view_dy;

    Projection frame = mine.frame;
    precise float2 uv = project(frame, p.position);
    float2 step_x, step_y;
    coordinate_steps(frame, p, uv, step_x, step_y);
    Held corner = (Held)0, across = (Held)0, down = (Held)0;
    [branch] if (alike) {
        corner = neighbour_held(p.quad, n0, mine, q0, q2);
        across = neighbour_held(p.quad + 1u, n1, mine, q0, q2);
        down = neighbour_held(p.quad + 2u, n2, mine, q0, q2);
    }

    precise float2 colour_coordinate = tile_coordinate(uv, atlas.colour_at, atlas.colour_scale);
    precise float4 colour = sample_decal(atlas.textures.x, colour_coordinate, alike, corner.colour, across.colour, down.colour);
    precise float first_mask = colour.w;
    if (atlas.atlased)
        first_mask = sample_decal(atlas.more.x, tile_coordinate(uv, mask_tile(atlas, 1u), atlas.mask_scale), alike,
                                  corner.first, across.first, down.first).x;
    precise float second_mask = sample_decal(atlas.more.x, tile_coordinate(uv, mask_tile(atlas, 2u), atlas.mask_scale), alike,
                                             corner.second, across.second, down.second).x;
    precise float first_low = low_half(part.b.x);
    precise float first_from = high_half(part.b.x), first_to = low_half(part.b.y);
    first_mask = saturate(legacy((-1.0f + first_low) + first_mask, 1.0f / first_low));
    first_mask = saturate(legacy(first_mask - first_from, 1.0f / (first_to - first_from)));
    precise float second_weight = 1.0f;
    if (!(high_half(part.b.w) == 0.0f)) {
        precise float second_low = low_half(part.b.z);
        precise float second_from = high_half(part.b.z), second_to = low_half(part.b.w);
        second_weight = saturate(legacy((second_low + -1.0f) + second_mask, 1.0f / second_low));
        second_weight = saturate(legacy(second_weight - second_from, 1.0f / (second_to - second_from)));
    }
    precise float coverage = legacy(second_weight, first_mask);
    precise float fade_sample = colour.w;
    if (atlas.atlased)
        fade_sample = sample_decal(atlas.more.x, tile_coordinate(uv, mask_tile(atlas, 3u), atlas.mask_scale), alike,
                                   corner.fade, across.fade, down.fade).x;

    precise float near_end = low_half(part.c.y);
    precise float near_start = fused(asfloat(0x3f733333u), near_end, 0.0f);
    precise float fade_in = 1.0f;
    if (!(low_half(part.c.y) <= near_start))
        fade_in = saturate(legacy(near_end - fade_sample, 1.0f / fused(asfloat(0x3d4cccd0u), near_end, 0.0f)));
    precise float3 facing = floats3_at(slots.decals, record + 16u);
    uint flags = word_at(slots.decals, record + 28u);
    precise float fade_keep = fused(-fade_in, high_half(part.c.w), 1.0f);
    precise float normal_gain = low_half(part.c.w);
    if ((flags & 8u) != 0u)
        normal_gain = fused(float_at(slots.views, choice.view * VIEW_BYTES + choice.weight_at), low_half(part.c.w), 0.0f);

    precise float2 detail = sample_decal(atlas.textures.z, colour_coordinate, alike, corner.colour, across.colour, down.colour).xy;
    precise float value_a = saturate(low_half(part.a.z) + detail.x);
    precise float value_b = saturate(high_half(part.a.z) + detail.y);
    precise float2 map = sample_decal(atlas.textures.y, colour_coordinate, alike, corner.colour, across.colour, down.colour).xy;

    precise float edge = distance + asfloat(0xbf266666u);
    precise float strength = fused(colour.w, high_half(part.b.y), 0.0f);
    edge = saturate(fused(asfloat(0x4036db6eu), -edge, 1.0f));
    strength = legacy(strength, coverage);
    strength = legacy(strength, edge);
    precise float3 normal = decal_normal(p, map, step_x, step_y, low_half(part.d.x), coverage);
    uint byte_weights = word_at(slots.decals, record + 140u);
    precise float facing_dot = legacy(facing.y, p.surface_normal.y);
    facing_dot = fused(facing.x, p.surface_normal.x, facing_dot);
    precise float red_scale = fused(BYTE_UNIT, low_half(part.a.x), 0.0f);
    precise float green_scale = fused(BYTE_UNIT, high_half(part.a.x), 0.0f);
    precise float blue_scale = fused(BYTE_UNIT, low_half(part.a.y), 0.0f);
    facing_dot = saturate(fused(facing.z, p.surface_normal.z, facing_dot));
    precise float green = legacy(green_scale, colour.y);
    precise float red = legacy(red_scale, colour.x);
    precise float facing_weight = saturate(facing_dot + facing_dot);
    precise float red_byte = byte_float(byte_weights, 0u), green_byte = byte_float(byte_weights, 1u), blue_byte = byte_float(byte_weights, 2u);
    precise float blue = legacy(blue_scale, colour.z);
    facing_weight = legacy(strength, facing_weight);
    precise float4 tint = float4(BYTE_UNIT * byte_float(part.d.z, 0u), BYTE_UNIT * byte_float(part.d.z, 1u),
                                 BYTE_UNIT * byte_float(part.d.z, 2u), BYTE_UNIT * byte_float(part.d.z, 3u));
    precise float red_tint = fused(-red, red_byte, tint.x);
    precise float red_out = legacy(red, red_byte);
    precise float green_tint = fused(-green, green_byte, tint.y);
    precise float green_out = legacy(green, green_byte);
    precise float blue_tint = fused(-blue, blue_byte, tint.z);
    precise float blue_out = legacy(blue, blue_byte);
    precise float value_b_out = fused(value_b, high_half(part.c.z), 0.0f);
    precise float value_a_out = fused(value_a, high_half(part.c.z), 0.0f);
    precise float values_weight = fused(facing_weight, high_half(part.c.z), 0.0f);
    precise float normal_weight = legacy(facing_weight, normal_gain);
    blue_out = fused(blue_tint, tint.w, blue_out);
    green_out = fused(green_tint, tint.w, green_out);
    red_out = fused(red_tint, tint.w, red_out);

    precise float cover = sample_decal(atlas.more.y, colour_coordinate, alike, corner.colour, across.colour, down.colour).x;
    precise float uncovered = 1.0f - cover;
    precise float far_start = fused(asfloat(0x3f733333u), high_half(part.d.y), 0.0f);
    precise float least_scale = fused(coverage, high_half(part.c.y), 0.0f);
    precise float values_uncovered = legacy(uncovered, values_weight);
    precise float colour_weight = fused(low_half(part.c.z), high_half(part.a.y), 0.0f);
    colour_weight = legacy(colour_weight, facing_weight);
    precise float least_candidate = fused(-least_scale, fade_keep, 1.0f);
    precise float values_blend = ((flags >> 4u) & 1u) == 1u ? values_uncovered : values_weight;
    precise float colour_blend = legacy(colour_weight, uncovered);
    precise float fade_out = 1.0f;
    if (!(high_half(part.d.y) <= far_start))
        fade_out = saturate(legacy(high_half(part.d.y) - fade_sample, 1.0f / fused(asfloat(0x3d4cccd0u), high_half(part.d.y), 0.0f)));

    uint2 bounds = words2_at(slots.decals, record + 300u);
    precise float keep = fused(-fade_out, high_half(part.c.w), 1.0f);
    keep = fused(-keep, coverage, 1.0f);
    precise float part_keep = legacy(choice.not_first_part, keep);
    precise float span_a = high_half(part.d.x) - high_half(bounds.x);
    precise float span_b = low_half(part.d.y) - low_half(bounds.y);
    precise float upper = fused(part_keep, span_a, high_half(bounds.x));
    precise float lower = fused(part_keep, span_b, low_half(bounds.y));
    if (0.0f < upper) {
        precise float lit_green = fused(part_keep, p.colour_less_tint.y, p.inverse_tint.y);
        precise float lit_red = fused(part_keep, p.colour_less_tint.x, p.inverse_tint.x);
        precise float lit_blue = fused(part_keep, p.colour_less_tint.z, p.inverse_tint.z);
        precise float inverse_upper = 1.0f / upper;
        precise float luma = legacy(asfloat(0x3f372474u), lit_green);
        luma = fused(asfloat(0x3e59999au), lit_red, luma);
        luma = saturate(fused(asfloat(0x3d93a92au), lit_blue, luma));
        precise float lower_rest = 1.0f - lower;
        inverse_upper = saturate(legacy(inverse_upper, luma));
        lower = fused(inverse_upper, lower_rest, lower);
        red_out = legacy(lower, red_out);
        green_out = legacy(lower, green_out);
        blue_out = legacy(lower, blue_out);
    }

    precise float red_step = red_out - blend.colour.x, green_step = green_out - blend.colour.y, blue_step = blue_out - blend.colour.z;
    precise float colour_rest = 1.0f - colour_blend, values_rest = 1.0f - values_blend;
    precise float3 blended = blend.colour;
    blended.x = fused(colour_blend, red_step, blended.x);
    precise float a_step = value_a_out - blend.value_a;
    blended.y = fused(colour_blend, green_step, blended.y);
    precise float b_step = value_b_out - blend.value_b;
    blended.z = fused(colour_blend, blue_step, blended.z);
    precise float n0_step = normal.x - blend.normal.x;
    precise float colour_keep = legacy(colour_rest, blend.colour_keep);
    precise float new_a = fused(values_blend, a_step, blend.value_a);
    precise float n1_step = normal.y - blend.normal.y;
    precise float new_b = fused(values_blend, b_step, blend.value_b);
    precise float n2_step = normal.z - blend.normal.z;
    precise float normal_rest = 1.0f - normal_weight;
    precise float values_keep = legacy(values_rest, blend.values_keep);
    precise float least = min(blend.least, least_candidate);
    precise float new_normal_y = fused(normal_weight, n1_step, blend.normal.y);
    precise float new_normal_z = fused(normal_weight, n2_step, blend.normal.z);
    precise float new_normal_x = fused(normal_weight, n0_step, blend.normal.x);
    precise float normal_keep = legacy(normal_rest, blend.normal_keep);
    blend.colour = blended;
    blend.colour_keep = colour_keep;
    blend.value_a = new_a;
    blend.value_b = new_b;
    blend.values_keep = values_keep;
    blend.least = least;
    blend.normal = float3(new_normal_x, new_normal_y, new_normal_z);
    blend.normal_keep = normal_keep;
}

// The tile this group resolves, from its id and the groups a folded dispatch asked for, which the host
// lays out in rows of at most 65,535; false for a group past them.
bool tile_of(uint3 group, out uint tile)
{
    uint asked = user[2].x;
    uint rows = asked == 0u ? 1u : (asked + (FOLD_ROW - 1u)) / FOLD_ROW;
    uint across = (asked + rows - 1u) / rows;
    uint folded = (group.y % rows) * across + group.x;
    tile = asked == 0u ? group.x : folded;
    return asked == 0u || folded < asked;
}

// The pixel of thread `thread` in the tile of word `word`: its triangle at the visibility texel, its
// view vector, and the targets' values the decals start from.
Pixel gather_pixel(uint thread, uint tile, uint word)
{
    Pixel p = (Pixel)0;
    uint2 size = row_of(slots.rows, 0u).xy;
    uint x = ((thread >> 1u) & 6u) | (thread & 1u) | ((word << 3u) & 0x7fff8u);
    uint y = (((word >> 16u) & 0xffffu) << 3u) + (((thread >> 3u) & 0x1ffffffeu) | ((thread >> 1u) & 1u));
    p.inside = !(size.x <= x || size.y <= y);
    p.at = uint2(x, y);
    p.quad = thread & ~3u;
    p.lane = thread;
    if (!p.inside) return p;

    p.tile_mask = rw_bytes_at(slots.tile_masks).Load4(tile * 16u);
    uint4 texel = asuint(texture_at(slots.visibility).Load(int3(x, y, 0)));
    precise float fx = float(x), fy = float(y);
    precise float inverse_width = float_at(slots.pass, 0x4cu), inverse_height = float_at(slots.pass, 0x50u);
    precise float clip_y = fused(-(fy + fy), inverse_height, 1.0f);
    precise float clip_x = fused(fx + fx, inverse_width, -1.0f);
    if (texel.y == 0u) return p;

    uint object = (texel.y & 0xffffu) - 1u;
    uint instance = texel.y >> 16u;
    uint2 field_masks = row_of(slots.rows, 1u).xy;
    precise float depth_scale = float_at(slots.pass, 0x08u), depth_bias = float_at(slots.pass, 0x0cu);
    precise float zx = float_at(slots.pass, 0x10u), zy = float_at(slots.pass, 0x14u), zw = float_at(slots.pass, 0x18u);
    precise float yx = float_at(slots.pass, 0x1cu), yy = float_at(slots.pass, 0x20u), yw = float_at(slots.pass, 0x24u);
    precise float xx = float_at(slots.pass, 0x28u), xy = float_at(slots.pass, 0x2cu), xw = float_at(slots.pass, 0x30u);
    precise float depth_x = float_at(slots.pass, 0x44u), depth_y = float_at(slots.pass, 0x48u);
    precise float depth_u = depth_x * (inverse_width * (fx + 0.5f)), depth_v = depth_y * (inverse_height * (fy + 0.5f));
    precise float3 seen = from_octahedral(fused(asfloat(0x3c008081u), float(texel.z >> 24u), -1.0f),
                                          fused(asfloat(0x3c008081u), float(texel.w >> 24u), -1.0f));
    p.seen_normal = seen;
    bool has_object = (texel.y & 0xffffu) != 0u;
    RWByteAddressBuffer objects = rw_bytes_at(slots.objects);
    uint fields = has_object ? objects.Load(object * 12u + 8u) : 0u;
    uint instance_class = word_at(slots.instances, instance * 48u + 28u);
    uint key = word_at(slots.instances, instance * 48u + 32u) & 0xffffu;
    precise float depth = texture_at(slots.depth).Load(int3(uint(depth_u), uint(depth_v), 0)).x;
    uint mask_set = (fields & field_masks.x) >> (firstbitlow(field_masks.x) & 31u);
    uint part = (fields & field_masks.y) >> (firstbitlow(field_masks.y) & 31u);
    uint view = word_at(slots.key_views, key * 8u);
    const float bary_unit = asfloat(0x33800001u);
    precise float bary_z = float(texel.z & 0xffffffu), bary_w = float(texel.w & 0xffffffu);
    precise float weight0 = saturate(bary_unit * bary_z);
    precise float weight1 = saturate(bary_unit * bary_w);
    precise float weight2 = saturate(fused(-bary_z, bary_unit, 1.0f)) - weight1;
    precise float ray_x = fused(xx, clip_x, fused(clip_y, xy, xw));
    precise float ray_y = fused(yx, clip_x, fused(yy, clip_y, yw));
    precise float ray_z = fused(zx, clip_x, fused(zy, clip_y, zw));
    precise float distance = legacy(depth_scale, 1.0f / ((depth_bias + 1.0f) - depth));
    precise float3 view_vector = float3(legacy(distance, ray_x), legacy(distance, ray_y), legacy(distance, ray_z));
    p.view = view_vector;
    p.has_view = true;
    if (key == 0u || view == 0xffffffffu || 63u < mask_set) return p;

    uint index_word = has_object ? objects.Load(object * 12u) : 0u;
    uint vertex_word = has_object ? objects.Load(object * 12u + 4u) : 0u;
    uint3 corners = corners_of(index_word, texel.x & 0x7ffffu);
    Streams streams = streams_of(vertex_word);
    float3 p0 = position_of(streams, corners.x), p1 = position_of(streams, corners.y), p2 = position_of(streams, corners.z);
    float3 n0 = normal_of(streams, corners.x), n1 = normal_of(streams, corners.y), n2 = normal_of(streams, corners.z);
    precise float3 position, normal;
    [unroll] for (uint axis = 0u; axis < 3u; axis++) {
        position[axis] = fused(p2[axis], weight2, fused(p1[axis], weight1, legacy(p0[axis], weight0)));
        normal[axis] = fused(n2[axis], weight2, fused(n1[axis], weight1, legacy(n0[axis], weight0)));
    }
    p.position = position;
    p.has_position = true;
    float first = coverage_of(streams, corners.x);
    precise float coverage = fused(first, weight2, fused(first, weight1, legacy(first, weight0)));
    p.coverage = coverage;
    if (!(0.0f < coverage)) return p;

    p.in_loop = true;
    p.key = uint3(view, mask_set, part);
    precise float4 stored = target_at(slots.target_colour)[p.at];
    uint material = uint(legacy(asfloat(0x437f0000u), stored.w));
    precise float4 colour = float4(linear_of(stored.x), linear_of(stored.y), linear_of(stored.z), stored.w);
    p.colour = colour;
    uint low_bits = material & 31u, middle_bits = material & 28u;
    uint barred = 0u;
    if (!(middle_bits == 0u || middle_bits == 4u || middle_bits == 8u || (material & 15u) == 12u)) {
        barred = 0x2000u;
        if (low_bits != 29u) barred = (low_bits - 21u < 2u && 7u < low_bits - 13u) ? 0x400u : 0u;
    }
    p.blends = barred == 0u;

    precise float normal_scale = rsqrt(fused(normal.z, normal.z, fused(normal.x, normal.x, normal.y * normal.y)));
    precise float3 surface = float3(legacy(normal_scale, normal.x), legacy(normal_scale, normal.y), legacy(normal_scale, normal.z));
    p.surface_normal = surface;
    uint tint_index = word_at(slots.class_records, (instance_class >> 16u) * 416u + 356u);
    precise float4 coded = target_at(slots.target_normal)[p.at];
    precise float3 tint = floats3_at(slots.tints, tint_index * 60u);
    uint code_x = uint(legacy(asfloat(0x437f0000u), coded.y));
    uint code_y = uint(legacy(asfloat(0x437f0000u), coded.z));
    uint code_z = uint(legacy(asfloat(0x437f0000u), coded.w));
    uint low_code = (code_y << 8u) | code_x;
    uint high_code = (code_z << 16u) | low_code;
    p.stored_normal = from_octahedral(fused(CODE_UNIT, float(low_code & 0xfffu), -1.0f),
                                      fused(CODE_UNIT, float((high_code >> 12u) & 0xfffu), -1.0f));
    precise float3 inverse_tint = float3(1.0f / tint.x, 1.0f / tint.y, 1.0f / tint.z);
    p.inverse_tint = inverse_tint;
    precise float3 colour_less_tint = float3(colour.x - inverse_tint.x, colour.y - inverse_tint.y, colour.z - inverse_tint.z);
    p.colour_less_tint = colour_less_tint;
    return p;
}

// The blended normal `normal` turned by the rotation that takes the visibility normal `seen` to the
// stored normal `stored`, scaled by `weight`: (y, z, x) of the result.
float3 turn(float3 normal, float3 seen, float3 stored, float weight)
{
    precise float length2 = fused(normal.x, normal.x, fused(normal.y, normal.y, normal.z * normal.z));
    precise float ny = 0.0f, nz = 0.0f, nx = 0.0f;
    if (asfloat(0x3727c5acu) < length2) {
        precise float scale = rsqrt(length2);
        ny = legacy(scale, normal.y);
        nz = legacy(scale, normal.z);
        nx = legacy(scale, normal.x);
    }
    precise float cosine = fused(seen.z, stored.z, fused(seen.x, stored.x, legacy(seen.y, stored.y)));
    precise float rw = 0.0f, rx = 0.0f, ry = 0.0f, rz = 0.0f;
    if (asfloat(0x38d1b717u) <= abs(-1.0f + cosine)) {
        precise float plus = 1.0f + cosine;
        precise float tx = stored.x, ty = stored.y, tz = stored.z;
        if (asfloat(0x38d1b717u) > abs(plus)) {
            bool z_most = abs(seen.z) > abs(seen.x) && abs(seen.z) > abs(seen.y);
            ty = z_most ? 1.0f : 0.0f;
            tz = z_most ? 0.0f : 1.0f;
            tx = 0.0f;
        }
        precise float a = legacy(ty, seen.z), b = legacy(tz, seen.x), c = legacy(tx, seen.y);
        rw = -1.0f + plus;
        ry = fused(tz, seen.y, -a);
        rx = fused(tx, seen.z, -b);
        rz = fused(ty, seen.x, -c);
    }
    precise float qx = legacy(rx, weight), qy = legacy(ry, weight), qw = fused(rw, weight, 1.0f), qz = legacy(rz, weight);
    precise float scale = rsqrt(fused(qz, qz, fused(qw, qw, fused(qy, qy, qx * qx))));
    precise float ux = legacy(scale, qx), uy = legacy(scale, qy), uz = legacy(scale, qz), uw = legacy(qw, scale);
    precise float a0 = legacy(ux, ny), a1 = legacy(uy, nx), a2 = legacy(uz, nz);
    precise float b0 = fused(uy, nz, -a0), b1 = fused(uz, ny, -a1), b2 = fused(ux, nx, -a2);
    b0 = fused(uw, nx, b0);
    b1 = fused(uw, nz, b1);
    b2 = fused(uw, ny, b2);
    precise float c0 = legacy(b0, uy), c1 = legacy(b1, uz);
    c0 = fused(b2, uz, -c0);
    precise float c2 = fused(b0, ux, -c1);
    precise float c3 = legacy(b2, ux);
    nz = fused(2.0f, c0, nz);
    ny = fused(2.0f, c2, ny);
    c3 = fused(b1, uy, -c3);
    nx = fused(2.0f, c3, nx);
    return float3(ny, nz, nx);
}

// What the targets take from a lane's decals: the blend, its weights, and the turned normal.
struct Result
{
    Blend blend;
    float colour_weight, values_weight, normal_weight, rest_weight;
    float3 turned;
};


// The decals of the lane's own walk `choice`, applied to the pixel `p` in order, lowest first, a decal a
// round and a round for each move to the next word, and what they leave for the targets.
Result run_decals(Pixel p, Choice choice)
{
    Blend blend;
    blend.colour = p.colour.xyz;
    blend.colour_keep = 1.0f;
    blend.value_a = 0.0f;
    blend.value_b = 0.0f;
    blend.values_keep = 1.0f;
    blend.least = 1.0f;
    blend.normal = 0.0f;
    blend.normal_keep = 1.0f;
    uint word = 0u;
    uint bits = choice.walk.x;
    [loop] for (uint round = 0u; round < MOST_ROUNDS; round++) {
        if (bits == 0u) {
            word++;
            if (word > 3u) break;
            bits = pick(choice.walk, word);
            continue;
        }
        uint bit = firstbitlow(bits);
        bits ^= 1u << bit;
        apply_decal(choice, p, (word << 5u) + bit, round, uniform_round(round), blend);
    }

    Result result;
    result.blend = blend;
    precise float colour_weight = legacy(1.0f - blend.colour_keep, p.coverage);
    precise float values_weight = legacy(1.0f - blend.values_keep, p.coverage);
    precise float normal_weight = legacy(1.0f - blend.normal_keep, p.coverage);
    precise float rest = legacy(blend.least, p.coverage);
    result.colour_weight = colour_weight;
    result.values_weight = values_weight;
    result.normal_weight = normal_weight;
    result.turned = turn(blend.normal, p.seen_normal, p.stored_normal, rest);
    precise float rest_weight = 1.0f - rest;
    result.rest_weight = rest_weight;
    return result;
}

// Lane `lane`'s turned normal where it ran the loop, else zero, as the console's swizzle reads a lane
// outside it.
float3 turned_of(uint lane) { return (shared_marks[lane] & MARK_LOOP) != 0u ? shared_turned[lane] : float3(0.0f, 0.0f, 0.0f); }

// The targets' new values for pixel `p` from what its decals left, `r`: the normal coded 12:12
// octahedral and read back, the turned normal's spread over the quad, and the six targets blended in
// place.
void store_targets(Pixel p, Result r)
{
    precise float ny = r.turned.x, nz = r.turned.y, nx = r.turned.z;
    precise float spread_gain = float_at(slots.frame, 0x620u), luma_low = float_at(slots.frame, 0x6c0u), luma_high = float_at(slots.frame, 0x6c4u);
    precise float luma_range = 1.0f / (luma_high - luma_low);
    precise float3 corner = turned_of(p.quad), across = turned_of(p.quad + 1u), down = turned_of(p.quad + 2u);
    precise float sum_inverse = 1.0f / ((abs(nz) + abs(ny)) + abs(nx));
    precise float fold_y = legacy(ny, sum_inverse), fold_z = legacy(nz, sum_inverse), fold = saturate(legacy(nx, -sum_inverse));
    fold_y = (0.0f <= fold_y) ? fold : -fold;
    fold_z = (0.0f <= fold_z) ? fold : -fold;
    fold_y = fused(ny, sum_inverse, fold_y);
    fold_z = fused(nz, sum_inverse, fold_z);
    uint code_y = uint(fused(asfloat(0x44fff000u), fold_y, asfloat(0x44fff000u)));
    uint code_z = uint(fused(asfloat(0x44fff000u), fold_z, asfloat(0x44fff000u)));
    uint packed = (code_z << 12u) | code_y;
    uint low = (((packed >> 8u) & 0xffu) << 8u) | (code_y & 0xffu);
    uint high = (((packed >> 16u) & 0xffu) << 16u) | low;
    precise float back_x = fused(CODE_UNIT, float(low & 0xfffu), -1.0f);
    precise float back_y = fused(CODE_UNIT, float((high >> 12u) & 0xfffu), -1.0f);
    precise float down_y = down.y - corner.y, across_y = across.y - corner.y, down_x = down.x - corner.x, across_x = across.x - corner.x;
    precise float down_z = down.z - corner.z, across_z = across.z - corner.z;
    precise float down_length = fused(down_z, down_z, fused(down_x, down_x, down_y * down_y));
    precise float across_length = fused(across_z, across_z, fused(across_x, across_x, across_y * across_y));
    precise float back_z = (1.0f - abs(back_x)) - abs(back_y);
    precise float brightest = max(max(r.blend.colour.x, r.blend.colour.y), r.blend.colour.z) - luma_low;
    precise float range = isinf(luma_range) ? abs(luma_range) : luma_range;
    precise float back_fold = saturate(-back_z);
    precise float spread = down_length + across_length;
    precise float back_y_folded = ((0.0f <= back_y) ? -back_fold : back_fold) + back_y;
    range = saturate(legacy(range, brightest));
    precise float keep = saturate(1.0f - r.blend.value_a);
    precise float out_green = legacy(keep, r.blend.colour.y);
    precise float back_x_folded = ((0.0f <= back_x) ? -back_fold : back_fold) + back_x;
    precise float out_blue = legacy(keep, r.blend.colour.z);
    precise float out_red = legacy(keep, r.blend.colour.x);
    precise float gain = spread_gain + 1.0f;
    const float dim = asfloat(0xbd2a64c3u);
    precise float dim_blue = fused(dim, range, r.blend.colour.z);
    precise float dim_red = fused(dim, range, r.blend.colour.x);
    precise float dim_one = fused(dim, range, 1.0f);
    precise float dim_green = fused(dim, range, r.blend.colour.y);
    precise float spread_turns = legacy(asfloat(0x3e22f983u), spread);
    precise float back_length = back_y_folded * back_y_folded;
    precise float red_left = fused(r.blend.value_a, -dim_red, dim_one);
    precise float green_left = fused(r.blend.value_a, -dim_green, dim_one);
    precise float spread_gained = legacy(spread_turns, gain);
    precise float blue_left = fused(-dim_blue, r.blend.value_a, dim_one);
    back_length = fused(back_x_folded, back_x_folded, back_length);
    red_left = sqrt(red_left);
    spread_gained = min(asfloat(0x3e3851ecu), spread_gained);
    back_length = fused(back_z, back_z, back_length);
    green_left = sqrt(green_left);
    precise float signed_weight = p.blends ? r.rest_weight : 0.0f;
    precise float blue_root = sqrt(blue_left);
    precise float red_rest = 1.0f - red_left;
    precise float spread_root = sqrt(spread_gained);
    green_left = 1.0f - green_left;
    precise float back_scale = rsqrt(back_length);
    precise float blue_rest = 1.0f - blue_root;
    precise float out_reflect_y = sqrt(green_left);
    precise float roughness = spread_root + r.blend.value_b;
    precise float half_z = 0.5f * back_z;
    precise float half_scale = 0.5f * back_scale;
    precise float out_reflect_z = sqrt(blue_rest);
    precise float out_normal_x = saturate(1.0f - roughness);
    precise float code_out_z = fused(half_z, back_scale, 0.5f);
    precise float code_out_y = fused(half_scale, back_y_folded, 0.5f);
    precise float out_reflect_x = sqrt(red_rest);
    precise float code_out_x = fused(half_scale, back_x_folded, 0.5f);

    RWTexture2D<float4> colour_target = target_at(slots.target_colour);
    precise float4 colour_out = float4(srgb_of(out_red), srgb_of(out_green), srgb_of(out_blue), p.colour.w);
    colour_target[p.at] = colour_out;
    RWTexture2D<float4> normal_target = target_at(slots.target_normal);
    precise float4 value = normal_target[p.at];
    value.x = fused(out_normal_x - value.x, r.values_weight, value.x);
    normal_target[p.at] = value;
    RWTexture2D<float4> reflect_target = target_at(slots.target_reflect);
    value = reflect_target[p.at];
    precise float reflect_dx = out_reflect_x - value.x, reflect_dy = out_reflect_y - value.y, reflect_dz = out_reflect_z - value.z;
    value.x = fused(reflect_dx, r.colour_weight, value.x);
    value.y = fused(reflect_dy, r.colour_weight, value.y);
    value.z = fused(reflect_dz, r.colour_weight, value.z);
    reflect_target[p.at] = value;
    RWTexture2D<float4> signed_target = target_at(slots.target_signed);
    value = signed_target[p.at];
    precise float signed_scale = float_at(slots.frame, 0x134u);
    precise float s = fused(value.x, 2.0f, -1.0f);
    precise float s_abs = legacy(asfloat(0x40384a12u), abs(s));
    s = legacy(s_abs, s);
    s_abs = 1.0f / legacy(asfloat(0x40384a12u), signed_scale);
    precise float s_weighted = legacy(legacy(signed_scale, s), signed_weight);
    s = legacy(fused(s, signed_scale, -s_weighted), s_abs);
    s_weighted = sqrt(abs(s));
    s = asfloat((asuint(s) & 0x80000000u) | (asuint(s_weighted) & 0x7fffffffu));
    value.x = saturate(fused(s, 0.5f, 0.5f));
    signed_target[p.at] = value;
    RWTexture2D<float4> code_target = target_at(slots.target_code);
    value = code_target[p.at];
    precise float code_dx = code_out_x - value.x, code_dy = code_out_y - value.y, code_dz = code_out_z - value.z;
    value.w = legacy(value.w, 1.0f - r.normal_weight);
    value.x = fused(code_dx, r.normal_weight, value.x);
    value.y = fused(code_dy, r.normal_weight, value.y);
    value.z = fused(code_dz, r.normal_weight, value.z);
    code_target[p.at] = value;
    RWTexture2D<float4> shade_target = target_at(slots.target_shade);
    value = shade_target[p.at];
    precise float4 shaded = float4(fused(r.values_weight, -value.x, value.x), fused(r.values_weight, -value.y, value.y),
                                   fused(r.values_weight, -value.z, value.z), legacy(value.w, 1.0f - r.values_weight));
    shade_target[p.at] = shaded;
}

// One tile: each thread's pixel, the console wave's exchanges before the decals, the rounds' verdicts and
// the turned normals after them, and the targets of the pixels in the loop.
[shader("compute")]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    uint place;
    if (!tile_of(group, place)) return;
    read_slots();
    uint4 counts = row_of(slots.rows, 0u);
    uint tile = counts.z * counts.w + ~place;
    uint word = rw_bytes_at(slots.tiles).Load(tile * 4u);
    if (word == 0xffffffffu) return;

    Pixel p = gather_pixel(thread, tile, word);
    Choice choice = (Choice)0;
    if (p.in_loop) choice = choice_of(p.key, p.tile_mask);
    if (thread == 0u) {
        [unroll] for (uint at = 0u; at < 5u; at++) shared_rounds[at] = 0xffffffffu;
    }
    shared_position[thread] = p.position;
    shared_view[thread] = p.view;
    shared_key[thread] = p.key;
    shared_walk[thread] = choice.walk;
    shared_marks[thread] = (p.inside ? MARK_INSIDE : 0u) | (p.has_position ? MARK_POSITION : 0u) |
                           (p.has_view ? MARK_VIEW : 0u) | (p.in_loop ? MARK_LOOP : 0u);
    GroupMemoryBarrierWithGroupSync();

    judge_rounds(p, thread);
    GroupMemoryBarrierWithGroupSync();

    Result r = (Result)0;
    if (p.in_loop) r = run_decals(p, choice);
    shared_turned[thread] = r.turned;
    GroupMemoryBarrierWithGroupSync();
    if (!p.in_loop) return;
    store_targets(p, r);
}
