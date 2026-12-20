// b8f3f7979d6bbc50, compute: the raster classification's results sorted into the lists of their classes. A
// thread is a 16 x 16 tile of the screen, a group 1,024 of them, 16 console waves of 64. Tile g of the
// classification, g = 1024 group + thread, lies at x = g mod z and y = g / z, where z is word 2 of row 0 of
// the constant view at table 1 +0x60 (word 1 the tiles' count, word 0 a flag in bit 8); the division is the
// console's, by a reciprocal and two corrections. A tile is live when 16 x and 16 y lie below the target's
// width and height (the floats at bytes 68 and 72 of table 1 +0x0) and g below the count; its word is element
// 2 count + g of the typed buffer at table 0 +0x780.
//
// A live tile whose word has bit 0 set takes one class of 0 to 15 from bits 1, 4, 9, 10 and 11 (and the
// flag), and a second of 18 to 21 from bits 6 and 13 when bit 2 or 13 is set. Of the first, a tile whose
// word has bit 9 clear and bit 4 or the flag set takes the paired-pixel class of its pair: 2, 3, 5, 11, 12
// or 14 in place of 0, 1, 4, 9, 10 or 13. Compiled with SHADOW_PAIRS_OFF, the variant the switch
// RAVANA_SHADOW_PAIRS_OFF takes, no tile does, as the console's code with its predicate made 0 gives
// none. Each class's list starts at
// dword 2 c of table 1 +0x20; the group's part of it at the group's word c of table 1 +0x40 (25 words a
// group); within it the console waves' parts in order, and within a wave its live lanes in order. A tile
// stores (y << 8) | x | (word << 16), in all four channels, at its place in each of its classes' lists.
//
// Threads are numbered as the translation numbers them: a counter in group memory gives each host wave of 32
// its first thread as it comes. A host wave counts its lanes of each class itself (the count and the count
// below each lane); the two host waves of a console wave add theirs through group memory at the console's
// first barrier: each writes its 25 counts and whether it has a live lane, and the upper one's lanes add
// the lower one's counts to theirs below. The console wave's first live lane, in the lower host wave when it
// has one, writes the wave's counts; thread t clears count word t and makes the sums of class t, where the
// console's thread 0 does it all, each only when the console's thread 0 is live, so group memory stays as it
// was where it is not. Three barriers, ordering group memory only.
//
// Bindings as the translation declares them: user data 6 the groups along X of a folded dispatch, 7 and 8
// the places of tables 1 and 0 among the tables' lists the host binds at t247 of space 1; the view heap by
// index, a table's view at the slot its list's word names, at most the null slot, as in translations. Host
// waves of 32 lanes, as the translation's.
//
// interface: user data b0 space0 9 dwords [6:DispatchFold/0/0 7:TableList/1/0 8:TableList/0/0]; constant buffers b space1 []; raw views t space1 [247]; raw views u space1 []; structures t space1 []; ordered views from u0 of spaces []; samplers none space0 []
// variant: SHADOW_PAIRS_OFF

cbuffer UserData : register(b0, space0) { uint4 user[3]; };
ByteAddressBuffer lists : register(t247, space1);

// Rows of a constant view.
struct Rows { uint4 row[4096]; };

static const uint NULL_SLOT = 999999u;
static const uint FOLD_ROW = 65535u;

// Whether a tile may take the paired-pixel class of its pair: never in the variant SHADOW_PAIRS_OFF.
#ifdef SHADOW_PAIRS_OFF
static const bool PAIRS = false;
#else
static const bool PAIRS = true;
#endif

// The classes, and the words a host wave writes: its count of each class, then whether it has a live lane.
static const uint CLASSES = 25u;
static const uint HOST_WORDS = 26u;

// The group-memory words of the group's first element of each class, and of the host waves' counter.
static const uint GROUP_FIRSTS = 800u;
static const uint WAVE_COUNTER = 928u;

// The group's index in the dispatch the title asked for, from its id and the groups a folded dispatch asked
// for, which the host lays out in rows of at most 65,535; false for a group past them.
bool group_of(uint3 id, out uint group)
{
    uint asked = user[1].z;
    uint rows = asked == 0u ? 1u : (asked + (FOLD_ROW - 1u)) / FOLD_ROW;
    uint across = (asked + rows - 1u) / rows;
    uint folded = (id.y % rows) * across + id.x;
    group = asked == 0u ? id.x : folded;
    return asked == 0u || folded < asked;
}

// The console's group memory: word 32 c + w the count of class c in console wave w, then the sum of those
// of the waves before it; word 800 + c the group's first element of class c; word 928 the counter that
// numbers the host waves.
groupshared uint shared_words[929];

// Each host wave's words: its count of each class, then 1 where it has a live lane.
groupshared uint host_counts[32 * 26];

// The heap slot the tables' lists name for the descriptor at byte `at` of the table whose list starts at
// byte `list` of the lists: the list's word there.
uint listed_word(uint list, uint at) { return lists.Load(((list + at) >> 5u) << 2u); }

// `numerator` / `divisor` and the remainder as the console divides: the divisor's reciprocal scaled to 32
// bits, one refining step, the product's high word and two corrections.
void divide(uint numerator, uint divisor, out uint quotient, out uint remainder)
{
    precise float reciprocal = 1.0f / float(divisor);
    precise float scaled = 4294966784.0f * reciprocal;
    uint estimate = uint(scaled);
    quotient = uint((uint64_t(numerator) * uint64_t(estimate + uint((uint64_t(estimate) * uint64_t((0u - divisor) * estimate)) >> 32ull))) >> 32ull);
    remainder = numerator - quotient * divisor;
    if (divisor <= remainder) { remainder -= divisor; quotient += 1u; }
    if (divisor <= remainder) { remainder -= divisor; quotient += 1u; }
}

// A group's 1,024 tiles: each thread's tile and word, its classes, the counts of the console waves, their
// sums and the group's first elements, and the stores into the classes' lists.
[shader("compute")]
[numthreads(1024, 1, 1)]
[WaveSize(32)]
void main(uint3 id : SV_GroupID)
{
    uint group;
    if (!group_of(id, group)) return;
    uint table0 = user[2].x;
    uint table1 = user[1].w;

    shared_words[WAVE_COUNTER] = 0u;
    GroupMemoryBarrierWithGroupSync();
    uint first_thread;
    InterlockedAdd(shared_words[WAVE_COUNTER], (WaveGetLaneIndex() == 0u) ? 32u : 0u, first_thread);
    uint thread = (WaveReadLaneFirst(first_thread) + WaveGetLaneIndex()) % 1024u;
    uint lane = WaveGetLaneIndex();
    uint host_wave = thread >> 5u;
    uint console_wave = thread >> 6u;
    bool upper_half = (host_wave & 1u) != 0u;

    uint tile = (group << 10u) + thread;

    ConstantBuffer<Rows> constants = ResourceDescriptorHeap[min(listed_word(table1, 0x60u), NULL_SLOT)];
    uint4 tiling = constants.row[0];
    uint tile_count = tiling.y;
    uint tiles_across = tiling.z;
    RWBuffer<float4> tile_buffer = ResourceDescriptorHeap[min(listed_word(table0, 0x780u), NULL_SLOT)];

    uint tile_x, tile_y;
    divide(tile, tiles_across, tile_y, tile_x);

    ByteAddressBuffer target = ResourceDescriptorHeap[min(listed_word(table1, 0u), NULL_SLOT)];
    float target_width = asfloat(target.Load(68u));
    float target_height = asfloat(target.Load(72u));
    bool in_x = target_width > float(tile_x << 4u);
    bool in_y = target_height > float(tile_y << 4u);

    bool live = false;
    uint word = 0u;
    if (in_x && in_y && tile < tile_count)
    {
        word = asuint(tile_buffer[(tile_count << 1u) + tile].x);
        live = true;
    }

    uint first_x, first_y;
    divide(group << 10u, tiles_across, first_y, first_x);
    bool first_live = target_width > float(first_x << 4u) && target_height > float(first_y << 4u) && (group << 10u) < tile_count;

    uint classes = 0u;
    if (live && (word & 1u) != 0u)
    {
        bool bit_10 = ((word >> 10u) & 1u) != 0u;
        bool bit_11 = ((word >> 11u) & 1u) != 0u;
        bool bit_13 = ((word >> 13u) & 1u) != 0u;
        bool alternate = PAIRS && (word & 0x200u) == 0u && ((word & 16u) | ((tiling.x >> 8u) & 1u)) != 0u;
        uint first_class;
        if ((word & 2u) == 0u)
        {
            if (bit_11) first_class = bit_10 ? 15u : (alternate ? 12u : 10u);
            else first_class = bit_10 ? 6u : (alternate ? 3u : 1u);
        }
        else
        {
            if (bit_11) first_class = alternate ? (bit_10 ? 14u : 11u) : (bit_10 ? 13u : 9u);
            else first_class = alternate ? (bit_10 ? 5u : 2u) : (bit_10 ? 4u : 0u);
        }
        classes = 1u << first_class;
        if ((word & 0x2004u) != 0u)
        {
            uint second_class = (((word >> 6u) & 1u) | 18u) + (bit_13 ? 2u : 0u);
            classes |= 1u << second_class;
        }
    }

    uint lanes_below[25];
    uint live_lanes = WaveActiveBallot(live).x;
    [unroll]
    for (uint class_index = 0u; class_index < CLASSES; class_index += 1u)
    {
        bool in_class = live && (classes & (1u << class_index)) != 0u;
        lanes_below[class_index] = WavePrefixCountBits(in_class);
        uint host_count = WaveActiveCountBits(in_class);
        if (lane == 0u)
            host_counts[host_wave * HOST_WORDS + class_index] = host_count;
    }
    if (lane == 0u)
        host_counts[host_wave * HOST_WORDS + CLASSES] = (live_lanes != 0u) ? 1u : 0u;

    if (first_live && thread < GROUP_FIRSTS)
        shared_words[thread] = 0u;
    GroupMemoryBarrierWithGroupSync();

    uint lower_counts = (host_wave & ~1u) * HOST_WORDS;
    uint upper_counts = lower_counts + HOST_WORDS;
    bool writer = live && lane == firstbitlow(live_lanes) && (!upper_half || host_counts[lower_counts + CLASSES] == 0u);
    if (writer)
    {
        [unroll]
        for (uint class_index = 0u; class_index < CLASSES; class_index += 1u)
            shared_words[(console_wave + (class_index << 5u))] = host_counts[lower_counts + class_index] + host_counts[upper_counts + class_index];
    }
    GroupMemoryBarrierWithGroupSync();

    if (first_live && thread < CLASSES)
    {
        uint class_index = thread;
        uint running = 0u;
        [unroll]
        for (uint wave = 0u; wave < 16u; wave += 1u)
        {
            uint count_at = wave + (class_index << 5u);
            uint count = shared_words[count_at];
            shared_words[count_at] = running;
            running += count;
        }
        RWByteAddressBuffer group_firsts = ResourceDescriptorHeap[min(listed_word(table1, 0x40u), NULL_SLOT)];
        shared_words[GROUP_FIRSTS + class_index] = group_firsts.Load(group * 100u + (class_index << 2u));
    }
    GroupMemoryBarrierWithGroupSync();

    if (live)
    {
        RWByteAddressBuffer class_starts = ResourceDescriptorHeap[min(listed_word(table1, 0x20u), NULL_SLOT)];
        uint entry = (tile_y << 8u) | tile_x | (word << 16u);
        [unroll]
        for (uint class_index = 0u; class_index < CLASSES; class_index += 1u)
        {
            if ((classes & (1u << class_index)) != 0u)
            {
                uint class_start = class_starts.Load(class_index << 3u);
                uint in_wave = lanes_below[class_index] + (upper_half ? host_counts[lower_counts + class_index] : 0u);
                uint element = class_start + shared_words[GROUP_FIRSTS + class_index] + shared_words[console_wave + (class_index << 5u)] + in_wave;
                tile_buffer[element] = asfloat(uint4(entry, entry, entry, entry));
            }
        }
    }
}
