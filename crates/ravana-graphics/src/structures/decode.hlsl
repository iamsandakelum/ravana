// What the host's builds read, written out on the card before them, one
// dispatch a geometry: the console's formats the host builds from none of,
// in formats it does, and the title's own indices and float positions,
// copied. Each reads the geometry's bytes at BIAS bytes into t0 and writes
// from the start of u0. Every index pass makes a triangle naming a vertex
// at or past LIMIT, the geometry's vertex count, 0 0 0, and every position
// pass makes a vertex with a component not finite or past 1e10 three NaNs,
// which a build takes for an inactive triangle: a build is never given an
// index past the vertices it is told of nor a position it cannot bound.
//
// UNPACK_INDICES: a packed index buffer. Its 12-byte head holds the count
// of 16-byte block records in the low 17 bits of its first dword and the
// count of triangle dwords in its second; the block records follow, then a
// dword a triangle (its corners in bits 0-6, 7-13 and 14-20, its block in
// bits 21-31), then 16-bit indices, of which a block's first is bit 14 of
// its record's first dword over the low 16 bits of its second. Written as
// 16-bit indices, two triangles a thread in three whole dwords so that no
// two threads write one dword; a triangle past the dwords is 0 0 0, the
// second of an odd last pair too, and SWAP turns corners 0 and 2.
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

#define SIGNATURE "RootConstants(num32BitConstants = 4, b0), SRV(t0), UAV(u0)"

// The bits of a float's magnitude past which it is not finite or past 1e10.
#define FAR 0x501502F9u

// A quiet NaN.
#define QUIET_NAN 0x7FC00000u

cbuffer Asked : register(b0)
{
    uint COUNT;
    uint STEP;
    uint BIAS;
    uint LIMIT;
};

ByteAddressBuffer source : register(t0);
RWByteAddressBuffer written : register(u0);

uint3 within(uint3 corner)
{
    return any(corner >= LIMIT) ? uint3(0u, 0u, 0u) : corner;
}

uint3 bounded(uint3 bits)
{
    return any((bits & 0x7FFFFFFFu) > FAR) ? uint3(QUIET_NAN, QUIET_NAN, QUIET_NAN) : bits;
}

uint half_at(uint at)
{
    uint place = BIAS + at;
    return (source.Load(place & ~3u) >> ((place & 2u) * 8u)) & 0xFFFFu;
}

uint3 corners(uint which, uint first, uint words)
{
    if (which >= COUNT || which >= words)
    {
        return uint3(0u, 0u, 0u);
    }
    uint word = source.Load(BIAS + first + 4u * which);
    uint2 record = source.Load2(BIAS + 12u + 16u * (word >> 21));
    uint base = (((record.x >> 14) & 1u) << 16) | (record.y & 0xFFFFu);
    uint indices = first + 4u * words;
    uint3 corner = uint3(word & 0x7Fu, (word >> 7) & 0x7Fu, (word >> 14) & 0x7Fu);
    if (STEP != 0u)
    {
        corner = corner.zyx;
    }
    return within(uint3(
        half_at(indices + 2u * (base + corner.x)),
        half_at(indices + 2u * (base + corner.y)),
        half_at(indices + 2u * (base + corner.z))));
}

uint3 triangle16(uint which)
{
    if (which >= COUNT)
    {
        return uint3(0u, 0u, 0u);
    }
    return within(uint3(half_at(6u * which), half_at(6u * which + 2u), half_at(6u * which + 4u)));
}

void put_pair(uint pair, uint3 a, uint3 b)
{
    written.Store3(12u * pair, uint3(a.x | (a.y << 16), a.z | (b.x << 16), b.y | (b.z << 16)));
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
    uint blocks = source.Load(BIAS) & 0x1FFFFu;
    uint words = source.Load(BIAS + 4u);
    uint first = 12u + 16u * blocks;
    put_pair(pair, corners(2u * pair, first, words), corners(2u * pair + 1u, first, words));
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
    uint4 head = source.Load4(BIAS);
    float3 offset = asfloat(head.xyz);
    float3 scale = asfloat(source.Load3(BIAS + 16u));
    uint2 bits = source.Load2(BIAS + 32u + STEP * vertex);
    float3 value = float3(
        float(bits.x >> 8),
        float(((bits.y & 0xFFFFu) << 8) | (bits.x & 0xFFu)),
        float(bits.y >> 16));
    float3 place = value * scale + offset;
    float3 ordered = head.w == 0u ? place.zyx : (head.w == 1u ? place.yzx : place);
    written.Store3(12u * vertex, bounded(asuint(ordered)));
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
    written.Store3(12u * which, within(source.Load3(BIAS + 12u * which)));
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
    written.Store3(12u * vertex, bounded(source.Load3(BIAS + STEP * vertex)));
}
