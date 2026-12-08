// What the host's builds read, written out on the card before them, one
// dispatch a geometry: the console's formats the host builds from none of,
// in formats it does, and the title's own indices and positions, copied.
// Each reads the geometry's bytes at BIAS bytes into t0, never past LENGTH
// bytes there, and writes from the start of u0. Every index pass makes a
// triangle naming a vertex at or past LIMIT, the geometry's vertex count,
// or one whose bytes it cannot read, 0 0 0. A position pass finds a vertex
// out of bounds where a component is not finite or past 1e6, or where its
// bytes cannot be read: with KEEP clear, a structure that takes no
// updates, it writes three NaNs, which a build takes for an inactive
// triangle; with KEEP set, a structure built for updates or an update, it
// writes the geometry's first vertex, or the origin where that is out of
// bounds too, so no triangle is inactive and none turns active or inactive
// between a build and its updates, which DXR forbids. A build is never
// given an index past the vertices it is told of nor a position it cannot
// bound.
//
// UNPACK_INDICES: a packed index buffer. Its 12-byte head holds the count
// of 16-byte block records in the low 17 bits of its first dword and the
// count of triangle dwords in its second; the block records follow, then a
// dword a triangle (its corners in bits 0-6, 7-13 and 14-20, its block in
// bits 21-31), then 16-bit indices, of which a block's first is bit 14 of
// its record's first dword over the low 16 bits of its second. Written as
// 16-bit indices, two triangles a thread in three whole dwords so that no
// two threads write one dword; a triangle past the dwords, or naming a
// block past the records, is 0 0 0, the second of an odd last pair too,
// and STEP turns corners 0 and 2.
//
// UNPACK_POSITIONS: quantised positions. A 32-byte head comes before the
// vertices: the offset's three floats and an order, then the scale's three
// floats. A vertex of two dwords holds three unsigned values, bits 8-31 of
// the first, bits 0-15 of the second over bits 0-7 of the first, and bits
// 16-31 of the second; each times its scale plus its offset, put as z y x
// by order 0, y z x by order 1, and as they come by any other. Written as
// three floats a vertex.
//
// COPY_INDICES16 and COPY_INDICES32: indices of 16 or 32 bits, three a
// triangle, written as they come: the 16-bit ones two triangles a thread
// as the packed ones, the 32-bit ones a triangle a thread.
//
// COPY_POSITIONS: three 32-bit floats a vertex, STEP bytes apart, written
// as three floats a vertex.
//
// COPY_HALVES: three 16-bit floats a vertex, or two with TWO set and z 0,
// STEP bytes apart, written as three 32-bit floats a vertex.
//
// COPY_BYTES: COUNT dwords of bytes as they lie from BIAS, a dword a
// thread, written from the start of u0 whatever BIAS's place in a dword:
// a held build's inputs, kept as they were at its call.

#define SIGNATURE "RootConstants(num32BitConstants = 6, b0), SRV(t0), UAV(u0)"

// The bits of a float's magnitude past which it is not finite or past 1e6.
#define FAR 0x49742400u

// A quiet NaN.
#define QUIET_NAN 0x7FC00000u

// MODE's bit asking a vertex out of bounds be kept, not made NaN.
#define KEEP 1u

// MODE's bit telling two 16-bit floats a vertex.
#define TWO 2u

cbuffer Asked : register(b0)
{
    uint COUNT;
    uint STEP;
    uint BIAS;
    uint LIMIT;
    uint MODE;
    uint LENGTH;
};

ByteAddressBuffer source : register(t0);
RWByteAddressBuffer written : register(u0);

bool readable(uint at, uint bytes)
{
    return at <= LENGTH && bytes <= LENGTH - at;
}

uint safe(uint at, uint bytes)
{
    return readable(at, bytes) ? at : 0u;
}

uint3 within(uint3 corner)
{
    return any(corner >= LIMIT) ? uint3(0u, 0u, 0u) : corner;
}

bool far(uint3 bits)
{
    return any((bits & 0x7FFFFFFFu) > FAR);
}

uint3 bounded(uint3 bits, uint3 first)
{
    uint3 kept = far(first) ? uint3(0u, 0u, 0u) : first;
    uint3 out_of_bounds = (MODE & KEEP) == 0u ? uint3(QUIET_NAN, QUIET_NAN, QUIET_NAN) : kept;
    return far(bits) ? out_of_bounds : bits;
}

uint half_at(uint at)
{
    uint place = BIAS + at;
    return (source.Load(safe(place & ~3u, 4u)) >> ((place & 2u) * 8u)) & 0xFFFFu;
}

bool half_readable(uint at)
{
    return readable((BIAS + at) & ~3u, 4u);
}

uint3 corners(uint which, uint first, uint2 counts)
{
    uint blocks = counts.x;
    uint words = counts.y;
    uint3 found = uint3(0u, 0u, 0u);
    [branch] if (which < COUNT && which < words && readable(BIAS + first + 4u * which, 4u))
    {
        uint word = source.Load(safe(BIAS + first + 4u * which, 4u));
        uint block = word >> 21;
        [branch] if (block < blocks && readable(BIAS + 12u + 16u * block, 8u))
        {
            uint2 record = source.Load2(safe(BIAS + 12u + 16u * block, 8u));
            uint base = (((record.x >> 14) & 1u) << 16) | (record.y & 0xFFFFu);
            uint indices = first + 4u * words;
            uint3 corner = uint3(word & 0x7Fu, (word >> 7) & 0x7Fu, (word >> 14) & 0x7Fu);
            if (STEP != 0u)
            {
                corner = corner.zyx;
            }
            uint3 at = indices + 2u * (base + corner);
            [branch] if (half_readable(at.x) && half_readable(at.y) && half_readable(at.z))
            {
                found = within(uint3(half_at(at.x), half_at(at.y), half_at(at.z)));
            }
        }
    }
    return found;
}

uint3 triangle16(uint which)
{
    uint3 found = uint3(0u, 0u, 0u);
    [branch] if (which < COUNT && readable(BIAS + 6u * which, 6u) && half_readable(6u * which + 4u))
    {
        found = within(uint3(half_at(6u * which), half_at(6u * which + 2u), half_at(6u * which + 4u)));
    }
    return found;
}

void put_pair(uint pair, uint3 a, uint3 b)
{
    written.Store3(12u * pair, uint3(a.x | (a.y << 16), a.z | (b.x << 16), b.y | (b.z << 16)));
}

uint3 quantised(uint vertex)
{
    uint3 found = uint3(QUIET_NAN, QUIET_NAN, QUIET_NAN);
    [branch] if (readable(BIAS, 32u) && readable(BIAS + 32u + STEP * vertex, 8u))
    {
        uint4 head = source.Load4(safe(BIAS, 16u));
        float3 offset = asfloat(head.xyz);
        float3 scale = asfloat(source.Load3(safe(BIAS + 16u, 12u)));
        uint2 bits = source.Load2(safe(BIAS + 32u + STEP * vertex, 8u));
        float3 value = float3(
            float(bits.x >> 8),
            float(((bits.y & 0xFFFFu) << 8) | (bits.x & 0xFFu)),
            float(bits.y >> 16));
        float3 place = value * scale + offset;
        float3 ordered = head.w == 0u ? place.zyx : (head.w == 1u ? place.yzx : place);
        found = asuint(ordered);
    }
    return found;
}

uint3 floats(uint vertex)
{
    uint at = BIAS + STEP * vertex;
    uint3 bits = uint3(QUIET_NAN, QUIET_NAN, QUIET_NAN);
    [branch] if (readable(at, 12u))
    {
        bits = source.Load3(safe(at, 12u));
    }
    return bits;
}

uint3 halves(uint vertex)
{
    uint at = STEP * vertex;
    bool two = (MODE & TWO) != 0u;
    uint last = two ? at + 2u : at + 4u;
    uint3 found = uint3(QUIET_NAN, QUIET_NAN, QUIET_NAN);
    [branch] if (half_readable(at) && half_readable(at + 2u) && half_readable(last))
    {
        uint third = 0u;
        [branch] if (!two)
        {
            third = asuint(f16tof32(half_at(at + 4u)));
        }
        found = uint3(asuint(f16tof32(half_at(at))), asuint(f16tof32(half_at(at + 2u))), third);
    }
    return found;
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void unpack_indices(uint3 id : SV_DispatchThreadID)
{
    uint pair = id.x;
    if (2u * pair >= COUNT)
    {
        return;
    }
    uint2 counts = uint2(0u, 0u);
    [branch] if (readable(BIAS, 8u))
    {
        counts = uint2(source.Load(safe(BIAS, 4u)) & 0x1FFFFu, source.Load(safe(BIAS + 4u, 4u)));
    }
    uint first = 12u + 16u * counts.x;
    put_pair(pair, corners(2u * pair, first, counts), corners(2u * pair + 1u, first, counts));
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void unpack_positions(uint3 id : SV_DispatchThreadID)
{
    uint vertex = id.x;
    if (vertex >= COUNT)
    {
        return;
    }
    written.Store3(12u * vertex, bounded(quantised(vertex), quantised(0u)));
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void copy_indices16(uint3 id : SV_DispatchThreadID)
{
    uint pair = id.x;
    if (2u * pair >= COUNT)
    {
        return;
    }
    put_pair(pair, triangle16(2u * pair), triangle16(2u * pair + 1u));
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void copy_indices32(uint3 id : SV_DispatchThreadID)
{
    uint which = id.x;
    if (which >= COUNT)
    {
        return;
    }
    uint at = BIAS + 12u * which;
    uint3 corner = uint3(0u, 0u, 0u);
    [branch] if (readable(at, 12u))
    {
        corner = within(source.Load3(safe(at, 12u)));
    }
    written.Store3(12u * which, corner);
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void copy_positions(uint3 id : SV_DispatchThreadID)
{
    uint vertex = id.x;
    if (vertex >= COUNT)
    {
        return;
    }
    written.Store3(12u * vertex, bounded(floats(vertex), floats(0u)));
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void copy_halves(uint3 id : SV_DispatchThreadID)
{
    uint vertex = id.x;
    if (vertex >= COUNT)
    {
        return;
    }
    written.Store3(12u * vertex, bounded(halves(vertex), halves(0u)));
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void copy_bytes(uint3 id : SV_DispatchThreadID)
{
    uint word = id.x;
    if (word >= COUNT)
    {
        return;
    }
    uint at = BIAS + 4u * word;
    uint low = source.Load(safe(at & ~3u, 4u));
    uint high = source.Load(safe((at & ~3u) + 4u, 4u));
    uint shift = (at & 3u) * 8u;
    uint value = shift == 0u ? low : (low >> shift) | (high << (32u - shift));
    written.Store(4u * word, value);
}
