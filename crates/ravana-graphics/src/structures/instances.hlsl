// The host instances of a top level, made on the card as its list runs
// from those the title wrote, and its instance array in the pool.
//
// make_instances: COUNT instances from SOURCE_BIAS bytes into t0, 64 bytes
// each: dwords 0 to 11 the transform's rows, 12 the instance's number with
// its mask in the top byte, 13 its hit group's offset with its flags in
// the top byte, 14 and 15 the title address of its bottom level. That
// address is looked up in the table at t1, filled as the list was sent,
// with room for CAPACITY entries: its first dword the entries it holds;
// from byte 16 the names, 16 bytes an entry, the title address of a bottom
// level standing in the book and the card address of its host structure,
// in the order of the first; after them, from byte 16 + 16 CAPACITY, the
// pool offset of each one's copy, 4 bytes an entry; after those, on 16
// bytes, each one's slot and stamp, 8 bytes an entry. Found, the instance
// takes the card address and its array entry the pool offset, unless the
// slot of u3 holds another stamp than the entry's while CHECKED is not 0:
// the card has not built that structure yet in its order. Not found, or 0,
// the instance names no structure and its mask is 0, its entry takes NONE,
// and the tally at u2 counts it: dword 0 every such instance, dword 1 the
// places written, and from byte 16 the address each such instance named, 8
// bytes a place, in turn over PLACES places, a group's in one run of places
// taken at once;
// the dword at MASKED_AT, past the places, counts those of them whose own
// mask was 0 already, which no ray of the title's meets.
// Found but not built yet, it names no
// structure either, its mask 0, counted in dword 2. One whose transform
// holds a word not finite or past 1e10 names none, its transform zeros,
// counted in dword 3. Of these, one whose title named a bottom level, an
// address not 0, names STAND_IN where that is not 0: a bottom level of
// Ravana's own its mask 0 hides from every ray, so the instance stays in
// the top level, which an update keeps, where one naming no structure is
// left out of every update until the next whole build; the dword at
// STOOD_AT counts them. Found, built or not, and FRAME not 0, the mark of
// its slot, past the SLOTS stamps of u3, takes FRAME: the frame a top level
// last named it. Of the flags only the host's four stay. The instance
// goes to u0, 64 bytes each; when ARRAYED, the array at u1 takes the count
// in dword 0, then 13 dwords an instance: the offset and the transform's
// twelve floats.
//
// The language evaluates both sides of && and ||, so every read that may
// lie outside its buffer sits in a branch of its own, its place clamped:
// the views here are bare addresses the card does not bound.

#define SIGNATURE "RootConstants(num32BitConstants = 8, b0), SRV(t0), SRV(t1), UAV(u0), UAV(u1), UAV(u2), UAV(u3)"

cbuffer Asked : register(b0)
{
    uint COUNT;
    uint CAPACITY;
    uint SOURCE_BIAS;
    uint ARRAYED;
    uint FRAME;
    uint2 STAND_IN;
    uint CHECKED;
};

ByteAddressBuffer written : register(t0);
ByteAddressBuffer table : register(t1);
RWByteAddressBuffer made : register(u0);
RWByteAddressBuffer instance_array : register(u1);
RWByteAddressBuffer tally : register(u2);
RWByteAddressBuffer stamps : register(u3);

static const uint NONE = 0xFFFFFFFFu;
static const uint PLACES = 4096u;
static const uint MASKED_AT = 16u + 8u * PLACES;
static const uint STOOD_AT = MASKED_AT + 4u;
static const uint NAMES = 16u;
static const uint SLOTS = 262144u;
static const uint FAR = 0x501502F9u;

groupshared uint missed;
groupshared uint masked;
groupshared uint unbuilt;
groupshared uint unbounded;
groupshared uint stood;
groupshared uint first_place;

uint offsets_at()
{
    return NAMES + 16u * CAPACITY;
}

uint expect_at()
{
    return offsets_at() + ((4u * CAPACITY + 15u) & ~15u);
}

bool far(uint4 row)
{
    return any((row & 0x7FFFFFFFu) > FAR);
}

uint within(uint entry)
{
    return min(entry, max(CAPACITY, 1u) - 1u);
}

bool earlier(uint2 left, uint2 right)
{
    return left.y < right.y || (left.y == right.y && left.x < right.x);
}

uint entry_of(uint2 name, uint entries)
{
    uint low = 0u;
    uint high = entries;
    while (low < high)
    {
        uint middle = (low + high) / 2u;
        if (earlier(table.Load2(NAMES + 16u * middle), name))
        {
            low = middle + 1u;
        }
        else
        {
            high = middle;
        }
    }
    uint found = entries;
    uint2 there = table.Load2(NAMES + 16u * within(low));
    if (low < entries && all(there == name))
    {
        found = low;
    }
    return found;
}

void mark_named(uint entry)
{
    uint slot = table.Load(expect_at() + 8u * within(entry));
    [branch] if (slot < SLOTS && FRAME != 0u)
    {
        stamps.Store(4u * (SLOTS + min(slot, SLOTS - 1u)), FRAME);
    }
}

bool built(uint entry)
{
    uint2 slot = table.Load2(expect_at() + 8u * within(entry));
    bool same = true;
    [branch] if (CHECKED != 0u && slot.x < SLOTS)
    {
        same = stamps.Load(4u * min(slot.x, SLOTS - 1u)) == slot.y;
    }
    return same;
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void make_instances(uint3 id : SV_DispatchThreadID, uint3 lane : SV_GroupThreadID)
{
    if (lane.x == 0u)
    {
        missed = 0u;
        masked = 0u;
        unbuilt = 0u;
        unbounded = 0u;
        stood = 0u;
    }
    if (id.x == 0u && ARRAYED != 0u)
    {
        instance_array.Store(0u, COUNT);
    }
    uint mine = NONE;
    uint2 named = uint2(0u, 0u);
    GroupMemoryBarrierWithGroupSync();
    if (id.x < COUNT)
    {
        uint entries = min(table.Load(0u), CAPACITY);
        uint at = SOURCE_BIAS + 64u * id.x;
        uint4 x = written.Load4(at);
        uint4 y = written.Load4(at + 16u);
        uint4 z = written.Load4(at + 32u);
        uint4 rest = written.Load4(at + 48u);
        uint2 name = rest.zw;
        uint entry = entries;
        if (any(name != 0u))
        {
            entry = entry_of(name, entries);
        }
        uint copy = NONE;
        rest.y &= 0x0FFFFFFFu;
        bool wild = far(x) || far(y) || far(z);
        [branch] if (wild)
        {
            x = uint4(0u, 0u, 0u, 0u);
            y = uint4(0u, 0u, 0u, 0u);
            z = uint4(0u, 0u, 0u, 0u);
            entry = entries;
        }
        bool early = false;
        [branch] if (entry < entries)
        {
            early = !built(entry);
            mark_named(entry);
        }
        [branch] if (entry < entries && !early)
        {
            rest.zw = table.Load2(NAMES + 16u * within(entry) + 8u);
            copy = table.Load(offsets_at() + 4u * within(entry));
        }
        else
        {
            bool hidden = (rest.x >> 24) == 0u;
            bool standing = any(name != 0u) && any(STAND_IN != 0u);
            rest.x &= 0x00FFFFFFu;
            rest.zw = standing ? STAND_IN : uint2(0u, 0u);
            uint others;
            if (standing)
            {
                InterlockedAdd(stood, 1u, others);
            }
            if (wild)
            {
                InterlockedAdd(unbounded, 1u, others);
            }
            else if (early)
            {
                InterlockedAdd(unbuilt, 1u, others);
            }
            else
            {
                InterlockedAdd(missed, 1u, mine);
                named = name;
                if (hidden)
                {
                    InterlockedAdd(masked, 1u, others);
                }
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
        tally.InterlockedAdd(4u, missed, turn);
        first_place = turn;
    }
    if (lane.x == 0u && masked != 0u)
    {
        uint before;
        tally.InterlockedAdd(MASKED_AT, masked, before);
    }
    if (lane.x == 0u && unbuilt != 0u)
    {
        uint before;
        tally.InterlockedAdd(8u, unbuilt, before);
    }
    if (lane.x == 0u && unbounded != 0u)
    {
        uint before;
        tally.InterlockedAdd(12u, unbounded, before);
    }
    if (lane.x == 0u && stood != 0u)
    {
        uint before;
        tally.InterlockedAdd(STOOD_AT, stood, before);
    }
    GroupMemoryBarrierWithGroupSync();
    if (mine != NONE)
    {
        tally.Store2(16u + 8u * ((first_place + mine) % PLACES), named);
    }
}
