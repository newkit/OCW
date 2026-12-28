// Terrain shadows (spec 4.5 *Terrain shadows*, v7.19): the shadow of the
// mountains from the height field, for every surface that is lit by the
// sun – the near and far terrain, roads, trees, houses, water, riders'
// gear, vehicles. `terrain_shadow::TerrainShadowMap` keeps the shadow line
// of the whole world (`ocw_world::terrain_shadow`) in an RG16F texture in
// world x / z: r the height (m above `params.y`) above which a point is in
// the sun, g the penumbra's half height (m). A fragment below the line
// loses the sun's direct light; above it (a crown, a roof over a shaded
// slope) it keeps it.
//
// With the sun's shadow maps on, the visibility goes into Bevy's
// `directional_shadow_factor` (it multiplies the cascades' shadow, so the
// trees and riders near the camera still cast). Without them (the
// phones, `shadows off`) the sun's direct term is taken out after the
// lighting: the same light, the same answer.

import bevy_pbr::render::{
    pbr_types::PbrInput,
    pbr_functions::{apply_pbr_lighting, calculate_diffuse_color, calculate_F0_dielectric},
    pbr_lighting as lighting,
    pbr_lighting::{LAYER_BASE, LAYER_CLEARCOAT},
    pbr_ambient,
    mesh_view_bindings as view_bindings,
    mesh_view_types,
    mesh_types::MESH_FLAGS_SHADOW_RECEIVER_BIT,
    shadows,
};
import ocw_render::world_globals::world;
@if(APP_VIEW_TEXTURE)
import ocw_render::light_grid;

@group(constants::MATERIAL_BIND_GROUP) @binding(121)
var terrain_shadow_map: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(122)
var terrain_shadow_sampler: sampler;

// `ocw_world::terrain_shadow::{MIN_SOFT_M, BIAS_M}`.
const MIN_SOFT_M: f32 = 3.0;
const BIAS_M: f32 = 3.0;

// A rigid frame (cos, sin, shift x, shift z) on a point (x, z), as
// `ocw_world::world_set::Frame::apply`.
fn frame_xz(f: vec4<f32>, p: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(f.x * p.x + f.y * p.y + f.z, -f.y * p.x + f.x * p.y + f.w);
}

// A direction (x, z) turned by a frame (`Frame::turn`).
fn turn_xz(f: vec4<f32>, d: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(f.x * d.x + f.y * d.y, -f.y * d.x + f.x * d.y);
}

// A point of the drawn metres where the world-space patterns take it.
fn pattern_xz(p: vec2<f32>) -> vec2<f32> {
    return frame_xz(world.shadow.pattern, p);
}

// A direction (x, z) into the patterns' metres, and back.
fn pattern_dir(d: vec2<f32>) -> vec2<f32> {
    return turn_xz(world.shadow.pattern, d);
}

fn pattern_back(d: vec2<f32>) -> vec2<f32> {
    let f = world.shadow.pattern;
    return vec2<f32>(f.x * d.x - f.y * d.y, f.y * d.x + f.x * d.y);
}

// The same for (x, y, z) directions: y kept.
fn pattern_dir3(d: vec3<f32>) -> vec3<f32> {
    let h = pattern_dir(d.xz);
    return vec3<f32>(h.x, d.y, h.y);
}

fn pattern_back3(d: vec3<f32>) -> vec3<f32> {
    let h = pattern_back(d.xz);
    return vec3<f32>(h.x, d.y, h.y);
}

// What wet surfaces mirror of the ambient light (`wet.wesl`,
// `wet::Reflection`): 0 up to the sky's brightness, 1 all of it (Bevy's
// own), 2 none.
fn wet_mode() -> u32 {
    return u32(world.shadow.params.w + 0.5);
}

// How much of the sun a point sees past the mountains (0 … 1).
fn terrain_sun(p: vec3<f32>) -> f32 {
    if world.shadow.params.x < 0.5 {
        return 1.0;
    }
    let uv = frame_xz(world.shadow.grid, p.xz) * world.shadow.scale.xy + world.shadow.scale.zw;
    if uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0 {
        return 1.0;
    }
    let t = textureSampleLevel(terrain_shadow_map, terrain_shadow_sampler, uv, 0.0).xy;
    let line = t.x + world.shadow.params.y;
    let soft = max(t.y, MIN_SOFT_M);
    let v = smoothstep(line - soft, line + soft, p.y + BIAS_M);
    return mix(1.0, v, world.shadow.params.z);
}

// How much of the flat ambient light a surface gets, by colour (spec 4.6.7;
// `hemisphere::Hemisphere::factor`): the sky's light from above, the
// ground's from below. `sun`: what the point sees of the sun past the
// mountains, so the ground's sunlight ends in their shadow.
const OWN_SHADE: f32 = 0.6;

fn sky_light(n: vec3<f32>, sun: f32) -> vec3<f32> {
    // Something that faces down shades the ground under it.
    let own_shade = 1.0 - OWN_SHADE * clamp(-n.y, 0.0, 1.0);
    let below = world.ground_light.rgb + world.ground_sun.rgb * sun * own_shade;
    return mix(below, world.sky_light.rgb, 0.5 * n.y + 0.5);
}

// The ambient light a surface at `p` gets, in shares of the flat one: the
// light grid's around the rider (`light_grid.wesl`), `sky_light` beyond it
// and everywhere without it. `surface`: how the surface lies, `n`: how it is
// lit. `bare`: one over the shade that is painted into the surface's colour
// (`ground.wesl`'s under the trees): the grid finds that shade by itself.
fn ambient(p: vec3<f32>, surface: vec3<f32>, n: vec3<f32>, sun: f32, bare: f32) -> vec3<f32> {
    var light = sky_light(n, sun);
@if(APP_VIEW_TEXTURE) {
    let grid = light_grid::at(p, surface, n);
    light = mix(light, grid.rgb * bare, grid.a);
}
    return light;
}

// The sun's direct light on this fragment without any shadow (Bevy's own
// `directional_light`, the inputs as `apply_pbr_lighting` builds them).
fn sun_direct(pbr: PbrInput) -> vec3<f32> {
    let metallic = pbr.material.metallic;
    let pr = pbr.material.perceptual_roughness;
    let base = pbr.material.base_color.rgb;
    let NdotV = max(dot(pbr.N, pbr.V), 0.0001);
    var li: lighting::LightingInput;
    li.layers[LAYER_BASE].NdotV = NdotV;
    li.layers[LAYER_BASE].N = pbr.N;
    li.layers[LAYER_BASE].R = reflect(-pbr.V, pbr.N);
    li.layers[LAYER_BASE].perceptual_roughness = pr;
    li.layers[LAYER_BASE].roughness = lighting::perceptualRoughnessToRoughness(pr);
    li.P = pbr.world_position.xyz;
    li.V = pbr.V;
    li.diffuse_color = calculate_diffuse_color(
        base,
        metallic,
        pbr.material.specular_transmission,
        pbr.material.diffuse_transmission
    );
    li.metallic = metallic;
    li.F0_dielectric = calculate_F0_dielectric(pbr.material.reflectance);
    li.F0_metallic = base;
    li.F_ab = lighting::F_AB(pr, NdotV);
@if(STANDARD_MATERIAL_CLEARCOAT) {
    let ccn = pbr.clearcoat_N;
    let ccpr = pbr.material.clearcoat_perceptual_roughness;
    li.layers[LAYER_CLEARCOAT].NdotV = max(dot(ccn, pbr.V), 0.0001);
    li.layers[LAYER_CLEARCOAT].N = ccn;
    li.layers[LAYER_CLEARCOAT].R = reflect(-pbr.V, ccn);
    li.layers[LAYER_CLEARCOAT].perceptual_roughness = ccpr;
    li.layers[LAYER_CLEARCOAT].roughness = lighting::perceptualRoughnessToRoughness(ccpr);
    li.clearcoat_strength = pbr.material.clearcoat;
}
@if(STANDARD_MATERIAL_ANISOTROPY) {
    li.anisotropy = pbr.anisotropy_strength;
    li.Ta = pbr.anisotropy_T;
    li.Ba = pbr.anisotropy_B;
}
    return lighting::directional_light(0u, &li, true);
}

// How much of the sun's direct light a face with the normal `surface` lets
// its relief have: none where it faces away from the sun. A normal map tips
// stones on a shaded wall towards the sun, and the shadow maps, which know
// only the flat wall, do not stop it: white dots. (Twin:
// `relief::faces_sun`.)
const FACES_SUN: f32 = 0.06;

fn faces_sun(surface: vec3<f32>) -> f32 {
    if view_bindings::lights.n_directional_lights == 0u {
        return 1.0;
    }
    let to_sun = view_bindings::lights.directional_lights[0].direction_to_light;
    return smoothstep(0.0, FACES_SUN, dot(surface, to_sun));
}

// The last part of the cascades' reach over which their shadow fades out
// (a share of the last cascade's far bound): the trees' and riders'
// shadows end softly, not at a line across the ground.
const CASCADE_FADE: f32 = 0.2;

// How far the fragment is into the cascades' fade-out (0 inside, 1 at and
// beyond their end; 1 without cascades).
fn cascade_fade(p: vec4<f32>) -> f32 {
    let light = &view_bindings::lights.directional_lights[0];
    let n = (*light).num_cascades;
    if n == 0u {
        return 1.0;
    }
    let view_z = dot(vec4<f32>(
        view_bindings::view.view_from_world[0].z,
        view_bindings::view.view_from_world[1].z,
        view_bindings::view.view_from_world[2].z,
        view_bindings::view.view_from_world[3].z
    ), p);
    let far = (*light).cascades[n - 1u].far_bound;
    return smoothstep((1.0 - CASCADE_FADE) * far, far, -view_z);
}

// `apply_pbr_lighting` with the terrain's shadow on the sun (the one
// directional light, `sky::Sun`). Inside the cascades the terrain's
// visibility multiplies their shadow; in their last 20 % the cascades'
// shadow fades out (the fragment's shadow is then done here: Bevy's is
// switched off and the shaded part of the sun's direct light taken out);
// beyond them only the terrain's; without shadow maps (the phones) the
// terrain's shadow is taken out the same way.
//
// The ambient light comes from where it comes from (`ambient`).
fn lit(pbr: PbrInput) -> vec4<f32> {
    let p = pbr.world_position.xyz;
    let v = terrain_sun(p);
    return lit_in_sun(pbr, v, ambient(p, normalize(pbr.world_normal), pbr.N, v, 1.0));
}

// `lit` with `v` of the sun past the mountains and `light` of the ambient
// light (`ambient`; an argument, so the big input is copied only once).
fn lit_in_sun(pbr: PbrInput, v: f32, light: vec3<f32>) -> vec4<f32> {
    var input = pbr;
    input.diffuse_occlusion = input.diffuse_occlusion * light;
    pbr_ambient::sky_light_is_in();
    let n = view_bindings::lights.n_directional_lights;
    var casts = false;
    if n > 0u {
        casts = (input.flags & MESH_FLAGS_SHADOW_RECEIVER_BIT) != 0u
            && (view_bindings::lights.directional_lights[0].flags
                & mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u;
    }
    // (Bevy takes the factor only together with its shadow maps.)
    var sun = v * input.directional_shadow_factor;
    if casts {
        let fade = cascade_fade(input.world_position);
        if fade <= 0.0 || fade >= 1.0 {
            // Bevy's own path (beyond the cascades it shadows nothing).
            input.directional_shadow_factor = input.directional_shadow_factor * v;
            return apply_pbr_lighting(input);
        }
        let view_z = dot(vec4<f32>(
            view_bindings::view.view_from_world[0].z,
            view_bindings::view.view_from_world[1].z,
            view_bindings::view.view_from_world[2].z,
            view_bindings::view.view_from_world[3].z
        ), input.world_position);
        let cascade = shadows::fetch_directional_shadow(
            0u,
            input.world_position,
            input.world_normal,
            view_z,
            input.frag_coord.xy
        );
        sun = v * mix(cascade, 1.0, fade) * input.directional_shadow_factor;
        // From here on the shadow is ours.
        input.flags = input.flags & ~MESH_FLAGS_SHADOW_RECEIVER_BIT;
    }
    var c = apply_pbr_lighting(input);
    if n > 0u && sun < 0.999 {
        let direct = view_bindings::view.exposure * sun_direct(input);
        c = vec4<f32>(max(c.rgb - (1.0 - sun) * direct, vec3<f32>(0.0)), c.a);
    }
    return c;
}
