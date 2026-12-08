// The fill light's passes. Each is compiled alone, with the define that
// names it, and all of them share one root signature: thirteen constants,
// the tiles and the grid as root views, the image the followed program
// wrote and the picture's depth as tables of one view.
//
// The tiles, 64 by 36 over the picture: from 0 the light each sends out,
// at TILE_COUNT the slow mean of all of them, from PLACES the point each
// tile's centre shows with its squared distance, negative where the centre
// shows the sky, from OWN_BASE, 25 to a tile, how much of the light at each
// place the sampling reads was the game's own, with whether the lift wrote
// it, at SURFACES_MEAN the slow mean of the tiles that show surfaces, and
// from TURNED the normal of the surface each tile's centre shows over how
// far it faces the eye, down to SEEN_LEAST, with the inverse of that.
//
// The grid, 160 by 90 points: four float4 a point, red, green and blue,
// each the light around the point by direction less its mean's part, then
// the mean, and the share of the sky the surface the point shows sees.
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
// does, and passes behind no surface on the way; the share of such ways
// over a surface is the share of the sky it sees, the part of the game's
// own light, its rays all finding nothing, that stands.

#define TILES_X 64
#define TILES_Y 36
#define TILE_COUNT (TILES_X * TILES_Y)
#define PLACES (TILE_COUNT + 1)
#define OWN_BASE (2 * TILE_COUNT + 1)
#define SURFACES_MEAN (OWN_BASE + 25 * TILE_COUNT)
#define TURNED (SURFACES_MEAN + 1)
#define GRID_X 160
#define GRID_Y 90
#define GRID_STRIDE 4
#define MARCH_STEPS 16
#define MARCH_FIRST 0.25
#define MARCH_GROWTH 1.6
#define SKY_WAYS 8
#define FAR_AWAY 1000.0
#define CREASE_POINTS 12
#define SAME_SURFACE_METRES 3.0
#define SAME_SURFACE_SHARE 0.05
#define FACING_LEAST 0.1
#define FACING_MOST 4.0
#define SEEN_LEAST 0.25

#define SIGNATURE "RootConstants(num32BitConstants = 13, b0), UAV(u1), UAV(u2), DescriptorTable(UAV(u0, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE)), DescriptorTable(SRV(t0, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE))"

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
};

Texture2D<float> depth : register(t0);
RWStructuredBuffer<float4> tiles : register(u1);
RWStructuredBuffer<float4> grid : register(u2);

static const float3 LUMINANCE = float3(0.2126, 0.7152, 0.0722);

// The depth stored at `texel`, read at the nearest texel inside the
// picture.
float stored_at(int2 texel)
{
    int2 inside = clamp(texel, int2(0, 0), int2(depth_size) - 1);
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
// surface at `centre` facing `normal`: their float4 summed, and the shares
// of the sky they see, each weighted by how near it lies and by how little
// its point stands off that surface, with the weights' sum. A point on the
// sky counts for nothing, nor one standing off the surface by
// SAME_SURFACE_METRES or SAME_SURFACE_SHARE of the distance, the more of the
// two: so a thin part before the sky or a far wall takes none of their
// light, its sum's weight 0.
struct Around
{
    float4 red;
    float4 green;
    float4 blue;
    float sky;
    float weight;
};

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
        float weight = (closeness.x * closeness.y + 1e-3) * same * same;
        uint first = (node.y * GRID_X + node.x) * GRID_STRIDE;
        sum.red += weight * grid[first];
        sum.green += weight * grid[first + 1];
        sum.blue += weight * grid[first + 2];
        sum.sky += weight * grid[first + 3].x;
        sum.weight += weight;
    }
    return sum;
}

// The light `sum` holds towards `direction`: its mean and `lean` times its
// first moment along the direction, held between `least` and `most` times
// the mean, then a fifth of the way to the slow mean of the tiles that show
// surfaces.
float3 towards(Around sum, float3 direction, float lean, float least, float most)
{
    float3 mean = float3(sum.red.w, sum.green.w, sum.blue.w) / sum.weight;
    float3 moment = float3(dot(sum.red.xyz, direction), dot(sum.green.xyz, direction), dot(sum.blue.xyz, direction));
    float3 light = clamp(mean + lean * moment / sum.weight, least * mean, most * mean);
    return lerp(light, tiles[SURFACES_MEAN].rgb, 0.2);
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

// Whether the way from `start` along `direction`, both in metres from the
// eye, reaches the sky the picture shows: it leads away from the eye, the
// picture shows the sky where it heads, as `sky_at` reads it, and at
// MARCH_STEPS distances along it, from MARCH_FIRST metres each MARCH_GROWTH
// times the last, it passes behind no surface by no more than a surface may
// be deep, until it leaves the picture, through its top over the sky or
// through a side as its heading says. A way toward the eye heads for what
// lies behind it, which the picture does not show, and is held, as is one
// heading for a surface or off the picture's sides or bottom below its top.
bool reaches_sky(float3 start, float3 direction)
{
    if (direction.z <= 0.0 || !sky_at(seen_at(direction)))
    {
        return false;
    }
    float2 picture = float2(depth_size);
    float travelled = MARCH_FIRST;
    for (int i = 0; i < MARCH_STEPS; i++)
    {
        float3 ahead = start + direction * travelled;
        travelled *= MARCH_GROWTH;
        float2 at = seen_at(ahead);
        if (at.y < 0.0)
        {
            return sky_at(at);
        }
        if (at.x < 0.0 || at.x >= picture.x || at.y >= picture.y)
        {
            return true;
        }
        float stored = stored_at(int2(at));
        float surface = near_plane / max(stored, 1e-7);
        if (!on_sky(stored) && ahead.z > surface && ahead.z - surface <= allowed_at(surface))
        {
            return false;
        }
    }
    return true;
}

// The share of the sky the surface at `centre` facing `normal` sees: of
// SKY_WAYS ways spread over its side, as many near the normal as light
// comes from there, those that reach the sky. A way toward the eye is
// taken as its like away from it, at the same height, where that still
// leaves the surface, as ground sees the sky behind the eye as it sees it
// before it; else it is held.
float sky_seen(float3 centre, float3 normal)
{
    float3 side = normalize(cross(normal, abs(normal.y) < 0.9 ? float3(0, 1, 0) : float3(1, 0, 0)));
    float3 other = cross(normal, side);
    float3 start = centre + normal * (0.05 + 0.002 * centre.z);
    float reached = 0.0;
    for (int i = 0; i < SKY_WAYS; i++)
    {
        float out_by = sqrt((i + 0.5) / SKY_WAYS);
        float angle = i * 2.399963;
        float3 way = (side * cos(angle) + other * sin(angle)) * out_by + normal * sqrt(1.0 - out_by * out_by);
        float3 away = float3(way.xy, abs(way.z));
        reached += reaches_sky(start, dot(away, normal) > 0.0 ? away : way) ? 1.0 : 0.0;
    }
    return reached / SKY_WAYS;
}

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

#ifdef SPREAD_PASS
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

// One thread a grid point: every tile's light, weighted by its squared
// distance from the eye over its squared distance from the point,
// softened by a reach that grows with depth, and for a point on a surface
// by how much more or less of its surroundings the tile covers seen from
// it. A tile of the sky lights a point on a surface from its direction, no
// more than it lights the eye: near the far clamp the sky's tiles and a
// far surface's points would otherwise lie side by side. Then the share of
// the sky the surface the point shows sees, whole for a point on the sky.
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
        float4 tile = tiles[PLACES + index];
        float3 sent = tiles[index].rgb;
        float3 apart = tile.xyz - here;
        float squared = dot(apart, apart);
        float weight = abs(tile.w) / (squared + soft);
        float3 toward = apart / sqrt(squared + 0.25 * soft);
        if (tile.w < 0.0 && !here_sky)
        {
            weight = min(weight, 1.0);
            toward = normalize(tile.xyz + float3(0, 0, 1e-6));
        }
        else if (!here_sky)
        {
            weight *= facing(tiles[TURNED + index], toward);
        }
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
    float sky = here_sky ? 1.0 : sky_seen(here, facing_normal(shown, here));
    grid[first + 3] = float4(sky, 0.0, 0.0, 0.0);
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

#ifdef REFLECT_PASS
RWTexture2D<float3> reflections : register(u0);

// One thread a texel of the reflections, half the picture's size: `share`
// of the light around taken along the reflected direction, as the lift
// takes it along the normal, and of the sky's light the program left,
// made no brighter than that, `even_level` kept. The texel stands for the
// nearest surface among the depth's texels it covers, up to three each
// way; where they all show the sky it is left, as the sky reflects
// nothing, and where no point of the grid shows its surface it gets no
// light of others.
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
    float2 picture = float2(depth_size);
    float2 scale = picture / float2(size);
    int2 first = int2(float2(texel.xy) * scale);
    int2 last = max(int2(ceil((float2(texel.xy) + 1.0) * scale)) - 1, first);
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
    if (at.x < 0)
    {
        return;
    }
    float3 centre = view_point(at);
    float3 normal = facing_normal(at, centre);
    float3 eye = normalize(centre);
    float3 mirrored = eye - 2.0 * dot(eye, normal) * normal;
    Around sum = around((float2(at) + 0.5) / picture * float2(GRID_X, GRID_Y) - 0.5, centre, normal);
    float3 found = sum.weight > 0.0 ? towards(sum, mirrored, 2.0, 0.1, 3.0) * share : 0.0;
    found = any(isnan(found)) || any(isinf(found)) ? 0.0 : max(found, 0.0);
    float3 sky = reflections[texel.xy];
    sky = any(isnan(sky)) || any(isinf(sky)) ? 0.0 : max(sky, 0.0);
    sky *= min(1.0, dot(found, LUMINANCE) / max(dot(sky, LUMINANCE), 1e-6));
    reflections[texel.xy] = lerp(found, sky, even_level);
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
// so blocks of stale memory and the sky's light under a roof do not stand,
// though never below the share of the sky the texel's surface sees, so
// open ground keeps the game's own light under the sky however dark its
// surroundings. Either way `floor_level` of the same warm white, shaded in
// the same creases, is added under it, so no place is left black; with no
// share the floor alone lifts what the program left, and nothing is held.
// A texel of the sky is left as it is, and one no point of the grid shows
// the surface of, a thin part or a far rim before the sky or a far wall,
// gets no light of others and keeps what the program left, held by nothing.
// The texel's noise turns the creases' spiral and moves where the grid is
// read by up to a quarter of a point each way, so neither leaves one
// pattern fixed on the screen.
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
    float open = openness(at, centre, normal, turn);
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
        float2 shifted = (float2(at) + 0.5) / picture * float2(GRID_X, GRID_Y) - 0.5 + (turn - 0.5) * 0.5;
        Around sum = around(shifted, centre, normal);
        if (sum.weight > 0.0)
        {
            found = towards(sum, normal, 1.2, 0.2, 2.5) * share * open;
            if (any(isnan(found)) || any(isinf(found)) || any(found < 0.0))
            {
                found = 0.0;
            }
            float top = max(dot(found, LUMINANCE) * ceiling, 1e-6);
            float held = min(1.0, top / max(dot(left, LUMINANCE), 1e-6));
            left *= max(held, saturate(sum.sky / sum.weight));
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
