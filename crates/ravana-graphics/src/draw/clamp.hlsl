// The indirect argument clamp: one thread a record, 64 a group. Each
// active record is read from the title's arguments, bounded, charged to
// the list's budget a group at a time and written to the scratch buffer,
// where the execution reads it; the records past the count are written
// empty, and the count the execution reads, the records' number bounded
// by the most there may be, goes after the last record, so the execution
// reads the scratch alone. With a trail, the first thread writes at the
// mark's place what the clamp let run, for a report of a lost device: the
// mark, the title's count, the count kept, the most records, and the
// first record's first three words as asked and as kept. With FOLD, a
// dispatch past WIDEST along X is folded into rows of equal length, as
// many as hold it at 65,535 a row, each Y's rows one after another, and
// every record is written as 16 bytes: the groups asked along X, 0 for one
// not folded, then the groups the card runs. WIDEST comes as a define.

#ifndef WIDEST
#define WIDEST 65535
#endif

#define BUDGET (1u << 27)
#define MOST_DRAW (1u << 23)
#define AHEAD_DRAW (1u << 24)
#define MOST_INSTANCES (1u << 26)
#define GROUPS (1u << 20)
#define LARGE (1u << 22)
#define ASKED_MOST (1u << 24)
#define MOST_SIDE 65535u
#define COUNTED 1u
#define AHEAD 2u
#define TRAIL 4u
#define FOLD 8u
#define FOLDED_STRIDE 16u
#define TRAIL_SLOTS 65536u
#define TRAIL_BYTES 64u

#define SIGNATURE "RootConstants(num32BitConstants = 7, b0), SRV(t0), SRV(t1), UAV(u0), UAV(u1), UAV(u2)"

cbuffer Clamp : register(b0)
{
    uint kind;
    uint stride;
    uint records;
    uint offset;
    uint flags;
    uint count_offset;
    uint mark;
};

ByteAddressBuffer source : register(t0);
ByteAddressBuffer counts : register(t1);
RWByteAddressBuffer destination : register(u0);
RWByteAddressBuffer budget : register(u1);
RWByteAddressBuffer trail : register(u2);

groupshared uint costs[64];
groupshared uint fits[64];
groupshared uint asked_most;
groupshared uint asked_sum;

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void main(uint3 block : SV_GroupID, uint lane : SV_GroupIndex)
{
    uint counted = records;
    if ((flags & COUNTED) != 0)
    {
        counted = counts.Load(count_offset);
    }
    uint effective = min(records, counted);
    uint index = block.x * 64 + lane;
    bool active = index < effective;
    uint at = offset + index * stride;
    bool folding = kind == 2 && (flags & FOLD) != 0;
    uint written = folding ? FOLDED_STRIDE : stride;
    bool tells = index == 0 && (flags & TRAIL) != 0;
    uint noted = (mark & (TRAIL_SLOTS - 1u)) * TRAIL_BYTES;
    if (index == 0)
    {
        destination.Store(records * written, effective);
    }
    if (tells)
    {
        trail.Store(noted, mark);
        trail.Store(noted + 4, counted);
        trail.Store(noted + 8, effective);
        trail.Store(noted + 12, records);
        for (uint asked_word = 0; asked_word < 3; asked_word++)
        {
            trail.Store(noted + 16 + asked_word * 4, source.Load(offset + asked_word * 4));
            trail.Store(noted + 28 + asked_word * 4, 0);
        }
    }
    uint first = 0;
    uint second = 0;
    uint third = 0;
    uint cost = 0;
    uint asked = 0;
    uint wide = 0;
    if (lane == 0)
    {
        asked_most = 0;
        asked_sum = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    if (active)
    {
        if (kind <= 1)
        {
            uint count = source.Load(at);
            uint instances = source.Load(at + 4);
            bool unfilled = (flags & AHEAD) != 0 && (count > AHEAD_DRAW || instances > AHEAD_DRAW);
            if (unfilled || count >= MOST_DRAW)
            {
                count = 0;
                instances = 0;
            }
            instances = min(instances, MOST_INSTANCES / max(count, 1u));
            first = count;
            second = instances;
            cost = count * instances;
        }
        else if (kind == 2)
        {
            uint x = source.Load(at);
            uint y = min(source.Load(at + 4), MOST_SIDE);
            uint z = min(source.Load(at + 8), MOST_SIDE);
            bool folds = folding && x > WIDEST;
            if (x > WIDEST && !folds)
            {
                x = MOST_SIDE;
            }
            if ((y != 0 && x > GROUPS / y) || (z != 0 && x * y > GROUPS / z))
            {
                x = 0;
                y = 0;
                z = 0;
                folds = false;
            }
            cost = x * y * z * 64;
            uint rows = folds ? (x + MOST_SIDE - 1u) / MOST_SIDE : 1u;
            wide = folds ? x : 0u;
            first = (x + rows - 1u) / rows;
            second = y * rows;
            third = z;
        }
        else
        {
            uint x = source.Load(at);
            uint y = source.Load(at + 4);
            uint z = source.Load(at + 8);
            if (x > MOST_SIDE)
            {
                x = 0;
                y = 0;
                z = 0;
            }
            else
            {
                asked = x;
            }
            first = x;
            second = min(y, 1u);
            third = min(z, 1u);
            cost = first * second * third * 128;
        }
    }
    costs[lane] = cost;
    if (asked != 0)
    {
        InterlockedMax(asked_most, asked);
        InterlockedAdd(asked_sum, asked);
    }
    GroupMemoryBarrierWithGroupSync();
    if (lane == 0 && block.x * 64 < effective)
    {
        uint spent;
        budget.InterlockedOr(0, 0, spent);
        uint won = spent;
        [allow_uav_condition] for (uint round = 0; round < 64; round++)
        {
            uint next = spent;
            for (uint each = 0; each < 64; each++)
            {
                uint charge = costs[each];
                if (charge == 0)
                {
                    continue;
                }
                if (next < BUDGET && BUDGET - next >= charge)
                {
                    next += charge;
                }
            }
            won = spent;
            if (next == spent)
            {
                break;
            }
            uint found;
            budget.InterlockedCompareExchange(0, spent, next, found);
            if (found == spent)
            {
                break;
            }
            spent = found;
        }
        uint running = won;
        uint refused = 0;
        uint largest = 0;
        for (uint other = 0; other < 64; other++)
        {
            uint charge = costs[other];
            bool fit = charge == 0 || (running < BUDGET && BUDGET - running >= charge);
            if (fit)
            {
                running += charge;
            }
            else
            {
                refused++;
                if (charge >= LARGE)
                {
                    largest = max(largest, charge);
                }
            }
            fits[other] = fit ? 1 : 0;
        }
        if (refused != 0)
        {
            uint before;
            budget.InterlockedAdd(12, refused, before);
        }
        if (largest != 0)
        {
            uint before;
            budget.InterlockedMax(16, largest, before);
        }
        if (asked_sum != 0)
        {
            uint before;
            budget.InterlockedMax(4, asked_most, before);
            budget.InterlockedAdd(8, asked_sum, before);
            if (before + asked_sum > ASKED_MOST)
            {
                budget.InterlockedMin(8, ASKED_MOST, before);
            }
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (!active)
    {
        if (index < records)
        {
            for (uint empty = 0; empty < written; empty += 4)
            {
                destination.Store(index * written + empty, 0);
            }
        }
        return;
    }
    if (fits[lane] == 0)
    {
        first = 0;
        second = 0;
        third = 0;
        wide = 0;
    }
    uint place = index * written;
    uint kept = kind <= 1 ? 8 : 12;
    if (tells)
    {
        trail.Store(noted + 28, first);
        trail.Store(noted + 32, second);
        trail.Store(noted + 36, third);
    }
    if (folding)
    {
        destination.Store(place, wide);
        place += 4;
    }
    destination.Store(place, first);
    destination.Store(place + 4, second);
    if (kind > 1)
    {
        destination.Store(place + 8, third);
    }
    if (!folding)
    {
        for (uint word = kept; word < stride; word += 4)
        {
            destination.Store(place + word, source.Load(at + word));
        }
    }
}
