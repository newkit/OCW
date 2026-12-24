// A tunnel's parts in daylight (`tunnel_material`): the standard PBR
// fragment shader in the world's light (`terrain_shadow`).

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::main_pass_post_lighting_processing,
};
import ocw_render::terrain_shadow;

// Half a cell of the grid's finest level (`ocw_world::light::GridSpec::cells`).
const HALF_CELL_M: f32 = 1.0;
// `tunnel_material::LOWER_M`.
const LOWER_M: f32 = 2.0;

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
    let sun = terrain_shadow::terrain_sun(p);
    let surface = normalize(pbr_input.world_normal);
    var asks = p + HALF_CELL_M * surface;
@if(VERTEX_COLORS) {
    // The top of its wall, just under the roof, asks lower down.
    asks.y -= LOWER_M * (1.0 - in.color.a);
}
    pbr_input.material.base_color.a = 1.0;
    let light = terrain_shadow::ambient(asks, surface, pbr_input.N, sun, 1.0);
    out.color = terrain_shadow::lit_in_sun(pbr_input, sun, light);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
