cbuffer Constants : register(b0)
{
    uint width;
    uint height;
    uint place;
    float fill;
    uint components;
};
Texture2D<float4> source : register(t0);
RWTexture2D<float4> target : register(u0);
RWByteAddressBuffer counts : register(u1);
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= width || id.y >= height)
    {
        return;
    }
    float4 value = source.Load(int3(id.xy, 0));
    bool4 kept = isfinite(value) || (components & uint4(1, 2, 4, 8)) == 0;
    if (!all(kept))
    {
        value = kept ? value : fill.xxxx;
        uint before;
        counts.InterlockedAdd(place * 4, 1, before);
    }
    target[id.xy] = value;
}
