
#define SIGNATURE "RootConstants(num32BitConstants = 6, b0), DescriptorTable(SRV(t0), UAV(u0)), StaticSampler(s0, filter = FILTER_MIN_MAG_MIP_LINEAR, addressU = TEXTURE_ADDRESS_CLAMP, addressV = TEXTURE_ADDRESS_CLAMP)"
cbuffer Sizes : register(b0) { uint2 drawn; uint2 shown; uint2 whole; };
Texture2D<float4> colour : register(t0);
RWTexture2D<float4> picture : register(u0);
SamplerState smooth : register(s0);
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 1)]
void main(uint3 at : SV_DispatchThreadID) {
    if (any(at.xy >= shown)) { return; }
    float2 corner = float2(drawn) / float2(whole);
    float2 inside = 0.5 / float2(whole);
    float2 place = (float2(at.xy) + 0.5) / float2(shown) * corner;
    picture[at.xy] = colour.SampleLevel(smooth, clamp(place, inside, corner - inside), 0);
}
