// a1bf269d5b19f025, compute: the radix sort of the classified ray-tile lists of the scattering, a list a
// group. Two passes over the inverted words, by byte 2 and then byte 3, each a histogram of 256 bins in
// group memory, its exclusive scan into the bins' starts and a scatter whose atomic adds give each word its
// place: from the second list into the first, then back. Thread t of group g, t = 256 g plus its index,
// takes the words c t up to min(n, c t + c), c = (n + 255) / 256, so while c t does not wrap only group 0
// has words.
//
// Group memory is the console's 640 dwords: an address made from t reads 0 past them and drops a write, as
// there. The scan is each console wave's (64 threads by index) sum below a thread, its total written by its
// lane 63 and the four totals summed by thread 0. Equal bytes take their places in the order their adds
// land, an order the console's waves may give as well.
//
// Bindings as the translation declares them: user data 4 and 5 the tables, 6 the groups along X of a
// folded dispatch; both heaps by index, a table's view at its byte offset over 32; a title slot at or
// past those the card's heap keeps reads the view of nothing that ends them, as in translations.
//
// interface: user data b0 space0 7 dwords [4:table/0/0 5:table/1/0 6:DispatchFold/0/0]; constant buffers b space1 []; raw views t space1 []; raw views u space1 []; structures t space1 []; ordered views from u0 of spaces []; samplers none space0 []

cbuffer UserData : register(b0, space0) { uint4 user[2]; };

static const uint NULL_SLOT = 999999u;
static const uint TITLE_SLOTS = 737855u;
static const uint FOLD_ROW = 65535u;
static const uint SHARED_DWORDS = 640u;
static const uint TOTALS = 1024u;
static const uint STARTS = 320u;

groupshared uint shared_words[640];

// The heap slot of the descriptor at byte `at` of the table whose user word is `table`: at most the view
// of nothing that ends the title slots the card's heap keeps, for a table starting below them, else at
// most the null slot.
uint table_slot(uint table, uint at)
{
    uint index = (table + at) >> 5u;
    return min(index, (table >> 5u) < TITLE_SLOTS ? TITLE_SLOTS : NULL_SLOT);
}

// Group memory at byte `byte`: 0 past the console's allocation.
uint shared_at(uint byte) { uint dword = byte >> 2u; return dword < SHARED_DWORDS ? shared_words[dword] : 0u; }

// Writes `value` to group memory at byte `byte`, dropped past the console's allocation.
void shared_put(uint byte, uint value) { uint dword = byte >> 2u; if (dword < SHARED_DWORDS) shared_words[dword] = value; }

// Rows of a constant view.
struct Rows { uint4 row[4096]; };

// The group's index in the dispatch the title asked for, from its id and the groups a folded dispatch
// asked for, which the host lays out in rows of at most 65,535; false for a group past them.
bool group_of(uint3 id, out uint group)
{
    uint asked = user[1].z;
    uint rows = asked == 0u ? 1u : (asked + (FOLD_ROW - 1u)) / FOLD_ROW;
    uint across = (asked + rows - 1u) / rows;
    uint folded = (id.y % rows) * across + id.x;
    group = asked == 0u ? id.x : folded;
    return asked == 0u || folded < asked;
}

// Byte 2 of the inverted word `word`, the first pass's bin.
uint first_bin(uint word) { return (~(word >> 16u)) & 0xffu; }

// Byte 3 of the inverted word `word`, the second pass's bin.
uint second_bin(uint word) { return ((~(word >> 22u)) & 0x3fcu) >> 2u; }

// Counts the words `first` up to `end` of the list at `slot` from element `base` into the bins.
void count_words(uint slot, uint base, uint first, uint end, bool second)
{
    RWBuffer<float4> list = ResourceDescriptorHeap[slot];
    for (uint at = first; at != end; at++) {
        uint word = asuint(list[base + at].x);
        InterlockedAdd(shared_words[second ? second_bin(word) : first_bin(word)], 1u);
    }
}

// Moves the words `first` up to `end` of the list at `from` to their places in the list at `to`, each
// place its bin's start counted up by an atomic add, the element's other three channels kept.
void scatter_words(uint from, uint to, uint base, uint first, uint end, bool second)
{
    RWBuffer<float4> source = ResourceDescriptorHeap[from];
    RWBuffer<float4> target = ResourceDescriptorHeap[to];
    for (uint at = first; at != end; at++) {
        uint word = asuint(source[base + at].x);
        uint place;
        InterlockedAdd(shared_words[STARTS + (second ? second_bin(word) : first_bin(word))], 1u, place);
        float4 kept = target[base + place];
        target[base + place] = float4(asfloat(word), kept.y, kept.z, kept.w);
    }
}

// The sort of one list: thread `thread` of the dispatch takes its range of the list's words.
[shader("compute")]
[numthreads(256, 1, 1)]
void main(uint3 id : SV_GroupID, uint index : SV_GroupIndex)
{
    uint group;
    if (!group_of(id, group)) return;
    uint thread = (group << 8u) + index;
    uint own = thread << 2u;
    shared_put(own, 0u);

    uint second_table = user[1].y;
    RWByteAddressBuffer counts = ResourceDescriptorHeap[table_slot(second_table, 0x0u)];
    uint count = counts.Load(group << 5u);
    uint list_a = table_slot(second_table, 0x20u);
    uint list_b = table_slot(second_table, 0x40u);
    GroupMemoryBarrierWithGroupSync();

    ConstantBuffer<Rows> constants = ResourceDescriptorHeap[table_slot(user[1].x, 0xca0u)];
    uint2 stride = constants.row[151].xy;
    uint base = stride.x * group * stride.y;
    uint chunk = (count + 255u) >> 8u;
    uint first = chunk * thread;
    uint end = min(count, first + chunk);
    bool has_words = first < end;
    uint wave_first = thread & ~63u;
    uint total_at = TOTALS + 4u + ((thread >> 6u) << 2u);

    [unroll] for (uint pass = 0u; pass < 2u; pass++) {
        bool second = pass == 1u;
        if (has_words) count_words(second ? list_a : list_b, base, first, end, second);
        GroupMemoryBarrierWithGroupSync();

        uint bin = shared_at(own);
        uint below = 0u;
        for (uint lane = wave_first; lane != thread; lane++) below += shared_at(lane << 2u);
        GroupMemoryBarrierWithGroupSync();
        if ((thread & 63u) == 63u) shared_put(total_at, below + bin);
        GroupMemoryBarrierWithGroupSync();
        if (thread == 0u) {
            shared_words[256] = 0u;
            uint sum = 0u;
            [unroll] for (uint wave = 1u; wave < 4u; wave++) {
                sum += shared_words[256u + wave];
                shared_words[256u + wave] = sum;
            }
        }
        GroupMemoryBarrierWithGroupSync();
        shared_put((STARTS << 2u) + own, shared_at(TOTALS + ((thread >> 6u) << 2u)) + below);
        GroupMemoryBarrierWithGroupSync();

        if (has_words) scatter_words(second ? list_a : list_b, second ? list_b : list_a, base, first, end, second);
        if (!second) {
            shared_put(own, 0u);
            AllMemoryBarrierWithGroupSync();
        }
    }
}
