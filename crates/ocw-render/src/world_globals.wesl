// The world globals (spec 11.4.2 *World globals*; `world_globals::WorldGlobals`
// in Rust, field by field): the values every world material shares, in one
// uniform buffer bound by all of them. A new value costs one buffer write;
// no material changes.

// The mountains' shadow (`terrain_shadow.wesl`).
struct TerrainShadow {
    // uv = world xz * scale.xy + scale.zw (texel centres on the nodes).
    scale: vec4<f32>,
    // x: on (1) / off (0); y: the height the texture's lines count from
    // (m); z: strength (0 … 1); w: `wet.reflection` (`wet_mode`).
    params: vec4<f32>,
    // The drawn metres → the metres the shadow grid was built in (cos,
    // sin, shift x, shift z; spec 4.7.5 E3 part 2): the identity, but
    // after a rebase at a zone seam until the grid is built again.
    grid: vec4<f32>,
    // The drawn metres → the session's (as `grid`): the world-space
    // patterns (ground layers, noise, ripples) are made there, so they
    // stay where they were when the ride frame rebases.
    pattern: vec4<f32>,
}

struct World {
    shadow: TerrainShadow,
    // The weather: x wetness, y puddles, z snow cover, w wind sway.
    weather: vec4<f32>,
    // The trees: x / z wind direction, y sway amount (0-1), w snow.
    wind: vec4<f32>,
    // The water: x ripple strength (0 flat), y wind speed (m/s), z wind
    // direction (rad), w reflection strength.
    water: vec4<f32>,
    // The drawn sky (as displayed): over the hills away from the sun
    // (w: 1 on, 0 off), low below the sun (w: the x of the unit vector
    // towards it across the ground), high up (w: its z).
    sky_away: vec4<f32>,
    sky_sun: vec4<f32>,
    sky_high: vec4<f32>,
    // xyz: the rider's head; w: gap before it where the sight fade ends
    // (negative = no focus).
    focus: vec4<f32>,
    // The close level of the plants (spec 4.6.1 T2): x, y the camera
    // across the ground, z the close radius, w the shadow radius.
    close: vec4<f32>,
    // Level zero reach (0 off), altitude fade, tree range and height.
    flight: vec4<f32>,
    // The ambient light by where a surface faces (spec 4.6.7,
    // `terrain_shadow::sky_light`; rgb, shares of the flat ambient light):
    // from the sky above, from the ground below, and what the sun on the
    // ground adds to that.
    sky_light: vec4<f32>,
    ground_light: vec4<f32>,
    ground_sun: vec4<f32>,
    // The season (spec 14 Phase 9, S8; `season::terrain_uniform`):
    // 0 snow ramp a, b, grass green-up ramp a, b; 1 grass dormancy a, b,
    // dryness a, b; 2 GDD a + b·alt, CDD a + b·alt; 3 on, maize share,
    // frost lo, hi; 4-8 the cereal and maize calendars (lo, hi pairs);
    // 9 the high pastures' brown ramp a, b, the region's tree line (m).
    season: array<vec4<f32>, 10>,
    // Arrival of near terrain in flight. One byte per site of the
    // eleven by eleven grid. No per-tile material changes.
    flight_grid: vec4<f32>,
    flight_tiles: array<vec4<u32>, 8>,
    // Shared transition bands for terrain (xy) and objects (zw).
    flight_bands: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(120)
var<uniform> world: World;

// Ground materials retain the switch for a missing neighbour. A
// changing flight height costs a single uniform write for every tile.
fn near_band(b: vec2<f32>) -> vec2<f32> {
    return select(b, world.flight_bands.xy, b.x >= 0.0 && world.flight.x > 0.0);
}

// Shared with the fully loaded interior in lod_blend.rs.
const FLIGHT_WIDTH: i32 = 11;
const FLIGHT_EDGE: f32 = 0.32;

// The fraction of a tile that has arrived since it became drawable.
fn flight_tile(cell: vec2<i32>) -> f32 {
    if any(cell < vec2<i32>(0)) || any(cell >= vec2<i32>(FLIGHT_WIDTH)) {
        return 0.0;
    }
    let i = u32(cell.y * FLIGHT_WIDTH + cell.x);
    let word = world.flight_tiles[i / 16u][(i / 4u) % 4u];
    return f32((word >> ((i % 4u) * 8u)) & 255u) / 255.0;
}

// At a shared edge take the less advanced neighbour, then blend back
// to this tile over 32% of its width. The diagonal closes the corners.
// Keep the immediate ground stable at take-off and on landing.
fn flight_land(p: vec2<f32>) -> f32 {
    let grid = world.flight_grid;
    if grid.z <= 0.0 || world.flight.x <= 0.0 || world.flight.w <= 24.0 {
        return 1.0;
    }
    let q = (p - grid.xy) * grid.z;
    // Fully loaded terrain around the camera needs no grid reads.
    let delta = abs(q - vec2<f32>(0.5 * f32(FLIGHT_WIDTH)));
    if max(delta.x, delta.y) < grid.w {
        return 1.0;
    }
    let c = vec2<i32>(floor(q));
    let f = fract(q);
    // GLSL ES 3.00 has no integer vector mix for a component-wise
    // select. Form the offset in float first. At the centre the edge
    // weight is zero, so either neighbour gives the same result.
    let side = vec2<i32>(2.0 * step(vec2<f32>(0.5), f) - 1.0);
    let d = min(f, 1.0 - f);
    let edge = vec2<f32>(1.0) - smoothstep(vec2<f32>(0.0), vec2<f32>(FLIGHT_EDGE), d);
    let own = flight_tile(c);
    var across = own;
    var along = own;
    if edge.x > 0.0 {
        across = min(own, flight_tile(c + vec2<i32>(side.x, 0)));
    }
    if edge.y > 0.0 {
        along = min(own, flight_tile(c + vec2<i32>(0, side.y)));
    }
    var corner = min(across, along);
    if edge.x * edge.y > 0.0 {
        corner = min(corner, flight_tile(c + side));
    }
    let a = mix(mix(own, across, edge.x), mix(along, corner, edge.x), edge.y);
    return mix(1.0, a, smoothstep(24.0, 170.0, world.flight.w));
}

// The detailed objects finish before the terrain rises or sinks to
// the coarser surface. While riding this stays off.
fn flight_detail(d: f32) -> f32 {
    return world.flight.y * (1.0 - smoothstep(world.flight_bands.z, world.flight_bands.w, d));
}

// Looking across a valley, keep the already resident trees on the
// opposite slope. The arrival mask tapers them at the actual boundary.
// As we climb, hand the canopy over to the radial detail band. Retain
// the slant limit for quality levels that clip tree chunks in 3D.
fn flight_trees(d: f32, slant: f32) -> f32 {
    let end = world.flight.z;
    var scale = 1.0;
    if world.flight_grid.z > 0.0 {
        scale = mix(0.39, 1.0, smoothstep(180.0, 640.0, world.flight.w));
    }
    return flight_detail(d * scale) * (1.0 - smoothstep(0.68 * end, 0.94 * end, slant));
}

// The season's climatological snow at the height `y` (m), 0 … 1.
fn season_snow(y: f32) -> f32 {
    return clamp(world.season[0].x + world.season[0].y * y, 0.0, 1.0);
}
