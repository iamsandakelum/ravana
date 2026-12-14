
#define LAYOUT "DescriptorTable(SRV(t0, numDescriptors = 2), visibility = SHADER_VISIBILITY_PIXEL), RootConstants(num32BitConstants = 16, b0, visibility = SHADER_VISIBILITY_PIXEL), StaticSampler(s0, filter = FILTER_MIN_MAG_MIP_LINEAR, addressU = TEXTURE_ADDRESS_CLAMP, addressV = TEXTURE_ADDRESS_CLAMP, visibility = SHADER_VISIBILITY_PIXEL)"
Texture2D<float4> scene : register(t0);
Texture2D<float4> overlay : register(t1);
SamplerState linear_clamp : register(s0);
cbuffer Places : register(b0) { float4 over_at; float4 over_from; float4 scene_at; float4 scene_from; };
struct Corner { float4 position : SV_Position; float2 uv : TEXCOORD0; };
float4 laid(float4 over, float4 below) {
    return float4(saturate(over.rgb + below.rgb * (1 - saturate(over.a))), 1);
}
[RootSignature(LAYOUT)]
Corner corner(uint id : SV_VertexID) {
    Corner made;
    made.uv = float2((id << 1) & 2, id & 2);
    made.position = float4(made.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return made;
}
[RootSignature(LAYOUT)]
float4 both(Corner at) : SV_Target {
    float4 below = scene.SampleLevel(linear_clamp, at.uv, 0);
    float4 over = overlay.SampleLevel(linear_clamp, at.uv, 0);
    return laid(over, below);
}
[RootSignature(LAYOUT)]
float4 boxed(Corner at) : SV_Target {
    float4 below = scene.SampleLevel(linear_clamp, at.uv, 0);
    float2 within = (at.position.xy - over_at.xy) * over_at.zw;
    float4 over = overlay.SampleLevel(linear_clamp, within, 0);
    return laid(all(within == saturate(within)) ? over : (float4)0, below);
}
float4 part(Texture2D<float4> plane, float4 place, float4 from, float2 position, float4 outside) {
    float2 within = (position - place.xy) * place.zw;
    float4 found = plane.SampleLevel(linear_clamp, from.xy + within * from.zw, 0);
    return all(within == saturate(within)) ? found : outside;
}
[RootSignature(LAYOUT)]
float4 placed(Corner at) : SV_Target {
    float4 below = part(scene, scene_at, scene_from, at.position.xy, float4(0, 0, 0, 1));
    float4 over = part(overlay, over_at, over_from, at.position.xy, (float4)0);
    return laid(over, below);
}
[RootSignature(LAYOUT)]
float4 alone(Corner at) : SV_Target {
    return float4(scene.SampleLevel(linear_clamp, at.uv, 0).rgb, 1);
}
