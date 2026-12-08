// The stamps of the ranges of structures the card has built, each
// written into its range's slot once the card's work on the range ended.
//
// write_stamps: COUNT pairs at t0, a slot and its stamp each, each stamp
// stored at its slot of u0, of SLOTS; a slot past them is left.

#define SIGNATURE "RootConstants(num32BitConstants = 1, b0), SRV(t0), UAV(u0)"

cbuffer Asked : register(b0)
{
    uint COUNT;
};

ByteAddressBuffer pairs : register(t0);
RWByteAddressBuffer stamps : register(u0);

static const uint SLOTS = 262144u;

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void write_stamps(uint3 id : SV_DispatchThreadID)
{
    [branch] if (id.x < COUNT)
    {
        uint2 pair = pairs.Load2(8u * min(id.x, COUNT - 1u));
        [branch] if (pair.x < SLOTS)
        {
            stamps.Store(4u * pair.x, pair.y);
        }
    }
}
