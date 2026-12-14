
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
Texture2D<float4> picture : register(t0);
RWByteAddressBuffer tally : register(u0);
groupshared uint stray;
groupshared uint lit;
[numthreads(16, 16, 1)]
void look(uint3 id : SV_DispatchThreadID, uint flat : SV_GroupIndex) {
    if (flat == 0) {
        stray = 0;
        lit = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    if (id.x < area.z && id.y < area.w) {
        float3 shown = saturate(picture.Load(int3(area.xy + id.xy, 0)).rgb);
        int3 level = int3(round(shown * 255.0));
        if (id.y < band) {
            int3 slate = int3(field & 255, (field >> 8) & 255, (field >> 16) & 255);
            if (any(abs(level - slate) > int(slack))) {
                stray = 1;
            }
        } else if (id.x >= area.z / 2 && all(level >= int(white))) {
            InterlockedAdd(lit, 1);
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (flat == 0) {
        if (stray != 0) {
            tally.InterlockedAdd(0, 1);
        }
        if (lit != 0) {
            tally.InterlockedAdd(4, lit);
        }
    }
}
[numthreads(1, 1, 1)]
void judge() {
    uint2 counts = tally.Load2(0);
    uint seen = tally.Load(24);
    uint start = (counts.x == 0 && counts.y >= need) ? 1 : 0;
    uint shows = (counts.x == 0 && (start | seen) != 0) ? 1 : 0;
    tally.Store4(0, uint4(0, 0, shows, 0));
    tally.Store2(16, counts);
    tally.Store(24, seen | start);
}
