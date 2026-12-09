// b96880482a17f632, compute: the projected decals' classification of a tile, vectorized. A group is one 8 x 8
// tile of the tile list (table 1 +0x60, a word a tile), taken from the list's end: group g reads entry
// z w - 1 - g, where z and w are words 2 and 3 of row 0 of the constant view at table 1 +0x80. Thread t is
// console lane t, its pixel 8 y + x of the tile. Each pixel inside the target rebuilds its position and
// normal from the triangle its visibility texel names and walks the decals of its own view's mask set,
// lowest first, until one holds it: inside the decal's box, a unit sphere after its part's half size and
// scale, and facing the pixel's normal. Threads 0 to 3 inside the target store the tile's four mask words
// (table 1 +0x40) all ones; a tile in which no pixel is held leaves the list, its word written -1.
//
// The console wave's one exchange goes through group memory: each thread's hit before the program's one
// barrier, after which thread 0 ORs the 64. A group ends early only as a whole (its tile word -1, or no
// pixel of the tile inside the target), before the barrier.
//
// Arithmetic as translations do it: the console's fused multiply-adds go through fused; a legacy product
// with a zero factor is +0; every other float operation is precise.
//
// Bindings as the translation declares them: user data 7 the groups along X of a folded dispatch, 8 and 9
// the places of tables 1 and 0 among the tables' lists the host binds at t247 of space 1; both heaps by
// index, a table's view at the slot its list's word names, at most the null slot, and a loaded descriptor
// word's at the word, where a title slot at or past those the card's heap keeps reads the view of nothing
// that ends them, as in translations.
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
// nothing that ends the title slots the card's heap keeps, and at most the null slot.
uint word_slot(uint word)
{
    uint index = (word << 5u) >> 5u;
    return min(min(index, TITLE_SLOTS), NULL_SLOT);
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

// Heap slots of the views a pixel reads, from table 0, and the field masks of its object's mask set and
// decal part, row 1 of the constant view.
struct Slots
{
    uint objects, instances, key_views, views, decals, boxes;
    uint2 field_masks;
};

// The corners of face `face` of the object whose index descriptor word is `word`: three entries a triangle
// of a typed buffer; for a negative word, a packed buffer of a header, a word a triangle (its group and
// three 7-bit offsets), a base a group and 16-bit indices.
uint3 corners_of(uint word, uint face)
{
    uint slot = word_slot(word);
    if (int(word) >= 0) {
        Buffer<float4> entries = lane_elements_at(slot);
        uint first = 3u * face;
        return uint3(asuint(entries.Load(first).x), asuint(entries.Load(first + 1u).x), asuint(entries.Load(first + 2u).x));
    }
    ByteAddressBuffer packed = lane_bytes_at(slot);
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

// An object's vertex streams: the words for positions (byte 0) and normals (byte 8), each a format in bits
// 0-4, a stride and an offset; and for quantised positions a base (byte 96), an axis order (108) and a
// scale (112).
struct Streams
{
    uint slot;
    uint position, normal;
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
    streams.normal = layout.Load(8u);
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

// The unit vector the octahedral pair `x`, `y` in [-1, 1] codes.
float3 from_octahedral(precise float x, precise float y)
{
    precise float z = (1.0f - abs(x)) - abs(y);
    precise float fold = saturate(-z);
    precise float y_folded = ((0.0f <= y) ? -fold : fold) + y;
    precise float x_folded = ((0.0f <= x) ? -fold : fold) + x;
    precise float length2 = fused(z, z, fused(x_folded, x_folded, legacy(y_folded, y_folded)));
    precise float scale = rsqrt(length2);
    return float3(legacy(x_folded, scale), legacy(y_folded, scale), legacy(scale, z));
}

// Vertex `vertex`'s normal: octahedral from 10:10 bits for a negative word, else 8:8 (format 1); three
// signed 10-bit units (format 7); zero for any other format.
float3 normal_of(Streams streams, uint vertex)
{
    uint format = streams.normal & 31u;
    if (format != 1u && format != 7u) return float3(0.0f, 0.0f, 0.0f);
    uint stride = (streams.normal >> 3u) & 60u;
    uint offset = stride * vertex + ((streams.normal >> 7u) & 0x1fffffcu);
    uint bits = lane_bytes_at(streams.slot).Load(offset);
    const float ten = asfloat(0x3b002008u);
    const float eight = asfloat(0x3c008081u);
    if (format == 7u)
        return float3(fused(ten, float(bits & 0x3ffu), -1.0f), fused(ten, float((bits >> 10u) & 0x3ffu), -1.0f),
                      fused(ten, float((bits >> 20u) & 0x3ffu), -1.0f));
    if (int(bits) < 0)
        return from_octahedral(fused(ten, float(bits & 0x3ffu), -1.0f), fused(ten, float((bits >> 10u) & 0x3ffu), -1.0f));
    return from_octahedral(fused(eight, float(bits & 0xffu), -1.0f), fused(eight, float((bits >> 8u) & 0xffu), -1.0f));
}

// Whether a decal of the mask set of the pixel (`pixel_x`, `pixel_y`) holds it. Its visibility texel names
// a triangle (19 bits of x), its instance (the high 16 bits of y) and its object plus 1 (the low 16), and two
// barycentric counts of 24 bits (z, w); a pixel with no object, no key, a key that names no view or a mask
// set past 63 is held by none. Each decal its view's mask set walks, lowest first, is tested until one
// holds it.
bool pixel_hit(Slots slots, uint pixel_x, uint pixel_y, uint visibility_slot)
{
    uint4 visibility = asuint(texture_at(visibility_slot).Load(int3(pixel_x, pixel_y, 0)));
    if (visibility.y == 0u) return false;
    uint object = (visibility.y & 0xffffu) - 1u;
    uint key = bytes_at(slots.instances).Load((visibility.y >> 16u) * 48u + 32u) & 0xffffu;
    uint fields = rw_bytes_at(slots.objects).Load(object * 12u + 8u);
    uint view = bytes_at(slots.key_views).Load(key * 8u);
    uint mask_set = (fields & slots.field_masks.x) >> (firstbitlow(slots.field_masks.x) & 31u);
    if (!(key != 0u && view != 0xffffffffu && mask_set < 64u)) return false;
    uint index_word = rw_bytes_at(slots.objects).Load(object * 12u);
    uint vertex_word = rw_bytes_at(slots.objects).Load(object * 12u + 4u);
    const float count_unit = asfloat(0x33800001u);
    precise float count_z = float(visibility.z & 0xffffffu);
    precise float count_w = float(visibility.w & 0xffffffu);
    precise float weight_1 = saturate(legacy(count_unit, count_w));
    precise float weight_0 = saturate(legacy(count_unit, count_z));
    precise float weight_2 = saturate(legacy(-count_z, count_unit) + 1.0f) - weight_1;
    uint decal_part = (fields & slots.field_masks.y) >> (firstbitlow(slots.field_masks.y) & 31u);
    uint3 corners = corners_of(index_word, visibility.x & 0x7ffffu);
    Streams streams = streams_of(vertex_word);
    float3 corner_0 = position_of(streams, corners.x), corner_1 = position_of(streams, corners.y), corner_2 = position_of(streams, corners.z);
    float3 normal_0 = normal_of(streams, corners.x), normal_1 = normal_of(streams, corners.y), normal_2 = normal_of(streams, corners.z);
    precise float3 position, normal;
    [unroll] for (uint axis = 0u; axis < 3u; axis++) {
        position[axis] = fused(corner_2[axis], weight_2, fused(corner_1[axis], weight_1, legacy(corner_0[axis], weight_0)));
        normal[axis] = fused(normal_2[axis], weight_2, fused(normal_1[axis], weight_1, legacy(normal_0[axis], weight_0)));
    }
    uint view_record = view * VIEW_BYTES;
    ByteAddressBuffer views = bytes_at(slots.views);
    uint4 decal_mask = views.Load4(view_record + (mask_set << 4u) + 448u);
    float3 origin = asfloat(views.Load3(view_record + 128u));
    float3 extent = asfloat(views.Load3(view_record + 144u));
    uint first_decal = views.Load(view_record + 160u);
    precise float3 relative = position - origin;
    precise float3 cell = float3(legacy(extent.x, asfloat(0x3a001002u)),
                                 legacy(extent.y, asfloat(0x3a802008u)),
                                 legacy(extent.z, asfloat(0x3a001002u)));
    uint half_offset = 0xc0u + 0x5cu * decal_part;
    ByteAddressBuffer decals = bytes_at(slots.decals);
    Texture2D<float4> boxes = texture_at(slots.boxes);
    [loop] for (uint quarter = 0u; quarter < 4u; quarter++) {
        uint pending = quarter == 3u ? decal_mask.w : quarter == 2u ? decal_mask.z : quarter == 1u ? decal_mask.y : decal_mask.x;
        [loop] while (pending != 0u) {
            uint bit = firstbitlow(pending);
            pending ^= 1u << bit;
            uint record = (bit + first_decal + (quarter << 5u)) * DECAL_BYTES;
            int box_x = int(asfloat(decals.Load(record)));
            uint half_word = decals.Load(record + half_offset);
            precise float scale = asfloat(decals.Load(record + 12u));
            precise float inverse = 1.0f / fused(f16tof32(half_word), scale, 0.0f);
            uint box = asuint(boxes.Load(int3(box_x, view, 0)).x);
            precise float dy = legacy(fused(float((box >> 11u) & 0x3ffu) + 0.5f, -cell.y, relative.y), inverse);
            precise float dx = legacy(fused(float(box >> 21u) + 0.5f, -cell.x, relative.x), inverse);
            precise float dz = legacy(fused(float(box & 0x7ffu) + 0.5f, -cell.z, relative.z), inverse);
            precise float distance2 = fused(dz, dz, fused(dx, dx, legacy(dy, dy)));
            if (1.0f > distance2) {
                float3 direction = asfloat(decals.Load3(record + 16u));
                precise float facing = fused(direction.z, normal.z, fused(direction.x, normal.x, legacy(direction.y, normal.y)));
                precise bool faces = !(0.0f >= facing);
                if (faces) return true;
            }
        }
    }
    return false;
}

// Each lane's hit: 1 where a decal holds its pixel.
groupshared uint lane_hits[64];

// A group's tile: its word, from the list's end; the pixel of each thread and whether a decal holds it; the
// mask words stored all ones and the tile taken out of the list where no decal holds any pixel.
[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 group_id : SV_GroupID, uint thread : SV_GroupIndex)
{
    uint group;
    if (!group_of(group_id, group)) return;
    uint table0 = user[2].y, table1 = user[2].x;
    uint4 sizes = constant_row(listed_slot(table1, 0x80u), 0u);
    uint tiles_slot = listed_slot(table1, 0x60u);
    uint tile = sizes.w * sizes.z + ~group;
    uint tile_word = rw_bytes_at(tiles_slot).Load(tile * 4u);
    if (tile_word == 0xffffffffu) return;
    uint tile_x = (tile_word << 3u) & 0x7fff8u, tile_y = ((tile_word >> 16u) & 0xffffu) << 3u;
    if (sizes.y <= tile_y || sizes.x <= tile_x) return;
    uint pixel_x = (thread & 7u) | tile_x, pixel_y = tile_y + (thread >> 3u);
    bool inside = !(sizes.y <= pixel_y || sizes.x <= pixel_x);
    bool hit = false;
    if (inside) {
        Slots slots;
        slots.objects = listed_slot(table0, 0xd80u);
        slots.instances = listed_slot(table0, 0x560u);
        slots.key_views = listed_slot(table0, 0x3c0u);
        slots.views = listed_slot(table0, 0x500u);
        slots.decals = listed_slot(table0, 0x220u);
        slots.boxes = listed_slot(table0, 0x760u);
        slots.field_masks = constant_row(listed_slot(table1, 0x80u), 1u).xy;
        hit = pixel_hit(slots, pixel_x, pixel_y, listed_slot(table1, 0x20u));
        if (thread < 4u) {
            uint masks_slot = listed_slot(table1, 0x40u);
            rw_bytes_at(masks_slot).Store(tile * 16u + (thread << 2u), 0xffffffffu);
        }
    }
    lane_hits[thread] = hit ? 1u : 0u;
    GroupMemoryBarrierWithGroupSync();
    if (thread == 0u) {
        uint any_hit = 0u;
        [unroll] for (uint lane = 0u; lane < 64u; lane++) any_hit |= lane_hits[lane];
        if (any_hit == 0u) rw_bytes_at(tiles_slot).Store(tile * 4u, 0xffffffffu);
    }
}
