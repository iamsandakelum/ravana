// The indirect argument clamp of many executions in one pass: one thread a
// job of the table the processor fills while the list is recorded, 64 a
// group. A job names a record in one of four argument copies by its byte
// there, its kind, the words of it the execution reads and how many
// executions read it, and the byte in the destination its clamped record
// goes to. Each record is bounded as the clamp of one execution bounds
// it, charged to the list's budget once for every execution reading it, a
// group at a time in lane order, and written whole, or empty past the
// budget. A dispatch of kind FOLDED is folded past WIDEST along X as the
// clamp of one execution folds it and written as four words, the groups
// asked along X, 0 for one not folded, then the groups the card runs.
// The records a group writes empty are added to the budget's sixth word.
// Threads past the table's count do nothing. WIDEST comes as a define. A
// console mesh dispatch is one-dimensional: its record's Y and Z are not
// read, and the card runs its X groups by one by one. Each place ends in
// a count, at COUNT_BYTE, also a define: 1 when the record written there
// runs anything, 0 when it runs nothing, so an execution reading its count
// there does nothing for an empty record, as it would have running it.
// A job whose fourth word has RUN_RECORD writes a record of a run instead:
// the words of root arguments the table keeps from the dword the word's
// low PREFIX_SHIFT bits name, as many as its next eight bits say, then
// the record, no count after it; a run's first, RUN_HEAD, writes the
// run's count RUN_HEADER_BYTES in front of it, from the dword before its
// words, every record of the run or with RUN_TRIM those up to the last
// asking for any work as asked, so a run counts no record with work out.

#ifndef WIDEST
#define WIDEST 65535
#endif

#ifndef COUNT_BYTE
#define COUNT_BYTE 28u
#endif

#ifndef RUN_RECORD
#define RUN_RECORD 0x80000000u
#define RUN_HEAD 0x40000000u
#define RUN_TRIM 0x20000000u
#define PREFIX_SHIFT 18u
#define PREFIX_FIRST 0x3FFFFu
#define RUN_HEADER_BYTES 8u
#endif

#define BUDGET (1u << 27)
#define MOST_DRAW (1u << 23)
#define MOST_INSTANCES (1u << 26)
#define GROUPS (1u << 20)
#define LARGE (1u << 22)
#define ASKED_MOST (1u << 24)
#define MOST_SIDE 65535u
#define MOST_JOBS 256u
#define MOST_WORDS 5u
#define FOLDED 3u

#define SIGNATURE "SRV(t0), SRV(t1), SRV(t2), SRV(t3), SRV(t4), UAV(u0), UAV(u1)"

ByteAddressBuffer copy0 : register(t0);
ByteAddressBuffer copy1 : register(t1);
ByteAddressBuffer copy2 : register(t2);
ByteAddressBuffer copy3 : register(t3);
ByteAddressBuffer table : register(t4);
RWByteAddressBuffer destination : register(u0);
RWByteAddressBuffer budget : register(u1);

groupshared uint costs[64];
groupshared uint fits[64];
groupshared uint working[64];
groupshared uint asked_most;
groupshared uint asked_sum;

uint read_copy(uint copy, uint at)
{
    if (copy == 0)
    {
        return copy0.Load(at);
    }
    if (copy == 1)
    {
        return copy1.Load(at);
    }
    if (copy == 2)
    {
        return copy2.Load(at);
    }
    return copy3.Load(at);
}

// Whether the record of kind written as `record` runs anything: a draw's
// vertices or indices and instances, a dispatch's groups on all three
// axes, a folded dispatch's after its word, a mesh dispatch's X, its Y and
// Z written as 1.
bool runs_any(uint kind, uint record[MOST_WORDS])
{
    if (kind <= 1)
    {
        return record[0] != 0 && record[1] != 0;
    }
    if (kind == FOLDED)
    {
        return record[1] != 0 && record[2] != 0 && record[3] != 0;
    }
    return record[0] != 0 && record[1] != 0 && record[2] != 0;
}

// How many of a run's records, its first the job at head, run: all
// records of them, or with trim only up to the last whose record as asked
// has any work, a mesh dispatch's Y and Z not read.
uint run_count(uint head, uint records, bool trim)
{
    if (!trim)
    {
        return records;
    }
    uint counted = 0;
    uint last = min(head + records, MOST_JOBS);
    for (uint member = head; member < last; member++)
    {
        uint4 asked = table.Load4(16 + member * 16);
        uint kind = (asked.x >> 4) & 15;
        uint copy = asked.x & 3;
        bool work = read_copy(copy, asked.y) != 0;
        if (kind <= 2)
        {
            work = work && read_copy(copy, asked.y + 4) != 0;
        }
        if (kind == 2)
        {
            work = work && read_copy(copy, asked.y + 8) != 0;
        }
        if (work)
        {
            counted = member - head + 1;
        }
    }
    return counted;
}

// Writes a record of a run, the job's at index, at its place: the words of
// root arguments the table keeps for it, then the record; the run's first
// writes the run's count in front of it.
void store_run(uint index, uint4 job, uint words, uint record[MOST_WORDS])
{
    uint first = job.w & PREFIX_FIRST;
    uint length = (job.w >> PREFIX_SHIFT) & 255u;
    for (uint carried = 0; carried < length; carried++)
    {
        destination.Store(job.z + carried * 4, table.Load((first + carried) * 4));
    }
    uint arguments = job.z + length * 4;
    for (uint stored = 0; stored < words; stored++)
    {
        destination.Store(arguments + stored * 4, record[stored]);
    }
    if ((job.w & RUN_HEAD) != 0)
    {
        uint records = table.Load((first - 1) * 4);
        uint count = run_count(index, records, (job.w & RUN_TRIM) != 0);
        destination.Store2(job.z - RUN_HEADER_BYTES, uint2(count, 0));
    }
}

[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void main(uint3 block : SV_GroupID, uint lane : SV_GroupIndex)
{
    uint count = min(table.Load(0), MOST_JOBS);
    uint index = block.x * 64 + lane;
    bool active = index < count;
    uint4 job = uint4(0, 0, 0, 0);
    uint kind = 0;
    uint words = 0;
    uint record[MOST_WORDS];
    for (uint clear = 0; clear < MOST_WORDS; clear++)
    {
        record[clear] = 0;
    }
    uint cost = 0;
    uint asked = 0;
    if (lane == 0)
    {
        asked_most = 0;
        asked_sum = 0;
    }
    if (active)
    {
        job = table.Load4(16 + index * 16);
        kind = (job.x >> 4) & 15;
        words = min((job.x >> 8) & 15, MOST_WORDS);
        for (uint word = 0; word < words; word++)
        {
            record[word] = read_copy(job.x & 3, job.y + word * 4);
        }
        if (kind <= 1)
        {
            if (record[0] >= MOST_DRAW)
            {
                record[0] = 0;
                record[1] = 0;
            }
            record[1] = min(record[1], MOST_INSTANCES / max(record[0], 1u));
            cost = record[0] * record[1];
        }
        else if (kind == 2 || kind == FOLDED)
        {
            uint x = record[0];
            uint y = min(record[1], MOST_SIDE);
            uint z = min(record[2], MOST_SIDE);
            bool folds = kind == FOLDED && x > WIDEST;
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
            if (kind == FOLDED)
            {
                uint rows = folds ? (x + MOST_SIDE - 1u) / MOST_SIDE : 1u;
                record[0] = folds ? x : 0u;
                record[1] = (x + rows - 1u) / rows;
                record[2] = y * rows;
                record[3] = z;
                words = 4;
            }
            else
            {
                record[0] = x;
                record[1] = y;
                record[2] = z;
            }
        }
        else
        {
            if (record[0] > MOST_SIDE)
            {
                record[0] = 0;
            }
            else
            {
                asked = record[0];
            }
            record[1] = 1u;
            record[2] = 1u;
            cost = record[0] * 128;
        }
        cost *= job.x >> 16;
    }
    costs[lane] = cost;
    working[lane] = active && runs_any(kind, record) ? 1u : 0u;
    GroupMemoryBarrierWithGroupSync();
    if (asked != 0)
    {
        InterlockedMax(asked_most, asked);
        InterlockedAdd(asked_sum, asked);
    }
    GroupMemoryBarrierWithGroupSync();
    if (lane == 0 && block.x * 64 < count)
    {
        uint spent;
        budget.InterlockedOr(0, 0, spent);
        [allow_uav_condition] while (spent < BUDGET)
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
        uint running = spent;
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
        uint taken = min(64u, count - block.x * 64);
        uint empties = 0;
        for (uint each_job = 0; each_job < taken; each_job++)
        {
            if (fits[each_job] == 0 || working[each_job] == 0)
            {
                empties++;
            }
        }
        if (empties != 0)
        {
            uint before;
            budget.InterlockedAdd(20, empties, before);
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
        return;
    }
    if (fits[lane] == 0)
    {
        record[0] = 0;
        record[1] = 0;
        if (kind > 1)
        {
            record[2] = 0;
        }
    }
    if ((job.w & RUN_RECORD) != 0)
    {
        store_run(index, job, words, record);
        return;
    }
    for (uint stored = 0; stored < words; stored++)
    {
        destination.Store(job.z + stored * 4, record[stored]);
    }
    destination.Store(job.z + COUNT_BYTE, runs_any(kind, record) ? 1u : 0u);
}
