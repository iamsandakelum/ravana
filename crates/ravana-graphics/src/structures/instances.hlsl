// The host instances of a top level, made on the card as its list runs
// from those the title wrote, and its instance array in the pool.
//
// make_instances: COUNT instances from SOURCE_BIAS bytes into t0, 64 bytes
// each: dwords 0 to 11 the transform's rows, 12 the instance's number with
// its mask in the top byte, 13 its hit group's offset with its flags in
// the top byte, 14 and 15 the title address of its bottom level. That
// address is looked up among the ENTRIES of the table at t1, 16 bytes
// each, the title address of a bottom level standing in the book and the
// card address of its host structure, in the order of the first; found,
// the instance takes the second, and its array entry the pool offset of
// the bottom level's copy at the entry's place in t2; not found, or 0, the
// instance names no structure and its mask is 0, its entry takes NONE,
// and the tally at u2 counts it: dword 0 every such instance, dword 1 the
// groups that had one, and from byte 16 the address one of each group
// named, 8 bytes a place, in turn over PLACES places. Of the flags only
// the host's four stay. The instance goes to u0, 64 bytes each; when
// ARRAYED, the array at u1 takes the count in dword 0, then 13 dwords an
// instance: the offset and the transform's twelve floats.

#define SIGNATURE "RootConstants(num32BitConstants = 4, b0), SRV(t0), SRV(t1), SRV(t2), UAV(u0), UAV(u1), UAV(u2)"

cbuffer Asked : register(b0)
{
    uint COUNT;
    uint ENTRIES;
    uint SOURCE_BIAS;
    uint ARRAYED;
};

ByteAddressBuffer written : register(t0);
ByteAddressBuffer standing : register(t1);
ByteAddressBuffer copies : register(t2);
RWByteAddressBuffer made : register(u0);
RWByteAddressBuffer instance_array : register(u1);
RWByteAddressBuffer tally : register(u2);

static const uint NONE = 0xFFFFFFFFu;
static const uint PLACES = 256u;

groupshared uint missed;
groupshared uint2 missed_name;

bool earlier(uint2 left, uint2 right)
{
    return left.y < right.y || (left.y == right.y && left.x < right.x);
}

uint entry_of(uint2 name)
{
    uint low = 0u;
    uint high = ENTRIES;
    while (low < high)
    {
        uint middle = (low + high) / 2u;
        if (earlier(standing.Load2(16u * middle), name))
        {
            low = middle + 1u;
        }
        else
        {
            high = middle;
        }
    }
    uint found = ENTRIES;
    if (low < ENTRIES && all(standing.Load2(16u * low) == name))
    {
        found = low;
    }
    return found;
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void make_instances(uint3 id : SV_DispatchThreadID, uint3 lane : SV_GroupThreadID)
{
    if (lane.x == 0u)
    {
        missed = 0u;
    }
    if (id.x == 0u && ARRAYED != 0u)
    {
        instance_array.Store(0u, COUNT);
    }
    GroupMemoryBarrierWithGroupSync();
    if (id.x < COUNT)
    {
        uint at = SOURCE_BIAS + 64u * id.x;
        uint4 x = written.Load4(at);
        uint4 y = written.Load4(at + 16u);
        uint4 z = written.Load4(at + 32u);
        uint4 rest = written.Load4(at + 48u);
        uint2 name = rest.zw;
        uint entry = ENTRIES;
        if (any(name != 0u))
        {
            entry = entry_of(name);
        }
        uint copy = NONE;
        rest.y &= 0x0FFFFFFFu;
        if (entry < ENTRIES)
        {
            rest.zw = standing.Load2(16u * entry + 8u);
            copy = copies.Load(4u * entry);
        }
        else
        {
            rest.x &= 0x00FFFFFFu;
            rest.zw = uint2(0u, 0u);
            uint others;
            InterlockedAdd(missed, 1u, others);
            if (others == 0u)
            {
                missed_name = name;
            }
        }
        uint into = 64u * id.x;
        made.Store4(into, x);
        made.Store4(into + 16u, y);
        made.Store4(into + 32u, z);
        made.Store4(into + 48u, rest);
        if (ARRAYED != 0u)
        {
            uint place = 4u + 52u * id.x;
            instance_array.Store(place, copy);
            instance_array.Store4(place + 4u, x);
            instance_array.Store4(place + 20u, y);
            instance_array.Store4(place + 36u, z);
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (lane.x == 0u && missed != 0u)
    {
        uint before;
        tally.InterlockedAdd(0u, missed, before);
        uint turn;
        tally.InterlockedAdd(4u, 1u, turn);
        tally.Store2(16u + 8u * (turn % PLACES), missed_name);
    }
}
