// Bevy 0.20.1's `bevy_pbr/render/pbr_ambient.wesl` (MIT OR Apache-2.0) with
// the hemisphere sky light (spec 4.6.7 *Riders, vehicles and everything with
// Bevy's own material*; `hemisphere` in Rust): Bevy adds the flat ambient
// light of `lights.ambient_color` to every material here, so here everything
// that does not go through `terrain_shadow::lit` – riders, bikes, vehicles,
// animals, aircraft, signs – gets the light of the sky above and the ground
// below, and around the rider the light grid's (`light_grid.wesl`: a rider
// under a bridge is as dark as the road there). The values are the world
// globals' (`hemisphere::scene_globals`), in the globals every view binds, and
// the grid's texture is the view's: no material has a binding or a pipeline
// more.

import package::render::{
    pbr_lighting::{EnvBRDFApprox, F_AB},
    mesh_view_bindings::{globals, lights},
};
@if(APP_VIEW_TEXTURE)
import ocw_render::light_grid;

// `ocw_world::terrain_shadow::{MIN_SOFT_M, BIAS_M}`.
const MIN_SOFT_M: f32 = 3.0;
const BIAS_M: f32 = 3.0;
// `terrain_shadow::WINDOW_NODES`: nodes per side.
const WINDOW_NODES: i32 = 7;

// The caller has the hemisphere light in the occlusion already.
var<private> has_sky_light: bool = false;

// Called by `terrain_shadow::lit` before Bevy's lighting: the world's own
// materials take it by themselves (their undersides shade the ground,
// `OWN_SHADE`, and wet surfaces need it too).
fn sky_light_is_in() {
    has_sky_light = true;
}

// A node of the mountains' shadow around the rider: the height above which
// a point is in the sun, and the penumbra's half height (m).
fn shadow_node(i: i32, k: i32) -> vec2<f32> {
    let n = k * WINDOW_NODES + i;
    let two = globals.scene[4 + n / 2];
    return select(two.xy, two.zw, (n & 1) == 1);
}

// How much of the sun a point sees past the mountains (0 … 1), as
// `terrain_shadow::terrain_sun`, from the nodes around the rider
// (`scene[3]`: the first one's x, z, 1 / their distance, 1 on); beyond them
// the nearest one counts.
fn sun_past_mountains(p: vec3<f32>) -> f32 {
    let w = globals.scene[3];
    if w.w < 0.5 {
        return 1.0;
    }
    let last = f32(WINDOW_NODES - 1);
    let at = clamp((p.xz - w.xy) * w.z, vec2<f32>(0.0), vec2<f32>(last));
    let i = min(vec2<i32>(at), vec2<i32>(WINDOW_NODES - 2));
    let t = at - vec2<f32>(i);
    let a = mix(shadow_node(i.x, i.y), shadow_node(i.x + 1, i.y), t.x);
    let b = mix(shadow_node(i.x, i.y + 1), shadow_node(i.x + 1, i.y + 1), t.x);
    let line = mix(a, b, t.y);
    let soft = max(line.y, MIN_SOFT_M);
    return smoothstep(line.x - soft, line.x + soft, p.y + BIAS_M);
}

// The road under the rider in `globals.scene` (`hemisphere::road::RoadBelow`):
// its light and half its width; the sun's on it and its grade; a point on its
// middle line; its direction.
const ROAD: u32 = 60u;
// `hemisphere::road::{ALONG_M, LEAST_M}`.
const ROAD_NEAR_M: f32 = 30.0;
const ROAD_FAR_M: f32 = 60.0;
const ROAD_LEAST_M: f32 = 0.05;
const ROAD_PI: f32 = 3.14159265;

// How much of the light from below is the road's (`RoadBelow::share`).
fn road_share(p: vec3<f32>, n: vec3<f32>) -> f32 {
    let half_m = globals.scene[ROAD].w;
    if half_m <= 0.0 {
        return 0.0;
    }
    let dir = globals.scene[ROAD + 3u].xy;
    let right = vec2<f32>(-dir.y, dir.x);
    let o = globals.scene[ROAD + 2u].xyz;
    let d = p.xz - o.xz;
    let along = dot(d, dir);
    let side = dot(d, right);
    let h = max(p.y - o.y - along * globals.scene[ROAD + 1u].w, ROAD_LEAST_M);
    let edge = vec2<f32>(half_m - side, half_m + side);
    let sines = edge / sqrt(edge * edge + h * h);
    let across = dot(n.xz, right);
    let ahead = dot(n.xz, dir);
    let down = 0.5 * (sines.x + sines.y);
    let facing = select(edge.yx, edge, across >= 0.0);
    let ends = max(vec2<f32>(-facing.y, facing.x), vec2<f32>(0.0));
    let cosines = h / sqrt(ends * ends + h * h);
    let beside = cosines.x - cosines.y;
    let angles = atan(edge / h);
    let ahead_of = (angles.x + angles.y) / ROAD_PI;
    let below = max(-n.y, 0.0);
    let share = down * below * below + beside * across * across + ahead_of * ahead * ahead;
    return clamp(share * (1.0 - smoothstep(ROAD_NEAR_M, ROAD_FAR_M, abs(along))), 0.0, 1.0);
}

// The lamp-lit pieces of the tunnels around the rider in `globals.scene`
// (`tunnel_lamps::vectors`): how many, then the two ends of each and how
// much the lamps count there.
const LAMPS: u32 = 43u;

// How much of a tunnel's painted lamp light is at `p` (0 … 1): there the
// grid, which does not know the lamps, does not count.
fn in_lamp_light(p: vec3<f32>) -> f32 {
    var most = 0.0;
    let n = u32(globals.scene[LAMPS].x);
    for (var i = 0u; i < n; i = i + 1u) {
        let a = globals.scene[LAMPS + 1u + 2u * i];
        let b = globals.scene[LAMPS + 2u + 2u * i];
        let along = b.xz - a.xz;
        let len = max(length(along), 1e-3);
        let s = dot(p.xz - a.xz, along) / len;
        let t = clamp(s / len, 0.0, 1.0);
        let c = mix(a, b, t);
        let side = 1.0 - smoothstep(6.5, 8.5, distance(p.xz, c.xz));
        let up = 1.0 - smoothstep(2.5, 3.5, abs(p.y - c.y - 2.5));
        let end = 1.0 - smoothstep(0.5, 1.5, abs(s - t * len));
        most = max(most, c.w * side * up * end);
    }
    return most;
}

// A meadow or canopy can colour most of the indirect light in shade.
// Adapt to a green illuminant on objects we see against it. Work on
// the light relative to the scene's ambient white, before the surface
// colour or the direct lights enter. Leave a little of the reflection.
fn adapted_bounce(light: vec3<f32>) -> vec3<f32> {
    let excess = light.g - max(light.r, light.b);
    let amount = 0.8 * saturate(excess / max(light.g * 0.08, 1e-6));
    let grey = dot(light, vec3<f32>(0.2126, 0.7152, 0.0722));
    return mix(light, vec3<f32>(grey), amount);
}

// How much of the flat ambient light a small free thing gets, by colour
// (`Hemisphere::factor_free`). Only in the ride's views: their ambient light
// has no alpha (`sky::apply_sky`); the workshop, the portraits, the globe
// and the Studio's models have an ambient light of their own and keep it.
fn sky_light(n: vec3<f32>, p: vec3<f32>) -> vec3<f32> {
    if has_sky_light || globals.scene[0].w < 0.5 || lights.ambient_color.a > 0.0 {
        return vec3<f32>(1.0);
    }
    // At full grid weight the road and mountain terms would be mixed
    // out entirely. Lamps can still reduce that weight inside a tunnel.
    var local = vec4<f32>(0.0);
@if(APP_VIEW_TEXTURE) {
    if globals.scene[0].w > 1.5 {
        let grid = light_grid::at(p, vec3<f32>(0.0), n);
        if grid.a > 0.0 {
            local = vec4<f32>(grid.rgb, grid.a * (1.0 - in_lamp_light(p)));
            if local.a >= 1.0 {
                return adapted_bounce(local.rgb);
            }
        }
    }
}
    // What is under a rider or a car is the road, not the land's mean.
    let road = road_share(p, n);
    let below = mix(globals.scene[1].rgb, globals.scene[ROAD].rgb, road)
        + mix(globals.scene[2].rgb, globals.scene[ROAD + 1u].rgb, road) * sun_past_mountains(p);
    let light = mix(below, globals.scene[0].rgb, 0.5 * n.y + 0.5);
    return adapted_bounce(mix(light, local.rgb, local.a));
}

// What a surface of the colour `diffuse_color` sends back of the ambient
// light, over that light: its colour, as Lambert's law has it and as the
// light grid and the hemisphere light count it (`wet::dry_ambient`). Bevy
// takes its table for mirrors at the full roughness for it, about 0.45 x the
// colour - 0.0024: open shade had half its light, and dark rock in it
// almost none (spec 4.6.7). Other scenes' own light (its alpha, as in
// `sky_light`) was set with that and keeps it.
fn matt(diffuse_color: vec3<f32>, NdotV: f32) -> vec3<f32> {
    if lights.ambient_color.a > 0.0 {
        return EnvBRDFApprox(diffuse_color, F_AB(1.0, NdotV));
    }
    return diffuse_color;
}

/// A precomputed `NdotV` is provided because it is computed regardless,
/// but `world_normal` and the view vector `V` are provided separately for more advanced uses.
fn ambient_light(
    world_position: vec4<f32>,
    world_normal: vec3<f32>,
    V: vec3<f32>,
    NdotV: f32,
    diffuse_color: vec3<f32>,
    specular_color: vec3<f32>,
    perceptual_roughness: f32,
    occlusion: vec3<f32>,
) -> vec3<f32> {
    let diffuse_ambient = matt(diffuse_color, NdotV);
    let specular_ambient = EnvBRDFApprox(specular_color, F_AB(perceptual_roughness, NdotV));

    // No real world material has specular values under 0.02, so we use this range as a
    // "pre-baked specular occlusion" that extinguishes the fresnel term, for artistic control.
    // See: https://google.github.io/filament/Filament.md.html#specularocclusion
    let specular_occlusion = saturate(dot(specular_color, vec3(50.0 * 0.33)));

    let light = lights.ambient_color.rgb * sky_light(world_normal, world_position.xyz);
    return (diffuse_ambient + specular_ambient * specular_occlusion) * light * occlusion;
}
