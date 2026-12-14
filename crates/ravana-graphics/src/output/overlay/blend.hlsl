
#define LAYOUT "RootConstants(num32BitConstants = 3, b0, visibility = SHADER_VISIBILITY_PIXEL), DescriptorTable(SRV(t0), visibility = SHADER_VISIBILITY_PIXEL)"
cbuffer Place : register(b0) { int2 origin; uint linear_light; };
Texture2D<float4> panel : register(t0);
[RootSignature(LAYOUT)]
float4 corner(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
float3 made_linear(float3 shown) {
    float3 low = shown / 12.92;
    float3 high = pow((shown + 0.055) / 1.055, 2.4);
    return lerp(high, low, step(shown, 0.04045));
}
[RootSignature(LAYOUT)]
float4 lay(float4 at : SV_Position) : SV_Target {
    float4 texel = panel.Load(int3(int2(at.xy) - origin, 0));
    if (linear_light != 0 && texel.a > 0) {
        texel.rgb = made_linear(texel.rgb / texel.a) * texel.a;
    }
    return texel;
}
