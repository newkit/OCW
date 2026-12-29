// Bevy's mesh vertex shader with the Earth's curvature (spec 4.7.4 Q12):
// the vertex lowered by `lod_blend::curve_drop` of its horizontal distance
// from the eye, so roads, houses and water stay on the curved terrain.
// The materials' fragment shaders are their own.

import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, decompress_vertex},
    mesh_functions,
    view_transformations::position_world_to_clip,
};
import ocw_render::lod_blend;

@vertex
fn vertex(vertex_in: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_in, vertex_in.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_in.instance_index);
@if(VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex_in.instance_index);
    let wp = lod_blend::curved(mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0)));
    out.world_position = wp;
    out.position = position_world_to_clip(wp.xyz);
@if(VERTEX_UVS_A)
    out.uv = vertex.uv;
@if(VERTEX_UVS_B)
    out.uv_b = vertex.uv_b;
@if(VERTEX_UVS_B && OCW_WATER) {
    // Flow is a local velocity. A second UTM zone rotates the mesh.
    // Apply just the linear part, keeping translation out of velocity.
    out.uv_b = (world_from_local * vec4<f32>(vertex.uv_b.x, 0.0, vertex.uv_b.y, 0.0)).xz;
}
@if(VERTEX_TANGENTS)
    out.world_tangent = mesh_functions::mesh_tangent_local_to_world(world_from_local, vertex.tangent, vertex_in.instance_index);
@if(VERTEX_COLORS)
    out.color = vertex.color;
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = vertex_in.instance_index;
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(vertex_in.instance_index, world_from_local[3]);
    return out;
}
