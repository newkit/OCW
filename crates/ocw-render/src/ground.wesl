// Terrain (spec §4.6, Phase 8 T2): the standard PBR fragment shader with
// the ground materials of the library blended by the tile's splat weights,
// and terrain fragments inside a tunnel tube near the rider discarded.
// `ground::blend_weights` and `tunnel_cut::inside` are the CPU twins.
// Independent of the light setup: only the PBR input is changed, the
// lighting is Bevy's.

import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, FragmentOutput, decompress_vertex},
    mesh_functions,
    view_transformations::position_world_to_clip,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
    mesh_view_bindings::view,
};
import ocw_render::terrain_shadow;
import ocw_render::world_globals::{world, season_snow};
import ocw_render::wet;
import ocw_render::lod_blend;
import ocw_render::maps;
import ocw_render::ground_noise::{vnoise, bank, snow_patch, forest_pattern, canopy_tone};
import ocw_render::world_globals::{flight_trees, flight_land, near_band};

struct TunnelCut {
    // x: number of pieces; y: wall height; z: crown height (m).
    shape: vec4<f32>,
    // Two per piece: (centre xyz, half length), (direction xz, half width,
    // grade).
    pieces: array<vec4<f32>, 128>,
    // Two per piece: its outline's corners (along, to the side), back left
    // and right, front left and right.
    corners: array<vec4<f32>, 128>,
}

struct TerrainLook {
    // x: textured; y: land-use cells per tile side; z, w: fade start, end (m).
    mode: vec4<f32>,
    // Repeat size (m) of the nine layers.
    sizes: array<vec4<f32>, 3>,
    // Near tint per layer (regional tint hook, neutral 1).
    material_tint: array<vec4<f32>, 9>,
    // x: normal strength; y: macro scale; z: blend contrast; w: border warp (m).
    params: vec4<f32>,
    // x: tile size (m); y: canopy shade (albedo factor under forest);
    // z: the terrain grid's samples per side (0: no slope texture).
    // w: crown cover in the colour map alpha (no material library).
    tile: vec4<f32>,
    // Orthophoto corridor (Phase 8 T7): x: bound; y: pixel size (m);
    // z, w: view-distance fade (m).
    ortho: vec4<f32>,
    // x, y: the sharp photo replaces the blurred one in the tint between
    // these distances (m); z: its share; w: the tint strength.
    ortho_blend: vec4<f32>,
    // The seasonal colours (linear, `season::palette_uniform`): the ground
    // palette, then the two russet tones of dormant alpine grass.
    season_colours: array<vec4<f32>, 12>,
    // The switch to the far level (spec 4.7.4 Q12, `lod_blend`; a start
    // below 0: off): xy the geomorph's band (the vertex moves to the far
    // grid's surface, its offset in uv_b.x), zw the band the tile fades out
    // over where the far level is under it.
    lod: vec4<f32>,
    // How much each layer shines, then the colour map (`sheen.rs`, spec
    // 4.6.3 item 7): x, y dry reflectance and least roughness, z, w wet.
    sheen: array<vec4<f32>, 10>,
    // The colour's factor of the same when wet (by four, like the sizes).
    wet_colour: array<vec4<f32>, 3>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> tunnel_cut: TunnelCut;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var<uniform> look: TerrainLook;
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var splat: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(103)
var splat_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(104)
var slopes: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(105)
var albedo_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(106)
var array_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(107)
var normal_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(108)
var ortho_tex: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(109)
var ortho_sampler: sampler;

// The splat weights of layers 0 – 3 (`side` 0) or 4 – 7 (1) at `uv` across
// the tile: the two halves of one texture (`package::Splat::image`).
fn splat_weights(uv: vec2<f32>, side: f32) -> vec4<f32> {
    let n = look.mode.y + 1.0;
    let p = uv * look.mode.y + 0.5;
    return textureSampleLevel(splat, splat_sampler, vec2<f32>((p.x + side * n) / (2.0 * n), p.y / n), 0.0);
}

// The ground's normal at `uv` across the tile, in the tile's own axes: the
// slope of the cubic B-spline surface through the terrain's heights, not
// the vertex normals blended over triangles, which drew a row of teeth
// along every steep edge (`ground_slopes`; `TileSlopes::normal` is the CPU
// twin). Each slope lies on the grid of its own midpoints: one bilinear
// sample each.
fn ground_normal(uv: vec2<f32>) -> vec3<f32> {
    let p = uv * (look.tile.z - 1.0);
    let size = look.tile.z + 1.0;
    let east = textureSampleLevel(slopes, splat_sampler, (p + vec2<f32>(1.0, 0.5)) / size, 0.0).x;
    let south = textureSampleLevel(slopes, splat_sampler, (p + vec2<f32>(0.5, 1.0)) / size, 0.0).y;
    return normalize(vec3<f32>(-east, 1.0, -south));
}

const ROCK: u32 = 3u;
const LAYERS: u32 = 9u;
const SNOW: u32 = 7u;
const SHEEN_MAP: u32 = 9u;

// Whether q is not farther than 2 cm beside the edge a – b (turn: the side
// the triangle lies on).
fn cut_beside(q: vec2<f32>, a: vec2<f32>, b: vec2<f32>, turn: f32) -> bool {
    let e = b - a;
    let d = q - a;
    return (e.x * d.y - e.y * d.x) * turn >= -0.02 * length(e);
}

fn cut_triangle(q: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> bool {
    let u = b - a;
    let v = c - a;
    let area = u.x * v.y - u.y * v.x;
    if abs(area) < 0.0001 {
        return false;
    }
    let turn = sign(area);
    return cut_beside(q, a, b, turn) && cut_beside(q, b, c, turn) && cut_beside(q, c, a, turn);
}

fn tunnel_cut_inside(p: vec3<f32>) -> bool {
    let n = u32(tunnel_cut.shape.x);
    let wall = tunnel_cut.shape.y;
    let crown = tunnel_cut.shape.z;
    for (var i = 0u; i < n; i = i + 1u) {
        let a = tunnel_cut.pieces[2u * i];
        let b = tunnel_cut.pieces[2u * i + 1u];
        let d = p - a.xyz;
        let along = dot(d, vec3<f32>(b.x, 0.0, b.y));
        let side = dot(d, vec3<f32>(-b.y, 0.0, b.x));
        if abs(along) > abs(a.w) || abs(side) > abs(b.z) {
            continue;
        }
        let back = tunnel_cut.corners[2u * i];
        let front = tunnel_cut.corners[2u * i + 1u];
        let q = vec2<f32>(along, side);
        if !cut_triangle(q, back.xy, back.zw, front.zw)
            && !cut_triangle(q, back.xy, front.zw, front.xy) {
            continue;
        }
        let lateral = abs(side) / abs(b.z);
        let h = d.y - along * b.w;
        if h <= 0.0 {
            continue;
        }
        // A negative half length: under a box's flat roof (a negative half
        // width too: a gallery's, 0.5 m higher).
        if a.w < 0.0 {
            if h <= tunnel_cut.shape.w + select(0.0, 0.5, b.z < 0.0) {
                return true;
            }
            continue;
        }
        // A negative half width: open to the sky (in front of a portal).
        if b.z < 0.0 {
            return true;
        }
        if h <= wall {
            return true;
        }
        let e = (h - wall) / (crown - wall);
        if lateral * lateral + e * e <= 1.0 {
            return true;
        }
    }
    return false;
}

// --- Seasons (spec §14 Phase 9, S8; CPU twins in `season.rs`) ---

fn lum3(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// `season::retint`: towards the hue of `want`, keeping `keep` of the
// brightness (the imagery's seasonal tint sets it).
fn retint(base: vec3<f32>, want: vec3<f32>, t: f32, keep: f32) -> vec3<f32> {
    if t <= 0.0 {
        return base;
    }
    let k = pow(max(lum3(base), 1e-4) / max(lum3(want), 1e-4), keep);
    return mix(base, want * k, clamp(t, 0.0, 1.0));
}

fn alt_ramp(a: f32, b: f32, h: f32) -> f32 {
    return clamp(a + b * h, 0.0, 1.0);
}

fn ramp01(x: f32, lohi: vec2<f32>) -> f32 {
    if lohi.y <= lohi.x {
        return select(0.0, 1.0, x >= lohi.x);
    }
    return clamp((x - lohi.x) / (lohi.y - lohi.x), 0.0, 1.0);
}

fn season_colour(i: u32) -> vec3<f32> {
    return look.season_colours[i].rgb;
}

// `season::grass_colour`: winter straw to lush green, dry in hot summers.
fn season_grass(base: vec3<f32>, h: f32) -> vec3<f32> {
    let s = world.season;
    let green = alt_ramp(s[0].z, s[0].w, h) * (1.0 - alt_ramp(s[1].x, s[1].y, h));
    let dry = alt_ramp(s[1].z, s[1].w, h);
    let c = retint(base, season_colour(0u), (1.0 - green) * 0.8, 0.65);
    return retint(c, season_colour(1u), dry * 0.85, 0.52);
}

// `season::russet_share`: how alpine the grass is around the tree line.
fn russet_share(h: f32) -> f32 {
    let tl = world.season[9].z;
    if tl <= 0.0 {
        return 0.0;
    }
    return smoothstep(tl - 300.0, tl + 50.0, h);
}

// `season::alpine_grass` (with `brown_grass`): dormant and dry grass above
// the tree line turns russet, between a rust and a darker brown by noise.
// Applied after the regional tint, so the measured palette's tan does not
// turn it back to ochre.
fn alpine_grass(c: vec3<f32>, p: vec3<f32>) -> vec3<f32> {
    let share = russet_share(p.y);
    if share <= 0.0 {
        return c;
    }
    let s = world.season;
    let green = alt_ramp(s[0].z, s[0].w, p.y) * (1.0 - alt_ramp(s[1].x, s[1].y, p.y));
    let dry = alt_ramp(s[1].z, s[1].w, p.y);
    let high_brown = alt_ramp(s[9].x, s[9].y, p.y);
    let brown = clamp(max(max(1.0 - green, dry), high_brown), 0.0, 1.0);
    let t = brown * share * 0.9;
    if t <= 0.0 {
        return c;
    }
    let v = clamp(vnoise(p.xz / 23.0 + vec2<f32>(3.1, 7.7)) * 0.65
        + vnoise(p.xz / 4.7 + vec2<f32>(1.3, 2.9)) * 0.35, 0.0, 1.0);
    let want = mix(season_colour(10u), season_colour(11u), v);
    return retint(c, want, t, 0.1);
}

// `season::crop_path`: the stages of a crop calendar in order.
fn crop_path(gdd: f32, cdd: f32, start: vec3<f32>, green: vec3<f32>, ripe: vec3<f32>,
             stubble: vec3<f32>, sprout: vec2<f32>, ripen: vec2<f32>, harvest: vec2<f32>,
             plough: vec2<f32>, sow: vec2<f32>) -> vec3<f32> {
    var c = mix(start, green, ramp01(gdd, sprout));
    c = mix(c, ripe, ramp01(gdd, ripen));
    c = mix(c, stubble, ramp01(gdd, harvest));
    c = mix(c, season_colour(2u), ramp01(gdd, plough));
    c = mix(c, season_colour(3u), ramp01(gdd, sow));
    let cut = ramp01(cdd, world.season[3].zw) * (1.0 - ramp01(gdd, harvest));
    return mix(c, stubble, cut);
}

// `season::crop_colour`, with cereal and maize fields in patches.
// `crop_a`: the colour map's alpha – the field's share of summer crops
// (section VEGE, `package::colour_map_seasonal`; 1: not known, the patches).
fn season_crop(base: vec3<f32>, p: vec3<f32>, crop_a: f32) -> vec3<f32> {
    let s = world.season;
    let gdd = s[2].x + s[2].y * p.y;
    let cdd = max(s[2].z + s[2].w * p.y, 0.0);
    let cereal = crop_path(max(gdd, 0.0), cdd, season_colour(3u), season_colour(4u),
        season_colour(5u), season_colour(6u), s[4].xy, s[4].zw, s[5].xy, s[5].zw, s[6].xy);
    let maize = crop_path(max(gdd, 0.0), cdd, season_colour(2u), season_colour(7u),
        season_colour(8u), season_colour(9u), s[6].zw, s[7].xy, s[7].zw, s[8].xy, s[8].zw);
    let n = vnoise(p.xz / 70.0 + vec2<f32>(5.3, 2.1));
    let share = s[3].y;
    var m = 1.0 - smoothstep(share - 0.04, share + 0.04, n);
    if crop_a < 0.995 {
        m = clamp(crop_a * 255.0 / 250.0, 0.0, 1.0);
    }
    return retint(base, mix(cereal, maize, m), 0.85, 0.45);
}

fn layer_size(layer: u32) -> f32 {
    return look.sizes[layer / 4u][layer % 4u];
}

// The macro sample is rotated, so its repeats do not line up with the detail's.
fn rot(v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(0.8 * v.x - 0.6 * v.y, 0.6 * v.x + 0.8 * v.y);
}

fn rot_back(v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(0.8 * v.x + 0.6 * v.y, -0.6 * v.x + 0.8 * v.y);
}

struct Sample {
    albedo: vec4<f32>,
    // How the relief leans along the plane's coordinates (`maps::lean`).
    n: vec2<f32>,
}

// A layer on a plane with coordinates `p` (m) and their screen derivatives,
// at two scales: detail and rotated macro; `far` (0 … 1) moves the weight
// to the macro scale.
fn sample_layer(layer: u32, p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, far: f32) -> Sample {
    let s = layer_size(layer);
    let m = s * look.params.y;
    let uv1 = p / s;
    let uv2 = rot(p) / m + vec2<f32>(0.37, 0.71);
    let a1 = textureSampleGrad(albedo_array, array_sampler, uv1, i32(layer), dx / s, dy / s);
    let a2 = textureSampleGrad(albedo_array, array_sampler, uv2, i32(layer), rot(dx) / m, rot(dy) / m);
    let n1 = maps::lean(textureSampleGrad(normal_array, array_sampler, uv1, i32(layer), dx / s, dy / s));
    let n2 = rot_back(maps::lean(textureSampleGrad(normal_array, array_sampler, uv2, i32(layer), rot(dx) / m, rot(dy) / m)));
    let k = mix(0.3, 0.8, far);
    // The macro sample mostly varies the brightness of the detail.
    let lum1 = dot(a1.rgb, vec3<f32>(0.3, 0.5, 0.2)) + 1e-3;
    let lum2 = dot(a2.rgb, vec3<f32>(0.3, 0.5, 0.2)) + 1e-3;
    let detail = a1.rgb * mix(1.0, clamp(lum2 / lum1, 0.6, 1.6), 0.5 * k);
    var out: Sample;
    out.albedo = vec4<f32>(mix(detail, a2.rgb, 0.5 * k), mix(a1.a, a2.a, k));
    out.n = mix(n1, n2, k);
    return out;
}

// The level-0 tile's vertex: the geomorph to the far grid's surface over
// the last 15 % of the ring's reach and the Earth's curvature (Q12).
@vertex
fn vertex(vertex_in: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_in, vertex_in.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_in.instance_index);
@if(VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex_in.instance_index);
    var wp = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
@if(VERTEX_UVS_B) {
    var morph = lod_blend::morph(lod_blend::ground_distance(wp.xyz), near_band(look.lod.xy));
    if look.lod.z >= 0.0 && world.flight_grid.z > 0.0 {
        morph = max(morph, 1.0 - flight_land(wp.xz));
    }
    wp.y = wp.y + morph * vertex.uv_b.x;
}
    wp = lod_blend::curved(wp);
    out.world_position = wp;
    out.position = position_world_to_clip(wp.xyz);
@if(VERTEX_UVS_A)
    out.uv = vertex.uv;
@if(VERTEX_UVS_B)
    out.uv_b = vertex.uv_b;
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

@fragment
fn fragment(
    vertex_out: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var in = vertex_out;
    if look.tile.z > 1.5 {
        in.world_normal = ground_normal(clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0)));
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
        in.world_normal = mesh_functions::mesh_normal_local_to_world(in.world_normal, in.instance_index);
    }
    // The second coordinate of the far offset is unused on ordinary
    // terrain. On a fitted cell, 1 is the shore and >1 the bed.
    var shore = 0.0;
@if(VERTEX_UVS_B)
    shore = in.uv_b.y;
    // The slope map describes the original height grid. Restore
    // the normals of the smaller fitted triangles at a wet edge.
    if shore > 0.0 && look.tile.z > 1.5 {
        in.world_normal = normalize(mix(in.world_normal, vertex_out.world_normal, smoothstep(0.0, 0.82, shore)));
    }
    if tunnel_cut_inside(in.world_position.xyz) {
        discard;
    }
    // The round boundary to the far level: the pixels cross-fade over the
    // last 15 % of the ring's reach (Q12).
    let gd = lod_blend::ground_distance(in.world_position.xyz);
    let band = near_band(look.lod.zw);
    let dither = lod_blend::noise(in.position.xy);
    // When the coarse tile has not arrived, always keep this surface.
    var ready = 1.0;
    if look.lod.z >= 0.0 && world.flight_grid.z > 0.0 {
        ready = flight_land(in.world_position.xz);
    }
    if dither >= ready || !lod_blend::keep(dither, gd, vec2<f32>(-1.0, -1.0), band) {
        discard;
    }

    var pbr_input = pbr_input_from_standard_material(in, is_front);
    // The colour map's alpha (the crop share, read before the opaque
    // alpha is set to 1).
    let map_alpha = pbr_input.material.base_color.a;
    let crop_a = select(map_alpha, 1.0, look.tile.w > 0.5);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );

    let wp = in.world_position.xyz;
    let dist = distance(wp, view.world_position.xyz);
    // Derivatives in uniform control flow, for the sampling below.
    let dx = dpdx(wp);
    let dy = dpdy(wp);
    // The patterns in the session's metres (spec 4.7.5 E3 part 2): the
    // ground looks the same after the ride frame's rebase at a zone seam.
    let pw = terrain_shadow::pattern_xz(wp.xz);
    let pp = vec3<f32>(pw.x, wp.y, pw.y);
    let pdx = terrain_shadow::pattern_dir3(dx);
    let pdy = terrain_shadow::pattern_dir3(dy);
    let fade_start = look.mode.z;
    let fade_end = look.mode.w;
    // The land-use colour the materials stand for (the colour map).
    let colour_map = pbr_input.material.base_color.rgb;
    // One over the canopy's shade in the ground's colour below: the light
    // grid's light has that shade already (`terrain_shadow::ambient`).
    var bare = 1.0;
    // How it shines: the layers', towards the colour map with distance.
    var sheen = look.sheen[SHEEN_MAP];
    var roughness = sheen.y;
    var wet_colour = look.wet_colour[SHEEN_MAP / 4u][SHEEN_MAP % 4u];
    if look.mode.x > 0.5 && dist < fade_end {
        let N = normalize(in.world_normal);
        // Splat weights at the cell corners, the lookup warped by noise.
        let warp = look.params.w / look.tile.x;
        let wofs = vec2<f32>(
            vnoise(pw * 0.13) - 0.5,
            vnoise(pw * 0.13 + vec2<f32>(31.7, 11.3)) - 0.5,
        ) * 2.0 * warp;
        let uv = clamp(in.uv + wofs, vec2<f32>(0.0), vec2<f32>(1.0));
        let wa = splat_weights(uv, 0.0);
        let wb = splat_weights(uv, 1.0);
        var w: array<f32, 9>;
        w[0] = wa.x; w[1] = wa.y; w[2] = wa.z; w[3] = wa.w;
        w[4] = wb.x; w[5] = wb.y; w[6] = wb.z; w[7] = wb.w;
        w[8] = max(0.0, 1.0 - (wa.x + wa.y + wa.z + wa.w + wb.x + wb.y + wb.z + wb.w));
        // Rock on steep slopes (`ground::rock_weight`).
        let ny = max(N.y, 1e-3);
        let slope = sqrt(max(0.0, 1.0 - ny * ny)) / ny;
        // Forests hold on steep slopes (`ground::rock_weight_under`).
        let r = smoothstep(0.75, 1.2, slope) * (1.0 - 0.7 * clamp(w[2], 0.0, 1.0));
        for (var i = 0u; i < LAYERS; i = i + 1u) {
            w[i] = w[i] * (1.0 - r);
        }
        w[ROCK] = w[ROCK] + r;
        // Height blend with a noise per material (`ground::blend_weights`).
        let contrast = look.params.z;
        var h: array<f32, 9>;
        var top = -1.0;
        for (var i = 0u; i < LAYERS; i = i + 1u) {
            let o = vec2<f32>(f32(i) * 17.3, f32(i) * 9.1);
            let nz = vnoise(pw / 4.0 + o) * 0.6 + vnoise(pw / 1.3 + o) * 0.4;
            h[i] = select(-1.0, w[i] + nz * 0.5, w[i] > 0.0);
            top = max(top, h[i]);
        }
        var sum = 0.0;
        for (var i = 0u; i < LAYERS; i = i + 1u) {
            w[i] = max(h[i] - (top - contrast), 0.0) * max(w[i], 0.0);
            sum = sum + w[i];
        }
        let far = smoothstep(15.0, fade_end, dist);
        var albedo = vec3<f32>(0.0);
        var rough = 0.0;
        var shine = vec4<f32>(0.0);
        var soaked = 0.0;
        var n = vec2<f32>(0.0);
        var tri_n = vec3<f32>(0.0);
        for (var i = 0u; i < LAYERS; i = i + 1u) {
            let wi = w[i] / max(sum, 1e-4);
            if wi < 0.02 {
                continue;
            }
            var s: Sample;
            if i == ROCK && slope > 0.6 {
                // Triplanar on steep ground: no stretched texture on cliffs.
                var b = pow(abs(N), vec3<f32>(4.0));
                b = b / (b.x + b.y + b.z);
                let sy = sample_layer(i, pw, pdx.xz, pdy.xz, far);
                let sx = sample_layer(i, vec2<f32>(pp.z, -pp.y), vec2<f32>(pdx.z, -pdx.y), vec2<f32>(pdy.z, -pdy.y), far);
                let sz = sample_layer(i, vec2<f32>(pp.x, -pp.y), vec2<f32>(pdx.x, -pdx.y), vec2<f32>(pdy.x, -pdy.y), far);
                s.albedo = sy.albedo * b.y + sx.albedo * b.x + sz.albedo * b.z;
                s.n = sy.n * b.y;
                tri_n = tri_n + wi * (vec3<f32>(0.0, -sx.n.y, sx.n.x) * b.x + vec3<f32>(sz.n.x, -sz.n.y, 0.0) * b.z);
            } else {
                s = sample_layer(i, pw, pdx.xz, pdy.xz, far);
            }
            // Match the colour map (GroundColours::cell). The regional
            // factors calibrate the original photo. Its blue channel can
            // be very weak in green grass. Boosting it after the winter
            // recolouring turns the straw pink.
            var a = s.albedo.rgb * look.material_tint[i].rgb;
            if world.season[3].x > 0.5 {
                if i == 0u {
                    a = alpine_grass(season_grass(a, wp.y), pp);
                } else if i == 1u {
                    a = season_crop(a, pp, crop_a);
                }
            }
            albedo = albedo + wi * a;
            // The photographed roughness only where it is rougher than the
            // material is outdoors: a smooth map makes a field a mirror.
            let sh = look.sheen[i];
            rough = rough + wi * max(s.albedo.a, sh.y);
            shine = shine + wi * sh;
            soaked = soaked + wi * look.wet_colour[i / 4u][i % 4u];
            n = n + wi * s.n;
        }
        // The ground under the canopy gets less light (`ground::canopy_shade`).
        let canopy = mix(1.0, look.tile.y, clamp(wa.z, 0.0, 1.0));
        albedo = albedo * canopy;
        // Top-down projection: u = +x, v = +z.
        let strength = look.params.x;
        let nw = normalize(N + strength * terrain_shadow::pattern_back3(vec3<f32>(n.x, 0.0, n.y) + tri_n));
        let t = smoothstep(fade_start, fade_end, dist);
        pbr_input.material.base_color = vec4<f32>(mix(albedo, pbr_input.material.base_color.rgb, t), 1.0);
        roughness = mix(rough, roughness, t);
        sheen = mix(shine, sheen, t);
        wet_colour = mix(soaked, wet_colour, t);
        pbr_input.N = normalize(mix(nw, pbr_input.N, t));
        bare = mix(1.0 / max(canopy, 0.1), 1.0, t);
    }

    // From above, the crowns take the place of the forest floor where
    // the individual trees fade. Use the existing forest layer, so
    // fields, villages, clearings and water keep their own colours.
    if world.flight.x > 0.0 && (look.tile.w > 0.5 || look.mode.x > 0.5) {
        let away = 1.0 - flight_trees(gd, dist) * ready;
        if away > 0.0 {
            var forest = map_alpha;
            if look.tile.w < 0.5 {
                // The forest floor contributes 60% on unbroken forest.
                forest = clamp(splat_weights(in.uv, 0.0).z / 0.6, 0.0, 1.0);
            }
            if forest > 0.0 {
                let sun = vec2<f32>(world.sky_sun.w, world.sky_high.w);
                let p = forest_pattern(pw, max(length(pdx.xz), length(pdy.xz)), sun);
                let base = pbr_input.material.base_color;
                let crown = canopy_tone(base.rgb, forest, max(world.wind.w, season_snow(in.world_position.y)));
                let relief = max(0.33, 1.0 + forest * dot(p, vec2<f32>(0.35, 0.20)));
                pbr_input.material.base_color = vec4<f32>(mix(base.rgb, crown * relief, away), base.a);
            }
        }
    }

    // The orthophoto corridor near the roads (`ortho::blend`, `ortho::apply`):
    // the photo's colour with the materials' brightness detail (their
    // luminance over the colour map's), the blurred photo up close, the
    // sharp one further away; times the corridor weight (alpha) and the
    // view-distance fade.
    if look.ortho.x > 0.5 && dist < look.ortho.w {
        let tsize = look.tile.x;
        let ouv = clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0));
        let o = textureSampleGrad(ortho_tex, ortho_sampler, ouv, dx.xz / tsize, dy.xz / tsize);
        let w = o.a * (1.0 - smoothstep(look.ortho.z, look.ortho.w, dist));
        if w > 0.002 {
            // The blurred photo: three levels above the pixel's footprint.
            let foot = max(length(dx.xz), length(dy.xz)) / look.ortho.y;
            let lod = log2(max(foot, 1.0)) + 3.0;
            let low = textureSampleLevel(ortho_tex, ortho_sampler, ouv, lod).rgb;
            let b = look.ortho_blend;
            let base = pbr_input.material.base_color.rgb;
            var photo = mix(low, o.rgb, smoothstep(b.x, b.y, dist) * b.z);
            // The photo is of one summer: the season recolours its meadows
            // and fields like the layers (S8), by the tile's splat weights.
            if world.season[3].x > 0.5 && look.mode.x > 0.5 {
                let sw = splat_weights(ouv, 0.0);
                photo = mix(photo, alpine_grass(season_grass(photo, in.world_position.y), pp), clamp(sw.x, 0.0, 1.0));
                photo = mix(photo, season_crop(photo, pp, crop_a), clamp(sw.y, 0.0, 1.0));
            }
            let lw = vec3<f32>(0.2126, 0.7152, 0.0722);
            let detail = clamp(dot(base, lw) / max(dot(colour_map, lw), 0.01), 0.4, 2.2);
            pbr_input.material.base_color = vec4<f32>(mix(base, photo * detail, w * b.w), 1.0);
            bare = mix(bare, 1.0, w * b.w);
        }
    }

    // Damp earth and gravel in the existing ground pass, after
    // the photo and before weather. The bank flecks use the same
    // session frame and metres-per-pixel filter as the terrain.
    var submerged = 0.0;
    if shore > 0.28 && dist < 110.0 {
        let near = 1.0 - smoothstep(35.0, 110.0, dist);
        let soil = bank(pw, max(length(pdx.xz), length(pdy.xz)));
        let band = shore + (soil.variation - 0.5) * 0.36;
        let damp = smoothstep(0.50, 0.92, band) * near;
        let colour = pbr_input.material.base_color.rgb;
        pbr_input.material.base_color = vec4<f32>(mix(colour, soil.colour, 0.92 * damp), 1.0);
        roughness = mix(roughness, 0.53, damp);
        submerged = smoothstep(1.0, 1.15, shore) * near;
    }

    // The weather (spec §14 Phase 9, S4; `ocw_weather::ground`): wet
    // ground darker and glossier (dry it is matt, `sheen.rs`); snow on the
    // ground that faces up (not on cliffs), in patches while it is thin: the
    // weather's or the season's climatological snow (S8,
    // `season::lying_snow`), whichever covers more.
    let wx = world.weather;
    var film = wx.x;
    var reflectance = sheen.x;
    let snow = max(wx.z, season_snow(in.world_position.y)) * (1.0 - submerged);
    if wx.x > 0.0 || snow > 0.0 {
        let up = normalize(in.world_normal).y;
        var c = pbr_input.material.base_color.rgb;
        // Towards the far level, which the rain does not darken, the ground
        // dries out: no border where they meet.
        var soak = wx.x;
        if look.lod.z >= 0.0 {
            soak = soak * (1.0 - lod_blend::ramp(band.x - (band.y - band.x), band.x, gd));
        }
        c = c * mix(1.0, wet_colour, soak);
        roughness = mix(roughness, sheen.w, wx.x);
        reflectance = mix(sheen.x, sheen.z, wx.x);
        if snow > 0.0 {
            let s = smoothstep(0.62, 0.86, up) * snow_patch(pw, snow);
            c = mix(c, vec3<f32>(0.86, 0.89, 0.93), s);
            let cold = mix(look.sheen[SNOW].xy, look.sheen[SNOW].zw, wx.x);
            reflectance = mix(reflectance, cold.x, s);
            roughness = mix(roughness, cold.y, s);
            film = film * (1.0 - s);
            bare = mix(bare, 1.0, s);
        }
        pbr_input.material.base_color = vec4<f32>(c, pbr_input.material.base_color.a);
    }
    pbr_input.material.perceptual_roughness = roughness;
    pbr_input.material.reflectance = vec3<f32>(reflectance);

    // Towards the far level the ground takes the far material's light (no
    // specular, fully rough: `far_terrain::far_material`), so both sides of
    // the cross-fade are lit alike (Q12).
    if look.lod.z >= 0.0 {
        let t = lod_blend::ramp(band.x - (band.y - band.x), band.x, gd);
        pbr_input.material.perceptual_roughness = mix(pbr_input.material.perceptual_roughness, 1.0, t);
        pbr_input.material.reflectance = mix(pbr_input.material.reflectance, vec3<f32>(0.0), t);
    }

    var out: FragmentOutput;
    out.color = wet::lit_bare(pbr_input, film, bare);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
