// Far terrain (spec 4.5 *Far terrain*, v6.58): the vertex colours of the
// 100 m grid (the land use's colours, the canopy, the satellite colour)
// with a texture where they would be flat: the forest's crowns and the
// stands they grow in, the stones and outcrops of the alpine ground. The
// detail fades out where a pixel covers more than its size (no shimmer),
// so far away only the stands' larger patches are left.
//
// Vertex data (`far_terrain::far_tile_arrays`): uv.x = the trees' cover
// (0 – 1), uv.y = the alpine share (0 – 1); uv_b.x = the offset to the next
// coarser level's surface (the geomorph, spec 4.7.4 Q12).
//
// The levels meet without a line (Q12, `lod_blend`): the vertex moves to
// the coarser surface over the last 15 % of its level's reach, the pixels
// cross-fade over the same band (a far square under the level-0 tiles fades
// in where they fade out, one beyond its reach fades out where the next
// level fades in), and the Earth's curvature lowers every vertex.

import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, FragmentOutput, decompress_vertex},
    mesh_functions,
    view_transformations::position_world_to_clip,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
    mesh_view_bindings::view,
};
import ocw_render::terrain_shadow;
import ocw_render::lod_blend;
import ocw_render::ground_noise::{forest_pattern, canopy_tone};
import ocw_render::world_globals::{world, flight_land, season_snow, near_band};

struct FarLook {
    // x: crown contrast, y: stand contrast, z: stone contrast, w: the
    // backlit canopy's strength.
    params: vec4<f32>,
    // xyz: the direction to the sun (the key light); w: the share of the
    // backlit canopy on open ground.
    sun: vec4<f32>,
    // The level's blend (Q12; a start below 0: off): xy the geomorph's band,
    // zw the band it fades in over (the finer level's).
    lod: vec4<f32>,
    // xy: the band it fades out over (its own, where the coarser level is).
    // z: L1 under an arriving tile. w: use the common inner band in flight.
    lod_out: vec4<f32>,
    // The loaded level-0 tiles it leaves the ground to (`on_ground`).
    ground: vec4<f32>,
    ground_tiles: vec4<u32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> far: FarLook;

fn hash2(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash2(i);
    let b = hash2(i + vec2<f32>(1.0, 0.0));
    let c = hash2(i + vec2<f32>(0.0, 1.0));
    let d = hash2(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Noise of feature size `size` (m), faded to its mean 0.5 where a pixel
// (`footprint`, m) is larger than a third of it.
fn detail(p: vec2<f32>, size: f32, footprint: f32) -> f32 {
    let keep = 1.0 - smoothstep(size * 0.15, size * 0.5, footprint);
    return mix(0.5, vnoise(p / size), keep);
}

@vertex
fn vertex(vertex_in: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_in, vertex_in.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_in.instance_index);
@if(VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex_in.instance_index);
    var wp = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
@if(VERTEX_UVS_B) {
    wp.y = wp.y + lod_blend::morph(lod_blend::ground_distance(wp.xyz), far.lod.xy) * vertex.uv_b.x;
}
    wp = lod_blend::curved(wp);
    out.world_position = wp;
    out.position = position_world_to_clip(wp.xyz);
@if(VERTEX_UVS_A)
    out.uv = vertex.uv;
@if(VERTEX_UVS_B)
    out.uv_b = vertex.uv_b;
@if(VERTEX_COLORS)
    out.color = vertex.color;
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = vertex_in.instance_index;
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(vertex_in.instance_index, world_from_local[3]);
    return out;
}

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    // The cross-fade with the finer and the coarser level (Q12).
    let gd = lod_blend::ground_distance(in.world_position.xyz);
    let dither = lod_blend::noise(in.position.xy);
    let inner = select(far.lod.zw, near_band(far.lod.zw), far.lod_out.w > 0.5);
    var keep = lod_blend::keep(dither, gd, inner, far.lod_out.xy);
    // Keep every sample the incoming tile is still leaving out.
    if far.lod_out.z > 0.5 && world.flight_grid.z > 0.0 && gd < inner.y {
        keep = keep || dither >= flight_land(in.world_position.xz);
    }
    if !keep || lod_blend::on_ground(in.world_position.xz, gd, dither, far.ground, far.ground_tiles) {
        discard;
    }
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let wp = in.world_position.xyz;
    let footprint = length(fwidth(wp.xz));
    // The patterns in the session's metres (spec 4.7.5 E3 part 2).
    let pw = terrain_shadow::pattern_xz(wp.xz);
    let trees = clamp(in.uv.x, 0.0, 1.0);
    let alpine = clamp(in.uv.y, 0.0, 1.0);
    var c = pbr_input.material.base_color.rgb;

    // Crowns (8 m) with the shade between them, in stands of 60 – 150 m.
    var canopy = 1.0;
    let pixel = max(length(dpdx(wp.xz)), length(dpdy(wp.xz)));
    if trees > 0.0 {
        var pattern: vec2<f32>;
        if world.flight.x > 0.0 {
            let sun = vec2<f32>(world.sky_sun.w, world.sky_high.w);
            pattern = forest_pattern(pw, pixel, sun);
            c = canopy_tone(c, trees, max(world.wind.w, season_snow(wp.y)));
        } else {
            let crowns = detail(pw + vec2<f32>(17.0, 3.0), 8.0, footprint);
            let stands = detail(pw, 90.0, footprint) * 0.6 + detail(pw + vec2<f32>(400.0, 0.0), 230.0, footprint) * 0.4;
            pattern = 2.0 * (vec2<f32>(crowns, stands) - 0.5);
        }
        canopy = max(0.33, 1.0 + trees * dot(far.params.xy, pattern));
    }
    // The alpine ground: pale stones and dark outcrops at 15 and 70 m.
    var rock = 1.0;
    if alpine > 0.0 && trees < 1.0 && footprint < 35.0 {
        let stones = detail(pw + vec2<f32>(-91.0, 37.0), 15.0, footprint) * 0.5
            + detail(pw + vec2<f32>(5.0, -230.0), 70.0, footprint) * 0.5;
        rock += alpine * (1.0 - trees) * far.params.z * (stones - 0.5) * 2.0;
    }
    c = c * canopy * rock;
    // Looking into a low sun a forest shows the shaded sides of its crowns
    // (`far_terrain::backlit_canopy`, v6.72).
    let low = 1.0 - smoothstep(0.14, 0.42, far.sun.y);
    let v = wp.xz - view.world_position.xz;
    let s = far.sun.xz;
    if low > 0.0 && dot(v, v) > 1e-6 && dot(s, s) > 1e-8 {
        let towards = max(dot(normalize(v), normalize(s)), 0.0);
        let cover = trees + (1.0 - trees) * far.sun.w;
        c = c * (1.0 - cover * far.params.w * towards * towards * low);
    }
    pbr_input.material.base_color = vec4<f32>(c, pbr_input.material.base_color.a);

    var out: FragmentOutput;
    out.color = terrain_shadow::lit(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
