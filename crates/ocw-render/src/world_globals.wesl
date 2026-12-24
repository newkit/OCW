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

// The light grid (`light_grid.wesl`, `light_grid::LightGridUniform`).
struct LightGrid {
    // The drawn metres → the grid's (cos, sin, shift x, shift z).
    frame: vec4<f32>,
    // rgb: one over the flat ambient light; w: how much the grid counts
    // (0: not at all).
    share: vec4<f32>,
    // rgb: the least light; w: how far off a surface it is read (cells).
    floor: vec4<f32>,
    // The probes along x, y, z; w: the levels.
    size: vec4<f32>,
    // The rider (the grid's metres), w: the layers of probes below them; the
    // levels fade out around here.
    middle: vec4<f32>,
    // Per level: the first probe's place, w: one over the probes' distance.
    first: array<vec4<f32>, 3>,
    // Per level: the first probe's texel (x, row, slice), w: the row where
    // the level begins.
    wrap: array<vec4<f32>, 3>,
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
    // The light from the probes around the rider.
    grid: LightGrid,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(120)
var<uniform> world: World;

// The season's climatological snow at the height `y` (m), 0 … 1.
fn season_snow(y: f32) -> f32 {
    return clamp(world.season[0].x + world.season[0].y * y, 0.0, 1.0);
}
