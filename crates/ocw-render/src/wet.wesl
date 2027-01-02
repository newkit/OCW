// Wet surfaces (spec 14 Phase 9, S4 *Wet surfaces*; realism plan L10a): what a wet
// road, verge or roof mirrors of the ambient light. `wet` in Rust is the
// CPU twin (the same constants and formulas, tested over the angles).
//
// Without an environment map Bevy's ambient light is one uniform
// brightness, and its specular part stands in for the reflected sky. Under
// clouds the ambient light the scene is exposed for is several times
// brighter than the sky that is drawn, and a wet road (roughness 0.2)
// mirrors more than half of it at a flat angle: it turned nearly white.
// So the wet film mirrors the ambient light only up to the brightness of
// the sky at the horizon (the fog's colour, already as displayed), and the
// light it mirrors does not reach the ground under it. Lamps and the sun
// (direct light) keep their full reflection. L10 puts the environment map
// here.

import bevy_pbr::render::{
    pbr_types::PbrInput,
    pbr_ambient,
    pbr_functions::{calculate_diffuse_color, calculate_F0},
    pbr_lighting::{EnvBRDFApprox, F_AB},
    mesh_view_bindings::{fog, lights, view},
    mesh_view_types::FOG_MODE_OFF,
};
import ocw_render::terrain_shadow;

const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// At a flat angle a road mirrors the horizon, where hills, trees and houses
// stand before a part of the sky (`wet::HORIZON`).
const HORIZON: f32 = 0.85;

// The share of the ambient light a wet film mirrors (`wet::sky_share`).
fn sky_share(ambient: vec3<f32>) -> f32 {
    if fog.mode == FOG_MODE_OFF {
        return 1.0;
    }
    return min(HORIZON * dot(fog.base_color.rgb, LUMA) / max(dot(ambient, LUMA), 1e-6), 1.0);
}

// `terrain_shadow::lit` for a surface with the share `film` (0 … 1) of a
// water film on it; at 0 it is `lit` itself.
fn lit(pbr: PbrInput, film: f32) -> vec4<f32> {
    return lit_bare(pbr, film, 1.0);
}

// The same for a surface with a shade in its colour (`bare`:
// `terrain_shadow::ambient`).
fn lit_bare(pbr: PbrInput, film: f32, bare: f32) -> vec4<f32> {
    return lit_surface(pbr, film, bare, false);
}

// Walls and roofs receive the same indirect light as the riders.
// Use it both on the dry surface and for the film's reflection.
fn lit_building(pbr: PbrInput, film: f32) -> vec4<f32> {
    return lit_surface(pbr, film, 1.0, true);
}

fn lit_surface(pbr: PbrInput, film: f32, bare: f32, building: bool) -> vec4<f32> {
    // The ambient light at the surface, here and in what the film changes
    // of it.
    let p = pbr.world_position.xyz;
    let sun = terrain_shadow::terrain_sun(p);
    var light = terrain_shadow::ambient(p, normalize(pbr.world_normal), pbr.N, sun, bare);
    if building {
        light = pbr_ambient::adapted_bounce(light);
    }
    let c = terrain_shadow::lit_in_sun(pbr, sun, light);
    // `wet.reflection ambient`: Bevy's own ambient light (comparisons).
    let mode = terrain_shadow::wet_mode();
    if film <= 0.0 || mode == 1u {
        return c;
    }
    // The ambient light as it is added (`pbr_ambient::ambient_light`) …
    let m = pbr.material;
    let NdotV = max(dot(pbr.N, pbr.V), 0.0001);
    let F0 = calculate_F0(m.base_color.rgb, m.metallic, m.reflectance);
    let mirrored = EnvBRDFApprox(F0, F_AB(m.perceptual_roughness, NdotV))
        * saturate(dot(F0, vec3<f32>(50.0 * 0.33)));
    let diffuse_color = calculate_diffuse_color(
        m.base_color.rgb, m.metallic, m.specular_transmission, m.diffuse_transmission);
    let diffuse = pbr_ambient::matt(diffuse_color, NdotV);
    let ambient = view.exposure * lights.ambient_color.rgb;
    // … and as the film gives it (`wet::film_ambient` less Bevy's).
    var share = sky_share(ambient);
    if mode == 2u {
        share = 0.0;
    }
    let change = mirrored * (share - 1.0) - diffuse * min(mirrored, vec3<f32>(1.0));
    return vec4<f32>(max(c.rgb + film * change * ambient * light * pbr.diffuse_occlusion, vec3<f32>(0.0)), c.a);
}
