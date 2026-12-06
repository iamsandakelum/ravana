// The fill light's passes. Each is compiled alone, with the define that
// names it, and all of them share one root signature: thirteen constants,
// the tiles and the grid as root views, the image the followed program
// wrote and the picture's depth as tables of one view.
//
// The tiles, 64 by 36 over the picture: from 0 the light each sends out,
// at TILE_COUNT the slow mean of all of them, from PLACES the point each
// tile's centre shows with its squared distance, and from OWN_BASE, 25 to
// a tile, how much of the light at each place the sampling reads was the
// game's own, with whether the lift wrote it.
//
// The grid, 160 by 90 points: three float4 a point, red, green and blue,
// each the light around the point by direction less its mean's part, then
// the mean.
//
// Depth is reversed and infinite: a point's distance is the near plane
// over its depth, no further than FAR_AWAY metres.

#define TILES_X 64
#define TILES_Y 36
#define TILE_COUNT (TILES_X * TILES_Y)
#define PLACES (TILE_COUNT + 1)
#define OWN_BASE (2 * TILE_COUNT + 1)
#define GRID_X 160
#define GRID_Y 90
#define FAR_AWAY 1000.0
#define CREASE_POINTS 12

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

// The point a depth texel shows, in metres from the eye, x right, y up and
// z away; the depth is read at the nearest texel inside the picture.
float3 view_point(int2 texel)
{
    float2 picture = float2(depth_size);
    int2 inside = clamp(texel, int2(0, 0), int2(depth_size) - 1);
    float stored = depth.Load(int3(inside, 0));
    float away = min(near_plane / max(stored, 1e-7), FAR_AWAY);
    float2 across = (float2(texel) + 0.5) / picture * 2.0 - 1.0;
    return float3(across.x * half_height * picture.x / picture.y * away, -across.y * half_height * away, away);
}

// The normal of the surface a texel shows at `centre`, from the neighbour
// nearer in depth on each axis, turned towards the eye.
float3 facing_normal(int2 texel, float3 centre)
{
    float3 left = view_point(texel + int2(-1, 0));
    float3 right = view_point(texel + int2(1, 0));
    float3 above = view_point(texel + int2(0, -1));
    float3 below = view_point(texel + int2(0, 1));
    float3 along_x = abs(left.z - centre.z) < abs(right.z - centre.z) ? centre - left : right - centre;
    float3 along_y = abs(above.z - centre.z) < abs(below.z - centre.z) ? centre - above : below - centre;
    float3 normal = normalize(cross(along_y, along_x) + float3(0, 0, -1e-9));
    return dot(normal, centre) > 0.0 ? -normal : normal;
}

// The grid's four points around `at`, in grid units: their float4 summed,
// each weighted by how near it lies and by how close its depth comes to
// `away`, with the weights' sum.
struct Around
{
    float4 red;
    float4 green;
    float4 blue;
    float weight;
};

Around around(float2 at, float away)
{
    Around sum = (Around)0;
    int2 corner = int2(floor(at));
    float2 part = at - float2(corner);
    float2 picture = float2(depth_size);
    for (int k = 0; k < 4; k++)
    {
        int2 offset = int2(k & 1, k >> 1);
        int2 node = clamp(corner + offset, int2(0, 0), int2(GRID_X, GRID_Y) - 1);
        float there = view_point(int2((float2(node) + 0.5) * picture / float2(GRID_X, GRID_Y))).z;
        float2 closeness = float2(offset.x == 1 ? part.x : 1 - part.x, offset.y == 1 ? part.y : 1 - part.y);
        float weight = (closeness.x * closeness.y + 1e-3) / (0.02 + abs(there - away) / away);
        uint first = (node.y * GRID_X + node.x) * 3;
        sum.red += weight * grid[first];
        sum.green += weight * grid[first + 1];
        sum.blue += weight * grid[first + 2];
        sum.weight += weight;
    }
    return sum;
}

// The light `sum` holds towards `direction`: its mean and `lean` times its
// first moment along the direction, held between `least` and `most` times
// the mean, then a fifth of the way to the slow mean of the tiles.
float3 towards(Around sum, float3 direction, float lean, float least, float most)
{
    float3 mean = float3(sum.red.w, sum.green.w, sum.blue.w) / sum.weight;
    float3 moment = float3(dot(sum.red.xyz, direction), dot(sum.green.xyz, direction), dot(sum.blue.xyz, direction));
    float3 light = clamp(mean + lean * moment / sum.weight, least * mean, most * mean);
    return lerp(light, tiles[TILE_COUNT].rgb, 0.2);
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
// One thread: the mean of every tile, which the slow mean follows by
// `settle_rate` a frame, or takes whole the first time.
[RootSignature(SIGNATURE)]
[numthreads(1, 1, 1)]
void settle_mean()
{
    float3 total = 0;
    for (uint index = 0; index < TILE_COUNT; index++)
    {
        total += tiles[index].rgb;
    }
    float4 kept = tiles[TILE_COUNT];
    float3 now = total / TILE_COUNT;
    tiles[TILE_COUNT] = float4(kept.a > 0.0 ? lerp(kept.rgb, now, settle_rate) : now, 1.0);
}
#endif

#ifdef LOCATE_PASS
// One thread a tile: the point its centre shows.
[RootSignature(SIGNATURE)]
[numthreads(8, 4, 1)]
void locate_tiles(uint3 tile : SV_DispatchThreadID)
{
    float3 shown = view_point(int2((float2(tile.xy) + 0.5) * float2(depth_size) / float2(TILES_X, TILES_Y)));
    tiles[PLACES + tile.y * TILES_X + tile.x] = float4(shown, shown.z * shown.z);
}
#endif

#ifdef SPREAD_PASS
// One thread a grid point: every tile's light, weighted by its squared
// distance from the eye over its squared distance from the point,
// softened by a reach that grows with depth.
[RootSignature(SIGNATURE)]
[numthreads(8, 2, 1)]
void spread_grid(uint3 node : SV_DispatchThreadID)
{
    float3 here = view_point(int2((float2(node.xy) + 0.5) * float2(depth_size) / float2(GRID_X, GRID_Y)));
    float soft = 0.25 + 0.0025 * here.z * here.z;
    float weights = 0;
    float3 heading = 0, light = 0, red = 0, green = 0, blue = 0;
    for (uint index = 0; index < TILE_COUNT; index++)
    {
        float4 tile = tiles[PLACES + index];
        float3 sent = tiles[index].rgb;
        float3 apart = tile.xyz - here;
        float squared = dot(apart, apart);
        float weight = tile.w / (squared + soft);
        float3 toward = apart / sqrt(squared + 0.25 * soft);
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
    uint first = (node.y * GRID_X + node.x) * 3;
    grid[first] = float4(red / weights - light.r * heading, light.r);
    grid[first + 1] = float4(green / weights - light.g * heading, light.g);
    grid[first + 2] = float4(blue / weights - light.b * heading, light.b);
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
    uint first = (node.y * GRID_X + node.x) * 3;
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
// made no brighter than that, `even_level` kept. The sky reflects nothing.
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
    int2 at = int2((float2(texel.xy) + 0.5) * picture / float2(size));
    float3 centre = view_point(at);
    if (centre.z >= FAR_AWAY - 1.0)
    {
        return;
    }
    float3 normal = facing_normal(at, centre);
    float3 eye = normalize(centre);
    float3 mirrored = eye - 2.0 * dot(eye, normal) * normal;
    Around sum = around((float2(at) + 0.5) / picture * float2(GRID_X, GRID_Y) - 0.5, centre.z);
    float3 found = towards(sum, mirrored, 2.0, 0.1, 3.0) * share;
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

// How open the surface at `texel` is: 1, less for each of twelve points
// spread over a disc of `crease_reach` metres around it, turned by `noise`,
// that stands out above its plane; 1 where the disc covers under one and a
// half texels, past 400 metres or with no strength.
float openness(int2 texel, float3 centre, float3 normal, float noise)
{
    float reach = min(crease_reach * float(depth_size.y) / (2.0 * half_height * centre.z), 128.0);
    if (!(crease_strength > 0.0 && reach >= 1.5 && centre.z < 400.0))
    {
        return 1.0;
    }
    float standing = 0.0;
    for (int i = 0; i < CREASE_POINTS; i++)
    {
        float angle = i * 2.399963 + noise * 6.2831853;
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
// so the sky's light stays outdoors and blocks of stale memory do not.
// Either way `floor_level` of the same warm white, shaded in the same
// creases, is added under it, so no place is left black; with no share
// the floor alone lifts what the program left, and nothing is held.
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 1)]
void lift_diffuse(uint3 texel : SV_DispatchThreadID)
{
    if (any(texel.xy >= depth_size))
    {
        return;
    }
    int2 at = int2(texel.xy);
    float3 centre = view_point(at);
    float3 normal = facing_normal(at, centre);
    float noise = frac(52.9829189 * frac(dot(float2(at), float2(0.06711056, 0.00583715))));
    float open = openness(at, centre, normal, noise);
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
        Around sum = around((float2(at) + 0.5) / picture * float2(GRID_X, GRID_Y) - 0.5 + (noise - 0.5) * 0.5, centre.z);
        found = towards(sum, normal, 1.2, 0.2, 2.5) * share * open;
        if (any(isnan(found)) || any(isinf(found)) || any(found < 0.0))
        {
            found = 0.0;
        }
        float top = max(dot(found, LUMINANCE) * ceiling, 1e-6);
        left *= min(1.0, top / max(dot(left, LUMINANCE), 1e-6));
    }
    float3 now = max(left, found + below);
    diffuse[at] = encode_shared(now);
    if (own_only > 0.0)
    {
        mark_own(at, left, now);
    }
}
#endif
