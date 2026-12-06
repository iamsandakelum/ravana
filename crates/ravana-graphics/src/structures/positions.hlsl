// The copies of the host bottom levels' triangles that a lifted program
// reads the committed hit's corners from, and the top levels' instance
// arrays that name them, written in the pool, u0.
//
// A copy: dword 0 the geometries G, dwords 1 to G each geometry's first
// triangle, dword G + 1 the triangles; from byte 4 (G + 2), 36 bytes a
// triangle, its three corners as three floats each in the order of its
// indices, after the geometry's transform: in the bottom level's space.
//
// write_triangles: one geometry, as its build reads it. COUNT triangles
// from FIRST of the copy at TARGET; the vertices at VERTEX_BIAS bytes into
// t0, STRIDE bytes apart, VERTICES of them, in FORMAT, a DXGI format of
// DXR 1.1's positions read as D3D12 reads it (a two-component format's z
// 0); the indices at INDEX_BIAS into t1, INDEX_BYTES each (0: none, the
// vertices in threes); the transform's rows at TRANSFORM_BIAS into t2 when
// TRANSFORMED. A corner past the vertices reads the last one. Thread 0
// writes the geometry's dword of the head, GEOMETRY of GEOMETRIES, with
// the count from the first and the total from the last; the threads go
// THREADS triangles a step.
//
// move_quads: QUADS pieces of 16 bytes from SOURCE to TARGET of the pool,
// for a copied structure's copy.
//
// place_words: QUADS pieces of 16 bytes from the start of t0 to TARGET,
// for a top level's instance array.

#define SIGNATURE "RootConstants(num32BitConstants = 16, b0), SRV(t0), SRV(t1), SRV(t2), UAV(u0)"

cbuffer Asked : register(b0)
{
    uint TARGET;
    uint FIRST;
    uint COUNT;
    uint GEOMETRY;
    uint GEOMETRIES;
    uint FORMAT;
    uint STRIDE;
    uint VERTICES;
    uint VERTEX_BIAS;
    uint INDEX_BYTES;
    uint INDEX_BIAS;
    uint TRANSFORMED;
    uint TRANSFORM_BIAS;
    uint THREADS;
    uint SOURCE;
    uint QUADS;
};

ByteAddressBuffer vertices : register(t0);
ByteAddressBuffer indices : register(t1);
ByteAddressBuffer transform : register(t2);
RWByteAddressBuffer pool : register(u0);

uint byte_at(uint at)
{
    return (vertices.Load(at & ~3u) >> ((at & 3u) * 8u)) & 0xFFu;
}

uint half_at(uint at)
{
    return (vertices.Load(at & ~3u) >> ((at & 2u) * 8u)) & 0xFFFFu;
}

float unit_of(uint value, float most)
{
    return float(value) / most;
}

float snorm16(uint value)
{
    return max(float(asint(value << 16u) >> 16) / 32767.0, -1.0);
}

float snorm8(uint value)
{
    return max(float(asint(value << 24u) >> 24) / 127.0, -1.0);
}

float3 corner(uint vertex)
{
    uint at = VERTEX_BIAS + STRIDE * min(vertex, VERTICES - 1u);
    switch (FORMAT)
    {
    case 6u:
        return asfloat(vertices.Load3(at));
    case 10u:
        return f16tof32(uint3(half_at(at), half_at(at + 2u), half_at(at + 4u)));
    case 34u:
        return float3(f16tof32(uint2(half_at(at), half_at(at + 2u))), 0.0);
    case 11u:
        return float3(unit_of(half_at(at), 65535.0), unit_of(half_at(at + 2u), 65535.0), unit_of(half_at(at + 4u), 65535.0));
    case 35u:
        return float3(unit_of(half_at(at), 65535.0), unit_of(half_at(at + 2u), 65535.0), 0.0);
    case 13u:
        return float3(snorm16(half_at(at)), snorm16(half_at(at + 2u)), snorm16(half_at(at + 4u)));
    case 37u:
        return float3(snorm16(half_at(at)), snorm16(half_at(at + 2u)), 0.0);
    case 24u:
    {
        uint word = vertices.Load(at);
        return float3(unit_of(word & 0x3FFu, 1023.0), unit_of((word >> 10) & 0x3FFu, 1023.0), unit_of((word >> 20) & 0x3FFu, 1023.0));
    }
    case 28u:
        return float3(unit_of(byte_at(at), 255.0), unit_of(byte_at(at + 1u), 255.0), unit_of(byte_at(at + 2u), 255.0));
    case 31u:
        return float3(snorm8(byte_at(at)), snorm8(byte_at(at + 1u)), snorm8(byte_at(at + 2u)));
    case 49u:
        return float3(unit_of(byte_at(at), 255.0), unit_of(byte_at(at + 1u), 255.0), 0.0);
    case 51u:
        return float3(snorm8(byte_at(at)), snorm8(byte_at(at + 1u)), 0.0);
    default:
        return float3(0.0, 0.0, 0.0);
    }
}

uint index_of(uint place)
{
    uint index = place;
    if (INDEX_BYTES == 2u)
    {
        uint at = INDEX_BIAS + 2u * place;
        index = (indices.Load(at & ~3u) >> ((at & 2u) * 8u)) & 0xFFFFu;
    }
    else if (INDEX_BYTES != 0u)
    {
        index = indices.Load(INDEX_BIAS + 4u * place);
    }
    return index;
}

float3 placed(float3 at)
{
    float3 moved = at;
    if (TRANSFORMED != 0u)
    {
        float4 x = asfloat(transform.Load4(TRANSFORM_BIAS));
        float4 y = asfloat(transform.Load4(TRANSFORM_BIAS + 16u));
        float4 z = asfloat(transform.Load4(TRANSFORM_BIAS + 32u));
        moved = float3(dot(x.xyz, at) + x.w, dot(y.xyz, at) + y.w, dot(z.xyz, at) + z.w);
    }
    return moved;
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void write_triangles(uint3 id : SV_DispatchThreadID)
{
    if (id.x == 0u)
    {
        if (GEOMETRY == 0u)
        {
            pool.Store(TARGET, GEOMETRIES);
        }
        pool.Store(TARGET + 4u + 4u * GEOMETRY, FIRST);
        if (GEOMETRY + 1u == GEOMETRIES)
        {
            pool.Store(TARGET + 8u + 4u * GEOMETRY, FIRST + COUNT);
        }
    }
    uint start = TARGET + 4u * (GEOMETRIES + 2u);
    for (uint face = id.x; face < COUNT; face += THREADS)
    {
        uint at = start + 36u * (FIRST + face);
        pool.Store3(at, asuint(placed(corner(index_of(3u * face)))));
        pool.Store3(at + 12u, asuint(placed(corner(index_of(3u * face + 1u)))));
        pool.Store3(at + 24u, asuint(placed(corner(index_of(3u * face + 2u)))));
    }
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void move_quads(uint3 id : SV_DispatchThreadID)
{
    for (uint quad = id.x; quad < QUADS; quad += THREADS)
    {
        pool.Store4(TARGET + 16u * quad, pool.Load4(SOURCE + 16u * quad));
    }
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void place_words(uint3 id : SV_DispatchThreadID)
{
    for (uint quad = id.x; quad < QUADS; quad += THREADS)
    {
        pool.Store4(TARGET + 16u * quad, vertices.Load4(16u * quad));
    }
}
