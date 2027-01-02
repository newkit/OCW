// See-through objects (trees): the standard PBR fragment shader, but
// fragments right in front of the lens or between the camera and the rider
// are discarded in an ordered 4 × 4 dither (screen-door transparency).
// `see_through_keep` mirrors `see_through::keep` in Rust.
//
// `TREE_SOLID` is the same without any test (`tree_path.wesl`): the vertex
// stage leaves out the trees that need one.

import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, FragmentOutput, decompress_vertex},
    mesh_functions,
    mesh_view_bindings::{view, globals},
    view_transformations::position_world_to_clip,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing, visibility_range_dither},
};
import ocw_render::terrain_shadow;
import ocw_render::lod_blend;
import ocw_render::world_globals::{world, season_snow, flight_trees, flight_land};
import ocw_render::tree_path;
import ocw_render::bark;
import ocw_render::crown;
import ocw_render::wet;
import ocw_render::maps;

// The ground detail's reflectance when wet (`sheen::GROUND_DETAIL`).
const WET_BITS_REFLECTANCE: f32 = 0.25;

struct SeeThroughFade {
    // x: near fade radius, y/z: sight radius at the eye/at the focus,
    // w: ramp width.
    shape: vec4<f32>,
    // x: 0 = height above the foot in uv.x, 1 = local y + y; z, w: a wet
    // road darkens it by the share z and gives it the roughness w (the
    // ground detail; z 0: not).
    sway: vec4<f32>,
    // x: 0 the basic models, 1 the close ones; y / z the bands; w: 1 only
    // the trees the solid pipeline leaves out (`tree_path.wesl`).
    close_side: vec4<f32>,
    // The bark (`bark::BarkLook`): [0] x drawn, y / z the fade out (m), w
    // the relief; [layer] its picture's mean colour, w its place in the
    // array + 1 (0: none). The crowns' patterns (`crowns::put`): [LOOK] x
    // the strength, y / z the fade out, w the relief; [layer] x the
    // picture's width (m), y its mean brightness, z with the slow change
    // (1) or without, w as the bark's.
    bark: array<vec4<f32>, 16>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> see_through: SeeThroughFade;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var bark_albedo: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var bark_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103)
var bark_normal: texture_2d_array<f32>;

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

// Whether this pixel of a tree belongs to the other level: the basic
// model shows where the share reaches the pixel's threshold, the close
// one where it does not: exactly complementary pixels.
fn close_hidden(foot: vec2<f32>, frag_xy: vec2<f32>, r: f32, band: f32) -> bool {
    let share = tree_path::close_share(foot, r, band);
    let t = tree_path::bayer4(frag_xy);
    if see_through.close_side.x > 0.5 {
        return share >= t;
    }
    return share < t;
}

// The sway (spec §14 Phase 9, S4; `see_through::sway_offset`): a lean
// downwind and an oscillation growing with the height above the foot; the
// phase follows the place, so gusts run through a forest as a wave. The
// shadow pass keeps the trees still (cheap; the shadows are soft).
fn sway_offset(height: f32, tree: f32, amount: f32, phase: f32) -> f32 {
    if amount <= 0.0 || height <= 0.3 {
        return 0.0;
    }
    let k = min(height / max(tree, 1.0), 1.5);
    let bend = amount * k * k * (0.55 + 0.45 * sin(phase)) * 1.6;
    return bend + 0.06 * amount * k * sin(phase * 4.3);
}

@vertex
fn vertex(vertex_in: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_in, vertex_in.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_in.instance_index);
    // The tree's foot across the ground, and whether this pipeline draws
    // the tree (`tree_path.wesl`).
    var foot = vec2<f32>(1.0e6, 1.0e6);
    var hidden = false;
    var tested = false;
    var alpha = 1.0;
@if(VERTEX_UVS_B) {
    let f = tree_path::foot_of(vertex.uv_b, world_from_local);
    if f.close > 0.5 {
        foot = f.at;
    }
    let share = tree_path::basic_share(f, world.close.z, see_through.close_side.y);
    var eps = vec2<f32>(0.0, 0.0);
@if(!TREE_SOLID)
    eps = vec2<f32>(tree_path::EPS_SHARE, tree_path::EPS_M);
    hidden = tree_path::level_hidden(share, see_through.close_side.x);
    tested = tree_path::in_band(share, eps.x)
        || tree_path::in_sight(f, view.world_position, world.focus, see_through.shape, eps.y);
}
@if(VISIBILITY_RANGE_DITHER) {
    // Between two levels of detail (`tree_path::choose` has given the mesh
    // its twin): every tree of a mesh with feet by the tested pipeline.
    let level = mesh_functions::get_visibility_range_dither_level(vertex_in.instance_index, world_from_local[3]);
@if(VERTEX_UVS_B)
    tested = tested || level != 0;
}
@if(VERTEX_COLORS)
    alpha = vertex.color.a;
@if(TREE_SOLID)
    let drawn = tree_path::drawn_solid(hidden, tested, alpha);
@else
    let drawn = tree_path::drawn_tested(hidden, tested, alpha, see_through.close_side.w);
    // Every vertex of an omitted triangle goes to the same point.
    // Skip its wind, terrain and colour work in the other pipeline.
    if !drawn {
        out.position = tree_path::NOWHERE;
        return out;
    }
@if(VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex_in.instance_index);
    var wp = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
    // Wind and foliage share the unswayed position in terrain metres.
    let site = terrain_shadow::pattern_xz(wp.xz);
    var height = vertex.position.y + see_through.sway.y;
@if(VERTEX_UVS_A) {
    if see_through.sway.x < 0.5 {
        height = vertex.uv.x;
    }
}
    // The same vertex move on solid and tested passes. A far crown
    // settles into the land cover below it as the ground approaches the
    // next level. Preserve the solid shader's early depth test.
    if world.flight.x > 0.0 && see_through.sway.x < 0.5 {
        let d = lod_blend::ground_distance(wp.xyz);
        let slant = length(vec2<f32>(d, wp.y - height - view.world_position.y));
        let keep = flight_trees(d, slant) * flight_land(wp.xz);
        wp.y = wp.y - (1.0 - keep) * (max(height, 0.0) + 4.0);
        height = height * keep;
    }
    var swayed = 0.0;
    let amount = world.wind.y;
    if amount > 0.0 {
        let phase = globals.time * (1.3 + 0.8 * amount) + dot(site, vec2<f32>(0.021, 0.034));
        let d = sway_offset(height, 9.0, amount, phase);
        wp = vec4<f32>(wp.x + world.wind.x * d, wp.y - 0.08 * d * d, wp.z + world.wind.z * d, wp.w);
        swayed = d;
    }
    // The Earth's curvature (spec 4.7.4 Q12).
    wp = lod_blend::curved(wp);
    out.world_position = wp;
    out.position = position_world_to_clip(wp.xyz);
@if(VERTEX_UVS_A)
    out.uv = bark::decode(vertex.uv.y);
    // A crown's pattern lies on it where it stands in calm air: the
    // fragments take the sway back.
@if(VERTEX_UVS_A) {
    if crown::projected(bark::layer_of(out.uv)) {
        out.uv.y = swayed;
        // Projected needles use no around-trunk coordinate. Keep the
        // height (m) within the layer's 16-unit slot in that varying.
        if bark::layer_of(out.uv) == crown::LEAF + 1u {
            out.uv.x += clamp(vertex.uv.x / crown::HEIGHT_UNIT, 0.0, crown::HEIGHT_LIMIT);
        }
    }
}
@if(VERTEX_UVS_B)
    out.uv_b = foot;
@if(VERTEX_TANGENTS)
    out.world_tangent = mesh_functions::mesh_tangent_local_to_world(world_from_local, vertex.tangent, vertex_in.instance_index);
@if(VERTEX_COLORS) {
    out.color = vertex.color;
    // At altitude a lit crown is a mixture of leaves and the shaded
    // gaps between them. Soften the brightest greens before they
    // meet the continuous canopy. Keep bare branches, autumn and the
    // riding view at their authored colours.
    if world.flight.w > 100.0 && see_through.sway.x < 0.5 {
        let c = vertex.color.rgb;
        let green = smoothstep(0.01, 0.10, c.g - max(c.r, c.b));
        let height_share = smoothstep(100.0, 480.0, world.flight.w);
        let shade = smoothstep(0.10, 0.34, c.g);
        let canopy = c * (vec3<f32>(1.0) - shade * vec3<f32>(0.26, 0.45, 0.16));
        out.color = vec4<f32>(mix(c, canopy, green * height_share), vertex.color.a);
    }
}
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = vertex_in.instance_index;
@if(VERTEX_COLORS && VERTEX_NORMALS && VERTEX_UVS_A) {
    let layer = bark::layer_of(out.uv);
    if crown::projected(layer) {
        // Ground plants, trunks and painted palm fronds use other layers
        // and keep their authored colour.
        let sun = vec2<f32>(world.sky_sun.w, world.sky_high.w);
        let shade = crown::foliage(out.color.rgb, out.world_normal,
            site, sun, layer == crown::LEAF);
        out.color = vec4<f32>(shade, out.color.a);
        // The entire far cone shares one upward tip normal. Give it
        // less weight across the sides: the next normalisation is
        // in the fragment, after interpolation with the rim.
        if layer == crown::LEAF + 1u {
            let tip = smoothstep(0.80, 1.0, out.world_normal.y);
            out.world_normal *= 1.0 - 0.72 * tip;
        }
    }
}
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(vertex_in.instance_index, world_from_local[3]);
    return out;
}

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER && !TREE_SOLID)
    visibility_range_dither(in.position, in.visibility_range_dither);
@if(VERTEX_UVS_B && !TREE_SOLID) {
    if close_hidden(in.uv_b, in.position.xy, world.close.z, see_through.close_side.y) {
        discard;
    }
}
@if(!TREE_SOLID) {
    var keep = see_through_keep(in.world_position.xyz, view.world_position, world.focus, see_through.shape);
    // A vertex alpha below 1 is the share of the pixels a part covers: the
    // see-through crown of twigs of a bare tree and thinning autumn crowns
    // (`flora::crown_form`), the same in the near and the far model.
@if(VERTEX_COLORS) {
    keep = min(keep, in.color.a);
}
    if keep < tree_path::bayer4(in.position.xy) {
        discard;
    }
}

    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );
    // The bark on the wood near the camera: the picture divided by its own
    // mean gives the detail, the vertex colour stays the colour.
@if(VERTEX_UVS_A) {
    // (Derivatives in uniform control flow.)
    let wp = in.world_position.xyz;
    let dp1 = dpdx(wp);
    let dp2 = dpdy(wp);
    let duv1 = dpdx(in.uv);
    let duv2 = dpdy(in.uv);
    let layer = bark::layer_of(in.uv);
    let mode = see_through.bark[0];
    let away = distance(wp, view.world_position.xyz);
    if layer > 0u && layer < crown::LEAF && mode.x > 0.5 && away < mode.z {
        let l = see_through.bark[layer];
        if l.w > 0.5 {
            let slot = i32(l.w - 0.5);
            // (The image's rows run down, the bark's go up the trunk.)
            let flip = vec2<f32>(1.0, -1.0);
            let uv = in.uv * flip;
            let a = textureSampleGrad(bark_albedo, bark_sampler, uv, slot, duv1 * flip, duv2 * flip);
            let xy = maps::lean(textureSampleGrad(bark_normal, bark_sampler, uv, slot, duv1 * flip, duv2 * flip));
            let t = 1.0 - smoothstep(mode.y, mode.z, away);
            let n = normalize(pbr_input.N);
            // (Flat towards the trunk's outline: a relief seen along the
            // surface turns away from the eye and would shine.)
            let face = saturate(3.0 * abs(dot(n, pbr_input.V)));
            let c = pbr_input.material.base_color;
            let part = a.rgb / max(l.rgb, vec3<f32>(0.02));
            let detail = clamp(c.rgb * part * bark::foot(layer, in.uv.y, part.g), vec3<f32>(0.0), vec3<f32>(1.0));
            pbr_input.material.base_color = vec4<f32>(mix(c.rgb, detail, t), c.a);
            pbr_input.material.perceptual_roughness = mix(pbr_input.material.perceptual_roughness, mix(0.7, 1.0, a.a), t);
            let grow = maps::along(n, dp1, dp2, duv1 * flip, duv2 * flip);
            pbr_input.N = normalize(n + grow * (xy * mode.w * t * face));
        }
    }
    // The water film on the leaves (`wet::lit`).
    var film = 0.0;
    // The pattern on a crown: its brightness against its mean, so the
    // crown's colour stays, and its relief.
    let leaves = see_through.bark[crown::LOOK];
    if crown::is_crown(layer) && leaves.x > 0.0 {
        let c = pbr_input.material.base_color;
        var colour = c.rgb;
        var rough = pbr_input.material.perceptual_roughness;
        let l = see_through.bark[layer];
        let t = leaves.x * (1.0 - smoothstep(leaves.y, leaves.z, away));
        if l.w > 0.5 && t > 0.0 {
            let n = normalize(pbr_input.N);
            // The place in calm air, in the patterns' metres.
            var p = wp;
            if crown::projected(layer) {
                let d = in.uv.y;
                p = vec3<f32>(wp.x - world.wind.x * d, wp.y + 0.08 * d * d, wp.z - world.wind.z * d);
            }
            let at = terrain_shadow::pattern_xz(p.xz);
            p = vec3<f32>(at.x, p.y, at.y);
            var spot: crown::Spot;
            if crown::projected(layer) {
                spot = crown::spot(p, terrain_shadow::pattern_dir3(n), terrain_shadow::pattern_dir3(dp1), terrain_shadow::pattern_dir3(dp2), l.x);
            } else {
                spot.uv = in.uv;
                spot.duv1 = duv1;
                spot.duv2 = duv2;
            }
            let flip = vec2<f32>(1.0, -1.0);
            let a = textureSampleGrad(bark_albedo, bark_sampler, spot.uv * flip, i32(l.w - 0.5), spot.duv1 * flip, spot.duv2 * flip);
            let face = saturate(3.0 * abs(dot(n, pbr_input.V)));
            let xy = (a.gb * 2.0 - 1.0) * leaves.w * t * face;
            if crown::projected(layer) {
                var slow = vec4<f32>(0.0);
                // (About half of what the pattern costs: not on Medium.)
                if l.z > 0.5 {
                    slow = crown::clump(p);
                }
                let px = sqrt(max(dot(dp1, dp1), dot(dp2, dp2)));
                let light = max(1.0 + (a.r / l.y - 1.0) * crown::contrast(layer, px), 0.15);
                colour *= max(mix(1.0, light * (1.0 + slow.w), t), 0.0);
                // The dark between the sprays has no sheen, else it is grey.
                pbr_input.material.reflectance *= mix(1.0, min(light, 1.0), min(t, 1.0));
                let lean = spot.right * xy.x + spot.up * xy.y + slow.xyz * t * face;
                pbr_input.N = normalize(n + terrain_shadow::pattern_back3(lean));
            } else {
                colour *= max(mix(1.0, a.r / l.y, t), 0.0);
                // (The pattern leans right and up, as these coordinates grow.)
                pbr_input.N = normalize(n + maps::along(n, dp1, dp2, duv1, duv2) * xy);
            }
            rough = mix(rough, mix(crown::DRY_ROUGH, 1.0, a.a), min(t, 1.0));
        }
        if layer == crown::LEAF + 1u && away > 80.0 && away < 1100.0 {
            let h = (in.uv.x - f32(layer) * bark::SPREAD) * crown::HEIGHT_UNIT;
            let footprint = max(length(dp1), length(dp2));
            if footprint < 1.4 {
                let calm = terrain_shadow::pattern_xz(wp.xz - world.wind.xz * in.uv.y);
                let fade = smoothstep(80.0, 160.0, away) * (1.0 - smoothstep(820.0, 1100.0, away));
                colour *= mix(1.0, crown::boughs(calm, h, footprint), fade);
            }
        }
        // Rain on the leaves, near and far.
        let wet = world.weather.x;
        colour *= 1.0 - crown::WET_DARK * wet;
        rough = mix(rough, crown::WET_ROUGH, wet);
        film = wet;
        pbr_input.material.base_color = vec4<f32>(min(colour, vec3<f32>(1.0)), c.a);
        pbr_input.material.perceptual_roughness = rough;
    }
}
    // The ground detail darkens and shines on a wet road
    // (`ground_detail::wet_look`).
    if see_through.sway.z > 0.0 {
        let wet = world.weather.x;
        let c = pbr_input.material.base_color;
        pbr_input.material.base_color = vec4<f32>(c.rgb * (1.0 - see_through.sway.z * wet), c.a);
        pbr_input.material.perceptual_roughness = 1.0 + (see_through.sway.w - 1.0) * wet;
        pbr_input.material.reflectance = mix(pbr_input.material.reflectance, vec3<f32>(WET_BITS_REFLECTANCE), wet);
    }
    // Snow on the crowns' upper sides (spec §14 Phase 9, S4): the
    // weather's or the season's (S8), whichever covers more.
    let snow = max(world.wind.w, season_snow(in.world_position.y));
    if snow > 0.0 {
        let up = normalize(in.world_normal).y;
        let s = smoothstep(0.05, 0.45, up) * snow * 0.85;
        let c = mix(pbr_input.material.base_color.rgb, vec3<f32>(0.85, 0.88, 0.92), s);
        pbr_input.material.base_color = vec4<f32>(c, pbr_input.material.base_color.a);
        film *= 1.0 - s;
    }
    var out: FragmentOutput;
    out.color = wet::lit(pbr_input, film);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
