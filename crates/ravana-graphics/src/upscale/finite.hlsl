cbuffer Constants : register(b0)
{
    uint width;
    uint height;
    uint place;
    float fill;
    uint components;
    float bright;
    float top;
};
Texture2D<float4> source : register(t0);
RWTexture2D<float4> target : register(u0);
RWByteAddressBuffer counts : register(u1);
groupshared uint brights;
groupshared uint tops;
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID, uint index : SV_GroupIndex)
{
    if (index == 0)
    {
        brights = 0;
        tops = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    if (id.x < width && id.y < height)
    {
        float4 value = source.Load(int3(id.xy, 0));
        bool4 kept = isfinite(value) || (components & uint4(1, 2, 4, 8)) == 0;
        if (!all(kept))
        {
            value = kept ? value : fill.xxxx;
            uint before;
            counts.InterlockedAdd(place * 4, 1, before);
        }
        float3 size = isfinite(value.rgb) ? abs(value.rgb) : float3(0.0, 0.0, 0.0);
        float most = max(size.r, max(size.g, size.b));
        uint seen;
        if (most >= bright)
        {
            InterlockedAdd(brights, 1, seen);
        }
        if (most >= top)
        {
            InterlockedAdd(tops, 1, seen);
        }
        target[id.xy] = value;
    }
    GroupMemoryBarrierWithGroupSync();
    if (index == 0)
    {
        uint added;
        if (brights != 0)
        {
            counts.InterlockedAdd(12, brights, added);
        }
        if (tops != 0)
        {
            counts.InterlockedAdd(16, tops, added);
        }
    }
}
