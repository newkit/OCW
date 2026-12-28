// A tunnel's parts in daylight (`tunnel_material`): the standard PBR
// fragment shader in the world's light (`terrain_shadow`).

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::main_pass_post_lighting_processing,
};
import bevy_pbr::render::{pbr_ambient, mesh_view_bindings::lights};
import ocw_render::terrain_shadow;
import ocw_render::world_globals::world;

// Half a cell of the grid's finest level (`ocw_world::light::GridSpec::cells`).
const HALF_CELL_M: f32 = 1.0;
// `tunnel_material::LOWER_M`.
const LOWER_M: f32 = 2.0;

// `tunnel_material::VAULT_M`.
const VAULT_M: f32 = 2.5;
const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// How much a part stands in a tunnel's lamp light instead of the daylight:
// the frame of a side tunnel's mouth inside the main one. A second look from
// lower down, for the vault above the riders' space. All of it from the
// middle of the lamps' fades on (`tunnel_material::INSIDE`): a portal at the
// open end lies before them.
fn in_tunnel(p: vec3<f32>) -> f32 {
    let low = p - vec3<f32>(0.0, VAULT_M, 0.0);
    let lamps = max(pbr_ambient::in_lamp_light(p), pbr_ambient::in_lamp_light(low));
    return smoothstep(0.15, 0.5, lamps);
}

// The ambient light in there, in shares of the flat one: grey, as the walls
// round it are painted, without the blue of the sky or the green of the
// meadow outside.
fn lamp_grey() -> vec3<f32> {
    let flat_light = lights.ambient_color.rgb;
    let around = 0.5 * dot(world.sky_light.rgb + world.ground_light.rgb, LUMA);
    return around * dot(flat_light, LUMA) / max(flat_light, vec3<f32>(1e-6));
}

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    var out: FragmentOutput;
    // As `lit`, but with the light a whole cell of the light grid off the
    // surface instead of half of one: a gallery's roof is thin, and so the
    // light above it never counts, wherever the cells lie. (The gallery is
    // wider and higher than two cells.)
    let p = pbr_input.world_position.xyz;
    let lamps = in_tunnel(p);
    let sun = terrain_shadow::terrain_sun(p) * (1.0 - lamps);
    let surface = normalize(pbr_input.world_normal);
    var asks = p + HALF_CELL_M * surface;
@if(VERTEX_COLORS) {
    // The top of its wall, just under the roof, asks lower down.
    asks.y -= LOWER_M * (1.0 - in.color.a);
}
    pbr_input.material.base_color.a = 1.0;
    let light = mix(terrain_shadow::ambient(asks, surface, pbr_input.N, sun, 1.0), lamp_grey(), lamps);
    out.color = terrain_shadow::lit_in_sun(pbr_input, sun, light);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
