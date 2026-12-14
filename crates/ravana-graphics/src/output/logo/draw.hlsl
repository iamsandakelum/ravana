
cbuffer Splash : register(b0) {
    uint4 area;
    uint band;
    uint need;
    uint field;
    uint slack;
    uint white;
    uint2 at;
    float fade;
};
Texture2D<float4> art : register(t0);
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 corner = float2((id << 1) & 2, id & 2);
    return float4(corner * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}
float4 ps(float4 position : SV_Position) : SV_Target {
    float4 ink = art.Load(int3(int2(position.xy) - int2(at), 0)) * fade;
    if (ink.a <= 0.0) {
        discard;
    }
    return ink;
}
