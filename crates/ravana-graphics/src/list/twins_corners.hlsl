
float4 whole_target(uint index : SV_VertexID) : SV_Position {
    uint2 bits = uint2(index & 1, index >> 1);
    return float4(float2(bits) * 4.0 - 1.0, 0.0, 1.0);
}
