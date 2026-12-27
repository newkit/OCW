// The ground detail where its plants are real ones near the camera (spec
// 4.6.2 *Real plants near the camera*; `ground_plants.rs`): lit, faded,
// wetted and snowed on like the ground detail in the trees' material
// (`see_through.wesl`, whose `see_through_keep` and `sway_offset` are copied
// here word for word – a test compares them), and split between
// the simple bits and the real plants by the distance to the eye, in
// complementary pixels of an ordered dither.

import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, FragmentOutput, decompress_vertex},
    mesh_functions,
    mesh_view_bindings::{view, globals},
    view_transformations::position_world_to_clip,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, main_pass_post_lighting_processing},
};
import ocw_render::terrain_shadow;
import ocw_render::lod_blend;
import ocw_render::tree_path;
import ocw_render::world_globals::{world, season_snow};

struct GroundPlantFade {
    // As the trees': x near fade radius, y / z sight radius at the eye / at
    // the focus, w ramp width.
    shape: vec4<f32>,
    // x: 0 the simple bits, 1 the real plants; y the radius up to which the
    // real ones are drawn, z the band before it in which they change; w how
    // far a triangle may reach (nothing beyond it can be seen).
    level: vec4<f32>,
    // x, y, z: a wet road darkens it by the share x and gives it the
    // roughness y and the reflectance z.
    wet: vec4<f32>,
}

// `ground_plants::SNOW_FROM_M`, `SNOW_FULL_M`.
const SNOW_FROM_M: f32 = 0.03;
const SNOW_FULL_M: f32 = 0.18;

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> plants: GroundPlantFade;

// `focus`: xyz the rider's head, w the gap before it where the sight fade
// ends (negative = no focus).
fn see_through_keep(p: vec3<f32>, eye: vec3<f32>, focus: vec4<f32>, shape: vec4<f32>) -> f32 {
    let ramp = max(shape.w, 1e-3);
    var keep = clamp((distance(p, eye) - shape.x) / ramp, 0.0, 1.0);
    if focus.w >= 0.0 {
        let to_focus = focus.xyz - eye;
        let len = length(to_focus);
        if len > 1e-3 {
            let dir = to_focus / len;
            let along = dot(p - eye, dir);
            if along > 0.0 {
                let off_axis = length(p - eye - dir * along);
                let radius = shape.y + (shape.z - shape.y) * min(along / len, 1.0);
                let sight = clamp((off_axis - radius) / ramp, 0.0, 1.0);
                let end = clamp((len - focus.w - along) / ramp, 0.0, 1.0);
                keep = min(keep, 1.0 - end * (1.0 - sight));
            }
        }
    }
    return keep;
}

fn sway_offset(height: f32, tree: f32, amount: f32, phase: f32) -> f32 {
    if amount <= 0.0 || height <= 0.3 {
        return 0.0;
    }
    let k = min(height / max(tree, 1.0), 1.5);
    let bend = amount * k * k * (0.55 + 0.45 * sin(phase)) * 1.6;
    return bend + 0.06 * amount * k * sin(phase * 4.3);
}

// Whether the vertex belongs to a plant that changes with the distance: all
// of the real ones; of the simple bits those marked by a colour alpha of 0
// (`ground_plants::MARK`), once the chunk's real plants are there (the
// mesh's tag).
fn changes(alpha: f32, instance_index: u32) -> bool {
    if plants.level.x > 0.5 {
        return true;
    }
    return alpha < 0.5 && mesh_functions::get_tag(instance_index) != 0u;
}

// How much of a plant at the distance `d` its simple bit draws, 0 … 1
// (`ground_plants::simple_share`).
fn simple_share(d: f32) -> f32 {
    let band = max(plants.level.z, 1e-3);
    return clamp((d - (plants.level.y - band)) / band, 0.0, 1.0);
}

@vertex
fn vertex(vertex_in: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_in, vertex_in.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_in.instance_index);
@if(VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex_in.instance_index);
    var wp = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
    let amount = world.wind.y;
    if amount > 0.0 {
        let phase = globals.time * (1.3 + 0.8 * amount) + dot(terrain_shadow::pattern_xz(wp.xz), vec2<f32>(0.021, 0.034));
        let d = sway_offset(vertex.uv.x, 9.0, amount, phase);
        wp = vec4<f32>(wp.x + world.wind.x * d, wp.y - 0.08 * d * d, wp.z + world.wind.z * d, wp.w);
    }
    // The Earth's curvature (spec 4.7.4 Q12).
    wp = lod_blend::curved(wp);
    out.world_position = wp;
    out.position = position_world_to_clip(wp.xyz);
    // The fragment's uv.y (not the mesh's, which is 0): 1 where the plant
    // changes with the distance. What the other
    // level draws alone is left out before it is rasterised: outside the
    // clip space, all corners at one point.
    out.uv = vec2<f32>(vertex.uv.x, 0.0);
    if changes(vertex.color.a, vertex_in.instance_index) {
        out.uv.y = 1.0;
        let d = distance(wp.xyz, view.world_position);
        let reach = plants.level.w;
        let r = plants.level.y;
        var gone = d < r - plants.level.z - reach;
        if plants.level.x > 0.5 {
            gone = d > r + reach;
        }
        if gone {
            out.position = tree_path::NOWHERE;
        }
    }
    out.color = vec4<f32>(vertex.color.rgb, 1.0);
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
    let t = tree_path::bayer4(in.position.xy);
    if in.uv.y > 0.5 {
        // Exactly complementary pixels: the simple bit where its share
        // reaches the pixel's threshold, the real plant where it does not.
        let simple = simple_share(distance(in.world_position.xyz, view.world_position)) >= t;
        if simple != (plants.level.x < 0.5) {
            discard;
        }
    }
    if see_through_keep(in.world_position.xyz, view.world_position, world.focus, plants.shape) < t {
        discard;
    }

    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );
    // It darkens and shines on a wet road (`ground_detail::wet_look`).
    let wet = world.weather.x;
    let dry = pbr_input.material.base_color;
    pbr_input.material.base_color = vec4<f32>(dry.rgb * (1.0 - plants.wet.x * wet), dry.a);
    pbr_input.material.perceptual_roughness = 1.0 + (plants.wet.y - 1.0) * wet;
    pbr_input.material.reflectance = mix(pbr_input.material.reflectance, vec3<f32>(plants.wet.z), wet);
    // Snow on the upper sides: the weather's or the season's, whichever
    // covers more.
    let snow = max(world.wind.w, season_snow(in.world_position.y));
    if snow > 0.0 {
        let up = normalize(in.world_normal).y;
        var s = smoothstep(0.05, 0.45, up) * snow * 0.85;
        // A real shrub's normals all lean up (soft light), so its foot is
        // told by its height: twigs show under the snow on top.
        if plants.level.x > 0.5 {
            s = s * smoothstep(SNOW_FROM_M, SNOW_FULL_M, in.uv.x);
        }
        let c = mix(pbr_input.material.base_color.rgb, vec3<f32>(0.85, 0.88, 0.92), s);
        pbr_input.material.base_color = vec4<f32>(c, pbr_input.material.base_color.a);
    }
    var out: FragmentOutput;
    out.color = terrain_shadow::lit(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
