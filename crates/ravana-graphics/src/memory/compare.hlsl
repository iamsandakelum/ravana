
#define ROOT "RootFlags(0), RootConstants(num32BitConstants=6, b0), SRV(t0), UAV(u0), UAV(u1), SRV(t1)"
cbuffer Constants : register(b0)
{
    uint mode;
    uint first_piece;
    uint skew;
    uint size;
    uint result_base;
    uint batched;
};
ByteAddressBuffer copy : register(t0);
RWByteAddressBuffer hashes : register(u0);
RWByteAddressBuffer results : register(u1);
ByteAddressBuffer jobs : register(t1);
groupshared uint4 partial[64];
static const uint4 SEEDS = uint4(0x9E3779B9, 0x85EBCA6B, 0xC2B2AE35, 0x27D4EB2F);
static const uint4 MULTIPLIERS = uint4(0x01000193, 0x9E3779B1, 0x85EBCA77, 0xC2B2AE3D);
uint4 mix(uint4 state, uint4 value)
{
    uint4 product = (state ^ value) * MULTIPLIERS;
    return product.yzwx ^ (product >> 15);
}
[RootSignature(ROOT)]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    uint piece = first_piece + group.x;
    uint result = result_base + group.x * 4;
    if (batched != 0)
    {
        uint2 job = jobs.Load2(group.x * 8);
        piece = job.x;
        result = job.y;
    }
    uint edge = piece * 65536;
    uint lo = edge > skew ? edge - skew : 0;
    uint hi = min(edge + 65536 - skew, size);
    lo = lo & ~15u;
    hi = min((hi + 15) & ~15u, size);
    uint4 state = SEEDS + thread;
    uint at = lo + thread * 16;
    for (; at + 7 * 1024 + 16 <= hi; at += 8 * 1024)
    {
        uint4 v0 = copy.Load4(at);
        uint4 v1 = copy.Load4(at + 1024);
        uint4 v2 = copy.Load4(at + 2048);
        uint4 v3 = copy.Load4(at + 3072);
        uint4 v4 = copy.Load4(at + 4096);
        uint4 v5 = copy.Load4(at + 5120);
        uint4 v6 = copy.Load4(at + 6144);
        uint4 v7 = copy.Load4(at + 7168);
        state = mix(state, v0);
        state = mix(state, v1);
        state = mix(state, v2);
        state = mix(state, v3);
        state = mix(state, v4);
        state = mix(state, v5);
        state = mix(state, v6);
        state = mix(state, v7);
    }
    for (; at + 16 <= hi; at += 1024)
    {
        state = mix(state, copy.Load4(at));
    }
    partial[thread] = state;
    GroupMemoryBarrierWithGroupSync();
    if (thread != 0)
    {
        return;
    }
    uint4 hash = partial[0];
    for (uint lane = 1; lane < 64; lane++)
    {
        hash = mix(hash, partial[lane]);
    }
    if (mode == 0)
    {
        hashes.Store4(piece * 16, hash);
        return;
    }
    uint4 stored = hashes.Load4(piece * 16);
    uint differs = any(stored != hash) ? 1u : 0u;
    uint folded = (hash.x ^ (hash.y * 3) ^ (hash.z * 5) ^ (hash.w * 7)) & 0x7FFFFFFFu;
    results.Store(result, (folded << 1) | differs);
    if (mode == 2)
    {
        hashes.Store4(piece * 16, hash);
    }
}
