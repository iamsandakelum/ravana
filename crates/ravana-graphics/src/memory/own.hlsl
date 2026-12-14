
#define SIGNATURE "RootConstants(num32BitConstants=2, b0), SRV(t0), UAV(u0)"
cbuffer Words : register(b0) {
    uint first;
    uint count;
};
ByteAddressBuffer pairs : register(t0);
RWByteAddressBuffer side : register(u0);
[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x < count) {
        uint2 pair = pairs.Load2(first + id.x * 8);
        side.Store(pair.x, pair.y);
    }
}
