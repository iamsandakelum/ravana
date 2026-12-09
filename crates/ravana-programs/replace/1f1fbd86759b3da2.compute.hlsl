// 1f1fbd86759b3da2, compute: the projected decals' classification of a tile, scalarized. A group is one 8 x 8 tile
// of the tile list (table 1 +0x60, a word a tile, the group's own) and one console wave, lane 8 y + x. Each pixel
// inside the target rebuilds its position from the triangle its visibility texel names. The tile's valid pixels
// are bounded by one sphere, their mean position and the largest distance from it, and the 128 decals of the mask
// the first valid pixel's view and mask set choose are tested against it, two a thread. The tile's four mask words
// (table 1 +0x40) get a bit for each decal whose sphere meets the tile's; a tile with none leaves the list, its
// word written -1.
//
// What the console wave shares goes through group memory: every lane's position and part before one barrier,
// from which each thread makes the sums, the count, the first valid lane and the radius itself, with the
// console's arithmetic (the sums a pairwise tree over the lanes in order); the decals' bits by atomic OR before a
// second barrier, after which threads 0 to 3 store the four words. Both barriers are reached by every thread: a
// group ends early only as a whole (its tile word -1, or no pixel of the tile inside the target).
//
// Arithmetic as translations do it: the console's fused multiply-adds go through fused; a legacy product with a
// zero factor is +0; every other float operation is precise.
//
// Bindings as the translation declares them: user data 7 the groups along X of a folded dispatch, 8 and 9 the
// places of tables 1 and 0 among the tables' lists the host binds at t247 of space 1; both heaps by index, a
// table's view at the slot its list's word names, at most the null slot, and an index or vertex buffer at the
// slot its object's descriptor word names, at most the view of nothing that ends the title slots, as in
// translations.
//
// interface: user data b0 space0 10 dwords [7:DispatchFold/0/0 8:TableList/1/0 9:TableList/0/0]; constant buffers b space1 []; raw views t space1 [247]; raw views u space1 []; structures t space1 []; ordered views from u0 of spaces []; samplers none space0 []

cbuffer UserData : register(b0, space0) { uint4 user[3]; };
ByteAddressBuffer lists : register(t247, space1);

// The console's fused multiply-add, compiled apart and linked in, so precise leaves it to the card as a
// translation's.
float fused(float a, float b, float c);

// Rows of a constant view.
struct Rows { uint4 row[4096]; };

static const uint NULL_SLOT = 999999u;
static const uint TITLE_SLOTS = 737855u;
static const uint FOLD_ROW = 65535u;

// The bytes of a decal record and of a view record, as the program strides them.
static const uint DECAL_BYTES = 420u;
static const uint VIEW_BYTES = 1472u;

// The group's index in the dispatch the title asked for, from its id and the groups a folded dispatch asked
// for, which the host lays out in rows of at most 65,535; false for a group past them.
bool group_of(uint3 id, out uint group)
{
    uint asked = user[1].w;
    uint rows = asked == 0u ? 1u : (asked + (FOLD_ROW - 1u)) / FOLD_ROW;
    uint across = (asked + rows - 1u) / rows;
    uint folded = (id.y % rows) * across + id.x;
    group = asked == 0u ? id.x : folded;
    return asked == 0u || folded < asked;
}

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

// Views of a heap slot, typed as the translation types them; the lane ones indexed per lane.
ByteAddressBuffer bytes_at(uint slot) { ByteAddressBuffer view = ResourceDescriptorHeap[slot]; return view; }
ByteAddressBuffer lane_bytes_at(uint slot) { ByteAddressBuffer view = ResourceDescriptorHeap[NonUniformResourceIndex(slot)]; return view; }
RWByteAddressBuffer rw_bytes_at(uint slot) { RWByteAddressBuffer view = ResourceDescriptorHeap[slot]; return view; }
Buffer<float4> lane_elements_at(uint slot) { Buffer<float4> view = ResourceDescriptorHeap[NonUniformResourceIndex(slot)]; return view; }
Texture2D<float4> texture_at(uint slot) { Texture2D<float4> view = ResourceDescriptorHeap[slot]; return view; }

// Row `row_index` of the constant view at heap slot `slot`.
uint4 constant_row(uint slot, uint row_index)
{
    ConstantBuffer<Rows> rows = ResourceDescriptorHeap[slot];
    return rows.row[row_index];
}

// The console's legacy product: a zero factor gives +0.
float legacy(float a, float b) { precise float product = a * b; return (a == 0.0f || b == 0.0f) ? 0.0f : product; }

// The corners of face `face` of the object whose index descriptor word is `word`: three entries a triangle
// of a typed buffer; for a negative word, a packed buffer of a header, a word a triangle (its group and
// three 7-bit offsets), a base a group and 16-bit indices.
uint3 corners_of(uint word, uint face)
{
    if (int(word) >= 0) {
        Buffer<float4> entries = lane_elements_at(word_slot(word));
        uint first = 3u * face;
        return uint3(asuint(entries.Load(first).x), asuint(entries.Load(first + 1u).x), asuint(entries.Load(first + 2u).x));
    }
    ByteAddressBuffer packed = lane_bytes_at(word_slot(word));
    uint entry = packed.Load((((packed.Load(0u) << 4u) & 0x1ffff0u) | 12u) + (face << 2u));
    uint2 header = packed.Load2(0u);
    uint2 group = packed.Load2(((entry >> 17u) & 0x7ff0u) + 12u);
    uint base = (((header.x << 4u) & 0x1ffff0u) | 12u) + (header.y << 2u) + ((((group.x << 2u) & 0x10000u) | (group.y & 0xffffu)) << 1u);
    uint3 index_bytes = base + uint3((entry << 1u) & 0xfeu, (entry >> 6u) & 0xfeu, (entry >> 13u) & 0xfeu);
    uint3 corners;
    [unroll] for (uint corner = 0u; corner < 3u; corner++) {
        uint pair = packed.Load(index_bytes[corner] & 0x7ffffffcu);
        corners[corner] = ((index_bytes[corner] >> 1u) & 1u) == 1u ? (pair >> 16u) : (pair & 0xffffu);
    }
    return corners;
}

// An object's vertex streams: the word for positions (byte 0), a format in bits 0-4, a stride and an
// offset; and for quantised positions a base (byte 96), an axis order (108) and a scale (112).
struct Streams
{
    uint slot;
    uint position;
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
    streams.base = 0.0f; streams.order = 0u; streams.scale = 0.0f;
    if ((streams.position & 31u) == 2u) {
        uint4 quantised = layout.Load4(96u);
        streams.base = asfloat(quantised.xyz); streams.order = quantised.w;
        streams.scale = asfloat(layout.Load3(112u));
    }
    return streams;
}

// Vertex `vertex`'s position: three floats (format 3), or 24, 24 and 16 bits each scaled and moved (format
// 2), ordered by the axis order and reversed; zero for any other format.
float3 position_of(Streams streams, uint vertex)
{
    uint format = streams.position & 31u;
    uint stride = (streams.position >> 3u) & 60u;
    uint offset = stride * vertex + ((streams.position >> 7u) & 0x1fffffcu);
    ByteAddressBuffer data = lane_bytes_at(streams.slot);
    if (format == 3u) return asfloat(data.Load3(offset));
    if (format != 2u) return float3(0.0f, 0.0f, 0.0f);
    uint2 bits = data.Load2(offset);
    precise float x = fused(float(bits.x >> 8u), streams.scale.x, streams.base.x);
    precise float y = fused(float((bits.x & 0xffu) | ((bits.y & 0xffffu) << 8u)), streams.scale.y, streams.base.y);
    precise float z = fused(float(bits.y >> 16u), streams.scale.z, streams.base.z);
    precise float3 ordered = float3(x, y, z);
    if (streams.order == 1u) ordered = float3(x, z, y);
    else if (streams.order != 0u) ordered = float3(z, y, x);
    return ordered.zyx;
}

// The pixel (`pixel_x`, `pixel_y`)'s position and whether it is valid: its visibility texel names a triangle
// (19 bits of x), its instance (the high 16 bits of y) and its object plus 1 (the low 16), and two barycentric
// counts of 24 bits (z, w). A pixel is valid with an object, an instance whose key names a view, and a mask set
// below 64. `part` is its mask set, view and decal part.
bool pixel_position(uint table0, uint table1, uint constants_slot, uint pixel_x, uint pixel_y, out float3 position, out uint4 part)
{
    position = float3(0.0f, 0.0f, 0.0f);
    part = uint4(0u, 0u, 0u, 0u);
    uint4 visibility = asuint(texture_at(listed_slot(table1, 0x20u)).Load(int3(pixel_x, pixel_y, 0)));
    if (visibility.y == 0u) return false;
    uint2 field_masks = constant_row(constants_slot, 1u).xy;
    uint object = (visibility.y & 0xffffu) - 1u;
    uint key = bytes_at(listed_slot(table0, 0x560u)).Load((visibility.y >> 16u) * 48u + 32u) & 0xffffu;
    RWByteAddressBuffer objects = rw_bytes_at(listed_slot(table0, 0xd80u));
    bool has_object = (visibility.y & 0xffffu) != 0u;
    uint fields = 0u;
    if (has_object) fields = objects.Load(object * 12u + 8u);
    uint view = bytes_at(listed_slot(table0, 0x3c0u)).Load(key * 8u);
    uint mask_set = (fields & field_masks.x) >> (firstbitlow(field_masks.x) & 31u);
    if (!(key != 0u && view != 0xffffffffu && mask_set < 64u)) return false;
    uint index_word = 0u, vertex_word = 0u;
    if (has_object) {
        index_word = objects.Load(object * 12u);
        vertex_word = objects.Load(object * 12u + 4u);
    }
    const float count_unit = asfloat(0x33800001u);
    precise float count_z = float(visibility.z & 0xffffffu);
    precise float count_w = float(visibility.w & 0xffffffu);
    precise float weight_1 = saturate(count_unit * count_w);
    precise float weight_0 = saturate(count_unit * count_z);
    precise float weight_2 = saturate(-count_z * count_unit + 1.0f) - weight_1;
    uint decal_part = (fields & field_masks.y) >> (firstbitlow(field_masks.y) & 31u);
    uint3 corners = corners_of(index_word, visibility.x & 0x7ffffu);
    Streams streams = streams_of(vertex_word);
    float3 corner_0 = position_of(streams, corners.x), corner_1 = position_of(streams, corners.y), corner_2 = position_of(streams, corners.z);
    precise float3 blended;
    [unroll] for (uint axis = 0u; axis < 3u; axis++) blended[axis] = fused(corner_2[axis], weight_2, fused(corner_1[axis], weight_1, legacy(corner_0[axis], weight_0)));
    position = blended;
    part = uint4(mask_set, view, decal_part, 0u);
    return true;
}

// Each lane's position (its three floats' bits, 0 for a lane that is not valid) and 1 where it is valid.
groupshared uint4 lane_positions[64];

// Each lane's mask set, view and decal part.
groupshared uint4 lane_parts[64];

// The tile's mask, a bit a decal: the console's group memory words 0 to 3.
groupshared uint mask_words[4];

// The sum of the 64 lanes' positions as the console's reduction adds them: a pairwise tree over the lanes in
// order.
float3 lane_sum()
{
    precise float3 eighths[8];
    [unroll] for (uint eighth = 0u; eighth < 8u; eighth++) {
        precise float3 positions[8];
        [unroll] for (uint lane = 0u; lane < 8u; lane++) positions[lane] = asfloat(lane_positions[8u * eighth + lane].xyz);
        eighths[eighth] = ((positions[0] + positions[1]) + (positions[2] + positions[3])) + ((positions[4] + positions[5]) + (positions[6] + positions[7]));
    }
    precise float3 total = ((eighths[0] + eighths[1]) + (eighths[2] + eighths[3])) + ((eighths[4] + eighths[5]) + (eighths[6] + eighths[7]));
    return total;
}

// A valid lane's squared distance from the mean.
float squared_distance(float3 position, float3 mean)
{
    precise float dy = position.y - mean.y;
    precise float dx = position.x - mean.x;
    precise float dz = position.z - mean.z;
    precise float distance2 = fused(dz, dz, fused(dx, dx, dy * dy));
    return distance2;
}

// A group's tile: its word, the pixel of each thread, the sphere of the valid pixels, the decals tested against
// it, the mask words stored and the tile taken out of the list where no decal meets it.
[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 group_id : SV_GroupID, uint thread : SV_GroupIndex)
{
    uint group;
    if (!group_of(group_id, group)) return;
    uint table0 = user[2].y, table1 = user[2].x;
    uint tile = group;
    uint tiles_slot = listed_slot(table1, 0x60u);
    uint tile_word = rw_bytes_at(tiles_slot).Load(tile * 4u);
    if (tile_word == 0xffffffffu) return;
    if (thread < 4u) mask_words[thread] = 0u;
    uint constants_slot = listed_slot(table1, 0x80u);
    uint4 target_size = constant_row(constants_slot, 0u);
    uint tile_x = (tile_word << 3u) & 0x7fff8u, tile_y = ((tile_word >> 16u) & 0xffffu) << 3u;
    if (target_size.y <= tile_y || target_size.x <= tile_x) return;
    uint pixel_x = (thread & 7u) | tile_x, pixel_y = tile_y + (thread >> 3u);
    bool inside = !(target_size.y <= pixel_y || target_size.x <= pixel_x);
    float3 position = float3(0.0f, 0.0f, 0.0f);
    uint4 part = uint4(0u, 0u, 0u, 0u);
    bool valid = false;
    if (inside) valid = pixel_position(table0, table1, constants_slot, pixel_x, pixel_y, position, part);
    lane_positions[thread] = valid ? uint4(asuint(position), 1u) : uint4(0u, 0u, 0u, 0u);
    lane_parts[thread] = part;
    GroupMemoryBarrierWithGroupSync();
    if (inside) {
        uint count = 0u, first_valid = 64u;
        [loop] for (uint lane = 0u; lane < 64u; lane++) {
            uint lane_valid = lane_positions[lane].w;
            count += lane_valid;
            if (lane_valid != 0u && first_valid == 64u) first_valid = lane;
        }
        if (count != 0u) {
            float3 sum = lane_sum();
            precise float count_reciprocal = 1.0f / float(count & 0xffu);
            precise float3 mean = sum * count_reciprocal;
            precise float farthest2 = asfloat(0xff800000u);
            [loop] for (uint other = 0u; other < 64u; other++) {
                uint4 other_position = lane_positions[other];
                if (other_position.w != 0u) farthest2 = max(farthest2, squared_distance(asfloat(other_position.xyz), mean));
            }
            precise float radius = sqrt(farthest2);
            uint4 first_part = lane_parts[first_valid];
            uint mask_set = first_part.x, view = first_part.y, decal_part = first_part.z;
            uint view_record = view * VIEW_BYTES;
            ByteAddressBuffer views = bytes_at(listed_slot(table0, 0x500u));
            uint4 decal_mask = views.Load4(view_record + (mask_set << 4u) + 448u);
            float3 origin = asfloat(views.Load3(view_record + 128u));
            float3 extent = asfloat(views.Load3(view_record + 144u));
            uint first_decal = views.Load(view_record + 160u);
            ByteAddressBuffer decals = bytes_at(listed_slot(table0, 0x220u));
            Texture2D<float4> boxes = texture_at(listed_slot(table0, 0x760u));
            precise float3 cell = float3(asfloat(0x3a001002u) * extent.x,
                                         asfloat(0x3a802008u) * extent.y,
                                         asfloat(0x3a001002u) * extent.z);
            precise float3 relative = mean - origin;
            uint half_offset = 0xc0u + 0x5cu * decal_part;
            [loop] for (uint decal = thread;;) {
                uint mask_word = (decal >> 5u) == 3u ? decal_mask.w : (decal >> 5u) == 2u ? decal_mask.z : (decal >> 5u) == 1u ? decal_mask.y : decal_mask.x;
                uint bit = 1u << (decal & 31u);
                if ((mask_word & bit) != 0u) {
                    uint record = (first_decal + decal) * DECAL_BYTES;
                    int box_x = int(asfloat(decals.Load(record)));
                    uint half_word = decals.Load(record + half_offset);
                    precise float scale = asfloat(decals.Load(record + 12u));
                    precise float reach = fused(f16tof32(half_word), scale, radius);
                    precise float reach2 = reach * reach;
                    uint box = asuint(boxes.Load(int3(box_x, view, 0)).x);
                    precise float dy = fused(float((box >> 11u) & 0x3ffu) + 0.5f, -cell.y, relative.y);
                    precise float dx = fused(float(box >> 21u) + 0.5f, -cell.x, relative.x);
                    precise float dz = fused(float(box & 0x7ffu) + 0.5f, -cell.z, relative.z);
                    precise float distance2 = fused(dz, dz, fused(dx, dx, dy * dy));
                    precise bool hit = distance2 <= reach2;
                    if (hit) InterlockedOr(mask_words[decal >> 5u], bit);
                }
                decal += 64u;
                if (decal > 127u) break;
            }
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (inside && thread < 4u) {
        uint masks_slot = listed_slot(table1, 0x40u);
        rw_bytes_at(masks_slot).Store(tile * 16u + (thread << 2u), mask_words[thread]);
    }
    if (thread == 0u && (mask_words[0] | mask_words[1] | mask_words[2] | mask_words[3]) == 0u) {
        rw_bytes_at(tiles_slot).Store(tile * 4u, 0xffffffffu);
    }
}
