// The sky without compute shaders (spec 14 Phase 9, 9B; realism plan L1):
// the clear sky from `ocw_sky::radiance`'s table, the earth-lit band at the
// horizon, the grey behind closed clouds, the night's floor and the sun's
// disc. `sky_dome::shown_at` is the CPU twin (without the tonemapping).

import bevy_pbr::render::{
    forward_io::VertexOutput,
    mesh_view_bindings::view,
};
@if(TONEMAP_IN_SHADER) import bevy_core_pipeline::tonemapping::{tone_mapping, screen_space_dither};

struct SkyDome {
    // xyz: towards the sun, w: the sky's mean luminance (scene units).
    sun: vec4<f32>,
    // rgb: the sky under closed clouds, w: its share.
    grey: vec4<f32>,
    // rgb: far land wholly in the haze, w: its share at the horizon.
    land: vec4<f32>,
    // rgb: the haze's glow towards the sun, w: its exponent.
    glow: vec4<f32>,
    // rgb: the night sky's own light, w: unused.
    night: vec4<f32>,
    // rgb: the sun's disc, w: unused.
    disc: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0)
var<uniform> dome: SkyDome;
@group(constants::MATERIAL_BIND_GROUP) @binding(1)
var table: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2)
var table_sampler: sampler;

const PI: f32 = 3.14159265;

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let d = normalize(in.world_position.xyz - view.world_position.xyz);
    let sun = dome.sun.xyz;
    let el = asin(clamp(d.y, -1.0, 1.0));
    // Where the table has this direction (`radiance::place`).
    let round_cos = clamp(dot(d.xz, sun.xz) / max(length(d.xz) * length(sun.xz), 1e-6), -1.0, 1.0);
    let place = sqrt(vec2<f32>(acos(round_cos) / PI, clamp(el / (0.5 * PI), 0.0, 1.0)));
    let size = vec2<f32>(textureDimensions(table));
    let uv = (place * (size - 1.0) + 0.5) / size;
    var rgb = textureSampleLevel(table, table_sampler, uv, 0.0).rgb * dome.sun.w * view.exposure;
    rgb = rgb + dome.night.rgb;
    rgb = mix(rgb, dome.grey.rgb, dome.grey.w);
    // Towards the horizon the sky is seen through the haze the far land
    // stands in; below it there is only that.
    let towards = max(dot(d, sun), 0.0);
    let land = dome.land.rgb + dome.glow.rgb * pow(towards, dome.glow.w);
    let band = mix(dome.land.w * exp(-max(el, 0.0) / 0.0524), 1.0, smoothstep(0.0, 0.026, -el));
    rgb = mix(rgb, land, band);
    // The sun's disc (radius 0.267°), its edge a pixel or so soft.
    let across = length(d - sun);
    rgb = rgb + dome.disc.rgb * (1.0 - smoothstep(0.00427, 0.00505, across));
@if(TONEMAP_IN_SHADER) {
    // A view without its own tonemapping pass writes 8 bits here: mapped as
    // the land beside it, dithered so the slow gradients show no bands.
    rgb = tone_mapping(vec4<f32>(rgb, 1.0), view.color_grading).rgb;
    rgb = pow(rgb, vec3<f32>(1.0 / 2.2)) + screen_space_dither(in.position.xy);
    rgb = pow(max(rgb, vec3<f32>(0.0)), vec3<f32>(2.2));
}
    return vec4<f32>(rgb, 1.0);
}
