// The fill light's passes. Each is compiled alone, with the define that
// names it, and all of them share one root signature: sixteen constants,
// the tiles, the grid and the kept depth as root views, and as tables of
// one view the image the followed program wrote, the picture's depth, the
// glass's own depth and the rows of the camera the reflections' program
// reads.
//
// The kept depth, a float a texel of the picture row by row, is the depth
// the reflections' pre-pass reads, kept right after it: with MODE_KEPT the
// passes read the picture's depth from it in place of a view the
// reflections' own program is given, which may show no surface where the
// picture does.
//
// The tiles, 64 by 36 over the picture: from 0 the light each sends out,
// at TILE_COUNT the slow mean of all of them, from PLACES the point each
// tile's centre shows with its squared distance, negative where the centre
// shows the sky, from OWN_BASE, 25 to a tile, how much of the light at each
// place the sampling reads was the game's own, with whether the lift wrote
// it, at SURFACES_MEAN the slow mean of the tiles that show surfaces, from
// TURNED the normal of the surface each tile's centre shows over how far
// it faces the eye, down to SEEN_LEAST, with the inverse of that, at
// ROOM_MEAN the room's level, the hue of its light at a luminance of 1 and
// the level's logarithm, from CAMERA_KEPT the camera's right, up and ahead
// in the world when its rows were last taken, the first's w 1 then, from
// MEMORY, two to a cell of a 32 by 32 octahedral map of the world's
// directions around the eye, the room's light seen that way with how sure
// the memory is of it and the share of the sky seen that way with how sure
// it is of that, and from LOBE that light over a wide lobe around each
// cell's direction, where what the memory is unsure of counts as the
// room's level.
//
// The grid, 160 by 90 points: five float4 a point, red, green and blue,
// each the light around the point by direction less its mean's part, then
// the mean, the share of the sky the surface the point shows sees with,
// where covered places are asked for, and 1 where a ceiling stands over it,
// where covered or open places are, and the steady share the point keeps
// from frame to frame with the depth it showed when it was kept, its
// steady cover and the level of the light around it kept settled.
//
// Depth is reversed and infinite: a point's distance is the near plane
// over its depth, no further than FAR_AWAY metres; the sky, where nothing
// was drawn, keeps a depth of 0. The sky lends no light to a surface
// beside it on screen: no texel of it is lifted, no point of the grid on it
// is read for a surface, and a tile of it lights a point no more than it
// lights the eye, whatever the point's distance.
//
// A tile lights a point on a surface by the share of the point's
// surroundings it covers seen from the point, not from the eye: its patch
// counts as large as it is turned from the eye and as small as it is
// turned from the point, so a surface's own plane and the far side of a
// figure light it next to nothing, as its rays would never reach them, and
// ground seen at a slant counts for all it covers.
//
// A way from a point reaches the sky where it leads away from the eye to
// where the picture shows the sky, or above its top where the top row
// does and no surface was seen that way, and passes behind no surface on
// the way; the share of such ways over a surface is the share of the sky
// it sees, the part of the game's own light, its rays all finding nothing,
// that stands. A reflected way keeps the game's sky where it reaches the
// sky inside the picture, and with the sky above asked for where its march
// leaves the picture through its top in a column whose top row shows the
// sky and the memory is sure it saw the sky that way.
//
// The room's level is where the logarithms of the light the surfaces send
// out settle, each held within a factor of two of the level, and moved most
// of the way at once when nearly all of them lie past that. The room's
// light by direction leaves out the sky and whatever sends out over twice
// the level, all of it past four times, as windows, doorways, lamps and
// sunlit patches do, so a reflection's stand-in neither takes their light
// nor changes as they come into view and leave it.

#define TILES_X 64
#define TILES_Y 36
#define TILE_COUNT (TILES_X * TILES_Y)
#define PLACES (TILE_COUNT + 1)
#define OWN_BASE (2 * TILE_COUNT + 1)
#define SURFACES_MEAN (OWN_BASE + 25 * TILE_COUNT)
#define TURNED (SURFACES_MEAN + 1)
#define ROOM_MEAN (TURNED + TILE_COUNT)
#define CAMERA_KEPT (ROOM_MEAN + 1)
#define MEMORY (CAMERA_KEPT + 3)
#define MEMORY_SIDE 32
#define MEMORY_CELLS (MEMORY_SIDE * MEMORY_SIDE)
#define LOBE (MEMORY + 2 * MEMORY_CELLS)
#define GRID_X 160
#define GRID_Y 90
#define GRID_STRIDE 5
#define MARCH_STEPS 16
#define MARCH_FIRST 0.25
#define MARCH_GROWTH 1.6
#define SKY_WAYS 8
#define STEADY_RATE 0.125
#define STEADY_DEPTH 0.03
#define STEADY_SAME_METRES 0.5
#define STEADY_SAME_SHARE 0.02
#define STEADY_FACING 0.8
#define HOLD_RISE 0.5
#define HOLD_FALL 0.03
#define ABOVE_STEPS 8
#define FAR_AWAY 1000.0
#define CREASE_POINTS 12
#define SAME_SURFACE_METRES 3.0
#define SAME_SURFACE_SHARE 0.05
#define FACING_LEAST 0.1
#define FACING_MOST 4.0
#define SEEN_LEAST 0.25
#define ROOM_CAP 2.0
#define LOG_TWO 0.6931472
#define LOG_SIXTEEN 2.7725887
#define MOST_PAST 0.85
#define JUMP_SHARE 0.3
#define FIXED_ONE 4096.0
#define SEEN_RATE 0.25
#define FULL_CELL 16.0
#define FORGET 0.998
#define HELD_LEAST 0.3
#define FAR_LEAST 2.0
#define WAY_STEPS 32
#define WAY_GROWTH 1.25
#define COVER_LEAST 0.5
#define CEILING_FACING -0.5
#define CEILING_SPAN 0.75
#define SPAN_DEPTH_LEAST 0.3
#define SPAN_DEPTH_SHARE 0.02
#define THIN_REACH_LOG 2.0
#define SPLIT_POINTS 16
#define SPLIT_THREADS 64
#define ROOF_FIRST 0.0625
#define ROOF_STEPS 38
#define ROOF_LEAST 0.1
#define ROOF_FACING 0.5
#define PIERCE_HALVINGS 8
#define PIERCE_LEAST 0.1
#define PIERCE_SHARE 0.01
#define ABOVE_SPREAD 5
#define ABOVE_WIDTH 1.0

#define MODE_ROOM 1
#define MODE_ALPHA 2
#define MODE_SKY 4
#define MODE_SHADE 8
#define MODE_ORIGIN 16
#define MODE_CAMERA 32
#define MODE_SEEN 64
#define MODE_HELD 128
#define MODE_CONES 256
#define MODE_FAR 512
#define MODE_STEADY 2048
#define MODE_COVER 4096
#define MODE_HOLD_SETTLE 8192
#define MODE_ABOVE 16384
#define MODE_KEPT 32768
#define MODE_SMOOTH 65536
#define MODE_THIN 131072
#define MODE_OPEN 262144
#define MODE_ROOFS 524288
#define MODE_SOFT 1048576

#define SIGNATURE "RootConstants(num32BitConstants = 16, b0), UAV(u1), UAV(u2), UAV(u3), DescriptorTable(UAV(u0, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE)), DescriptorTable(SRV(t0, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE)), DescriptorTable(SRV(t1, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE)), DescriptorTable(SRV(t2, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE))"

cbuffer Fill : register(b0)
{
    uint2 depth_size;
    float share;
    float even_level;
    float near_plane;
    float half_height;
    float crease_strength;
    float crease_reach;
    float settle_rate;
    float ceiling;
    float haze_ceiling;
    float own_only;
    float floor_level;
    uint mode;
    float spec_blocked;
    float spec_reach;
};

Texture2D<float> depth : register(t0);
Texture2D<float> origin : register(t1);
ByteAddressBuffer camera : register(t2);
RWStructuredBuffer<float4> tiles : register(u1);
RWStructuredBuffer<float4> grid : register(u2);
RWStructuredBuffer<float> kept_depth : register(u3);

static const float3 LUMINANCE = float3(0.2126, 0.7152, 0.0722);

// The depth stored at `texel`, read at the nearest texel inside the
// picture: from the kept depth with MODE_KEPT, else from the depth's view.
float stored_at(int2 texel)
{
    int2 inside = clamp(texel, int2(0, 0), int2(depth_size) - 1);
    if ((mode & MODE_KEPT) != 0)
    {
        return kept_depth[inside.y * depth_size.x + inside.x];
    }
    return depth.Load(int3(inside, 0));
}

// Whether `stored` is the sky's depth: nothing drawn, 0, or no number.
bool on_sky(float stored)
{
    return !(stored > 0.0);
}

// The point `away` metres off along the ray through `texel`, x right, y up
// and z away.
float3 point_at(int2 texel, float away)
{
    float2 picture = float2(depth_size);
    float2 across = (float2(texel) + 0.5) / picture * 2.0 - 1.0;
    return float3(across.x * half_height * picture.x / picture.y * away, -across.y * half_height * away, away);
}

// The point a depth texel shows, in metres from the eye; the sky's at
// FAR_AWAY.
float3 view_point(int2 texel)
{
    return point_at(texel, min(near_plane / max(stored_at(texel), 1e-7), FAR_AWAY));
}

// The most two points may lie apart in depth, or off one surface, and
// still count as on it: SAME_SURFACE_METRES, or SAME_SURFACE_SHARE of
// `away` where that is more.
float allowed_at(float away)
{
    return max(SAME_SURFACE_METRES, SAME_SURFACE_SHARE * away);
}

// Whether the neighbour at `texel` shows the surface at `centre`: not the
// sky, and no further from it in depth than allowed.
bool beside(int2 texel, float3 neighbour, float3 centre)
{
    return !on_sky(stored_at(texel)) && abs(neighbour.z - centre.z) <= allowed_at(centre.z);
}

// The surface's step along `step` at `centre`, which `texel` shows: to the
// neighbour on that axis nearer in depth, one on the sky or across an edge
// in depth left out, and across the picture at the centre's own distance
// where both are, so a part a texel or two wide before the sky or a far
// wall faces the eye.
float3 along(int2 texel, int2 step, float3 centre)
{
    float3 before = view_point(texel - step);
    float3 after = view_point(texel + step);
    bool before_on = beside(texel - step, before, centre);
    bool after_on = beside(texel + step, after, centre);
    float3 stepped = point_at(texel + step, centre.z) - centre;
    if (before_on && after_on)
    {
        stepped = abs(before.z - centre.z) < abs(after.z - centre.z) ? centre - before : after - centre;
    }
    else if (before_on)
    {
        stepped = centre - before;
    }
    else if (after_on)
    {
        stepped = after - centre;
    }
    return stepped;
}

// The normal of the surface a texel shows at `centre`, from its steps
// along both axes, turned towards the eye.
float3 facing_normal(int2 texel, float3 centre)
{
    float3 along_x = along(texel, int2(1, 0), centre);
    float3 along_y = along(texel, int2(0, 1), centre);
    float3 normal = normalize(cross(along_y, along_x) + float3(0, 0, -1e-9));
    return dot(normal, centre) > 0.0 ? -normal : normal;
}

// The grid's four points around `at`, in grid units, that show the
// surface at `centre` facing `normal`: their float4 summed, the shares of
// the sky they see from under a ceiling, 0 for one in the open, and
// whether a ceiling stands over them, the steady ones where those are
// asked for, each weighted by how near it lies and by how little its point
// stands off that surface, with the weights' sum. A point on the sky
// counts for nothing, nor one standing off the surface by
// SAME_SURFACE_METRES or SAME_SURFACE_SHARE of the distance, the more of the
// two: so a thin part before the sky or a far wall takes none of their
// light, its sum's weight 0.
struct Around
{
    float4 red;
    float4 green;
    float4 blue;
    float sky;
    float cover;
    float settled;
    float weight;
};

// Adds the grid's point `node` to `sum` by `weight`: its float4 of each
// colour, its shares of the sky and its cover, the steady ones where those
// are asked for, and its settled level.
void add_point(inout Around sum, int2 node, float weight)
{
    uint first = (node.y * GRID_X + node.x) * GRID_STRIDE;
    sum.red += weight * grid[first];
    sum.green += weight * grid[first + 1];
    sum.blue += weight * grid[first + 2];
    sum.sky += weight * ((mode & MODE_STEADY) != 0 ? grid[first + 4].x : grid[first + 3].x);
    sum.cover += weight * ((mode & MODE_STEADY) != 0 ? grid[first + 4].z : grid[first + 3].y);
    sum.settled += weight * grid[first + 4].w;
    sum.weight += weight;
}

Around around(float2 at, float3 centre, float3 normal)
{
    Around sum = (Around)0;
    int2 corner = int2(floor(at));
    float2 part = at - float2(corner);
    float2 picture = float2(depth_size);
    float allowed = allowed_at(centre.z);
    for (int k = 0; k < 4; k++)
    {
        int2 offset = int2(k & 1, k >> 1);
        int2 node = clamp(corner + offset, int2(0, 0), int2(GRID_X, GRID_Y) - 1);
        int2 shown = int2((float2(node) + 0.5) * picture / float2(GRID_X, GRID_Y));
        if (on_sky(stored_at(shown)))
        {
            continue;
        }
        float off = abs(dot(view_point(shown) - centre, normal));
        float same = saturate(1.0 - off / allowed);
        float2 closeness = float2(offset.x == 1 ? part.x : 1 - part.x, offset.y == 1 ? part.y : 1 - part.y);
        add_point(sum, node, (closeness.x * closeness.y + 1e-3) * same * same);
    }
    return sum;
}

// For a texel at `centre` facing `normal` none of whose four points around
// `at`, in grid units, shows its surface: of the 4 by 4 points around it,
// those that show its surface, weighted as `around` weighs its four and by
// how near each lies; where none does, those not on the sky whose distance
// lies within two to the power THIN_REACH_LOG times the texel's or under,
// weighted by how near each lies and how near its distance is. So a thin
// part or an edge no point of its own surface shows takes the light of the
// surfaces around it, and one before the sky, or a wall far past it, keeps
// the game's own light.
Around around_far(float2 at, float3 centre, float3 normal)
{
    Around same = (Around)0;
    Around near_by = (Around)0;
    int2 corner = int2(floor(at)) - 1;
    float2 picture = float2(depth_size);
    float allowed = allowed_at(centre.z);
    for (int k = 0; k < 16; k++)
    {
        int2 node = clamp(corner + int2(k & 3, k >> 2), int2(0, 0), int2(GRID_X, GRID_Y) - 1);
        int2 shown = int2((float2(node) + 0.5) * picture / float2(GRID_X, GRID_Y));
        if (on_sky(stored_at(shown)))
        {
            continue;
        }
        float3 there = view_point(shown);
        float2 apart = float2(node) - at;
        float closeness = 1.0 / (1.0 + dot(apart, apart));
        float on_surface = saturate(1.0 - abs(dot(there - centre, normal)) / allowed);
        float alike = saturate(1.0 - abs(log2(there.z / centre.z)) / THIN_REACH_LOG);
        add_point(same, node, closeness * on_surface * on_surface);
        add_point(near_by, node, closeness * alike);
    }
    if (same.weight > 0.0)
    {
        return same;
    }
    return near_by;
}

// The weight `around` gives the grid's four points around `at` for the
// surface at `centre` facing `normal`, read from the depth alone, without
// the grid: 0 for a thin part before the sky or a far wall.
float grid_weight(float2 at, float3 centre, float3 normal)
{
    int2 corner = int2(floor(at));
    float2 part = at - float2(corner);
    float2 picture = float2(depth_size);
    float allowed = allowed_at(centre.z);
    float total = 0.0;
    for (int k = 0; k < 4; k++)
    {
        int2 offset = int2(k & 1, k >> 1);
        int2 node = clamp(corner + offset, int2(0, 0), int2(GRID_X, GRID_Y) - 1);
        int2 shown = int2((float2(node) + 0.5) * picture / float2(GRID_X, GRID_Y));
        if (on_sky(stored_at(shown)))
        {
            continue;
        }
        float off = abs(dot(view_point(shown) - centre, normal));
        float same = saturate(1.0 - off / allowed);
        float2 closeness = float2(offset.x == 1 ? part.x : 1 - part.x, offset.y == 1 ? part.y : 1 - part.y);
        total += (closeness.x * closeness.y + 1e-3) * same * same;
    }
    return total;
}

// The light `sum` holds towards `direction`: its mean and `lean` times its
// first moment along the direction, held between `least` and `most` times
// the mean and scaled by `scale`, then a fifth of the way to the slow mean
// of the tiles that show surfaces.
float3 towards(Around sum, float3 direction, float lean, float least, float most, float scale)
{
    float3 mean = float3(sum.red.w, sum.green.w, sum.blue.w) / sum.weight;
    float3 moment = float3(dot(sum.red.xyz, direction), dot(sum.green.xyz, direction), dot(sum.blue.xyz, direction));
    float3 light = clamp(mean + lean * moment / sum.weight, least * mean, most * mean);
    return lerp(light * scale, tiles[SURFACES_MEAN].rgb, 0.2);
}

// Where in the picture `ahead`, in metres from the eye before it, is seen:
// in texels from the picture's top left corner.
float2 seen_at(float3 ahead)
{
    float2 picture = float2(depth_size);
    float2 across = float2(ahead.x / (half_height * picture.x / picture.y), -ahead.y / half_height) / ahead.z;
    return (across * 0.5 + 0.5) * picture;
}

// Whether the picture shows the sky at `at`, in texels, or above its top
// where its top row shows the sky in the nearest column, as what lies above
// a roof or a ceiling there is the roof's; not past its sides or bottom
// below its top.
bool sky_at(float2 at)
{
    float2 picture = float2(depth_size);
    if (at.y < 0.0)
    {
        return on_sky(stored_at(int2(clamp(at.x, 0.0, picture.x - 1.0), 0.0)));
    }
    if (at.x < 0.0 || at.x >= picture.x || at.y >= picture.y)
    {
        return false;
    }
    return on_sky(stored_at(int2(at)));
}

// How a march along the way from `start` along `direction` ends, at
// MARCH_STEPS distances along it, from MARCH_FIRST metres each
// MARCH_GROWTH times the last: -1 where it passes behind a surface by no
// more than a surface may be deep, that surface at least `least` metres
// from `start`, 1 where it leaves the picture through its top, at `exit`,
// 2 through a side or the bottom, and 0 where it runs its steps out.
int marched(float3 start, float3 direction, float least, out float2 exit)
{
    float2 picture = float2(depth_size);
    float travelled = MARCH_FIRST;
    exit = float2(0.0, 0.0);
    for (int i = 0; i < MARCH_STEPS; i++)
    {
        float3 ahead = start + direction * travelled;
        travelled *= MARCH_GROWTH;
        float2 at = seen_at(ahead);
        if (at.y < 0.0)
        {
            exit = at;
            return 1;
        }
        if (at.x < 0.0 || at.x >= picture.x || at.y >= picture.y)
        {
            return 2;
        }
        float stored = stored_at(int2(at));
        float surface = near_plane / max(stored, 1e-7);
        if (!on_sky(stored) && ahead.z > surface && ahead.z - surface <= allowed_at(surface)
            && length(point_at(int2(at), surface) - start) >= least)
        {
            return -1;
        }
    }
    return 0;
}

// The octahedral square, -1 to 1 each way, of the direction `towards`.
float2 folded(float3 towards)
{
    float3 shrunk = towards / (abs(towards.x) + abs(towards.y) + abs(towards.z) + 1e-9);
    float2 square = shrunk.xy;
    if (shrunk.z < 0.0)
    {
        square = (1.0 - abs(shrunk.yx)) * float2(shrunk.x >= 0.0 ? 1.0 : -1.0, shrunk.y >= 0.0 ? 1.0 : -1.0);
    }
    return square;
}

// The direction at `square` of the octahedral square, before its length is
// made one.
float3 unfolded(float2 square)
{
    float3 towards = float3(square, 1.0 - abs(square.x) - abs(square.y));
    if (towards.z < 0.0)
    {
        towards.xy = (1.0 - abs(towards.yx)) * float2(towards.x >= 0.0 ? 1.0 : -1.0, towards.y >= 0.0 ? 1.0 : -1.0);
    }
    return towards;
}

// The memory's cell the world's direction `towards` falls in.
uint cell_of(float3 towards)
{
    uint2 cell = min(uint2((folded(towards) * 0.5 + 0.5) * MEMORY_SIDE), uint2(MEMORY_SIDE - 1, MEMORY_SIDE - 1));
    return cell.y * MEMORY_SIDE + cell.x;
}

// The world's direction at the middle of the memory's cell `cell`, before
// its length is made one.
float3 cell_towards(uint cell)
{
    float2 square = (float2(cell % MEMORY_SIDE, cell / MEMORY_SIDE) + 0.5) / MEMORY_SIDE * 2.0 - 1.0;
    return unfolded(square);
}

// The camera in the world: its right, up and ahead, and whether its rows
// were taken.
struct Basis
{
    float3 right;
    float3 up;
    float3 ahead;
    bool taken;
};

// The camera whose rows, as the reflections' program forms a view ray
// from the picture's place, are `across`, `rising` and `forward`, the ray
// for the right edge, the top and the middle: taken where their lengths
// are finite and above nothing and they stand at right angles within a
// twentieth, each then made one long and square to those before it.
Basis basis_of(float3 across, float3 rising, float3 forward)
{
    Basis basis = (Basis)0;
    float3 lengths = float3(length(across), length(rising), length(forward));
    if (!(all(lengths > 1e-3) && all(lengths < 1e3)))
    {
        return basis;
    }
    float3 right = across / lengths.x;
    float3 up = rising / lengths.y;
    float3 ahead = forward / lengths.z;
    if (abs(dot(right, ahead)) > 0.05 || abs(dot(up, ahead)) > 0.05 || abs(dot(right, up)) > 0.05)
    {
        return basis;
    }
    basis.ahead = ahead;
    basis.right = normalize(right - dot(right, ahead) * ahead);
    basis.up = normalize(up - dot(up, ahead) * ahead - dot(up, basis.right) * basis.right);
    basis.taken = true;
    return basis;
}

// The camera the reflections' program reads, from its rows at bytes 16,
// 28 and 40 of its view, each three floats, columns the rays for the right
// edge, the top and the middle; none without the view.
Basis camera_basis()
{
    if ((mode & MODE_CAMERA) == 0)
    {
        return (Basis)0;
    }
    float3 first = asfloat(camera.Load3(16));
    float3 second = asfloat(camera.Load3(28));
    float3 third = asfloat(camera.Load3(40));
    return basis_of(float3(first.x, second.x, third.x), float3(first.y, second.y, third.y), float3(first.z, second.z, third.z));
}

// The world's direction of `towards`, x right, y up and z away from the
// eye, as `basis` turns it.
float3 world_of(Basis basis, float3 towards)
{
    return towards.x * basis.right + towards.y * basis.up + towards.z * basis.ahead;
}

// The room's light at its level: the hue of its light at the level, or
// the slow mean of the tiles that show surfaces before any level is set.
float3 room_light()
{
    float4 kept = tiles[ROOM_MEAN];
    if (dot(kept.rgb, LUMINANCE) < 0.5)
    {
        return tiles[SURFACES_MEAN].rgb;
    }
    return kept.rgb * exp(kept.w);
}

// The room's light over the wide lobe around the world's direction
// `towards`, read between the four nearest cells.
float3 lobe_light(float3 towards)
{
    float2 at = (folded(towards) * 0.5 + 0.5) * MEMORY_SIDE - 0.5;
    int2 corner = int2(floor(at));
    float2 part = at - float2(corner);
    float3 light = 0.0;
    for (int k = 0; k < 4; k++)
    {
        int2 offset = int2(k & 1, k >> 1);
        int2 cell = clamp(corner + offset, int2(0, 0), int2(MEMORY_SIDE - 1, MEMORY_SIDE - 1));
        float2 closeness = float2(offset.x == 1 ? part.x : 1 - part.x, offset.y == 1 ? part.y : 1 - part.y);
        light += closeness.x * closeness.y * tiles[LOBE + cell.y * MEMORY_SIDE + cell.x].rgb;
    }
    return light;
}

// The room's light a way along `towards`, from the eye's point of view,
// meets: over the lobe around its direction in the world where the
// camera's rows were taken, else the room's light at its level.
float3 room_towards(Basis basis, float3 towards)
{
    return basis.taken ? lobe_light(world_of(basis, towards)) : room_light();
}

// What the memory says of the sky above the picture's top along
// `direction`, whose way leaves the picture through it in column
// `column`: from the direction to the top edge in that column, held to the
// picture's width, in ABOVE_STEPS steps both ends among them, the first the
// memory is sure of, at least half, says whether the sky is seen there, 1
// for the sky and 0 for none; -1 where it is sure of none of them, the
// camera was never taken or the memory is not asked for.
int sky_remembered(float3 direction, float column)
{
    if ((mode & MODE_SEEN) == 0)
    {
        return -1;
    }
    float4 right = tiles[CAMERA_KEPT];
    if (right.w <= 0.0)
    {
        return -1;
    }
    float3 up = tiles[CAMERA_KEPT + 1].xyz;
    float3 ahead = tiles[CAMERA_KEPT + 2].xyz;
    float2 picture = float2(depth_size);
    float across = clamp((column + 0.5) / picture.x * 2.0 - 1.0, -1.0, 1.0);
    float3 edge = normalize(float3(across * half_height * picture.x / picture.y, half_height, 1.0));
    float3 from = normalize(direction);
    [loop]
    for (int i = 0; i < ABOVE_STEPS; i++)
    {
        float3 way = lerp(from, edge, float(i) / float(ABOVE_STEPS - 1));
        float3 world = way.x * right.xyz + way.y * up + way.z * ahead;
        float2 kept = tiles[MEMORY + 2 * cell_of(world) + 1].xy;
        if (kept.y >= 0.5)
        {
            return kept.x >= 0.5 ? 1 : 0;
        }
    }
    return -1;
}

// What the memory keeps of the sky toward the world's direction `world`,
// read between the four cells around it by how near each lies rather than
// from the one it falls in: the share of the sky weighted by how sure each
// cell is, and how sure they are, so the read moves smoothly as the
// direction moves from one cell to the next.
float2 remembered_between(float3 world)
{
    float2 at = (folded(world) * 0.5 + 0.5) * MEMORY_SIDE - 0.5;
    int2 corner = int2(floor(at));
    float2 part = at - float2(corner);
    float sky = 0.0;
    float sure = 0.0;
    for (int k = 0; k < 4; k++)
    {
        int2 offset = int2(k & 1, k >> 1);
        int2 cell = clamp(corner + offset, int2(0, 0), int2(MEMORY_SIDE - 1, MEMORY_SIDE - 1));
        float2 near_by = float2(offset.x == 1 ? part.x : 1.0 - part.x, offset.y == 1 ? part.y : 1.0 - part.y);
        float2 kept = tiles[MEMORY + 2 * (cell.y * MEMORY_SIDE + cell.x) + 1].xy;
        float weight = near_by.x * near_by.y * saturate(kept.y);
        sky += weight * saturate(kept.x);
        sure += weight;
    }
    return float2(sky, sure);
}

// How far the memory holds that no sky lies along the ways from `from` to
// `edge`, in the camera's view, `right`, `up` and `ahead` turning them into
// the world's: ABOVE_STEPS ways, both ends among them, read as
// `remembered_between` reads them and taken in turn as `sky_remembered`
// takes the first it is sure of, but softly: each takes, of what the ways
// before it left, as much as twice its sureness, whole from half sure up,
// and lends it the share of no sky it reads; what none takes counts as
// open, as where the memory is sure of nothing.
float covered_toward(float3 from, float3 edge, float3 right, float3 up, float3 ahead)
{
    float left_over = 1.0;
    float covered = 0.0;
    [loop]
    for (int i = 0; i < ABOVE_STEPS; i++)
    {
        float3 way = lerp(from, edge, float(i) / float(ABOVE_STEPS - 1));
        float3 world = way.x * right + way.y * up + way.z * ahead;
        float2 kept = remembered_between(world);
        float sky = kept.y > 1e-6 ? kept.x / kept.y : 0.0;
        float taken = left_over * saturate(2.0 * kept.y);
        covered += taken * (1.0 - sky);
        left_over -= taken;
    }
    return covered;
}

// How far the memory holds that no sky lies above the picture's top along
// `direction`, whose way leaves the picture through it in column `column`,
// 0 to 1: the mean over ABOVE_SPREAD columns spread over ABOVE_WIDTH of the
// picture's width around it, past its sides too, of what `covered_toward`
// finds from the direction to the top edge in each. A step of a cell sure
// of the sky beside one sure of none, as tall buildings and the gaps
// between them leave along the skyline, decided whole columns from the top
// of the picture to its bottom where the first cell the memory was sure of
// decided alone; read between cells and over a stretch of columns the
// answer slopes smoothly across the screen and moves smoothly from frame to
// frame as the memory and the camera move. 0 where the camera was never
// taken or the memory is not asked for.
float covered_above(float3 direction, float column)
{
    if ((mode & MODE_SEEN) == 0)
    {
        return 0.0;
    }
    float4 right = tiles[CAMERA_KEPT];
    if (right.w <= 0.0)
    {
        return 0.0;
    }
    float3 up = tiles[CAMERA_KEPT + 1].xyz;
    float3 ahead = tiles[CAMERA_KEPT + 2].xyz;
    float2 picture = float2(depth_size);
    float across = clamp((column + 0.5) / picture.x * 2.0 - 1.0, -1.0, 1.0);
    float3 from = normalize(direction);
    float covered = 0.0;
    [loop]
    for (int s = 0; s < ABOVE_SPREAD; s++)
    {
        float spread = across + (float(s) / float(ABOVE_SPREAD - 1) - 0.5) * ABOVE_WIDTH;
        float3 edge = normalize(float3(spread * half_height * picture.x / picture.y, half_height, 1.0));
        covered += covered_toward(from, edge, right.xyz, up, ahead);
    }
    return saturate(covered / float(ABOVE_SPREAD));
}

// Whether the way from `start` along `direction` reaches the sky inside
// the picture: it leads away from the eye to a place inside the picture
// that shows the sky, and its march passes behind no surface. Its march
// stays inside the picture, between where it starts and where it heads,
// so no rule for what lies past the picture's edges is asked.
bool sky_inside(float3 start, float3 direction)
{
    if (direction.z <= 0.0)
    {
        return false;
    }
    float2 picture = float2(depth_size);
    float2 vanishing = seen_at(direction);
    if (any(vanishing < 0.0) || any(vanishing >= picture) || !on_sky(stored_at(int2(vanishing))))
    {
        return false;
    }
    float2 exit;
    return marched(start, direction, 0.0, exit) >= 0;
}

// Whether the memory is sure it saw the sky along `direction`, whose way
// heads above the picture: the cell of its direction in the world where
// the camera's rows were last kept sure of what it saw, at least half,
// and the sky at least half of it; never where the camera was never
// taken.
bool sky_sure(float3 direction)
{
    float4 right = tiles[CAMERA_KEPT];
    if (right.w <= 0.0)
    {
        return false;
    }
    float3 up = tiles[CAMERA_KEPT + 1].xyz;
    float3 ahead = tiles[CAMERA_KEPT + 2].xyz;
    float3 way = normalize(direction);
    float3 world = way.x * right.xyz + way.y * up + way.z * ahead;
    float2 kept = tiles[MEMORY + 2 * cell_of(world) + 1].xy;
    return kept.y >= 0.5 && kept.x >= 0.5;
}

// Whether the way from `start` along `direction` reaches the sky above
// the picture: it leads away from the eye and heads above the picture's
// top, its march passes behind no surface and leaves the picture through
// its top in a column whose top row shows the sky, and the memory is
// sure it saw the sky that way. A floor under a ceiling just above the
// picture, which the eye has not seen, keeps none, as the memory is
// sure of no sky there; wet ground in the open keeps the sky the eye
// saw above it, as the view turns down and back.
bool sky_above(float3 start, float3 direction)
{
    if (direction.z <= 0.0 || seen_at(direction).y >= 0.0)
    {
        return false;
    }
    float2 exit;
    return marched(start, direction, 0.0, exit) == 1 && sky_at(exit) && sky_sure(direction);
}

// Whether the surface the picture shows at `texel`, at `there`, is a
// ceiling: its side the picture shows faces down.
bool ceiling_at(int2 texel, float3 there)
{
    return facing_normal(texel, there).y < CEILING_FACING;
}

// Whether the picture shows the point `ahead` behind a surface: inside the
// picture, not on the sky, and further than the surface there.
bool hidden_at(float3 ahead)
{
    float2 picture = float2(depth_size);
    float2 at = seen_at(ahead);
    if (any(at < 0.0) || any(at >= picture))
    {
        return false;
    }
    float stored = stored_at(int2(at));
    return !on_sky(stored) && ahead.z > near_plane / max(stored, 1e-7);
}

// Whether the surface the picture shows at `there` is a roof seen from
// above: its side the picture shows faces up.
bool roof_at(int2 texel, float3 there)
{
    return facing_normal(texel, there).y > ROOF_FACING;
}

// Whether the surface the picture shows at `there`, facing down or, as a
// roof seen from above, `roof`, facing up along `normal`, spans
// CEILING_SPAN metres across, as a deck, a roof or a canopy does and a
// shoe, a knee, a head, a mirror or a gutter does not: along each of two
// axes, the point that far off it on one side or the other lies on a
// surface the picture shows facing the same way, within SPAN_DEPTH_LEAST
// metres or SPAN_DEPTH_SHARE of its distance, the more of the two, or lies
// off the picture or behind the eye, where nothing tells otherwise. A
// ceiling's axes are the picture's sideways and depthways ones at its
// height; a roof's lie in its own plane, sideways and away from the eye,
// as a roof seen from above under a camera looking down leaves the
// picture's depthways axis at once.
bool spans_as(float3 there, bool roof, float3 normal)
{
    float2 picture = float2(depth_size);
    float tolerance = max(SPAN_DEPTH_LEAST, SPAN_DEPTH_SHARE * there.z);
    float3 across = float3(1.0, 0.0, 0.0);
    float3 deep = float3(0.0, 0.0, 1.0);
    if (roof)
    {
        across = normalize(cross(normal, float3(0.0, 0.0, 1.0)) + float3(1e-6, 0.0, 0.0));
        deep = cross(across, normal);
    }
    for (int axis = 0; axis < 2; axis++)
    {
        bool spans = false;
        for (int side = 0; side < 2; side++)
        {
            float reach = side == 0 ? CEILING_SPAN : -CEILING_SPAN;
            float3 off = there + (axis == 0 ? across : deep) * reach;
            if (off.z <= near_plane)
            {
                spans = true;
                continue;
            }
            float2 at = seen_at(off);
            if (any(at < 0.0) || any(at >= picture))
            {
                spans = true;
                continue;
            }
            int2 texel = int2(at);
            float stored = stored_at(texel);
            if (on_sky(stored))
            {
                continue;
            }
            float3 shown = point_at(texel, near_plane / max(stored, 1e-7));
            bool facing = roof ? roof_at(texel, shown) : ceiling_at(texel, shown);
            spans = spans || (length(shown - off) <= tolerance && facing);
        }
        if (!spans)
        {
            return false;
        }
    }
    return true;
}

// Whether the surface facing down the picture shows at `there` spans
// CEILING_SPAN metres across, as `spans_as` has it for a ceiling.
bool ceiling_spans(float3 there)
{
    return spans_as(there, false, float3(0.0, -1.0, 0.0));
}

// Whether the way from `start` along `direction` passes under a ceiling
// between `low` metres along it, where the picture shows it, and `high`,
// where it shows it behind a surface: that span halved six times to where
// the way first goes behind the surface, and that surface a ceiling that
// spans as `ceiling_spans` has it, at least `least` metres from `start` and
// no further from the way there than a surface may be deep, so a roof
// standing between the eye and a place far beyond it holds none of its
// ways.
bool crossed_ceiling(float3 start, float3 direction, float low, float high, float least)
{
    for (int k = 0; k < 6; k++)
    {
        float middle = 0.5 * (low + high);
        if (hidden_at(start + direction * middle))
        {
            high = middle;
        }
        else
        {
            low = middle;
        }
    }
    float3 crossing = start + direction * high;
    int2 texel = int2(seen_at(crossing));
    float3 there = point_at(texel, near_plane / max(stored_at(texel), 1e-7));
    return length(there - crossing) <= allowed_at(crossing.z) && length(there - start) >= least
        && ceiling_at(texel, there) && ceiling_spans(there);
}

// Whether the way from `start` along `direction` comes out over a roof the
// picture shows from above between `low` metres along it, where the picture
// shows it behind a surface, and `high`, where it shows it: that span
// halved PIERCE_HALVINGS times to where the way last lies behind the
// surface, the way there no further behind it than PIERCE_LEAST metres or
// PIERCE_SHARE of its distance, the more of the two, as a way rising
// through a roof's top lies just under it and a way rising behind a car or
// a figure seen past it lies far behind; and that surface a roof facing up
// that spans as `spans_as` has it, at least `least` metres from `start`. So
// a seat or a figure in a car seen from above through its windows has the
// car's roof over it, which the picture shows only from above.
bool left_roof(float3 start, float3 direction, float low, float high, float least)
{
    for (int k = 0; k < PIERCE_HALVINGS; k++)
    {
        float middle = 0.5 * (low + high);
        if (hidden_at(start + direction * middle))
        {
            low = middle;
        }
        else
        {
            high = middle;
        }
    }
    float3 under = start + direction * low;
    int2 texel = int2(seen_at(under));
    float stored = stored_at(texel);
    if (on_sky(stored))
    {
        return false;
    }
    float surface = near_plane / max(stored, 1e-7);
    float3 there = point_at(texel, surface);
    float3 normal = facing_normal(texel, there);
    return under.z - surface <= max(PIERCE_LEAST, PIERCE_SHARE * surface) && length(there - start) >= least
        && normal.y > ROOF_FACING && spans_as(there, true, normal);
}

// How a way from `start` along `direction` ends where covered places are
// asked for, marched finer than `marched`, at WAY_STEPS distances from
// MARCH_FIRST metres each WAY_GROWTH times the last: -1 where it passes
// behind a surface by no more than a surface may be deep, or under a
// ceiling where it first goes behind one, as a roof seen from below hides
// all that lies over it, either at least `least` metres from `start`; 1
// where it leaves the picture through its top, at `exit`, 2 through a side
// or the bottom, and 0 where it runs its steps out.
int marched_under(float3 start, float3 direction, float least, out float2 exit)
{
    float2 picture = float2(depth_size);
    float before = 0.0;
    float travelled = MARCH_FIRST;
    bool was_hidden = false;
    exit = float2(0.0, 0.0);
    for (int i = 0; i < WAY_STEPS; i++)
    {
        float3 ahead = start + direction * travelled;
        float2 at = seen_at(ahead);
        if (at.y < 0.0)
        {
            exit = at;
            return 1;
        }
        if (at.x < 0.0 || at.x >= picture.x || at.y >= picture.y)
        {
            return 2;
        }
        int2 texel = int2(at);
        float stored = stored_at(texel);
        float surface = near_plane / max(stored, 1e-7);
        bool hidden = !on_sky(stored) && ahead.z > surface;
        if (hidden && ahead.z - surface <= allowed_at(surface) && length(point_at(texel, surface) - start) >= least)
        {
            return -1;
        }
        if (hidden && !was_hidden && crossed_ceiling(start, direction, before, travelled, least))
        {
            return -1;
        }
        was_hidden = hidden;
        before = travelled;
        travelled *= WAY_GROWTH;
    }
    return 0;
}

// Whether the way from `start` along `direction`, both in metres from the
// eye, reaches the sky from under a ceiling: it leads away from the eye,
// the picture shows the sky where it heads, as `sky_at` reads it, unless
// above its top the memory saw a surface that way, and its march by
// `marched_under` passes behind no surface and under no ceiling until it
// leaves the picture, through its top over the sky or through a side as
// its heading says. A way toward the eye heads for what lies behind it,
// which the picture does not show, and is held. With the far sky asked
// for, a surface nearer than FAR_LEAST metres holds no way: the game's own
// screen-space cones shade a place that near a surface after the lift.
bool reaches_sky_under(float3 start, float3 direction)
{
    if (direction.z <= 0.0)
    {
        return false;
    }
    float2 vanishing = seen_at(direction);
    if (!sky_at(vanishing))
    {
        return false;
    }
    if (vanishing.y < 0.0 && sky_remembered(direction, vanishing.x) == 0)
    {
        return false;
    }
    float2 exit;
    int end = marched_under(start, direction, (mode & MODE_FAR) != 0 ? FAR_LEAST : 0.0, exit);
    if (end < 0)
    {
        return false;
    }
    if (end == 1)
    {
        return sky_at(exit);
    }
    return true;
}

// How the way straight up from `start` ends, at WAY_STEPS heights from
// MARCH_FIRST metres each WAY_GROWTH times the last: 1 where it passes
// under a ceiling at least COVER_LEAST metres above `start`, 2 where it
// leaves the picture through its top, at `exit`, and 0 where it leaves it
// through a side or the bottom or runs its steps out. With roofs asked for
// it starts at ROOF_FIRST metres and takes ROOF_STEPS heights, reaching
// about as high, and a ceiling counts from ROOF_LEAST metres up, as does a
// roof the picture shows from above that the way comes out over, as
// `left_roof` has it: a car's roof 20 centimetres over a head, which the old
// first height already passed, and a roof seen from behind or above the
// car, whose underside the picture never shows.
int way_up(float3 start, out float2 exit)
{
    float2 picture = float2(depth_size);
    float3 up = float3(0.0, 1.0, 0.0);
    bool roofs = (mode & MODE_ROOFS) != 0;
    float least = roofs ? ROOF_LEAST : COVER_LEAST;
    int steps = roofs ? ROOF_STEPS : WAY_STEPS;
    float below = 0.0;
    float rise = roofs ? ROOF_FIRST : MARCH_FIRST;
    bool was_hidden = false;
    exit = float2(0.0, 0.0);
    [loop]
    for (int i = 0; i < steps; i++)
    {
        float3 ahead = start + up * rise;
        float2 at = seen_at(ahead);
        if (at.y < 0.0)
        {
            exit = at;
            return 2;
        }
        if (any(at < 0.0) || any(at >= picture))
        {
            return 0;
        }
        bool hidden = hidden_at(ahead);
        if (hidden && !was_hidden && rise >= least && crossed_ceiling(start, up, below, rise, least))
        {
            return 1;
        }
        if (roofs && !hidden && was_hidden && rise >= least && left_roof(start, up, below, rise, least))
        {
            return 1;
        }
        was_hidden = hidden;
        below = rise;
        rise *= WAY_GROWTH;
    }
    return 0;
}

// Whether a ceiling stands over `start`: going straight up from it, until
// the way leaves the picture, it passes under a ceiling at least
// COVER_LEAST metres above `start`.
bool ceiling_over(float3 start)
{
    float2 exit;
    return way_up(start, exit) == 1;
}

// The share of the sky the surface at `centre` facing `normal` sees from
// under a ceiling, and 1 for covered; both 0 where no ceiling stands over
// it. Of `ways` ways spread over its side, as many near the normal as
// light comes from there, those that reach the sky as `reaches_sky_under`
// has it, so none passing under the ceiling counts; a way toward the eye
// is taken as its like away from it, at the same height, where that still
// leaves the surface, else it is held.
float2 sky_under_ceiling(float3 centre, float3 normal, uint ways)
{
    float3 start = centre + normal * (0.05 + 0.002 * centre.z);
    if (!ceiling_over(start))
    {
        return float2(0.0, 0.0);
    }
    float3 side = normalize(cross(normal, abs(normal.y) < 0.9 ? float3(0, 1, 0) : float3(1, 0, 0)));
    float3 other = cross(normal, side);
    float reached = 0.0;
    for (uint i = 0; i < ways; i++)
    {
        float out_by = sqrt((i + 0.5) / ways);
        float angle = i * 2.399963;
        float3 way = (side * cos(angle) + other * sin(angle)) * out_by + normal * sqrt(1.0 - out_by * out_by);
        float3 away = float3(way.xy, abs(way.z));
        reached += reaches_sky_under(start, dot(away, normal) > 0.0 ? away : way) ? 1.0 : 0.0;
    }
    return float2(reached / ways, 1.0);
}

// How far along `way` from `start` a surface holds it, within `reach`
// metres: at MARCH_FIRST metres and each step MARCH_GROWTH times further,
// the first point the picture shows behind a surface by no more than the
// step's own length, or HELD_LEAST metres where that is more, so a thin
// part the way passes under or behind holds nothing; `reach` where none
// does before the way leaves the picture, comes within the near plane, or
// runs past `reach`. `where` is the texel showing the surface that holds
// it, -1 across where none does.
float held_at(float3 start, float3 way, float reach, out int2 where)
{
    float2 picture = float2(depth_size);
    float travelled = MARCH_FIRST;
    float previous = 0.0;
    where = int2(-1, -1);
    [loop]
    while (travelled <= reach)
    {
        float3 ahead = start + way * travelled;
        if (ahead.z <= near_plane)
        {
            break;
        }
        float2 at = seen_at(ahead);
        if (any(at < 0.0) || any(at >= picture))
        {
            break;
        }
        float stored = stored_at(int2(at));
        float surface = near_plane / max(stored, 1e-7);
        if (!on_sky(stored) && ahead.z > surface && ahead.z - surface <= max(HELD_LEAST, travelled - previous))
        {
            where = int2(at);
            return travelled;
        }
        previous = travelled;
        travelled *= MARCH_GROWTH;
    }
    return reach;
}

// What a way along `way` brings from the surface holding it, which the
// texel `where` shows: with the holders' light asked for, the light that
// texel's tile sent out the frame before, where the way meets the side of
// the surface the picture shows; `blocked` where it meets the side turned
// away, as under a table top seen from above, or nothing holds it.
float3 holder_light(int2 where, float3 way, float3 blocked)
{
    if ((mode & MODE_HELD) == 0 || where.x < 0)
    {
        return blocked;
    }
    float3 holder = view_point(where);
    if (dot(facing_normal(where, holder), way) >= 0.0)
    {
        return blocked;
    }
    uint2 tile = min(uint2((float2(where) + 0.5) / float2(depth_size) * float2(TILES_X, TILES_Y)), uint2(TILES_X - 1, TILES_Y - 1));
    float3 sent = tiles[tile.y * TILES_X + tile.x].rgb;
    return any(isnan(sent)) || any(isinf(sent)) ? blocked : max(sent, 0.0);
}

// `light` scaled so its luminance lies between those of `least` and
// `most`, `least` where it has none: a held way's light is never darker
// than the share of the stand-in a held way kept before, nor brighter
// than what the open ways see.
float3 within(float3 light, float3 least, float3 most)
{
    float has = dot(light, LUMINANCE);
    float low = dot(least, LUMINANCE);
    float wanted = clamp(has, low, max(dot(most, LUMINANCE), low));
    return has > 1e-6 ? light * (wanted / has) : least;
}

// `way` turned by `angle` radians about the axis `axis`, one long.
float3 turned(float3 way, float3 axis, float angle)
{
    float c = cos(angle);
    float s = sin(angle);
    return way * c + cross(axis, way) * s + axis * dot(axis, way) * (1.0 - c);
}

// How open the way along `mirrored` is from `start` on the surface facing
// `normal`: of four ways, the mirrored one, it turned half a radian less a
// twentieth each way about the normal, and it tilted half a radian towards
// the normal unless it nearly lies along it, the mean of each one's
// distance held at over the reach, squared, one for a way nothing holds.
// `brought` is the mean of what each way brings from the surface holding
// it, by how much less than one its own share is: the first row of
// `bounds`, or its holder's light kept between the two rows, the second
// what the open ways see.
float visibility(float3 start, float3 normal, float3 mirrored, float2x3 bounds, out float3 brought)
{
    float total = 0.0;
    float ways = 0.0;
    brought = 0.0;
    float reach = max(spec_reach, 1e-3);
    float lying = abs(dot(normal, mirrored));
    for (int k = 0; k < 4; k++)
    {
        float3 way = mirrored;
        if (k == 1)
        {
            way = turned(mirrored, normal, 0.45);
        }
        else if (k == 2)
        {
            way = turned(mirrored, normal, -0.45);
        }
        else if (k == 3)
        {
            if (lying > 0.99)
            {
                continue;
            }
            way = turned(mirrored, normalize(cross(mirrored, normal)), 0.5);
        }
        int2 where;
        float held = held_at(start, way, reach, where) / reach;
        total += held * held;
        brought += (1.0 - held * held) * within(holder_light(where, way, bounds[0]), bounds[0], bounds[1]);
        ways += 1.0;
    }
    brought /= max(ways, 1.0);
    return total / max(ways, 1.0);
}

// Interleaved gradient noise at `texel`, 0 to 1: neighbours far apart in
// value, so a pattern turned or shifted by it at each texel leaves no
// pattern on the screen once the upscaler has averaged its samples.
float texel_noise(int2 texel)
{
    return frac(52.9829189 * frac(dot(float2(texel), float2(0.06711056, 0.00583715))));
}

// How open the surface at `texel` is: 1, less for each of twelve points
// spread over a disc of `crease_reach` metres around it, a spiral turned
// by `turn` of a whole turn, that stands out above its plane; 1 where the
// disc covers under one and a half texels, past 400 metres or with no
// strength.
float openness(int2 texel, float3 centre, float3 normal, float turn)
{
    float reach = min(crease_reach * float(depth_size.y) / (2.0 * half_height * centre.z), 128.0);
    if (!(crease_strength > 0.0 && reach >= 1.5 && centre.z < 400.0))
    {
        return 1.0;
    }
    float standing = 0.0;
    for (int i = 0; i < CREASE_POINTS; i++)
    {
        float angle = i * 2.399963 + turn * 6.2831853;
        float2 offset = float2(cos(angle), sin(angle)) * (sqrt((i + 0.5) / CREASE_POINTS) * reach);
        float3 apart = view_point(texel + int2(round(offset))) - centre;
        float squared = dot(apart, apart);
        float rise = dot(apart, normal) - 0.004 * centre.z - 0.005;
        standing += max(rise, 0.0) / sqrt(squared + 1e-6) * saturate(1.0 - squared / (crease_reach * crease_reach));
    }
    return saturate(1.0 - crease_strength * 2.0 * standing / CREASE_POINTS);
}

#ifdef KEEP_PASS
// One thread a texel of the picture's depth: the depth the reflections'
// pre-pass reads, as its view holds it now, kept for the reflections'
// passes, which read it later in the frame where their own program reads
// no depth of the picture.
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 1)]
void keep_depth(uint3 texel : SV_DispatchThreadID)
{
    if (any(texel.xy >= depth_size))
    {
        return;
    }
    kept_depth[texel.y * depth_size.x + texel.x] = depth.Load(int3(texel.xy, 0));
}
#endif

#ifdef SAMPLE_PASS
RWTexture2D<float3> emitted : register(u0);

// One thread a tile: the mean of 25 places spread over it of the light the
// visible surfaces send out, each finite and not below zero, a lamp or a
// glint counted as bright as 20 at most, and with `own_only` only the
// share of it the lift marked as the game's own.
[RootSignature(SIGNATURE)]
[numthreads(8, 4, 1)]
void sample_tiles(uint3 tile : SV_DispatchThreadID)
{
    uint2 size;
    emitted.GetDimensions(size.x, size.y);
    uint index = tile.y * TILES_X + tile.x;
    float3 total = 0;
    for (uint y = 0; y < 5; y++)
    {
        for (uint x = 0; x < 5; x++)
        {
            uint2 texel = uint2((float2(tile.xy) + (float2(x, y) + 0.5) / 5.0) * float2(size) / float2(TILES_X, TILES_Y));
            float3 light = max(emitted[texel], 0.0);
            light = any(isnan(light)) || any(isinf(light)) ? 0.0 : light;
            light /= max(1.0, dot(light, LUMINANCE) / 20.0);
            float4 own = tiles[OWN_BASE + index * 25 + y * 5 + x];
            total += own_only > 0.0 && own.y > 0.0 ? light * saturate(own.x) : light;
        }
    }
    tiles[index] = float4(total / 25.0, 1.0);
}
#endif

#ifdef SETTLE_PASS
// One thread: the mean of every tile, and that of the tiles whose centres
// showed surfaces when last found, each followed by its slow mean by
// `settle_rate` a frame, or taken whole the first time; the surfaces' slow
// mean is kept while no tile shows a surface.
[RootSignature(SIGNATURE)]
[numthreads(1, 1, 1)]
void settle_mean()
{
    float3 total = 0;
    float3 surfaces = 0;
    float count = 0;
    for (uint index = 0; index < TILE_COUNT; index++)
    {
        float3 sent = tiles[index].rgb;
        total += sent;
        if (tiles[PLACES + index].w >= 0.0)
        {
            surfaces += sent;
            count += 1.0;
        }
    }
    float4 kept = tiles[TILE_COUNT];
    float3 now = total / TILE_COUNT;
    tiles[TILE_COUNT] = float4(kept.a > 0.0 ? lerp(kept.rgb, now, settle_rate) : now, 1.0);
    if (count > 0.0)
    {
        float4 kept_surfaces = tiles[SURFACES_MEAN];
        float3 now_surfaces = surfaces / count;
        tiles[SURFACES_MEAN] = float4(kept_surfaces.a > 0.0 ? lerp(kept_surfaces.rgb, now_surfaces, settle_rate) : now_surfaces, 1.0);
    }
}
#endif

#ifdef LOCATE_PASS
// One thread a tile: the point its centre shows, with its squared
// distance, made negative where the centre shows the sky, and the normal
// of the surface there over how far it faces the eye, down to SEEN_LEAST,
// with the inverse of that; none on the sky.
[RootSignature(SIGNATURE)]
[numthreads(8, 4, 1)]
void locate_tiles(uint3 tile : SV_DispatchThreadID)
{
    int2 centre = int2((float2(tile.xy) + 0.5) * float2(depth_size) / float2(TILES_X, TILES_Y));
    float3 shown = view_point(centre);
    bool sky = on_sky(stored_at(centre));
    float squared = shown.z * shown.z;
    uint index = tile.y * TILES_X + tile.x;
    float3 normal = facing_normal(centre, shown);
    float seen = max(-dot(normal, normalize(shown)), SEEN_LEAST);
    tiles[PLACES + index] = float4(shown, sky ? -squared : squared);
    tiles[TURNED + index] = sky ? float4(0.0, 0.0, 0.0, 0.0) : float4(normal / seen, 1.0 / seen);
}
#endif

// How much more or less of a point's surroundings a tile covers seen from
// the point than seen from the eye, from `turned`, the tile's normal over
// how far its surface faces the eye with the inverse of that, and
// `toward`, the softened way from the point to the tile: as much more as
// its surface is turned from the eye and as much less as it is turned from
// the point, nothing from behind its plane and next to nothing right at
// the point; held between FACING_LEAST, so a point nothing faces keeps its
// own surface's light, and FACING_MOST.
float facing(float4 turned, float3 toward)
{
    return clamp(min(-dot(turned.xyz, toward), turned.w), FACING_LEAST, FACING_MOST);
}

// The softened way from a grid point at `here`, on the sky or not as
// `here_sky` says, its reach softened by `soft`, to a tile whose point is
// `place`, turned as `turned` says, and the weight the tile's light takes
// there: its squared distance from the eye over its squared distance from
// the point, and for a point on a surface how much more or less of its
// surroundings the tile covers seen from it. A tile of the sky lights a
// point on a surface from its direction, no more than it lights the eye:
// near the far clamp the sky's tiles and a far surface's points would
// otherwise lie side by side.
float4 lent(float4 place, float4 turned, float3 here, bool here_sky, float soft)
{
    float3 apart = place.xyz - here;
    float squared = dot(apart, apart);
    float weight = abs(place.w) / (squared + soft);
    float3 toward = apart / sqrt(squared + 0.25 * soft);
    if (place.w < 0.0 && !here_sky)
    {
        weight = min(weight, 1.0);
        toward = normalize(place.xyz + float3(0, 0, 1e-6));
    }
    else if (!here_sky)
    {
        weight *= facing(turned, toward);
    }
    return float4(toward, weight);
}

// Whether a ceiling stands over the surface a grid point shows at `here`,
// through `shown`, for the open places' hold, 0 to 1: 1 where the picture
// shows one over it; where the way straight up leaves the picture through
// its top, with the soft memory asked for, how far the memory holds that no
// sky lies that way, as `covered_above` gives it, else 1 where the memory is
// sure it saw no sky that way, the first cell it is sure of deciding for the
// whole column; 0 otherwise.
float covered_over(int2 shown, float3 here)
{
    float3 start = here + facing_normal(shown, here) * (0.05 + 0.002 * here.z);
    float2 exit;
    int end = way_up(start, exit);
    if (end == 2)
    {
        if ((mode & MODE_SOFT) != 0)
        {
            return covered_above(float3(0.0, 1.0, 0.0), exit.x);
        }
        return sky_remembered(float3(0.0, 1.0, 0.0), exit.x) == 0 ? 1.0 : 0.0;
    }
    return end == 1 ? 1.0 : 0.0;
}

// The share of the sky the surface a grid point shows, at `here` through
// `shown`, sees from under a ceiling, and whether a ceiling stands over it,
// as the grid keeps them: with covered places asked for, the share of
// SKY_WAYS ways and 1 where a ceiling stands over it, both 0 in the open;
// with open places asked for alone, 0 and whether a ceiling stands over it
// as `covered_over` finds it; both 0 on the sky or with neither asked for,
// where nothing is marched.
float2 covered_at(int2 shown, float3 here, bool here_sky)
{
    if (here_sky)
    {
        return float2(0.0, 0.0);
    }
    if ((mode & MODE_COVER) != 0)
    {
        return sky_under_ceiling(here, facing_normal(shown, here), SKY_WAYS);
    }
    if ((mode & MODE_OPEN) != 0)
    {
        return float2(0.0, covered_over(shown, here));
    }
    return float2(0.0, 0.0);
}

#ifdef SPREAD_PASS
// One thread a grid point: every tile's light, weighted and turned as
// `lent` has it, softened by a reach that grows with depth. Then the share
// of the sky the point's surface sees from under a ceiling and whether one
// stands over it, as `covered_at` finds them.
[RootSignature(SIGNATURE)]
[numthreads(32, 2, 1)]
void spread_grid(uint3 node : SV_DispatchThreadID)
{
    int2 shown = int2((float2(node.xy) + 0.5) * float2(depth_size) / float2(GRID_X, GRID_Y));
    float3 here = view_point(shown);
    bool here_sky = on_sky(stored_at(shown));
    float soft = 0.25 + 0.0025 * here.z * here.z;
    float weights = 0;
    float3 heading = 0, light = 0, red = 0, green = 0, blue = 0;
    for (uint index = 0; index < TILE_COUNT; index++)
    {
        float3 sent = tiles[index].rgb;
        float4 given = lent(tiles[PLACES + index], tiles[TURNED + index], here, here_sky, soft);
        float weight = given.w;
        float3 toward = given.xyz;
        weights += weight;
        heading += weight * toward;
        light += weight * sent;
        red += weight * sent.r * toward;
        green += weight * sent.g * toward;
        blue += weight * sent.b * toward;
    }
    weights = max(weights, 1e-6);
    light /= weights;
    heading /= weights;
    uint first = (node.y * GRID_X + node.x) * GRID_STRIDE;
    grid[first] = float4(red / weights - light.r * heading, light.r);
    grid[first + 1] = float4(green / weights - light.g * heading, light.g);
    grid[first + 2] = float4(blue / weights - light.b * heading, light.b);
    grid[first + 3] = float4(covered_at(shown, here, here_sky), 0.0, 0.0);
}
#endif

#ifdef SPLIT_PASS
groupshared float4 split_places[SPLIT_THREADS];
groupshared float4 split_sent[SPLIT_THREADS];
groupshared float4 split_turned[SPLIT_THREADS];
groupshared float4 split_sums[4 * SPLIT_THREADS];

// One group of SPLIT_THREADS threads for SPLIT_POINTS points of a row of
// the grid, four threads a point: each takes every fourth tile as
// `spread_grid` takes them all, the group reading the tiles into its own
// memory SPLIT_THREADS at a time; then each point's four sums are added in
// the order of its threads and the point's light written as `spread_grid`
// writes it, the same but for the order of the sums. Its share of the sky
// and its cover are left to `cover_grid`.
[RootSignature(SIGNATURE)]
[numthreads(SPLIT_THREADS, 1, 1)]
void spread_split(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    uint lane = thread.x;
    uint quarter = lane & 3;
    uint2 node = uint2(group.x * SPLIT_POINTS + (lane >> 2), group.y);
    int2 shown = int2((float2(node) + 0.5) * float2(depth_size) / float2(GRID_X, GRID_Y));
    float3 here = view_point(shown);
    bool here_sky = on_sky(stored_at(shown));
    float soft = 0.25 + 0.0025 * here.z * here.z;
    float weights = 0;
    float3 heading = 0, light = 0, red = 0, green = 0, blue = 0;
    for (uint chunk = 0; chunk < TILE_COUNT; chunk += SPLIT_THREADS)
    {
        GroupMemoryBarrierWithGroupSync();
        split_places[lane] = tiles[PLACES + chunk + lane];
        split_sent[lane] = tiles[chunk + lane];
        split_turned[lane] = tiles[TURNED + chunk + lane];
        GroupMemoryBarrierWithGroupSync();
        for (uint k = quarter; k < SPLIT_THREADS; k += 4)
        {
            float3 sent = split_sent[k].rgb;
            float4 given = lent(split_places[k], split_turned[k], here, here_sky, soft);
            float weight = given.w;
            float3 toward = given.xyz;
            weights += weight;
            heading += weight * toward;
            light += weight * sent;
            red += weight * sent.r * toward;
            green += weight * sent.g * toward;
            blue += weight * sent.b * toward;
        }
    }
    split_sums[lane * 4] = float4(weights, heading);
    split_sums[lane * 4 + 1] = float4(light, red.x);
    split_sums[lane * 4 + 2] = float4(red.yz, green.xy);
    split_sums[lane * 4 + 3] = float4(green.z, blue);
    GroupMemoryBarrierWithGroupSync();
    if (quarter != 0 || node.x >= GRID_X)
    {
        return;
    }
    uint base = lane * 4;
    float4 weighed = split_sums[base] + split_sums[base + 4] + split_sums[base + 8] + split_sums[base + 12];
    float4 sent_red = split_sums[base + 1] + split_sums[base + 5] + split_sums[base + 9] + split_sums[base + 13];
    float4 red_green = split_sums[base + 2] + split_sums[base + 6] + split_sums[base + 10] + split_sums[base + 14];
    float4 green_blue = split_sums[base + 3] + split_sums[base + 7] + split_sums[base + 11] + split_sums[base + 15];
    weights = max(weighed.x, 1e-6);
    heading = weighed.yzw / weights;
    light = sent_red.xyz / weights;
    red = float3(sent_red.w, red_green.xy);
    green = float3(red_green.zw, green_blue.x);
    blue = green_blue.yzw;
    uint first = (node.y * GRID_X + node.x) * GRID_STRIDE;
    grid[first] = float4(red / weights - light.r * heading, light.r);
    grid[first + 1] = float4(green / weights - light.g * heading, light.g);
    grid[first + 2] = float4(blue / weights - light.b * heading, light.b);
}
#endif

#ifdef COVER_PASS
// One thread a grid point, beside the light `spread_split` wrote: with open
// places asked for, whether a ceiling stands over its surface as
// `covered_over` finds it, else 0, and no share of the sky, as the split
// spread runs only without covered places.
[RootSignature(SIGNATURE)]
[numthreads(32, 2, 1)]
void cover_grid(uint3 node : SV_DispatchThreadID)
{
    int2 shown = int2((float2(node.xy) + 0.5) * float2(depth_size) / float2(GRID_X, GRID_Y));
    float covered = 0.0;
    if ((mode & MODE_OPEN) != 0 && !on_sky(stored_at(shown)))
    {
        covered = covered_over(shown, view_point(shown));
    }
    grid[(node.y * GRID_X + node.x) * GRID_STRIDE + 3] = float4(0.0, covered, 0.0, 0.0);
}
#endif

#ifdef STEADY_PASS
// One thread a grid point, where the steady share or the settled hold is
// asked for: the mean of the shares of the sky under a ceiling of the
// points around it, 3 by 3,
// 0 for those in the open, that show the
// same surface, each weighted by how little its point stands off that
// surface, by STEADY_SAME_METRES or STEADY_SAME_SHARE of the distance, the
// more of the two, and by how nearly its surface faces the same way, none
// whose normal turns from the point's by more than STEADY_FACING allows,
// so a figure or a bike standing on the ground lends the ground around it
// none of its share; then the share the point kept moved toward that mean by
// STEADY_RATE where the point shows a depth within STEADY_DEPTH of the one
// kept with it, else that mean taken whole, kept with the depth it shows;
// the same for whether a ceiling stands over it. So a way flipping between
// held and open as the game's jitter moves the depth from frame to frame
// moves the share the lift reads by a small part of an eighth, and a
// ceiling's edge does not flicker. Where the settled hold is asked for, the
// level of the light the point gathers is followed too, up by HOLD_RISE a
// frame and down by HOLD_FALL, and taken whole where the point shows
// another surface. A point on the sky keeps none of them.
[RootSignature(SIGNATURE)]
[numthreads(32, 2, 1)]
void steady_sky(uint3 node : SV_DispatchThreadID)
{
    if ((mode & (MODE_STEADY | MODE_HOLD_SETTLE)) == 0)
    {
        return;
    }
    float2 picture = float2(depth_size);
    int2 shown = int2((float2(node.xy) + 0.5) * picture / float2(GRID_X, GRID_Y));
    uint first = (node.y * GRID_X + node.x) * GRID_STRIDE;
    if (on_sky(stored_at(shown)))
    {
        grid[first + 4] = float4(0.0, 0.0, 0.0, 0.0);
        return;
    }
    float3 here = view_point(shown);
    float3 normal = facing_normal(shown, here);
    float allowed = max(STEADY_SAME_METRES, STEADY_SAME_SHARE * here.z);
    float2 total = 0.0;
    float weights = 0.0;
    for (int k = 0; k < 9; k++)
    {
        int2 near = clamp(int2(node.xy) + int2(k % 3, k / 3) - 1, int2(0, 0), int2(GRID_X, GRID_Y) - 1);
        int2 there = int2((float2(near) + 0.5) * picture / float2(GRID_X, GRID_Y));
        if (on_sky(stored_at(there)))
        {
            continue;
        }
        float3 there_point = view_point(there);
        float same = saturate(1.0 - abs(dot(there_point - here, normal)) / allowed);
        float alike = saturate((dot(normal, facing_normal(there, there_point)) - STEADY_FACING) / (1.0 - STEADY_FACING));
        float weight = same * same * alike;
        total += weight * grid[(near.y * GRID_X + near.x) * GRID_STRIDE + 3].xy;
        weights += weight;
    }
    float2 mean = total / max(weights, 1e-6);
    float4 kept = grid[first + 4];
    bool still = kept.y > 0.0 && abs(kept.y - here.z) <= STEADY_DEPTH * here.z;
    float2 steady = still ? lerp(kept.xz, mean, STEADY_RATE) : mean;
    float level = dot(float3(grid[first].w, grid[first + 1].w, grid[first + 2].w), LUMINANCE);
    float settled = still && kept.w > 0.0 ? lerp(kept.w, level, level > kept.w ? HOLD_RISE : HOLD_FALL) : level;
    grid[first + 4] = float4(steady.x, here.z, steady.y, settled);
}
#endif

#ifdef REMEMBER_PASS
groupshared uint kept_words[5 * MEMORY_CELLS + 4];

// One group of 256 threads: the room's level, then what the memory keeps
// of the room by direction. The level's logarithm moves by `settle_rate`
// of the mean of the surface tiles' logarithms' offsets from it, each held
// within a factor of two, or by three tenths of their mean, at most a
// factor of sixteen, where over MOST_PAST of them lie past one bound, and
// is taken whole the first time; its hue is the light of the surface tiles
// at or below four times the level over its own luminance, followed at the
// same rate. Where the camera's rows are taken, each tile's centre is
// found in the world and its light, by how much of it is kept under twice
// the level, all of it past four times none, counted in its cell, with
// whether it shows the sky: a cell some tiles fall in moves towards their
// light by SEEN_RATE, less for fewer than FULL_CELL tiles, and grows surer,
// less sure where they show only the sky or light left out, and its sky
// share follows them; one none fall in grows less sure by FORGET a frame,
// by half the frame the level jumps.
[RootSignature(SIGNATURE)]
[numthreads(256, 1, 1)]
void remember_room(uint3 thread : SV_GroupThreadID)
{
    uint index = thread.x;
    float4 kept = tiles[ROOM_MEAN];
    bool set = dot(kept.rgb, LUMINANCE) >= 0.5;
    float level_log = set ? kept.w : 0.0;
    float most = set ? 4.0 * exp(level_log) : 3.0e38;
    float count = 0.0, held = 0.0, above = 0.0, above_sum = 0.0, below = 0.0, below_sum = 0.0, logs = 0.0;
    float3 hue = 0.0;
    for (uint tile = index; tile < TILE_COUNT; tile += 256)
    {
        if (tiles[PLACES + tile].w < 0.0)
        {
            continue;
        }
        float3 sent = tiles[tile].rgb;
        float bright = dot(sent, LUMINANCE);
        float logged = log(max(bright, 1e-4));
        float off = logged - level_log;
        count += 1.0;
        logs += logged;
        held += clamp(off, -LOG_TWO, LOG_TWO);
        if (off > LOG_TWO)
        {
            above += 1.0;
            above_sum += off;
        }
        if (off < -LOG_TWO)
        {
            below += 1.0;
            below_sum += off;
        }
        if (bright <= most)
        {
            hue += sent;
        }
    }
    uint base = index * 10;
    kept_words[base] = asuint(count);
    kept_words[base + 1] = asuint(held);
    kept_words[base + 2] = asuint(above);
    kept_words[base + 3] = asuint(above_sum);
    kept_words[base + 4] = asuint(below);
    kept_words[base + 5] = asuint(below_sum);
    kept_words[base + 6] = asuint(logs);
    kept_words[base + 7] = asuint(hue.r);
    kept_words[base + 8] = asuint(hue.g);
    kept_words[base + 9] = asuint(hue.b);
    GroupMemoryBarrierWithGroupSync();
    for (uint half_count = 128; half_count > 0; half_count >>= 1)
    {
        if (index < half_count)
        {
            for (uint word = 0; word < 10; word++)
            {
                kept_words[base + word] = asuint(asfloat(kept_words[base + word]) + asfloat(kept_words[(index + half_count) * 10 + word]));
            }
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (index == 0)
    {
        float surfaces = asfloat(kept_words[0]);
        float3 summed = float3(asfloat(kept_words[7]), asfloat(kept_words[8]), asfloat(kept_words[9]));
        float summed_bright = dot(summed, LUMINANCE);
        float jumped = 0.0;
        float4 now = kept;
        if (surfaces > 0.0)
        {
            float3 frame_hue = summed_bright > 1e-6 ? summed / summed_bright : (set ? kept.rgb : float3(1.0, 1.0, 1.0));
            if (!set)
            {
                now = float4(frame_hue, asfloat(kept_words[6]) / surfaces);
                jumped = 1.0;
            }
            else
            {
                float moved = settle_rate * asfloat(kept_words[1]) / surfaces;
                float past_above = asfloat(kept_words[2]);
                float past_below = asfloat(kept_words[4]);
                if (past_above > MOST_PAST * surfaces)
                {
                    moved = clamp(JUMP_SHARE * asfloat(kept_words[3]) / past_above, -LOG_SIXTEEN, LOG_SIXTEEN);
                    jumped = 1.0;
                }
                else if (past_below > MOST_PAST * surfaces)
                {
                    moved = clamp(JUMP_SHARE * asfloat(kept_words[5]) / past_below, -LOG_SIXTEEN, LOG_SIXTEEN);
                    jumped = 1.0;
                }
                float3 followed = lerp(kept.rgb, frame_hue, settle_rate);
                now = float4(followed / max(dot(followed, LUMINANCE), 1e-6), kept.w + moved);
            }
            tiles[ROOM_MEAN] = now;
        }
        bool level_set = dot(now.rgb, LUMINANCE) >= 0.5;
        kept_words[5 * MEMORY_CELLS] = asuint(level_set ? exp(now.w) : 0.0);
        kept_words[5 * MEMORY_CELLS + 1] = asuint(jumped);
    }
    GroupMemoryBarrierWithGroupSync();
    float level = asfloat(kept_words[5 * MEMORY_CELLS]);
    float jump = asfloat(kept_words[5 * MEMORY_CELLS + 1]);
    Basis basis = camera_basis();
    bool learn = basis.taken && level > 0.0;
    GroupMemoryBarrierWithGroupSync();
    for (uint cleared = index; cleared < 5 * MEMORY_CELLS; cleared += 256)
    {
        kept_words[cleared] = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    if (learn)
    {
        for (uint placed = index; placed < TILE_COUNT; placed += 256)
        {
            float4 place = tiles[PLACES + placed];
            bool sky = place.w < 0.0;
            float3 sent = tiles[placed].rgb;
            float keep = sky ? 0.0 : saturate(2.0 - dot(sent, LUMINANCE) / (ROOM_CAP * level));
            float3 counted = min(sent / level, 1000.0) * keep * FIXED_ONE + 0.5;
            uint into = cell_of(world_of(basis, normalize(place.xyz + float3(0.0, 0.0, 1e-6))));
            uint first = into * 5;
            InterlockedAdd(kept_words[first], uint(counted.r));
            InterlockedAdd(kept_words[first + 1], uint(counted.g));
            InterlockedAdd(kept_words[first + 2], uint(counted.b));
            InterlockedAdd(kept_words[first + 3], uint(keep * FIXED_ONE + 0.5));
            InterlockedAdd(kept_words[first + 4], sky ? 0x10001u : 1u);
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (learn)
    {
        for (uint cell = index; cell < MEMORY_CELLS; cell += 256)
        {
            uint counts = cell * 5;
            uint tallied = kept_words[counts + 4];
            float fell = float(tallied & 0xFFFF);
            float skies = float(tallied >> 16);
            float4 room = tiles[MEMORY + 2 * cell];
            float4 open = tiles[MEMORY + 2 * cell + 1];
            if (fell > 0.0)
            {
                float rate = SEEN_RATE * saturate(fell / FULL_CELL);
                float weight = float(kept_words[counts + 3]) / FIXED_ONE;
                if (weight > 0.25)
                {
                    float3 seen_light = float3(kept_words[counts], kept_words[counts + 1], kept_words[counts + 2]) / FIXED_ONE / weight * level;
                    room.rgb = room.w > 0.0 ? lerp(room.rgb, seen_light, rate) : seen_light;
                    room.w = lerp(room.w, 1.0, rate);
                }
                else
                {
                    room.w *= 1.0 - rate;
                }
                float share_now = skies / fell;
                open.x = open.y > 0.0 ? lerp(open.x, share_now, rate) : share_now;
                open.y = lerp(open.y, 1.0, rate);
            }
            else
            {
                float fading = jump > 0.0 ? 0.5 : FORGET;
                room.w *= fading;
                open.y *= fading;
            }
            tiles[MEMORY + 2 * cell] = room;
            tiles[MEMORY + 2 * cell + 1] = float4(open.xy, 0.0, 0.0);
        }
        if (index == 0)
        {
            tiles[CAMERA_KEPT] = float4(basis.right, 1.0);
            tiles[CAMERA_KEPT + 1] = float4(basis.up, 0.0);
            tiles[CAMERA_KEPT + 2] = float4(basis.ahead, 0.0);
        }
    }
}
#endif

#ifdef BLUR_PASS
// One thread a cell of the memory: the room's light over a wide lobe
// around the cell's direction, the fourth power of how far each cell faces
// it, by the share of the sphere each cell covers; a cell counts as sure
// of its light as the memory is, the rest as the room's level.
[RootSignature(SIGNATURE)]
[numthreads(64, 1, 1)]
void blur_room(uint3 thread : SV_DispatchThreadID)
{
    uint cell = thread.x;
    if (cell >= MEMORY_CELLS)
    {
        return;
    }
    float3 toward = normalize(cell_towards(cell));
    float3 level = room_light();
    float3 light = 0.0;
    float weights = 0.0;
    [loop]
    for (uint other = 0; other < MEMORY_CELLS; other++)
    {
        float3 direction = cell_towards(other);
        float length_of = length(direction);
        float facing_by = saturate(dot(direction, toward) / length_of);
        float squared = facing_by * facing_by;
        float weight = squared * squared / (length_of * length_of * length_of);
        float4 room = tiles[MEMORY + 2 * other];
        light += weight * lerp(level, room.rgb, saturate(room.w));
        weights += weight;
    }
    tiles[LOBE + cell] = float4(light / max(weights, 1e-9), 1.0);
}
#endif

#ifdef HAZE_PASS
RWTexture3D<float3> haze : register(u0);

// One thread a cell of the volume: what the air scatters held under
// `haze_ceiling` times the light around, the room's slow mean near the eye
// giving way with depth to the grid's mean in that direction, as towards a
// window the air outside may be as bright as the sky.
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 2)]
void cap_haze(uint3 cell : SV_DispatchThreadID)
{
    uint3 size;
    haze.GetDimensions(size.x, size.y, size.z);
    if (any(cell >= size))
    {
        return;
    }
    uint2 node = min(uint2((float2(cell.xy) + 0.5) / float2(size.xy) * float2(GRID_X, GRID_Y)), uint2(GRID_X - 1, GRID_Y - 1));
    uint first = (node.y * GRID_X + node.x) * GRID_STRIDE;
    float3 there = float3(grid[first].w, grid[first + 1].w, grid[first + 2].w);
    float deep = float(cell.z) / float(size.z);
    float cap = haze_ceiling * lerp(dot(tiles[TILE_COUNT].rgb, LUMINANCE), dot(there, LUMINANCE), deep);
    float3 scattered = haze[cell];
    float bright = dot(scattered, LUMINANCE);
    if (bright > cap)
    {
        haze[cell] = scattered * (cap / bright);
    }
}
#endif

#ifdef PARTICLES_PASS
RWTexture3D<float3> carried : register(u0);

// One thread a cell of the volume of the light the game draws transparent
// surfaces and particles with: held under `share` times the room's light at
// its level, where the light of the surfaces on screen settles, which the
// sky never moves and windows and lamps move little, alike in every cell,
// or under the slow mean of the tiles that show surfaces before a level is
// set, and left as it is before either is first kept. A cell of no number
// or of no end is left too.
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 2)]
void hold_particles(uint3 cell : SV_DispatchThreadID)
{
    uint3 size;
    carried.GetDimensions(size.x, size.y, size.z);
    bool level_set = dot(tiles[ROOM_MEAN].rgb, LUMINANCE) >= 0.5;
    if (any(cell >= size) || !(level_set || tiles[SURFACES_MEAN].a > 0.0))
    {
        return;
    }
    float cap = share * dot(max(room_light(), 0.0), LUMINANCE);
    float3 light = carried[cell];
    float bright = dot(light, LUMINANCE);
    if (bright > cap && !isinf(bright))
    {
        carried[cell] = light * (cap / bright);
    }
}
#endif

#ifdef REFLECT_PASS
RWTexture2D<float3> reflections : register(u0);

// What a missed ray left at a texel, finite and not below zero.
float3 left_at(uint2 texel)
{
    float3 left = reflections[texel];
    return any(isnan(left)) || any(isinf(left)) ? 0.0 : max(left, 0.0);
}

// `light` finite and not below zero, else none.
float3 sound(float3 light)
{
    return any(isnan(light)) || any(isinf(light)) ? 0.0 : max(light, 0.0);
}

// What a texel's reflection sees where its ways are open, from its
// stand-in `stand`, the sky the program `left` there and whether its way
// `reaches` the sky inside the picture: the sky made no brighter than the
// stand-in, `even_level` of it kept, or the sky itself where the way
// reaches it.
float3 seen_light(float3 stand, float3 left, bool reaches)
{
    float3 capped = left * min(1.0, dot(stand, LUMINANCE) / max(dot(left, LUMINANCE), 1e-6));
    return lerp(lerp(stand, capped, even_level), left, reaches ? 1.0 : 0.0);
}

// What a texel's reflection becomes from its stand-in `stand`, what it
// sees where its ways are open, `seen`, how open they are, `open`, and
// what its held ways bring, `brought`: with the shading asked for, where
// its ways are held, `spec_blocked` of the stand-in, or with the holders'
// light asked for, what they bring.
float3 composed(float3 stand, float3 seen, float open, float3 brought)
{
    if ((mode & MODE_SHADE) == 0)
    {
        return seen;
    }
    return (mode & MODE_HELD) != 0 ? open * seen + brought : open * seen + (1.0 - open) * spec_blocked * stand;
}

// The nearest surface among the depth's texels a reflection texel covers,
// up to three each way, -1 where they all show the sky.
int2 covered_by(uint2 texel, uint2 size)
{
    float2 picture = float2(depth_size);
    float2 scale = picture / float2(size);
    int2 first = int2(float2(texel) * scale);
    int2 last = max(int2(ceil((float2(texel) + 1.0) * scale)) - 1, first);
    int2 at = int2(-1, -1);
    float nearest = 0.0;
    for (int y = 0; y < 3; y++)
    {
        for (int x = 0; x < 3; x++)
        {
            int2 covered = min(first + int2(x, y), last);
            float stored = stored_at(covered);
            if (!on_sky(stored) && stored > nearest)
            {
                nearest = stored;
                at = covered;
            }
        }
    }
    return at;
}

// A texel as the reflections were filled before the room's light: `share`
// of the light around taken along the reflected direction, held as the
// grid holds it, and of the sky the program left, made no brighter than
// that, `even_level` kept.
void estimated(uint2 texel, uint2 size)
{
    int2 at = covered_by(texel, size);
    if (at.x < 0)
    {
        return;
    }
    float2 picture = float2(depth_size);
    float3 centre = view_point(at);
    float3 normal = facing_normal(at, centre);
    float3 eye = normalize(centre);
    float3 mirrored = eye - 2.0 * dot(eye, normal) * normal;
    Around sum = around((float2(at) + 0.5) / picture * float2(GRID_X, GRID_Y) - 0.5, centre, normal);
    float3 found = sum.weight > 0.0 ? towards(sum, mirrored, 2.0, 0.1, 3.0, 1.0) * share : 0.0;
    found = sound(found);
    float3 sky = left_at(texel);
    sky *= min(1.0, dot(found, LUMINANCE) / max(dot(sky, LUMINANCE), 1e-6));
    reflections[texel] = lerp(found, sky, even_level);
}

// An opaque surface's texel: its stand-in `share` of the room's light
// along the reflected direction, or the light around taken along it as
// before without the room's, none for a thin part no point of the grid
// shows; shaded, with that asked for, in its creases and by how open its
// ways are; the sky the program left kept where the way reaches the sky
// inside the picture, or above it as `sky_above` reads it, with each
// asked for.
void opaque(uint2 texel, uint2 size)
{
    int2 at = covered_by(texel, size);
    if (at.x < 0)
    {
        return;
    }
    float2 picture = float2(depth_size);
    float3 centre = view_point(at);
    float3 normal = facing_normal(at, centre);
    float3 eye = normalize(centre);
    float3 mirrored = eye - 2.0 * dot(eye, normal) * normal;
    float2 in_grid = (float2(at) + 0.5) / picture * float2(GRID_X, GRID_Y) - 0.5;
    float3 stand = 0.0;
    if ((mode & MODE_ROOM) != 0)
    {
        if (grid_weight(in_grid, centre, normal) > 0.0)
        {
            stand = share * room_towards(camera_basis(), mirrored);
        }
    }
    else
    {
        Around sum = around(in_grid, centre, normal);
        stand = sum.weight > 0.0 ? towards(sum, mirrored, 2.0, 0.1, 3.0, 1.0) * share : 0.0;
    }
    stand = sound(stand);
    float3 start = centre + normal * (0.05 + 0.002 * centre.z);
    if ((mode & MODE_SHADE) != 0 && (mode & MODE_HELD) == 0)
    {
        stand *= openness(at, centre, normal, texel_noise(at));
    }
    bool reaches = false;
    if ((mode & MODE_SKY) != 0)
    {
        reaches = sky_inside(start, mirrored)
            || ((mode & MODE_ABOVE) != 0 && sky_above(start, mirrored));
    }
    float3 seen = seen_light(stand, left_at(texel), reaches);
    float open = 1.0;
    float3 brought = 0.0;
    if ((mode & MODE_SHADE) != 0)
    {
        open = visibility(start, normal, mirrored, float2x3(spec_blocked * stand, seen), brought);
    }
    reflections[texel] = composed(stand, seen, open, brought);
}

// The glass's depth at a reflection texel, linear, where it is one: above
// the near plane and finite, and no further than a twentieth and 5 cm past
// the opaque surface behind it; else 0.
float glass_depth(int2 texel, uint2 size)
{
    if ((mode & MODE_ORIGIN) == 0)
    {
        return 0.0;
    }
    int2 inside = clamp(texel, int2(0, 0), int2(size) - 1);
    float away = origin.Load(int3(inside, 0));
    int2 under = int2((float2(inside) + 0.5) * float2(depth_size) / float2(size));
    float stored = stored_at(under);
    float behind = on_sky(stored) ? FAR_AWAY : near_plane / max(stored, 1e-7);
    return away > near_plane && away < FAR_AWAY && away <= behind * 1.05 + 0.05 ? away : 0.0;
}

// The glass's point at the reflection texel `texel` of an image `size`,
// `away` metres from the eye.
float3 glass_point(int2 texel, uint2 size, float away)
{
    float2 picture = float2(depth_size);
    float2 across = (float2(texel) + 0.5) / float2(size) * 2.0 - 1.0;
    return float3(across.x * half_height * picture.x / picture.y * away, -across.y * half_height * away, away);
}

// The glass's step along `step` at `centre`, which the reflection texel
// `texel` shows: to the neighbour on that axis nearer in depth among those
// that show glass on the same surface, across at the centre's own distance
// where neither does.
float3 glass_along(int2 texel, int2 step, float3 centre, uint2 size)
{
    float before_away = glass_depth(texel - step, size);
    float after_away = glass_depth(texel + step, size);
    float3 before = glass_point(texel - step, size, before_away);
    float3 after = glass_point(texel + step, size, after_away);
    bool before_on = before_away > 0.0 && abs(before_away - centre.z) <= allowed_at(centre.z);
    bool after_on = after_away > 0.0 && abs(after_away - centre.z) <= allowed_at(centre.z);
    float3 stepped = glass_point(texel + step, size, centre.z) - centre;
    if (before_on && after_on)
    {
        stepped = abs(before.z - centre.z) < abs(after.z - centre.z) ? centre - before : after - centre;
    }
    else if (before_on)
    {
        stepped = centre - before;
    }
    else if (after_on)
    {
        stepped = after - centre;
    }
    return stepped;
}

// A glass texel of the alpha layer: from the glass's own point and normal,
// where its depth is given and is glass, its stand-in `share` of the
// room's light along its reflected direction, shaded in the creases and by
// how open its ways are among the opaque surfaces around it, and the sky
// the program left kept where its way reaches the sky inside the picture
// or above it, with each asked for; elsewhere `share` of the room's light
// at its level, unshaded.
void glass(uint2 texel, uint2 size)
{
    float3 left = left_at(texel);
    int2 at = int2(texel);
    float away = glass_depth(at, size);
    if (away <= 0.0)
    {
        float3 room = sound(share * room_light());
        reflections[texel] = composed(room, seen_light(room, left, false), 1.0, 0.0);
        return;
    }
    float3 centre = glass_point(at, size, away);
    float3 along_x = glass_along(at, int2(1, 0), centre, size);
    float3 along_y = glass_along(at, int2(0, 1), centre, size);
    float3 normal = normalize(cross(along_y, along_x) + float3(0, 0, -1e-9));
    normal = dot(normal, centre) > 0.0 ? -normal : normal;
    float3 eye = normalize(centre);
    float3 mirrored = eye - 2.0 * dot(eye, normal) * normal;
    float3 stand = sound(share * room_towards(camera_basis(), mirrored));
    float3 start = centre + normal * (0.05 + 0.002 * centre.z);
    int2 under = int2((float2(at) + 0.5) * float2(depth_size) / float2(size));
    if ((mode & MODE_SHADE) != 0 && (mode & MODE_HELD) == 0)
    {
        stand *= openness(under, centre, normal, texel_noise(under));
    }
    bool reaches = false;
    if ((mode & MODE_SKY) != 0)
    {
        reaches = sky_inside(start, mirrored)
            || ((mode & MODE_ABOVE) != 0 && sky_above(start, mirrored));
    }
    float3 seen = seen_light(stand, left, reaches);
    float open = 1.0;
    float3 brought = 0.0;
    if ((mode & MODE_SHADE) != 0)
    {
        open = visibility(start, normal, mirrored, float2x3(spec_blocked * stand, seen), brought);
    }
    reflections[texel] = composed(stand, seen, open, brought);
}

// One thread a texel of the reflections, half the picture's size. Without
// the room's light, the estimate as before. With it, an opaque surface's
// texel takes `share` of the room's light along its reflected direction,
// as the memory holds it by direction, so it does not change as the view
// turns; the alpha layer's texel the same from the glass's own point. The
// texel stands for the nearest surface among the depth's texels it covers,
// up to three each way; where they all show the sky it is left, as the sky
// reflects nothing, and where no point of the grid shows its surface it
// gets no light of others.
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 1)]
void fill_reflections(uint3 texel : SV_DispatchThreadID)
{
    uint2 size;
    reflections.GetDimensions(size.x, size.y);
    if (any(texel.xy >= size))
    {
        return;
    }
    if ((mode & MODE_ROOM) == 0 && (mode & (MODE_SKY | MODE_SHADE)) == 0)
    {
        estimated(texel.xy, size);
    }
    else if ((mode & MODE_ALPHA) != 0 && (mode & MODE_ROOM) != 0)
    {
        glass(texel.xy, size);
    }
    else if ((mode & MODE_ALPHA) != 0)
    {
        estimated(texel.xy, size);
    }
    else
    {
        opaque(texel.xy, size);
    }
}
#endif

#ifdef LIFT_PASS
RWTexture2D<uint> diffuse : register(u0);

// R9G9B9E5 as a 32-bit integer: nine bits of each mantissa and a shared
// exponent with a bias of 15.
float3 decode_shared(uint packed)
{
    uint3 mantissa = uint3(packed, packed >> 9, packed >> 18) & 511;
    return float3(mantissa) * exp2(float(packed >> 27) - 24.0);
}

uint encode_shared(float3 light)
{
    light = clamp(light, 0.0, 65408.0);
    float top = max(light.r, max(light.g, light.b));
    int exponent = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - exponent));
    if (top * scale >= 511.5)
    {
        exponent = min(exponent + 1, 31);
        scale = exp2(float(24 - exponent));
    }
    uint3 mantissa = min(uint3(light * scale + 0.5), 511u);
    return mantissa.r | (mantissa.g << 9) | (mantissa.b << 18) | (uint(exponent) << 27);
}

// What the program left that can stand: finite, not below zero, and not
// the magenta or blue-violet the probes' memory holds, green far under red
// and blue, or blue far over green and above red; daylight keeps green
// above 0.4 of blue and sunsets keep blue low, so neither is touched.
float3 trusted(float3 left)
{
    if (any(isnan(left)) || any(isinf(left)) || any(left < 0.0))
    {
        return 0.0;
    }
    if (left.g < 0.5 * min(left.r, left.b) && max(left.r, left.b) > 0.02)
    {
        return 0.0;
    }
    if (left.b > 2.5 * left.g && left.b > left.r && left.b > 0.02)
    {
        return 0.0;
    }
    return left;
}

// With `own_only`, at the places the next sampling reads, the share of the
// light there that was the game's own.
void mark_own(int2 texel, float3 left, float3 now)
{
    float2 picture = float2(depth_size);
    float2 in_tiles = (float2(texel) + 0.5) / picture * float2(TILES_X, TILES_Y);
    uint2 tile = min(uint2(in_tiles), uint2(TILES_X - 1, TILES_Y - 1));
    uint2 place = min(uint2((in_tiles - float2(tile)) * 5.0), uint2(4, 4));
    uint2 read_at = uint2((float2(tile) + (float2(place) + 0.5) / 5.0) * picture / float2(TILES_X, TILES_Y));
    if (all(read_at == uint2(texel)))
    {
        float own = dot(left, LUMINANCE) / max(dot(now, LUMINANCE), 1e-6);
        tiles[OWN_BASE + (tile.y * TILES_X + tile.x) * 25 + place.y * 5 + place.x] = float4(own, 1.0, 0.0, 0.0);
    }
}

// One thread a texel of the diffuse light: with `even_level`, that level
// shaded in creases; else `share` of the light around along the normal,
// shaded, which what the program left may pass only up to `ceiling` times,
// so blocks of stale memory and the sky's light under a roof do not stand.
// With the settled hold asked for, the light around is scaled by the level
// the grid's points around keep settled over the level they gather this
// frame, so a light flashing, entering or leaving near a place moves
// neither what is added there nor what is held by much from one frame to
// the next.
// Where covered places are asked for, under a ceiling what the program
// left, the sky's light its rays all finding nothing, is cut outright to
// the share of the sky the texel's surface sees from under it, the steady
// one where that is asked for, as rays would meet the ceiling, however
// bright the estimate. Either way `floor_level` of the same warm white, shaded in
// the same creases, is added under it, so no place is left black; with no
// share the floor alone lifts what the program left, and nothing is held.
// A texel of the sky is left as it is, and one no point of the grid shows
// the surface of, a thin part or a far rim before the sky or a far wall,
// gets no light of others and keeps what the program left, held by nothing;
// with thin parts asked for, such a texel takes the points further around
// it as `around_far` finds them, and keeps what the program left only
// before the sky or a wall far past it. With open places asked for, what
// the program left is held under the estimate only in the share of the
// texel's points a ceiling stands over, and stands whole in the open, where
// the game's own light is the sky's and no rays would meet a roof.
// The texel's noise turns the creases' spiral and, unless the smooth read
// is asked for, moves where the grid is read by up to a quarter of a point
// each way, so neither leaves one pattern fixed on the screen. With the
// game's cones asked for there are no creases: the game's final gather
// shades the lifted light in its own screen-space cones after this pass.
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 1)]
void lift_diffuse(uint3 texel : SV_DispatchThreadID)
{
    if (any(texel.xy >= depth_size))
    {
        return;
    }
    int2 at = int2(texel.xy);
    if (on_sky(stored_at(at)))
    {
        return;
    }
    float3 centre = view_point(at);
    float3 normal = facing_normal(at, centre);
    float turn = texel_noise(at);
    float open = (mode & MODE_CONES) != 0 ? 1.0 : openness(at, centre, normal, turn);
    float3 below = float3(1.0, 0.98, 0.94) * floor_level * open;
    if (even_level > 0.0)
    {
        diffuse[at] = encode_shared(float3(1.0, 0.98, 0.94) * even_level * open + below);
        return;
    }
    float3 left = trusted(decode_shared(diffuse[at]));
    float3 found = 0.0;
    if (share > 0.0)
    {
        float2 picture = float2(depth_size);
        float2 place = (float2(at) + 0.5) / picture * float2(GRID_X, GRID_Y) - 0.5;
        float2 shifted = (mode & MODE_SMOOTH) != 0 ? place : place + (turn - 0.5) * 0.5;
        Around sum = around(shifted, centre, normal);
        if (sum.weight <= 0.0 && (mode & MODE_THIN) != 0)
        {
            sum = around_far(place, centre, normal);
        }
        if (sum.weight > 0.0)
        {
            float scale = 1.0;
            if ((mode & MODE_HOLD_SETTLE) != 0)
            {
                scale = sum.settled / max(dot(float3(sum.red.w, sum.green.w, sum.blue.w), LUMINANCE), 1e-6);
            }
            found = towards(sum, normal, 1.2, 0.2, 2.5, scale) * share * open;
            if (any(isnan(found)) || any(isinf(found)) || any(found < 0.0))
            {
                found = 0.0;
            }
            float top = max(dot(found, LUMINANCE) * ceiling, 1e-6);
            float held = min(1.0, top / max(dot(left, LUMINANCE), 1e-6));
            float open_keep = (mode & MODE_OPEN) != 0 ? 1.0 : held;
            float covered_keep = (mode & MODE_COVER) != 0 && sum.cover > 0.0 ? saturate(sum.sky / sum.cover) : held;
            left *= lerp(open_keep, covered_keep, saturate(sum.cover / sum.weight));
        }
    }
    float3 now = max(left, found + below);
    diffuse[at] = encode_shared(now);
    if (own_only > 0.0)
    {
        mark_own(at, left, now);
    }
}
#endif
