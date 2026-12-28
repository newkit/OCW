// The shadows of see-through objects (trees): the standard prepass, but a
// part with a vertex alpha below 1 – the see-through crown of twigs of a
// bare tree, a thinning autumn crown (`flora::crown_form`) – casts only that
// share of its shadow, in the same ordered 4 x 4 dither as the main pass
// (`see_through.wesl`). Used where the shadow pass needs a fragment shader:
// the tree material is alpha-masked (`see_through::with_crown_alpha`), and
// without depth clipping (WebGL 2) for every see-through material.
//
// The trees that need no such test are left to the solid pipeline
// (`TREE_SOLID`, `tree_path.wesl`), whose shadows have no fragment shader;
// the vertex stage decides, as in the main pass, but by the shadow radius.

import bevy_pbr::prepass::io as prepass_io;
import bevy_pbr::prepass::io::{Vertex, decompress_vertex};
import bevy_pbr::render::{mesh_functions, view_transformations::position_world_to_clip};
import ocw_render::world_globals::world;
import ocw_render::tree_path;

// The material's uniform (`see_through.wesl`).
struct SeeThroughFade {
    shape: vec4<f32>,
    sway: vec4<f32>,
    close_side: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> see_through: SeeThroughFade;

// Bevy's prepass vertex shader (no skins, no morph targets), without the
// trees that are not this pipeline's. No sway and no curvature here.
@vertex
fn vertex(vertex_in: Vertex) -> prepass_io::VertexOutput {
    var out: prepass_io::VertexOutput;
    let vertex = decompress_vertex(vertex_in, vertex_in.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_in.instance_index);
    var foot = vec2<f32>(1.0e6, 1.0e6);
    var drawn = true;
    // (An opaque material's shadows have no material to read: it has no
    // feet and no see-through parts, and one pipeline.)
@if(MAY_DISCARD || TREE_SOLID) {
    var hidden = false;
    var tested = false;
    var alpha = 1.0;
@if(VERTEX_UVS_B) {
    let f = tree_path::foot_of(vertex.uv_b, world_from_local);
    if f.close > 0.5 {
        foot = f.at;
    }
    let share = tree_path::basic_share(f, world.close.w, see_through.close_side.z);
    var eps = 0.0;
@if(!TREE_SOLID)
    eps = tree_path::EPS_SHARE;
    hidden = tree_path::level_hidden(share, see_through.close_side.x);
    tested = tree_path::in_band(share, eps);
}
@if(VERTEX_COLORS)
    alpha = vertex.color.a;
@if(TREE_SOLID)
    drawn = tree_path::drawn_solid(hidden, tested, alpha);
@else
    drawn = tree_path::drawn_tested(hidden, tested, alpha, see_through.close_side.w);
}
    out.world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
    out.position = select(tree_path::NOWHERE, position_world_to_clip(out.world_position.xyz), drawn);
@if(UNCLIPPED_DEPTH_ORTHO_EMULATION) {
    out.unclipped_depth = out.position.z;
    out.position.z = min(out.position.z, 1.0); // Clamp depth to avoid clipping
}
@if(VERTEX_UVS_A)
    out.uv = vertex.uv;
@if(VERTEX_UVS_B)
    out.uv_b = foot;
@if(NORMAL_PREPASS_OR_DEFERRED_PREPASS && VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex_in.instance_index);
@if(NORMAL_PREPASS_OR_DEFERRED_PREPASS && VERTEX_TANGENTS)
    out.world_tangent = mesh_functions::mesh_tangent_local_to_world(world_from_local, vertex.tangent, vertex_in.instance_index);
@if(VERTEX_COLORS)
    out.color = vertex.color;
@if(MOTION_VECTOR_PREPASS)
    out.previous_world_position = mesh_functions::mesh_position_local_to_world(
        mesh_functions::get_previous_world_from_local(vertex_in.instance_index), vec4<f32>(vertex.position, 1.0));
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = vertex_in.instance_index;
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(vertex_in.instance_index, world_from_local[3]);
    return out;
}

// The close level's shadows (spec 4.6.1 T2): the close model casts within
// the shadow radius, the basic one beyond (`see_through.wesl`'s
// `close_hidden` with the shadow radius; no band there, so all of a tree's
// pixels or none).
fn close_shadow(in: prepass_io::VertexOutput) {
@if(VERTEX_UVS_B) {
    let share = tree_path::close_share(in.uv_b, world.close.w, see_through.close_side.z);
    let t = tree_path::bayer4(in.position.xy);
    if see_through.close_side.x > 0.5 {
        if share >= t {
            discard;
        }
    } else if share < t {
        discard;
    }
}
}

// The share of a part's shadow that is cast (its vertex alpha). No
// cross-fade dither of the visibility ranges here: it would be measured
// from the light's view, not the camera's, and swap the near trees' shadows
// for the far models' (as the shadow pass without a fragment shader, both
// levels cast theirs).
fn crown_shadow(in: prepass_io::VertexOutput) {
@if(!TREE_SOLID) {
    close_shadow(in);
@if(VERTEX_COLORS) {
    if in.color.a < tree_path::bayer4(in.position.xy) {
        discard;
    }
}
}
}

@if(PREPASS_FRAGMENT)
@fragment
fn fragment(in: prepass_io::VertexOutput) -> prepass_io::FragmentOutput {
    crown_shadow(in);
    var out: prepass_io::FragmentOutput;
@if(NORMAL_PREPASS)
    out.normal = vec4(in.world_normal * 0.5 + vec3(0.5), 1.0);
@if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    out.frag_depth = in.unclipped_depth;
    return out;
}
@else
@fragment
fn fragment(in: prepass_io::VertexOutput) {
    crown_shadow(in);
}
