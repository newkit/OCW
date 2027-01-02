// Rider and bike materials (spec §14 Phase 8 T6): the standard PBR fragment
// shader with real materials on the generated models – carbon weave under a
// clear coat, spun / brushed metal with anisotropic highlights, rubber with
// a file tread, grips, saddle leather, jersey knit with mesh side panels,
// lycra, plastics – and the jersey designer's patterns, colours and race
// numbers (Rust twin: ocw_core::kit). Our own procedural work; with the
// material library's gear layers (jersey knit, carbon twill, saddle leather,
// CC0 from ambientCG) those three are textured (triplanar).
//
// Vertex data (ocw-render `gear`): uv = (x, y), uv_b.x = z of the vertex in
// its rest coordinates (the rider: the model's rest pose, the pelvis at the
// origin, metres; bike parts: their node, e.g. a wheel about its hub, the
// axle along x); uv_b.y = the body region (0 torso, 1 arm, 2 leg, 3 head,
// 4 hand, 5 foot); on a bike's parts the finish of the vertex and its
// coordinate (`FINISH_*`; Rust: ocw_assets::finish::pack). Detail fades out
// by the pixel's footprint: far riders use the plain far model
// (StandardMaterial), so this runs only up close.
//
// **What a bike mirrors** (`bike_world`): the sky over a dark line of trees
// and the ground below, in the light of the place (the hemisphere light's:
// dark in a tunnel and under a bridge); in the workshop the room with the
// lamps under its ceiling. It takes the place of the flat light Bevy's
// ambient mirrors, as on the vehicles (`vehicle.wesl`); a clear coat
// mirrors it once more, sharp, over the paint or the carbon.
//
// Bindless where the platform has it (the materials of all riders in one
// slab: their draws batch; a bind group per rider and part cost several ms
// with 30 riders), plain bindings otherwise (WebGL 2). The material comes
// per draw from the bindless index table, so nothing below may assume it
// is uniform: no derivative builtins inside branches – the detail's slopes
// are differences of its height one pixel over in rest coordinates.

import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, FragmentOutput, decompress_vertex},
    mesh_functions,
    mesh_view_bindings::{view, fog, globals, lights},
    view_transformations::{frag_coord_to_ndc, position_ndc_to_view, direction_view_to_world},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, calculate_F0, main_pass_post_lighting_processing, visibility_range_dither},
    pbr_lighting::{EnvBRDFApprox, F_AB},
    pbr_ambient,
    mesh_bindings::mesh,
};
import bevy_render::bindless::{bindless_samplers_filtering, bindless_textures_2d_array};

import ocw_render::maps;

struct GearLook {
    // x: kind (KIND_*); y: garment (0 none, 1 jersey, 2 shorts, 3 helmet);
    // z: pattern (ocw_core::KitPattern wire number); w: flags (1 three
    // colours, 2 textured, 4 mesh side panels, 8 a bike's part, 16 its
    // finishes have their own colours, 32 skin and facial details).
    mode: vec4<f32>,
    // x: race number (0 none); y: detail strength; z: detail size (m);
    // w: anisotropy (brushed metal).
    params: vec4<f32>,
    // Linear colours: the garment's own (base), first, second, third.
    base: vec4<f32>,
    first: vec4<f32>,
    second: vec4<f32>,
    third: vec4<f32>,
    // Per texture layer (knit, carbon, leather): mean albedo, repeat (m).
    layers: array<vec4<f32>, 3>,
    // The rider's name on the newk.it kit (ocw_core::kit::newkit::pack_name:
    // five 6-bit codes in x, y, z; the count in w; zero elsewhere).
    name: vec4<u32>,
}

@if(BINDLESS) {
// The extension's bindless index table (ocw-render `gear`: bindings 50-53).
struct GearIndices {
    look: u32,
    albedo: u32,
    albedo_sampler: u32,
    normal: u32,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<storage> gear_indices: array<GearIndices>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var<storage> gear_looks: array<GearLook>;
}
@else {
@group(constants::MATERIAL_BIND_GROUP) @binding(50) var<uniform> gear_look: GearLook;
@group(constants::MATERIAL_BIND_GROUP) @binding(51) var albedo_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(52) var array_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(53) var normal_array: texture_2d_array<f32>;
}

fn sample_albedo(slot: u32, uv: vec2<f32>, layer: i32, gx: vec2<f32>, gy: vec2<f32>) -> vec4<f32> {
@if(BINDLESS)
    return textureSampleGrad(bindless_textures_2d_array[gear_indices[slot].albedo], bindless_samplers_filtering[gear_indices[slot].albedo_sampler], uv, layer, gx, gy);
@else
    return textureSampleGrad(albedo_array, array_sampler, uv, layer, gx, gy);
}

fn sample_normal(slot: u32, uv: vec2<f32>, layer: i32, gx: vec2<f32>, gy: vec2<f32>) -> vec2<f32> {
@if(BINDLESS)
    return maps::lean(textureSampleGrad(bindless_textures_2d_array[gear_indices[slot].normal], bindless_samplers_filtering[gear_indices[slot].albedo_sampler], uv, layer, gx, gy));
@else
    return maps::lean(textureSampleGrad(normal_array, array_sampler, uv, layer, gx, gy));
}

const KIND_PLAIN: u32 = 0u;
const KIND_PAINT: u32 = 1u;
const KIND_CARBON: u32 = 2u;
const KIND_METAL: u32 = 3u;
const KIND_TYRE: u32 = 4u;
const KIND_GRIP: u32 = 5u;
const KIND_LEATHER: u32 = 6u;
const KIND_KNIT: u32 = 7u;
const KIND_LYCRA: u32 = 8u;
const KIND_PLASTIC: u32 = 9u;
const KIND_PAD: u32 = 10u;
const KIND_FLAKE: u32 = 11u;
const KIND_HAIR: u32 = 12u;
const KIND_LENS: u32 = 13u;
// The hair's flow coordinate: the vertex colour's blue × this (m; Rust
// twin: ocw_assets::hair::FLOW_SPAN).
const HAIR_FLOW_SPAN: f32 = 0.5;
// The hair pieces carry their thinning rank (4N Q36) in uv_b.y as this +
// the rank (-1 ... 0 the receding front, 0 ... 1 the crown; Rust twin:
// gear::HAIR_RANK_BASE, ocw_assets::hair::kept); look.second.xy says how
// far the look's hairline thins them (receding, crown).
const HAIR_RANK_BASE: f32 = 8.0;

// The finishes of a bike's vertices (Rust: ocw_assets::finish::Finish) and
// how they are packed with their coordinate.
const FINISH_POLISHED: u32 = 1u;
const FINISH_SATIN: u32 = 2u;
const FINISH_BLACK: u32 = 3u;
const FINISH_COG: u32 = 4u;
const FINISH_CHAIN: u32 = 5u;
const FINISH_ROTOR: u32 = 6u;
const FINISH_SPOKE: u32 = 7u;
const FINISH_BOLT: u32 = 8u;
const FINISH_RUBBER: u32 = 9u;
const FINISH_COVER: u32 = 10u;
const FINISH_HOUSING: u32 = 11u;
const FINISH_PLASTIC: u32 = 12u;
const FINISH_TYRE: u32 = 13u;
const FINISH_TAPE: u32 = 14u;
const FINISH_CHAIN_RUN: u32 = 15u;
const FINISH_RING: u32 = 16u;
const FINISH_RING_DRAWN: u32 = 17u;
const FINISH_ROTOR_DRAWN: u32 = 18u;
const FINISH_COGS_DRAWN: u32 = 19u;
const FINISH_KNOBS_DRAWN: u32 = 20u;
const FINISH_CLOTH: u32 = 21u;
const FINISH_CENTRE_DRAWN: u32 = 22u;
const FINISH_CASING: u32 = 23u;
const FINISH_PACK: f32 = 4.0;
// How far two drawn cogs are apart (in `along`), the chain's pitch, a brake rotor's band, the width of a tape's turn (m;
// Rust twins: ocw_assets::bikes).
const COG_STEP: f32 = 0.2;
const CHAIN_PITCH: f32 = 0.0127;
const ROTOR_BAND: f32 = 0.0145;
const TAPE_WINDING: f32 = 0.018;
// The blocks round a knobby tyre whose blocks are drawn: a trail tyre's, a
// gravel tyre's.
const TRAIL_BLOCKS: f32 = 35.0;
const GRAVEL_BLOCKS: f32 = 67.0;
const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// Bare carbon's share of the ambient light (Rust: gear::CARBON_AMBIENT):
// the warm ambient's specular on the dark base made it read grey-brown.
const CARBON_AMBIENT: f32 = 0.3;
// The "newk it" paint (Rust twins: gear::SLIVER_*, BLACK_ROUGH, PEARL_*):
// holographic slivers on the black, a colour-shift pearl at the rear.
const SLIVER_LEN: vec2<f32> = vec2<f32>(0.6, 0.9);
const SLIVER_HALF_W_M: f32 = 0.00007;
const SLIVER_JITTER: f32 = 0.2;
const SLIVER_TILT: f32 = 0.6;
const SLIVER_ROUGH: f32 = 0.18;
const SLIVER_DIM: f32 = 0.08;
const BLACK_ROUGH: f32 = 0.2;
const PEARL_METALLIC: f32 = 0.7;
const PEARL_ROUGH: f32 = 0.3;
const PEARL_FACE: vec3<f32> = vec3<f32>(0.7454, 0.0116, 0.4793);
const PEARL_MID: vec3<f32> = vec3<f32>(0.1022, 0.0037, 0.0648);
const PEARL_GOLD: vec3<f32> = vec3<f32>(0.4341, 0.3515, 0.0296);
const PEARL_GRAZE: vec3<f32> = vec3<f32>(0.0452, 0.2542, 0.0452);
const PEARL_STOPS: vec4<f32> = vec4<f32>(8.0, 30.0, 55.0, 75.0);
const PEARL_GRAIN_M: f32 = 0.0003;
// Brushing (Rust twin: gear::brush): spun rings about the node's x axle,
// linear along a tube, or plain (flat faces).
const BRUSH_SPUN: u32 = 0u;
const BRUSH_LINEAR: u32 = 1u;
const BRUSH_PLAIN: u32 = 2u;
// Within this distance (m) of the node's x axis a tube along it is an
// axle part (hub barrel, bottom bracket): spun.
const AXLE_R: f32 = 0.03;

// ocw_core::kit::layout.
const BAND_MID: f32 = 0.29;
const BAND_HALF: f32 = 0.05;
const PIN: f32 = 0.014;
const SASH_ANGLE: f32 = 0.62;
const SASH_HALF: f32 = 0.042;
const STRIPE: f32 = 0.045;
const CHEVRON_FROM: f32 = 0.16;
const CHEVRON: f32 = 0.07;
const CHEVRON_SLOPE: f32 = 0.9;
const SIDE_PANEL: f32 = 0.138;
const HELMET_STRIPE: f32 = 0.02;
const BIB_CENTRE: vec2<f32> = vec2<f32>(0.0, 0.29);
const BIB_HALF: vec2<f32> = vec2<f32>(0.1, 0.075);
const BIB_DIGIT: f32 = 0.075;
const BIB_BACK_Z: f32 = 0.07;
const HIP_X: f32 = 0.174;
const HIP_CENTRE: vec2<f32> = vec2<f32>(0.0, -0.07);
const HIP_DIGIT: f32 = 0.036;
// Number 13 is pinned on upside down (ocw_core::kit::number_ink).
const UPSIDE_DOWN_NUMBER: u32 = 13u;

fn hash1(p: vec3<f32>) -> f32 {
    return fract(sin(dot(p, vec3<f32>(12.9898, 78.233, 37.719))) * 43758.5453);
}

// Smooth value noise in 3D (0-1).
fn noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = mix(hash1(i), hash1(i + vec3<f32>(1.0, 0.0, 0.0)), u.x);
    let b = mix(hash1(i + vec3<f32>(0.0, 1.0, 0.0)), hash1(i + vec3<f32>(1.0, 1.0, 0.0)), u.x);
    let c = mix(hash1(i + vec3<f32>(0.0, 0.0, 1.0)), hash1(i + vec3<f32>(1.0, 0.0, 1.0)), u.x);
    let d = mix(hash1(i + vec3<f32>(0.0, 1.0, 1.0)), hash1(i + vec3<f32>(1.0, 1.0, 1.0)), u.x);
    return mix(mix(a, b, u.y), mix(c, d, u.y), u.z);
}

// Coverage of s > e, box-filtered over aa.
fn over(s: f32, e: f32, aa: f32) -> f32 {
    return clamp((s - e) / (2.0 * aa) + 0.5, 0.0, 1.0);
}

// Coverage of |d| < half.
fn within(d: f32, half: f32, aa: f32) -> f32 {
    return clamp((half - abs(d)) / (2.0 * aa) + 0.5, 0.0, 1.0);
}

// Weights (base, first, second, third) of one of the pattern's colours:
// 0 base, 1 second, 2 third.
fn pick(i: i32) -> vec4<f32> {
    if i == 1 {
        return vec4<f32>(0.0, 0.0, 1.0, 0.0);
    }
    if i == 2 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    return vec4<f32>(1.0, 0.0, 0.0, 0.0);
}

// The second colour inside |d| < half, the third along its edges.
fn banded(d: f32, half: f32, three: bool, aa: f32) -> vec4<f32> {
    let a = within(d, half, aa);
    var b = 0.0;
    if three {
        b = max(within(d, half + PIN, aa) - a, 0.0);
    }
    return vec4<f32>(1.0 - a - b, 0.0, a, b);
}

// Index of stripe k (stripes) or chevron k (chevrons).
fn step_index(k: i32, chevrons: bool, three: bool) -> i32 {
    if chevrons {
        if k == 0 || k == 2 {
            return 1;
        }
        if k == 1 && three {
            return 2;
        }
        return 0;
    }
    let n = select(2, 3, three);
    return ((k % n) + n) % n;
}

// Steps of width w along s, anti-aliased across each boundary.
fn steps(s: f32, w: f32, aa: f32, chevrons: bool, three: bool) -> vec4<f32> {
    let t = s / w;
    let k = i32(floor(t));
    let f = t - floor(t);
    let d = min(f, 1.0 - f) * w;
    let own = clamp(0.5 + d / (2.0 * aa), 0.0, 1.0);
    let other = select(k + 1, k - 1, f < 0.5);
    return pick(step_index(k, chevrons, three)) * own
        + pick(step_index(other, chevrons, three)) * (1.0 - own);
}

// First to second (through the third for three colours) over t.
fn blend(t0: f32, three: bool) -> vec4<f32> {
    let t = smoothstep(0.0, 1.0, clamp(t0, 0.0, 1.0));
    if three {
        if t < 0.5 {
            let u = t * 2.0;
            return vec4<f32>(0.0, 1.0 - u, 0.0, u);
        }
        let u = t * 2.0 - 1.0;
        return vec4<f32>(0.0, 0.0, u, 1.0 - u);
    }
    return vec4<f32>(0.0, 1.0 - t, t, 0.0);
}

// Kit construction in rest metres. Integrate both sides of the raised
// seam over a pixel, so the stitching thins away as the rider recedes.
fn piping(d: f32, aa: f32) -> f32 {
    let a = over(d, -0.002, aa);
    let b = over(d, 0.0007, aa);
    let c = over(d, 0.0028, aa);
    return 0.13 * (b - c) - 0.27 * (a - b);
}

fn tailoring(p: vec3<f32>, garment: u32, region: u32, aa: f32) -> f32 {
    let x = abs(p.x);
    var relief = 0.0;
    if garment == 1u && region == 0u {
        // Raglan panel from the collarbone down to the underarm,
        // curved side panels, and the elastic band parallel to the hem.
        let yoke = smoothstep(0.369, 0.53, p.y);
        let waist = smoothstep(0.05, 0.21, p.y);
        let panel = 0.139 + 0.016 * waist - 0.096 * yoke;
        let hem = p.y + 0.015 + 0.189 * (p.z - 0.022);
        let band = 1.0 - over(hem, 0.032, aa);
        relief = piping(x - panel, aa) * (1.0 - band)
            + piping(hem - 0.032, aa) - 0.10 * band;
        // A little slack collects above the waistband at each hip.
        let hip = smoothstep(0.02, 0.125, x) * (1.0 - waist) * (1.0 - band);
        let crease = hem + x * 0.31 + p.z * 0.13;
        relief += hip * (0.092 * sin(crease * 138.0) + 0.037 * sin(hem * 247.0 - x * 74.0));
        relief -= 0.085 * smoothstep(0.485, 0.512, p.y);
    } else if garment == 1u && region == 1u {
        let band = within(p.y - 0.344, 0.014, aa);
        relief = piping(p.y - 0.358, aa) - 0.115 * band;
    } else if garment == 2u && region == 2u {
        let grip = within(p.y + 0.278, 0.022, aa);
        let line = x - 0.131 - 0.016 * smoothstep(-0.25, -0.06, p.y);
        relief = (piping(line, aa) * over(p.y, -0.256, aa)
            + piping(p.y + 0.256, aa) - 0.12 * grip) * (1.0 - smoothstep(-0.1, -0.036, p.y));
    }
    return 1.0 + relief * (1.0 - smoothstep(0.002, 0.009, aa));
}

fn jersey_weights(p: vec3<f32>, region: u32, pattern: u32, three: bool, aa: f32) -> vec4<f32> {
    if pattern == 6u {
        return newkit_jersey(p, region, three, aa);
    }
    if region != 0u && pattern != 5u {
        return vec4<f32>(1.0, 0.0, 0.0, 0.0);
    }
    switch pattern {
        case 1u: {
            return banded(p.y - BAND_MID, BAND_HALF, three, aa);
        }
        case 2u: {
            let d = -p.x * sin(SASH_ANGLE) + (p.y - 0.29) * cos(SASH_ANGLE);
            return banded(d, SASH_HALF, three, aa);
        }
        case 3u: {
            return steps(p.x + 0.5 * STRIPE, STRIPE, aa, false, three);
        }
        case 4u: {
            let v = p.y - CHEVRON_SLOPE * abs(p.x) - CHEVRON_FROM;
            return steps(v, CHEVRON, aa * 1.35, true, three);
        }
        case 5u: {
            return blend((p.y - 0.02) / 0.48, three);
        }
        default: {
            return vec4<f32>(1.0, 0.0, 0.0, 0.0);
        }
    }
}

fn shorts_weights(p: vec3<f32>, region: u32, pattern: u32, three: bool, aa: f32) -> vec4<f32> {
    if pattern == 6u {
        return newkit_shorts(p, region, three, aa);
    }
    if pattern == 0u || (region != 0u && region != 2u) {
        return vec4<f32>(1.0, 0.0, 0.0, 0.0);
    }
    let side = abs(p.x);
    let panel = over(side, SIDE_PANEL, aa);
    let pin = max(over(side, SIDE_PANEL - PIN * 0.5, aa) - panel, 0.0);
    if three {
        return vec4<f32>(1.0 - panel - pin, panel, 0.0, pin);
    }
    return vec4<f32>(1.0 - panel - pin, panel, pin, 0.0);
}

fn helmet_weights(p: vec3<f32>, pattern: u32, three: bool, aa: f32) -> vec4<f32> {
    if pattern == 0u {
        return vec4<f32>(1.0, 0.0, 0.0, 0.0);
    }
    if pattern == 5u {
        let w = blend((p.z + 0.12) / 0.26, three);
        return vec4<f32>(0.0, w.x + w.y, w.z, w.w);
    }
    let a = within(p.x, HELMET_STRIPE, aa);
    var b = 0.0;
    if three {
        b = max(within(p.x, HELMET_STRIPE + PIN * 0.6, aa) - a, 0.0);
    }
    return vec4<f32>(0.0, 1.0 - a - b, a, b);
}

fn glyph(d: u32) -> u32 {
    var g = array<u32, 10>(31599u, 29850u, 29671u, 31207u, 18925u, 31183u, 31695u, 9383u, 31727u, 31215u);
    return g[min(d, 9u)];
}

// Ink of the number n at (u, v) in a line of digits h high centred at the
// origin (ocw_core::kit::digits_ink).
fn digits_ink(n: u32, u: f32, v: f32, h: f32) -> f32 {
    let px = h / 5.0;
    var count = 1u;
    if n >= 100u {
        count = 3u;
    } else if n >= 10u {
        count = 2u;
    }
    let width = f32(4u * count - 1u) * px;
    let gx = (u + 0.5 * width) / px;
    let gy = (0.5 * h - v) / px;
    if gx < 0.0 || gy < 0.0 || gx >= width / px || gy >= 5.0 {
        return 0.0;
    }
    let cell = u32(floor(gx / 4.0));
    let col = u32(floor(gx)) - cell * 4u;
    if col >= 3u {
        return 0.0;
    }
    var div = 1u;
    for (var i = cell + 1u; i < count; i++) {
        div = div * 10u;
    }
    let digit = (n / div) % 10u;
    let row = u32(floor(gy));
    return f32((glyph(digit) >> (row * 3u + col)) & 1u);
}

// Box-filtered over the pixel (four taps).
fn digits_cover(n: u32, u: f32, v: f32, h: f32, aa: f32) -> f32 {
    let o = 0.5 * aa;
    return 0.25 * (digits_ink(n, u - o, v - o, h) + digits_ink(n, u + o, v - o, h)
        + digits_ink(n, u - o, v + o, h) + digits_ink(n, u + o, v + o, h));
}

// The newk.it kit (pattern 6; spec 14 Phase 8, 8E; the design and the name
// newk.it are the user's, used with permission; Rust twin:
// ocw_core::kit::newkit, the same layout constants).
const NK_END: f32 = 4.04;
const NK_DOT_CENTRE: f32 = 3.09;
const NK_AXIS_Z: f32 = 0.035;
const NK_SEMI: vec2<f32> = vec2<f32>(0.175, 0.11);
const NK_ROUND: f32 = 0.14;
const NK_COLS: vec2<f32> = vec2<f32>(0.19, 0.31);
const NK_ROWS: vec4<f32> = vec4<f32>(0.01, 0.13, 0.36, 0.62);
const NK_CELL_GAP: f32 = 0.007;
const NK_CELL_STROKE: f32 = 0.011;
const NK_CELL_RADIUS: f32 = 0.035;
const NK_COLLAR: f32 = 0.5;
const NK_COLLAR_X: f32 = 0.1;
const NK_CHEST_XH: f32 = 0.052;
const NK_CHEST_SQUEEZE: f32 = 0.72;
const NK_CHEST_BASE: f32 = 0.322;
const NK_OUTLINE: f32 = 0.006;
const NK_BACK_XH: f32 = 0.13;
const NK_BACK_TOP: f32 = 0.47;
const NK_BACK_BASE: f32 = -0.1;
const NK_BACK_IT_XH: f32 = 0.075;
const NK_BACK_IT_TOP: f32 = 0.11;
const NK_BACK_IT_BASE: f32 = 0.09;
const NK_SLEEVE_LINE: f32 = 0.235;
const NK_SLEEVE_LINE_HALF: f32 = 0.004;
const NK_CUFF: f32 = 0.212;
const NK_SLEEVE_AXIS: vec2<f32> = vec2<f32>(0.18, 0.03);
const NK_SLEEVE_R: f32 = 0.046;
const NK_THIGH_AXIS: vec2<f32> = vec2<f32>(0.09, 0.0);
const NK_THIGH_R: f32 = 0.07;
const NK_LEG_XH: f32 = 0.065;
const NK_LEG_BOTTOM: f32 = -0.285;
const NK_LEG_BASE: f32 = 0.045;
const NK_SQUARES: vec3<f32> = vec3<f32>(-0.265, -0.205, -0.145);
const NK_SQUARE_HALF: f32 = 0.024;
const NK_SQUARE_RADIUS: f32 = 0.008;
const NK_SQUARE_STROKE: f32 = 0.007;
const NK_CHEST_NAME: vec4<f32> = vec4<f32>(-0.085, 0.44, 0.022, 0.11);
const NK_SLEEVE_NAME: vec4<f32> = vec4<f32>(0.0, 0.27, 0.02, 0.1);
const NK_SHORTS_NAME: vec4<f32> = vec4<f32>(0.0, -0.092, 0.02, 0.2);
const NK_SHORTS_BACK_Z: f32 = 0.04;
const NK_SOCK_BAND: f32 = -0.77;
const NK_SOCK_BAND_HALF: f32 = 0.006;
const NK_NAME_MAX: u32 = 12u;
const NK_H: f32 = 0.1;

fn nk_box(p: vec2<f32>, lo: vec2<f32>, hi: vec2<f32>) -> f32 {
    let d = max(lo - p, p - hi);
    return length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0);
}

fn nk_circle(p: vec2<f32>, c: vec2<f32>, r: f32) -> f32 {
    return length(p - c) - r;
}

fn nk_capsule(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, h: f32) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let t = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * t) - h;
}

// A ring of radius r, half width h about c: the top half (part 0), the
// bottom half (1) or the bottom-left quarter (2); flat ends.
fn nk_arc(p: vec2<f32>, c: vec2<f32>, r: f32, h: f32, part: u32) -> f32 {
    let q = p - c;
    var inside = q.y >= 0.0;
    if part == 1u {
        inside = q.y <= 0.0;
    } else if part == 2u {
        inside = q.x <= 0.0 && q.y <= 0.0;
    }
    if inside {
        return abs(length(q) - r) - h;
    }
    let a = nk_box(p, vec2<f32>(c.x - r - h, c.y), vec2<f32>(c.x - r + h, c.y));
    if part == 2u {
        return min(a, nk_box(p, vec2<f32>(c.x, c.y - r - h), vec2<f32>(c.x, c.y - r + h)));
    }
    return min(a, nk_box(p, vec2<f32>(c.x + r - h, c.y), vec2<f32>(c.x + r + h, c.y)));
}

// Signed distance (x-heights) to glyph g of "newk.it" (0 n, 1 e, 2 w, 3 k,
// 4 ".", 5 i, 6 t), p from its left edge and the baseline.
fn nk_glyph(g: u32, p: vec2<f32>) -> f32 {
    switch g {
        case 0u: {
            return min(min(nk_box(p, vec2<f32>(0.0, 0.0), vec2<f32>(0.2, 0.72)),
                nk_box(p, vec2<f32>(0.36, 0.0), vec2<f32>(0.56, 0.72))),
                nk_arc(p, vec2<f32>(0.28, 0.72), 0.18, NK_H, 0u));
        }
        case 1u: {
            var d = min(nk_arc(p, vec2<f32>(0.28, 0.72), 0.18, NK_H, 0u),
                nk_arc(p, vec2<f32>(0.28, 0.28), 0.18, NK_H, 1u));
            d = min(d, nk_box(p, vec2<f32>(0.0, 0.28), vec2<f32>(0.2, 0.72)));
            d = min(d, nk_box(p, vec2<f32>(0.36, 0.28), vec2<f32>(0.56, 0.72)));
            d = min(d, nk_box(p, vec2<f32>(0.0, 0.44), vec2<f32>(0.56, 0.56)));
            return max(d, -nk_box(p, vec2<f32>(0.3, 0.14), vec2<f32>(0.7, 0.44)));
        }
        case 2u: {
            var d = min(nk_box(p, vec2<f32>(0.0, 0.28), vec2<f32>(0.2, 1.0)),
                nk_box(p, vec2<f32>(0.36, 0.28), vec2<f32>(0.56, 1.0)));
            d = min(d, nk_box(p, vec2<f32>(0.72, 0.28), vec2<f32>(0.92, 1.0)));
            d = min(d, nk_arc(p, vec2<f32>(0.28, 0.28), 0.18, NK_H, 1u));
            return min(d, nk_arc(p, vec2<f32>(0.64, 0.28), 0.18, NK_H, 1u));
        }
        case 3u: {
            let diag = max(min(nk_capsule(p, vec2<f32>(0.15, 0.38), vec2<f32>(0.48, 0.92), NK_H),
                nk_capsule(p, vec2<f32>(0.26, 0.5), vec2<f32>(0.48, 0.08), NK_H)),
                nk_box(p, vec2<f32>(0.0, 0.0), vec2<f32>(0.56, 1.0)));
            return min(nk_box(p, vec2<f32>(0.0, 0.0), vec2<f32>(0.2, 1.42)), diag);
        }
        case 4u: {
            return nk_circle(p, vec2<f32>(0.13, 0.13), 0.13);
        }
        case 5u: {
            return min(nk_box(p, vec2<f32>(0.0, 0.0), vec2<f32>(0.2, 1.0)),
                nk_circle(p, vec2<f32>(0.1, 1.24), 0.11));
        }
        default: {
            var d = min(nk_box(p, vec2<f32>(0.04, 0.26), vec2<f32>(0.24, 1.3)),
                nk_arc(p, vec2<f32>(0.3, 0.26), 0.16, NK_H, 2u));
            d = min(d, nk_box(p, vec2<f32>(0.3, 0.0), vec2<f32>(0.44, 0.2)));
            return min(d, nk_box(p, vec2<f32>(0.0, 0.82), vec2<f32>(0.44, 1.0)));
        }
    }
}

// Signed distance (x-heights) to the glyphs first..=last of "newk.it".
fn nk_word(p: vec2<f32>, first: u32, last: u32) -> f32 {
    var starts = array<f32, 7>(0.00, 0.65, 1.30, 2.31, 2.96, 3.31, 3.60);
    if p.y < -0.5 || p.y > 1.9 || p.x < starts[first] - 0.5 || p.x > NK_END + 0.5 {
        return 1.0;
    }
    var d = 1.0;
    for (var g = first; g <= last; g++) {
        d = min(d, nk_glyph(g, vec2<f32>(p.x - starts[g], p.y)));
    }
    return d;
}

// Round the torso from the zip and from the spine (m, + to the right).
fn nk_around(p: vec3<f32>) -> f32 {
    return atan2(p.x / NK_SEMI.x, -(p.z - NK_AXIS_Z) / NK_SEMI.y) * NK_ROUND;
}

fn nk_behind(p: vec3<f32>) -> f32 {
    return atan2(p.x / NK_SEMI.x, (p.z - NK_AXIS_Z) / NK_SEMI.y) * NK_ROUND;
}

// Signed distance to a rounded panel centred at c with the half sizes h
// (the gap taken off).
fn nk_panel_sd(p: vec2<f32>, c: vec2<f32>, h: vec2<f32>) -> f32 {
    let q = abs(p - c) - (h - NK_CELL_GAP) + NK_CELL_RADIUS;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - NK_CELL_RADIUS;
}

// The panel at (u, y): x 1 when filled white, y its signed distance (m).
// The back above the lowest row is one panel across the spine.
fn nk_panel(u: f32, y: f32) -> vec2<f32> {
    let pi_r = 3.14159265 * NK_ROUND;
    if abs(u) > NK_COLS.y && y >= NK_ROWS.y {
        let s = select(-pi_r - u, pi_r - u, u > 0.0);
        let w = pi_r - NK_COLS.y;
        let sd = nk_panel_sd(vec2<f32>(s, y), vec2<f32>(0.0, 0.5 * (NK_ROWS.y + NK_ROWS.w)),
            vec2<f32>(w, 0.5 * (NK_ROWS.w - NK_ROWS.y)));
        return vec2<f32>(0.0, sd);
    }
    var cols = array<f32, 7>(-pi_r, -NK_COLS.y, -NK_COLS.x, 0.0, NK_COLS.x, NK_COLS.y, pi_r);
    var k = 5;
    for (var i = 0; i < 6; i++) {
        if u < cols[i + 1] {
            k = i;
            break;
        }
    }
    var j = 2;
    if y < NK_ROWS.y {
        j = 0;
    } else if y < NK_ROWS.z {
        j = 1;
    }
    var rows = array<f32, 4>(NK_ROWS.x, NK_ROWS.y, NK_ROWS.z, NK_ROWS.w);
    let u0 = cols[k];
    let u1 = cols[k + 1];
    let y0 = rows[j];
    let y1 = rows[j + 1];
    let sd = nk_panel_sd(vec2<f32>(u, y), vec2<f32>(0.5 * (u0 + u1), 0.5 * (y0 + y1)),
        vec2<f32>(0.5 * (u1 - u0), 0.5 * (y1 - y0)));
    let white = (j == 1 && k >= 1 && k <= 4) || (j == 0 && k == 5);
    return vec2<f32>(select(0.0, 1.0, white), sd);
}

fn newkit_jersey(p: vec3<f32>, region: u32, three: bool, aa: f32) -> vec4<f32> {
    let black = vec4<f32>(1.0, 0.0, 0.0, 0.0);
    let white = vec4<f32>(0.0, 0.0, 1.0, 0.0);
    let pink = select(white, vec4<f32>(0.0, 0.0, 0.0, 1.0), three);
    if region == 0u {
        let u = nk_around(p);
        let pn = nk_panel(u, p.y);
        let inside = over(-pn.y, 0.0, aa);
        let core = over(-pn.y, NK_CELL_STROKE, aa);
        var w = mix(black, white, select(inside - core, inside, pn.x > 0.5));
        if p.z < NK_AXIS_Z {
            let g = vec2<f32>(NK_DOT_CENTRE - u / (NK_CHEST_XH * NK_CHEST_SQUEEZE), (p.y - NK_CHEST_BASE) / NK_CHEST_XH);
            // Behind the wordmark the panels' fills only (no outline or gap
            // through the letters).
            if g.x >= -0.2 && g.x < NK_END + 0.2 && g.y >= -0.2 && g.y < 1.65 {
                w = select(black, white, pn.x > 0.5);
            }
            let d = nk_word(g, 0u, 6u) * NK_CHEST_XH * NK_CHEST_SQUEEZE;
            w = mix(w, white, over(-d, -NK_OUTLINE, aa));
            w = mix(w, black, over(-d, 0.0, aa));
        } else {
            let s = nk_behind(p);
            let newk = nk_word(vec2<f32>((NK_BACK_TOP - p.y) / NK_BACK_XH, (s - NK_BACK_BASE) / NK_BACK_XH), 0u, 3u) * NK_BACK_XH;
            let it = nk_word(vec2<f32>(2.96 + (NK_BACK_IT_TOP - p.y) / NK_BACK_IT_XH, (s - NK_BACK_IT_BASE) / NK_BACK_IT_XH), 4u, 6u) * NK_BACK_IT_XH;
            w = mix(w, pink, over(-min(newk, it), 0.0, aa));
        }
        return mix(w, white, over(p.y, NK_COLLAR, aa) * within(p.x, NK_COLLAR_X, aa));
    }
    if region == 1u {
        let line = within(p.y - NK_SLEEVE_LINE, NK_SLEEVE_LINE_HALF, aa);
        var w = mix(black, white, line);
        if p.x > 0.0 {
            // The right sleeve: white with a black line.
            w = mix(white, black, line);
        }
        return mix(w, black, 1.0 - over(p.y, NK_CUFF, aa));
    }
    return black;
}

// The socks: a thin pink band under the cuff.
fn newkit_socks(p: vec3<f32>, region: u32, three: bool, aa: f32) -> vec4<f32> {
    let pink = select(vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 1.0), three);
    if region != 2u {
        return vec4<f32>(1.0, 0.0, 0.0, 0.0);
    }
    return mix(vec4<f32>(1.0, 0.0, 0.0, 0.0), pink, within(p.y - NK_SOCK_BAND, NK_SOCK_BAND_HALF, aa));
}

// Round the thigh from its outside (m): + to the back on the left leg,
// + to the front on the right one.
fn nk_round_thigh(p: vec3<f32>) -> f32 {
    let dx = abs(p.x) - NK_THIGH_AXIS.x;
    let dz = p.z - NK_THIGH_AXIS.y;
    return atan2(select(-dz, dz, p.x < 0.0), dx) * NK_THIGH_R;
}

fn newkit_shorts(p: vec3<f32>, region: u32, three: bool, aa: f32) -> vec4<f32> {
    let black = vec4<f32>(1.0, 0.0, 0.0, 0.0);
    let white = vec4<f32>(0.0, 0.0, 1.0, 0.0);
    if region != 2u {
        return black;
    }
    let s = nk_round_thigh(p);
    if p.x < 0.0 {
        let pink = select(white, vec4<f32>(0.0, 0.0, 0.0, 1.0), three);
        let d = nk_word(vec2<f32>((p.y - NK_LEG_BOTTOM) / NK_LEG_XH, (NK_LEG_BASE - s) / NK_LEG_XH), 0u, 6u) * NK_LEG_XH;
        return mix(black, pink, over(-d, 0.0, aa));
    }
    var squares = array<f32, 3>(NK_SQUARES.x, NK_SQUARES.y, NK_SQUARES.z);
    var cov = 0.0;
    for (var i = 0; i < 3; i++) {
        let q = abs(vec2<f32>(s, p.y - squares[i])) - NK_SQUARE_HALF + NK_SQUARE_RADIUS;
        let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - NK_SQUARE_RADIUS;
        var c = over(-d, 0.0, aa);
        if i > 0 {
            c = c - over(-d, NK_SQUARE_STROKE, aa);
        }
        cov = max(cov, c);
    }
    return mix(black, white, cov);
}

// The name font (ocw_core::kit::newkit::NAME_GLYPHS): 4 x 7 pixels, bit
// row * 4 + col.
fn nk_name_glyph(c: u32) -> u32 {
    var g = array<u32, 40>(0u, 161085846u, 127498647u, 235999518u, 127506839u, 252801311u, 17920287u, 244961566u, 161085849u, 119677479u, 110659724u, 160772953u, 252776721u, 161062905u, 161340345u, 110729622u, 17922455u, 177576342u, 160790935u, 126378270u, 35791399u, 110729625u, 107583897u, 167745945u, 160851609u, 35792213u, 252781711u, 110861718u, 119677490u, 252856470u, 126380167u, 143194521u, 110659359u, 110719254u, 35792015u, 110717334u, 109635990u, 28672u, 33554432u, 34u);
    return g[min(c, 39u)];
}

// Ink of the packed name at (u, v) in its spot (centred, u to the reader's
// right): ocw_core::kit::newkit::name_ink.
fn nk_name_ink(name: vec4<u32>, u: f32, v: f32, h_max: f32, w_max: f32) -> f32 {
    let n = min(name.w, NK_NAME_MAX);
    if n == 0u {
        return 0.0;
    }
    let px = min(h_max / 7.0, w_max / f32(6u * n - 2u));
    let h = px * 7.0;
    let width = f32(6u * n - 2u) * px;
    let gx = (u + 0.5 * width) / px;
    let gy = (0.5 * h - v) / px;
    if gx < 0.0 || gy < 0.0 || gx >= width / px || gy >= 7.0 {
        return 0.0;
    }
    let cell = u32(floor(gx / 6.0));
    let col = u32(floor(gx)) - cell * 6u;
    if col >= 4u || cell >= n {
        return 0.0;
    }
    var words = array<u32, 3>(name.x, name.y, name.z);
    let code = (words[cell / 5u] >> (6u * (cell % 5u))) & 63u;
    let row = u32(floor(gy));
    return f32((nk_name_glyph(code) >> (row * 4u + col)) & 1u);
}

// Where the name sits at p (xy: the spot's coordinates, z: the largest
// letter height, 0 = none; w: the widest line).
fn nk_name_spot(garment: u32, region: u32, p: vec3<f32>) -> vec4<f32> {
    if garment == 1u && region == 0u && p.z < NK_AXIS_Z && (p.y < NK_COLLAR || abs(p.x) >= NK_COLLAR_X) {
        let c = NK_CHEST_NAME;
        return vec4<f32>(c.x - nk_around(p), p.y - c.y, c.z, c.w);
    }
    if garment == 1u && region == 1u && p.x < 0.0 {
        let dx = -(p.x + NK_SLEEVE_AXIS.x);
        let dz = p.z - NK_SLEEVE_AXIS.y;
        if dx > 0.0 {
            let c = NK_SLEEVE_NAME;
            return vec4<f32>(atan2(dz, dx) * NK_SLEEVE_R - c.x, p.y - c.y, c.z, c.w);
        }
    }
    if garment == 2u && region == 0u && p.z > NK_SHORTS_BACK_Z {
        let c = NK_SHORTS_NAME;
        return vec4<f32>(p.x - c.x, p.y - c.y, c.z, c.w);
    }
    return vec4<f32>(0.0);
}

// The name's ink, box-filtered over the pixel (four taps).
fn nk_name_cover(name: vec4<u32>, s: vec4<f32>, aa: f32) -> f32 {
    if s.z <= 0.0 {
        return 0.0;
    }
    let o = 0.5 * aa;
    return 0.25 * (nk_name_ink(name, s.x - o, s.y - o, s.z, s.w) + nk_name_ink(name, s.x + o, s.y - o, s.z, s.w)
        + nk_name_ink(name, s.x - o, s.y + o, s.z, s.w) + nk_name_ink(name, s.x + o, s.y + o, s.z, s.w));
}

// The rest-to-world frame of the surface from screen derivatives: the
// mesh's rest coordinates are an affine image of its world position, so
// (dlx, dly) ↦ (dwx, dwy) is the same linear map everywhere on it.
struct Frame {
    l1: vec3<f32>,
    l2: vec3<f32>,
    w1: vec3<f32>,
    w2: vec3<f32>,
}

// A world direction (the normal) in rest coordinates.
// The colour-shift pearl seen at `cos_view` (Rust twin: gear::pearl_colour).
fn pearl_colour(cos_view: f32) -> vec3<f32> {
    let deg = degrees(acos(clamp(cos_view, 0.0, 1.0)));
    let s = PEARL_STOPS;
    var c = mix(PEARL_FACE, PEARL_MID, smoothstep(s.x, s.y, deg));
    c = mix(c, PEARL_GOLD, smoothstep(s.y, s.z, deg));
    return mix(c, PEARL_GRAZE, smoothstep(s.z, s.w, deg));
}

// A saturated rainbow colour of hue `h` (0 ... 1).
fn rainbow(h: f32) -> vec3<f32> {
    return clamp(abs(fract(vec3<f32>(h) + vec3<f32>(0.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0) - 1.0, vec3<f32>(0.0), vec3<f32>(1.0));
}

// One layer of holographic slivers in plane coordinates `uv` (m): a needle
// per cell of `size` for a `share` of the cells, of random direction and
// length (Rust twin: gear::sliver_cover). x: how much of the pixel it
// covers; y, z, w: its own random numbers (hue, tilt).
fn sliver(uv: vec2<f32>, layer: f32, size: f32, share: f32, px: f32) -> vec4<f32> {
    let cell = floor(uv / size);
    let key = vec3<f32>(cell, layer * 71.0);
    let h0 = hash1(key);
    let h1 = hash1(key + vec3<f32>(17.0, 3.0, 11.0));
    let h2 = hash1(key + vec3<f32>(5.0, 29.0, 7.0));
    let h3 = hash1(key + vec3<f32>(41.0, 13.0, 23.0));
    if h0 <= 1.0 - share {
        return vec4<f32>(0.0, h1, h2, h3);
    }
    let a = h1 * 3.14159265;
    let dir = vec2<f32>(cos(a), sin(a));
    let centre = (cell + 0.5 + (vec2<f32>(h2, h3) - 0.5) * SLIVER_JITTER) * size;
    let half_len = 0.5 * size * mix(SLIVER_LEN.x, SLIVER_LEN.y, fract(h0 * 7.0 + h2));
    let q = uv - centre;
    let along = clamp(dot(q, dir), -half_len, half_len);
    let dist = length(q - dir * along);
    let hw = max(SLIVER_HALF_W_M, px * 0.5);
    let edge = 1.0 - smoothstep(hw - px * 0.5, hw + px * 0.5, dist);
    return vec4<f32>(edge * min(SLIVER_HALF_W_M * 2.0 / max(px, 1e-9), 1.0), h1, h2, h3);
}

fn to_rest(f: Frame, n: vec3<f32>) -> vec3<f32> {
    let wn = cross(f.w1, f.w2);
    let ln = cross(f.l1, f.l2);
    let det = dot(wn, wn);
    if det <= 0.0 || dot(ln, ln) <= 0.0 {
        return vec3<f32>(0.0, 1.0, 0.0);
    }
    let a = dot(n, cross(f.w2, wn)) / det;
    let b = dot(n, cross(wn, f.w1)) / det;
    let c = dot(n, wn) / det;
    let s = length(f.w1) / max(length(f.l1), 1e-12);
    return normalize(a * f.l1 + b * f.l2 + c * s * ln);
}

// A rest-coordinate direction in the world.
fn to_world(f: Frame, v: vec3<f32>) -> vec3<f32> {
    let ln = cross(f.l1, f.l2);
    let det = dot(ln, ln);
    if det <= 0.0 {
        return vec3<f32>(0.0, 1.0, 0.0);
    }
    let a = dot(v, cross(f.l2, ln)) / det;
    let b = dot(v, cross(ln, f.l1)) / det;
    let c = dot(v, ln) / det;
    let s = length(f.w1) / max(length(f.l1), 1e-12);
    return a * f.w1 + b * f.w2 + c * cross(f.w1, f.w2) / max(s, 1e-12);
}

// Mikkelsen's bump mapping from the height's screen derivatives. (Seen
// exactly edge-on there is no slope to take and nothing to normalise: the
// normal stays.)
fn bump(n: vec3<f32>, f: Frame, dhx: f32, dhy: f32) -> vec3<f32> {
    let r1 = cross(f.w2, n);
    let r2 = cross(n, f.w1);
    let det = dot(f.w1, r1);
    let g = sign(det) * (dhx * r1 + dhy * r2);
    let b = abs(det) * n - g;
    if dot(b, b) <= 0.0 {
        return n;
    }
    return normalize(b);
}

// A unit vector across the unit normal `n` (Rust twin: gear::any_tangent).
fn any_tangent(n: vec3<f32>) -> vec3<f32> {
    let a = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.7);
    return normalize(cross(n, a));
}

struct Detail {
    albedo: vec3<f32>,
    rough: f32,
    // Height derivatives along the screen (bump).
    dhx: f32,
    dhy: f32,
}

// A texture layer, triplanar in rest coordinates: albedo (tinted to
// `tone`), roughness and the bump.
fn triplanar(lk: GearLook, slot: u32, layer: i32, p: vec3<f32>, nl: vec3<f32>, f: Frame, tone: vec3<f32>, strength: f32) -> Detail {
    // A variable: arrays are indexed by a run-time layer.
    var look = lk;
    let size = look.layers[layer].w;
    var w = pow(abs(nl), vec3<f32>(4.0));
    w = w / max(w.x + w.y + w.z, 1e-6);
    // Planes: x → (z, y), y → (x, z), z → (x, y).
    let uvx = p.zy / size;
    let uvy = p.xz / size;
    let uvz = p.xy / size;
    let ax = sample_albedo(slot, uvx, layer, f.l1.zy / size, f.l2.zy / size);
    let ay = sample_albedo(slot, uvy, layer, f.l1.xz / size, f.l2.xz / size);
    let az = sample_albedo(slot, uvz, layer, f.l1.xy / size, f.l2.xy / size);
    let nx = sample_normal(slot, uvx, layer, f.l1.zy / size, f.l2.zy / size);
    let ny = sample_normal(slot, uvy, layer, f.l1.xz / size, f.l2.xz / size);
    let nz = sample_normal(slot, uvz, layer, f.l1.xy / size, f.l2.xy / size);
    let a = ax * w.x + ay * w.y + az * w.z;
    // How the relief leans along each plane's axes (`maps::lean`).
    let g = vec3<f32>(0.0, nx.y, nx.x) * w.x + vec3<f32>(ny.x, 0.0, ny.y) * w.y
        + vec3<f32>(nz.x, nz.y, 0.0) * w.z;
    // Height in units of the repeat: slope × size.
    let gs = -g * strength * size * 0.15;
    var d: Detail;
    let mean = max(look.layers[layer].rgb, vec3<f32>(0.02));
    d.albedo = clamp(a.rgb * tone / mean, vec3<f32>(0.0), vec3<f32>(1.0));
    d.rough = clamp(a.a, 0.05, 1.0);
    d.dhx = dot(gs, f.l1) / size;
    d.dhy = dot(gs, f.l2) / size;
    return d;
}

// The detail heights (m) of the procedural materials at rest point q.
fn h_twill(q: vec3<f32>, plane: u32, strength: f32) -> vec2<f32> {
    // A 2 × 2 twill of 3 mm tows on the dominant plane; y: the tow's
    // shade (along u lighter).
    var uv = q.xy;
    if plane == 0u {
        uv = q.zy;
    } else if plane == 1u {
        uv = q.xz;
    }
    let t = uv / 0.003;
    let cell = floor(t);
    let fr = t - cell;
    let along_u = (i32(cell.x) - i32(cell.y) + 4096) % 4 < 2;
    let across = select(fr.x, fr.y, along_u);
    return vec2<f32>(sin(3.14159 * across) * 0.0004 * strength, select(0.8, 1.25, along_u));
}

fn h_grain(q: vec3<f32>, size: f32, amp: f32) -> f32 {
    return noise3(q / max(size, 1e-4)) * size * amp;
}

fn h_metal(q: vec3<f32>, size: f32, strength: f32) -> f32 {
    // Spun: fine rings about the node's x axis.
    let r = length(q.yz);
    return (noise3(vec3<f32>(r / max(size, 1e-4), q.x * 3.0, 0.5)) - 0.5) * size * 0.2 * strength;
}

// Linear brushing: fine grooves along the rest direction `a` (unit), with
// `b1`, `b2` across it.
fn h_brushed(q: vec3<f32>, a: vec3<f32>, b1: vec3<f32>, b2: vec3<f32>, size: f32, strength: f32) -> f32 {
    let s = max(size, 1e-4);
    return (noise3(vec3<f32>(dot(q, a) * 3.0, dot(q, b1) / s, dot(q, b2) / s)) - 0.5) * s * 0.2 * strength;
}

// How a metal surface is brushed (Rust twin: gear::brush): `nl` the rest
// normal, `al` the tube's axis in rest coordinates (zero on flat faces),
// `q` the rest point.
fn brush(nl: vec3<f32>, al: vec3<f32>, q: vec3<f32>) -> u32 {
    if abs(nl.x) > 0.7 {
        // A face across the axle: discs, flanges, rings, rotors.
        return BRUSH_SPUN;
    }
    if dot(al, al) < 0.25 {
        return BRUSH_PLAIN;
    }
    if abs(al.x) > 0.9 && length(q.yz) < AXLE_R {
        return BRUSH_SPUN;
    }
    return BRUSH_LINEAR;
}

fn h_tyre(q: vec3<f32>, size: f32, strength: f32) -> f32 {
    // About the hub: a slick centre strip, a file tread on the shoulders
    // (diamonds of `size`, a whole number round the wheel: no seam).
    let count = floor(6.2832 * 0.33 / size);
    let u = atan2(q.y, q.z) / 6.2832 * count * size;
    let a = fract((u + q.x) / size) - 0.5;
    let b = fract((u - q.x) / size) - 0.5;
    let diamond = (abs(a) + abs(b)) * size;
    let centre = 1.0 - smoothstep(0.003, 0.006, abs(q.x));
    return diamond * 0.12 * strength * (1.0 - centre) + noise3(q * 900.0) * 0.00015;
}

fn h_rib(q: vec3<f32>, size: f32, strength: f32) -> f32 {
    return sin(q.y / max(size, 1e-4) * 6.2832) * size * 0.03 * strength;
}

// The hair's strands (hair v2, 4N *Hair*; Rust twin for the pictures:
// ocw-assets' hair-preview example): 0 … 1 at flow coordinate `s` (m
// across the strands) and rest point `p`, by texture code – 1 straight,
// 2 wavy, 3 curly, 4 coily, 5 cropped (single short hairs), 6 locs,
// 7 braided (the geometry codes the plait's herringbone into `s`).
fn hair_strand(texture: u32, s: f32, p: vec3<f32>) -> f32 {
    let along = vec2<f32>(p.y * 25.0 + p.x * 9.0, p.z * 25.0);
    if texture == 2u {
        return noise3(vec3<f32>((s + 0.004 * sin(p.y * 180.0)) * 1800.0, along));
    }
    if texture == 3u {
        let wave = 0.006 * sin(p.y * 420.0 + p.x * 300.0);
        return 0.5 * noise3(vec3<f32>((s + wave) * 1500.0, p.y * 60.0, p.z * 60.0)) + 0.5 * noise3(p * 260.0);
    }
    if texture == 4u {
        return smoothstep(0.25, 0.75, noise3(p * 700.0));
    }
    if texture == 5u {
        return noise3(p * 1600.0);
    }
    if texture == 6u {
        let rope = fract(s / 0.009);
        let groove = smoothstep(0.0, 0.25, rope) * smoothstep(1.0, 0.75, rope);
        return groove * (0.4 + 0.6 * noise3(vec3<f32>(s * 1800.0, along)));
    }
    if texture == 7u {
        let plait = smoothstep(0.1, 0.45, abs(fract(s / 0.007) - 0.5) * 2.0);
        return plait * (0.5 + 0.5 * noise3(vec3<f32>(s * 1500.0, along)));
    }
    return noise3(vec3<f32>(s * 1800.0, along));
}

// Height of `kind`'s detail at q (the twill: its own function).
fn detail_height(kind: u32, q: vec3<f32>, size: f32, strength: f32) -> f32 {
    if kind == KIND_METAL {
        return h_metal(q, size, strength);
    }
    if kind == KIND_TYRE {
        return h_tyre(q, size, strength);
    }
    if kind == KIND_GRIP || kind == KIND_PAD {
        return h_grain(q, size, 0.25 * strength);
    }
    if kind == KIND_LYCRA {
        return h_rib(q, size, strength);
    }
    // Knit and leather without the library: a fine grain.
    return h_grain(q, size, 0.08 * strength);
}

// The clip position of a local point, computed relative to the eye. By way
// of the world position it is only as fine as an f32 there: 2 mm steps
// 25 km from a world's origin, more than a decal's lift (0.4 - 0.7 mm), so
// the paint came through the letters laid on it. The node's place minus
// the eye's is exact, and the rest stays small.
fn local_to_clip(world_from_local: mat4x4<f32>, position: vec3<f32>) -> vec4<f32> {
    let node = world_from_local[3].xyz - view.world_position;
    let turned = world_from_local[0].xyz * position.x
        + world_from_local[1].xyz * position.y
        + world_from_local[2].xyz * position.z;
    let rel = node + turned;
    let in_view = view.view_from_world[0].xyz * rel.x
        + view.view_from_world[1].xyz * rel.y
        + view.view_from_world[2].xyz * rel.z;
    return view.clip_from_view * vec4<f32>(in_view, 1.0);
}

// The way from the eye to a fragment along the world's axes, as fine as the
// depth buffer (see local_to_clip).
fn eye_to_fragment(frag_coord: vec4<f32>) -> vec3<f32> {
    return direction_view_to_world(position_ndc_to_view(frag_coord_to_ndc(frag_coord)));
}

// Bevy's mesh vertex shader (no skins or morph targets: the avatars are
// posed by their nodes and morphed on the CPU) with that clip position.
@vertex
fn vertex(vertex_in: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_in, vertex_in.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_in.instance_index);
@if(VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex_in.instance_index);
    out.world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
    out.position = local_to_clip(world_from_local, vertex.position);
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

// What a lens (KIND_LENS) sees in direction r (world): outdoors the sky
// from the horizon's colour (the scene's fog: day, dusk, cloud and night as
// they are) up to a deeper zenith, a ridge of hills, the ground and the
// sun's glow; in a tunnel (sky 0) dark walls under a row of lamps; without
// fog (the workshop, the pictures) a room with two bright windows. In
// displayed units. No texture and no pass: a few sines per pixel of a lens.
fn lens_world(r: vec3<f32>, sky: f32) -> vec3<f32> {
    let round = atan2(r.z, r.x);
@if(DISTANCE_FOG) {
    let horizon = fog.base_color.rgb;
    // A clear day's horizon is bluish: a blue zenith; under cloud a grey one.
    let blue = clamp((horizon.b - horizon.r) / max(horizon.b, 0.001) * 3.0, 0.0, 1.0);
    let zenith = horizon * mix(vec3<f32>(0.72), vec3<f32>(0.3, 0.5, 0.92), blue);
    var c = mix(horizon * 1.1, zenith, smoothstep(0.0, 0.75, r.y));
    let sun = lights.directional_lights[0].direction_to_light;
    let light = lights.directional_lights[0].color.rgb * view.exposure;
    c += min(light, vec3<f32>(2.0)) * 0.6 * pow(max(dot(r, sun), 0.0), 40.0);
    let ridge = 0.05 + 0.035 * sin(round * 3.0 + 0.6) + 0.02 * sin(round * 7.0);
    let ground = horizon * mix(vec3<f32>(0.2, 0.23, 0.15), vec3<f32>(0.3, 0.29, 0.27), smoothstep(0.05, 0.6, -r.y));
    let hills = horizon * vec3<f32>(0.26, 0.32, 0.3);
    c = mix(hills, c, smoothstep(ridge - 0.015, ridge + 0.015, r.y));
    c = mix(ground, c, smoothstep(-0.03, 0.0, r.y));
    let lamp = smoothstep(0.80, 0.9, r.y) * smoothstep(0.2, 0.5, abs(sin(r.z * 9.0)));
    let tunnel = vec3<f32>(0.035, 0.033, 0.03) * (1.0 + r.y) + vec3<f32>(0.5, 0.42, 0.3) * lamp;
    return mix(tunnel, c, sky);
}
@else {
    var c = mix(vec3<f32>(0.05, 0.045, 0.04), vec3<f32>(0.17, 0.17, 0.18), smoothstep(-0.4, 0.5, r.y));
    // Windows at two sides, each with its cross bar.
    let across = sin(round * 2.0 + 0.8);
    let pane = smoothstep(0.55, 0.62, across) * smoothstep(0.08, 0.13, r.y) * (1.0 - smoothstep(0.56, 0.62, r.y));
    let bar = smoothstep(0.008, 0.022, abs(r.y - 0.34));
    c = mix(c, vec3<f32>(0.85, 0.9, 1.0), pane * bar);
    return c;
}
}

// What a bike's surface of roughness `rough` mirrors towards `r`, in units
// of the ambient light at the place (`open` how much of the open sky's is
// there, 0 ... 1): the rougher, the softer its edges; and as soft as the
// surface turns within a pixel (`spread`), or a lamp in a thin tube would be
// a row of dots.
fn bike_world(r: vec3<f32>, rough: f32, spread: f32, open: f32) -> vec3<f32> {
    let soft = 0.02 + 0.9 * rough * rough + spread;
    let ambient = view.exposure * lights.ambient_color.rgb;
    let round = atan2(r.z, r.x);
    if lights.ambient_color.a > 0.0 {
        // (The lamps are warm; steel in all of their colour looks rusty.)
        let lamp = mix(vec3<f32>(dot(ambient, LUMA)), ambient, 0.35);
        // Indoors: under the bike a grey mat on a bright wooden floor,
        // darker towards the walls; a light wall on one side and a dark one on the
        // other, a bright window in the light one; a row of long lamps on
        // either side under the ceiling.
        let down = r.xz / max(-r.y, 0.05);
        let away = length(down);
        let wood = vec3<f32>(1.80, 1.60, 1.42) * mix(1.0, 0.45, smoothstep(2.0, 5.0 + soft, away));
        let grey = vec3<f32>(0.76, 0.76, 0.77);
        let land = mix(grey, wood, smoothstep(0.62 - 2.0 * soft, 0.72 + 2.0 * soft, away));
        let side = smoothstep(-0.30 - soft, 0.30 + soft, sin(round + 2.2));
        var c = mix(vec3<f32>(0.20, 0.20, 0.22), vec3<f32>(1.15, 1.18, 1.16), side);
        c = mix(c, vec3<f32>(0.45), smoothstep(0.45 - soft, 0.60 + soft, r.y));
        c = mix(land, c, smoothstep(-0.05 - soft, 0.03 + soft, r.y));
        let at = r.xz / max(r.y, 0.05);
        let w = 0.13 + soft;
        let long = 1.0 - smoothstep(2.6, 3.4 + 2.0 * soft, abs(at.y));
        let across = 1.0 - smoothstep(2.6, 3.4 + 2.0 * soft, abs(at.x));
        let rows = (1.0 - smoothstep(0.5 * w, w, abs(abs(at.x) - 0.75))) * long;
        let cross_row = (1.0 - smoothstep(0.5 * w, w, abs(abs(at.y) - 1.5))) * across;
        c += vec3<f32>(17.0, 16.5, 15.8) * (0.13 / w) * max(rows, 0.6 * cross_row) * smoothstep(0.05, 0.25, r.y);
        let pane = smoothstep(0.55 - soft, 0.62 + soft, sin(round + 0.8))
            * smoothstep(0.06 - soft, 0.13 + soft, r.y) * (1.0 - smoothstep(0.40 - soft, 0.50 + soft, r.y));
        c += vec3<f32>(3.2, 3.5, 4.0) * pane;
        return lamp * c;
    }
    var sky = vec3<f32>(1.1);
    var below = vec3<f32>(0.55);
    if globals.scene[0].w >= 0.5 {
        sky = globals.scene[0].rgb;
        below = globals.scene[1].rgb + 0.7 * globals.scene[2].rgb;
    }
    // (What lies round a rider is hardly as green as the meadows: the road.
    // More of their green makes a chain look like olive brass.)
    below = 0.8 * mix(vec3<f32>(dot(below, LUMA)), below, 0.12);
    // Bright and pale with haze over the horizon, deeper and bluer above,
    // the mean the hemisphere's (all blue, steel looks lilac).
    let haze = mix(vec3<f32>(dot(sky, LUMA)), sky, 0.45);
    let high = mix(haze * 1.35, sky * 0.72, smoothstep(0.02, 0.85, r.y));
    // A ragged line of trees and hills; the ground dark in the bike's own
    // shadow right below.
    let ridge = 0.09 + 0.045 * sin(round * 3.0 + 0.6) + 0.025 * sin(round * 7.0) + 0.012 * sin(round * 19.0);
    let trees = mix(below, sky, 0.35) * vec3<f32>(0.28, 0.30, 0.26);
    let ground = below * mix(1.0, 0.55, smoothstep(0.35, 0.95, -r.y));
    let land = mix(ground, trees, smoothstep(-0.10 - soft, 0.0, r.y) * (1.0 - 0.75 * smoothstep(0.1, 0.5, rough)));
    let c = mix(land, high, smoothstep(ridge - 0.012 - soft, ridge + 0.012 + soft, r.y));
    return ambient * c * open;
}

// What a finish makes of a bike's surface.
struct Made {
    albedo: vec3<f32>,
    metallic: f32,
    rough: f32,
    kind: u32,
    strength: f32,
    size: f32,
    // The light and the mirrored world that reach it (a hollow: little).
    shade: f32,
}

// The finish `make` with its coordinate `along` at rest point `p` (`px`: a
// pixel there, m) of a part of slot colour `base`; `own`: it takes the
// finish's colour, not only its gloss and detail.
fn finished(make: u32, along: f32, p: vec3<f32>, px: f32, base: vec3<f32>, m0: Made, own: bool) -> Made {
    var m = m0;
    var tone = base;
    let r = length(p.yz);
    switch make {
        case FINISH_POLISHED: {
            tone = vec3<f32>(0.58, 0.58, 0.59);
            m.metallic = 1.0;
            m.rough = 0.17;
            m.kind = KIND_METAL;
            m.strength = 0.25;
        }
        case FINISH_SATIN: {
            tone = vec3<f32>(0.49, 0.49, 0.50);
            m.metallic = 1.0;
            m.rough = 0.36;
            m.kind = KIND_METAL;
            m.strength = 0.7;
        }
        case FINISH_BLACK: {
            tone = vec3<f32>(0.013, 0.013, 0.014);
            m.metallic = 0.3;
            m.rough = 0.38;
            m.kind = KIND_METAL;
            m.strength = 0.4;
        }
        case FINISH_COG, FINISH_COGS_DRAWN: {
            tone = vec3<f32>(0.50, 0.485, 0.455);
            m.metallic = 1.0;
            m.rough = 0.30;
            m.kind = KIND_METAL;
            m.strength = 0.8;
            if make == FINISH_COG {
                m.shade = mix(0.35, 1.0, smoothstep(0.0, 0.55, along));
            } else {
                // Every cog's edge, the gaps between them in its shade.
                let t = abs(fract(along / COG_STEP + 0.5) - 0.5) * 2.0;
                let cut = 1.0 - smoothstep(0.35, 0.60, t);
                m.shade = mix(0.80, mix(0.58, 1.0, cut), 1.0 - smoothstep(0.0015, 0.0035, px));
            }
        }
        case FINISH_CHAIN, FINISH_CHAIN_RUN: {
            tone = vec3<f32>(0.34, 0.325, 0.30);
            m.metallic = 1.0;
            m.rough = 0.33;
            m.kind = KIND_METAL;
            m.strength = 0.3;
            if make == FINISH_CHAIN {
                // The inner plates lie in the outer ones' shade.
                m.shade = select(1.0, 0.82, dot(base, LUMA) < 0.25);
            } else {
                // Its plates: waisted between the pins, every other one
                // further in.
                let t = along / CHAIN_PITCH;
                let waist = 0.5 + 0.5 * cos(6.2831853 * t);
                let link = select(0.86, 1.0, fract(0.5 * t) < 0.5);
                m.shade = mix(0.86, mix(0.68, 1.0, smoothstep(0.0, 0.40, waist)) * link, 1.0 - smoothstep(0.0025, 0.006, px));
            }
        }
        case FINISH_ROTOR, FINISH_ROTOR_DRAWN: {
            m.kind = KIND_METAL;
            if r > along - ROTOR_BAND - 0.0004 {
                tone = vec3<f32>(0.50, 0.495, 0.48);
                m.metallic = 1.0;
                m.rough = 0.30;
                m.strength = 1.4;
            } else {
                // The arms and the carrier: black anodised.
                tone = vec3<f32>(0.022, 0.022, 0.024);
                m.metallic = 0.4;
                m.rough = 0.40;
                m.strength = 0.4;
            }
            if make == FINISH_ROTOR_DRAWN && r > along - ROTOR_BAND {
                // The groups of holes: a round one, a long one, a round one,
                // slanted.
                let g = atan2(p.z, p.y) / 0.78539816;
                let u = (g - round(g)) * 0.78539816 * r;
                let w = r - (along - 0.5 * ROTOR_BAND);
                let lean = w - u * 0.4235;
                let hole = min(min(length(vec2<f32>(u - 0.0085, w - 0.0036)), length(vec2<f32>(u + 0.0085, w + 0.0036))), length(vec2<f32>(max(abs(u) - 0.0022, 0.0), lean)));
                let cover = 1.0 - smoothstep(0.0021 - 0.5 * px, 0.0021 + 0.5 * px, hole);
                m.shade = 1.0 - 0.9 * cover * clamp(0.0042 / max(px, 0.0042), 0.0, 1.0);
            }
        }
        case FINISH_RING, FINISH_RING_DRAWN: {
            m.kind = KIND_METAL;
            m.strength = 0.8;
            let teeth = over(r, along - 0.0042, max(0.75 * px, 1e-5));
            // Dark anodised with a bright groove turned into it, the teeth
            // worn to the bare metal.
            tone = mix(vec3<f32>(0.036, 0.037, 0.040), vec3<f32>(0.44, 0.43, 0.41), teeth);
            m.metallic = mix(0.75, 1.0, teeth);
            m.rough = 0.34;
            if make == FINISH_RING_DRAWN {
                let count = round(6.2831853 * along / CHAIN_PITCH);
                let t = abs(fract(atan2(p.z, p.y) / 6.2831853 * count) - 0.5) * 2.0;
                let gap = smoothstep(0.45, 0.75, t) * smoothstep(along - 0.0040, along - 0.0015, r);
                m.shade = 1.0 - 0.5 * gap * (1.0 - smoothstep(0.0025, 0.006, px)) - 0.2 * teeth * smoothstep(0.0025, 0.006, px);
            }
        }
        case FINISH_SPOKE: {
            m.kind = KIND_METAL;
            m.metallic = max(m.metallic, 0.9);
            m.rough = 0.26;
            m.strength = 0.0;
            // The nipple at the rim, lighter.
            let nipple = 1.0 - smoothstep(0.011 - px, 0.011 + px, along);
            tone = base * (1.0 + 0.25 * nipple);
            m.albedo = tone;
            return m;
        }
        case FINISH_BOLT: {
            tone = vec3<f32>(0.10, 0.10, 0.105);
            m.metallic = 1.0;
            m.rough = 0.32;
            m.kind = KIND_METAL;
            m.strength = 0.0;
        }
        case FINISH_RUBBER: {
            tone = vec3<f32>(0.016, 0.016, 0.0165);
            m.metallic = 0.0;
            m.rough = 0.72;
            m.kind = KIND_GRIP;
        }
        case FINISH_COVER: {
            tone = vec3<f32>(0.0145, 0.0145, 0.015);
            m.metallic = 0.0;
            m.rough = 0.50;
        }
        case FINISH_HOUSING: {
            tone = vec3<f32>(0.011, 0.011, 0.012);
            m.metallic = 0.0;
            m.rough = 0.30;
            m.kind = KIND_PLASTIC;
        }
        case FINISH_PLASTIC: {
            tone = vec3<f32>(0.019, 0.019, 0.020);
            m.metallic = 0.0;
            m.rough = 0.52;
            m.kind = KIND_GRIP;
            m.strength = 0.25;
            m.size = 0.0009;
        }
        case FINISH_TAPE: {
            m.rough = 0.62;
            m.metallic = 0.0;
            m.kind = KIND_GRIP;
            m.albedo = base;
            return m;
        }
        case FINISH_CLOTH: {
            tone = vec3<f32>(0.017, 0.017, 0.019);
            m.metallic = 0.0;
            m.rough = 0.88;
            m.kind = KIND_GRIP;
        }
        case FINISH_TYRE, FINISH_KNOBS_DRAWN, FINISH_CENTRE_DRAWN, FINISH_CASING: {
            // The tread a little dusty and matt, the side wall darker and
            // smoother.
            let wall = smoothstep(1.02, 1.12, along);
            let dust = (1.0 - wall) * (0.35 + 0.65 * noise3(p * 55.0)) * f32(own);
            m.albedo = mix(base * mix(1.0, 0.8, wall * f32(own)), vec3<f32>(0.062, 0.055, 0.046), 0.18 * dust);
            m.rough = mix(0.86, 0.60, wall);
            if make == FINISH_CASING {
                m.shade = mix(0.45, 1.0, wall);
            } else if make != FINISH_TYRE {
                let turn = atan2(p.z, p.y) / 6.2831853;
                var block = 0.0;
                if make == FINISH_KNOBS_DRAWN {
                    let e = 0.03;
                    let a = abs(fract(turn * TRAIL_BLOCKS + 0.5) - 0.5);
                    let b = abs(fract(turn * TRAIL_BLOCKS) - 0.5);
                    let c = abs(fract(turn * TRAIL_BLOCKS + 0.25) - 0.5);
                    block = (1.0 - smoothstep(0.17 - e, 0.17 + e, a)) * (1.0 - smoothstep(0.19, 0.23, along));
                    block = max(block, (1.0 - smoothstep(0.17 - e, 0.17 + e, b)) * smoothstep(0.22, 0.27, along) * (1.0 - smoothstep(0.55, 0.60, along)));
                    block = max(block, (1.0 - smoothstep(0.21 - e, 0.21 + e, c)) * smoothstep(0.70, 0.76, along) * (1.0 - smoothstep(1.09, 1.14, along)));
                } else {
                    let a = abs(fract(turn * GRAVEL_BLOCKS + 0.5) - 0.5);
                    block = (1.0 - smoothstep(0.25, 0.31, a)) * (1.0 - smoothstep(0.27, 0.32, along));
                    block = max(block, smoothstep(0.30, 0.36, along));
                }
                block = max(block, wall);
                m.shade = mix(0.72, mix(0.45, 1.0, block), 1.0 - smoothstep(0.006, 0.016, px));
                m.shade = max(m.shade, wall);
            }
            return m;
        }
        default: {
            return m;
        }
    }
    if own {
        m.albedo = tone;
    }
    return m;
}

// The relief drawn on a finish (m) at rest point `p`, coordinate `along`.
fn h_finish(make: u32, along: f32, p: vec3<f32>) -> f32 {
    if make == FINISH_TYRE || make == FINISH_CENTRE_DRAWN {
        if along <= 0.0 {
            return noise3(p * 700.0) * 0.00012;
        }
        // Round the wheel (m) and out from the crown.
        let u = atan2(p.z, p.y) / 6.2831853 * 432.0;
        let shoulder = smoothstep(0.34, 0.42, along) * (1.0 - smoothstep(0.98, 1.06, along));
        // Fine slanted grooves over the shoulder, three to a group.
        let s = u + 2.3 * along;
        let cut = abs(fract(s) - 0.5) * 2.0;
        let skip = step(0.24, fract(s * 0.25));
        let groove = smoothstep(0.62, 0.86, cut) * shoulder * skip;
        // The wall: a moulded line below the shoulder and one at the bead,
        // the casing's threads between them.
        let wall = smoothstep(1.06, 1.14, along);
        let line = 1.0 - smoothstep(0.0, 0.05, min(abs(along - 1.22), abs(along - 2.05)));
        let threads = sin((u * 1.6 + along * 16.0) * 6.2831853) * 0.000025;
        return noise3(p * 700.0) * 0.00010 - 0.00045 * groove + wall * (0.00022 * line + threads);
    }
    if make == FINISH_RUBBER {
        // Small raised dots, in rows, on the sides.
        let q = p.zy / 0.0021;
        let cell = floor(q.y);
        let d = fract(vec2<f32>(q.x + 0.5 * (cell - 2.0 * floor(0.5 * cell)), q.y)) - 0.5;
        return 0.00022 * (1.0 - smoothstep(0.22, 0.36, length(d))) + noise3(p * 1500.0) * 0.00004;
    }
    if make == FINISH_TAPE {
        var h = noise3(p * 1300.0) * 0.00012;
        if along > 0.0 {
            // The turns: each rises to its far edge.
            let t = fract(along / TAPE_WINDING);
            h += 0.0008 * t * (1.0 - smoothstep(0.82, 1.0, t));
        }
        return h;
    }
    if make == FINISH_CLOTH {
        let q = vec2<f32>(p.y + 0.3 * p.x, p.z + 0.3 * p.x) / 0.0011;
        return 0.00009 * (sin(q.x * 6.2831853) + sin(q.y * 6.2831853));
    }
    return 0.0;
}

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);

    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let slot = mesh[in.instance_index].material_and_lightmap_bind_group_slot & 0xffffu;
@if(BINDLESS)
    var look = gear_looks[gear_indices[slot].look];
@else
    var look = gear_look;

    let p = vec3<f32>(in.uv.x, in.uv.y, in.uv_b.x);
    let region = u32(in.uv_b.y + 0.5);
    // The only derivatives: in uniform control flow, before any branch.
    var f: Frame;
    f.l1 = dpdx(p);
    f.l2 = dpdy(p);
    // (From the eye, not from in.world_position: its steps of 2 mm 25 km
    // from the origin are as large as a pixel, so its slopes were noise -
    // black and white static on brushed metal and the flakes.)
    let from_eye = eye_to_fragment(in.position);
    f.w1 = dpdx(from_eye);
    f.w2 = dpdy(from_eye);
    // How the normal turns across the pixel (brushed metal: round a tube,
    // not along it).
    let dn1 = dpdx(in.world_normal);
    let dn2 = dpdy(in.world_normal);
    // How the hair's flow coordinate (the vertex colour's blue, hair v2)
    // changes across the pixel: the strands' bump.
    var dflow = vec2<f32>(0.0, 0.0);
@if(VERTEX_COLORS) {
    dflow = vec2<f32>(dpdx(in.color.b), dpdy(in.color.b));
}
    let packed_dx = dpdx(in.uv_b.y);
    let packed_dy = dpdy(in.uv_b.y);
    let spread = min(0.7 * (length(dpdx(in.world_normal)) + length(dpdy(in.world_normal))), 0.5);
    let px = max(max(length(f.l1), length(f.l2)), 1e-6);
    let aa = 0.75 * px;

    var kind = u32(look.mode.x + 0.5);
    let garment = u32(look.mode.y + 0.5);
    let pattern = u32(look.mode.z + 0.5);
    let flags = u32(look.mode.w + 0.5);
    let three = (flags & 1u) != 0u;
    let textured = (flags & 2u) != 0u;
    var strength = look.params.y;
    var size = look.params.z;

    // A bike's part: its finish here.
    let bike = (flags & 8u) != 0u;
    var make = 0u;
    var along = 0.0;
    if bike {
        make = u32(in.uv_b.y / FINISH_PACK);
        along = max(in.uv_b.y - f32(make) * FINISH_PACK - 0.5, 0.0);
    }
    var shade = 1.0;

    var n = pbr_input.N;
    var rough = pbr_input.material.perceptual_roughness;
    var albedo = look.base.rgb;
    // Skin and facial details retain the standard material's vertex
    // colours (face shading, pupils and iris rims).
    if kind == KIND_PLAIN {
        albedo = pbr_input.material.base_color.rgb;
    }
    if make != 0u {
        var m: Made;
        m.albedo = albedo;
        m.metallic = pbr_input.material.metallic;
        m.rough = rough;
        m.kind = kind;
        m.strength = strength;
        m.size = size;
        m.shade = 1.0;
        m = finished(make, along, p, px, albedo, m, (flags & 16u) != 0u);
        albedo = m.albedo * m.shade;
        pbr_input.material.metallic = m.metallic;
        rough = m.rough;
        kind = m.kind;
        strength = m.strength;
        size = m.size;
        shade = m.shade;
    }

@if(STANDARD_MATERIAL_ANISOTROPY) {
    // Every pixel of a brushed metal's pipeline is lit with a tangent
    // frame, the flat faces too, which have no brushing: without one (Bevy
    // leaves T and B zero when a mesh has no tangents) the highlight's
    // distribution is a division by zero as soon as the half vector is
    // behind the face, and that times no light is not a number: black
    // pixels on pedals, brake blocks and mechs; short of it the highlight
    // was far too bright. With strength 0 any frame gives the plain
    // highlight; the brushed branches below set their own.
    pbr_input.anisotropy_strength = 0.0;
    pbr_input.anisotropy_T = any_tangent(n);
    pbr_input.anisotropy_B = cross(n, pbr_input.anisotropy_T);
}

    // The design's colours (garments).
    if garment != 0u {
        var w = vec4<f32>(1.0, 0.0, 0.0, 0.0);
        if garment == 1u {
            w = jersey_weights(p, region, pattern, three, aa);
        } else if garment == 2u {
            w = shorts_weights(p, region, pattern, three, aa);
        } else if garment == 4u {
            // Socks: the newk.it kit's band (other kits never get here).
            w = newkit_socks(p, region, three, aa);
        } else {
            w = helmet_weights(p, pattern, three, aa);
        }
        albedo = w.x * look.base.rgb + w.y * look.first.rgb + w.z * look.second.rgb + w.w * look.third.rgb;
        // The broad weave of bib shorts breaks up the hard specular
        // streak along the leg. Leave glossy overshoes and gloves alone.
        if garment == 2u && kind == KIND_LYCRA {
            rough = max(rough, 0.61);
        }
        if garment <= 2u && aa < 0.009 {
            albedo = albedo * tailoring(p, garment, region, max(aa, 0.0001));
        }
    }

    // Hair, eyebrows, moustaches and beards (spec 14 Phase 4, 4N Faces):
    // fine strands, and where the mesh carries the hair's density (the
    // vertex colour's red; 1 without one) less of it thins into the
    // skin's colour (look.first, shaded by the green) in dots the size of single hairs, from
    // afar into an even mix. (Skin, eyes and lips are standard materials:
    // Bevy multiplies their vertex colours, a shade, with the paint.)
    var vc = vec4<f32>(1.0, 1.0, 1.0, 1.0);
@if(VERTEX_COLORS) {
    vc = in.color;
}
    var hair_dh = vec2<f32>(0.0, 0.0);
    let hair_flow = kind == KIND_HAIR && vc.a < 0.995;
    if kind == KIND_HAIR {
        let close = 1.0 - smoothstep(0.0006, 0.0025, px);
        var dens = clamp(vc.r, 0.0, 1.0);
        // The hairline with age (4N Q36): the rank thins the density, so
        // the receded hairline and the crown's whorl thin into the skin as
        // the natural hairline does.
        if hair_flow && in.uv_b.y > HAIR_RANK_BASE - 1.5 {
            let rank = clamp(in.uv_b.y - HAIR_RANK_BASE, -1.0, 1.0);
            dens = dens * (1.0 - look.second.x * max(-rank, 0.0)) * (1.0 - look.second.y * max(rank, 0.0));
        }
        let dots = noise3(p * 1400.0) * 0.9;
        var cover = mix(dens, smoothstep(dots, dots + 0.4, dens * 1.3), close);
        if hair_flow {
            // Hair v2: the hairline a narrow, soft band (the density
            // sharpened to its middle third), broken by single hairs a
            // quarter of a millimetre fine – only near the edge, and only
            // while a pixel is smaller than a hair's spacing; from further
            // the even mix (no speckle, no aliasing).
            // The hairline breaks into small locks in head space.
            // Filter these before the finer individual strands too.
            let lock = (noise3(p * 390.0) - 0.5) * (1.0 - smoothstep(0.0006, 0.002, px));
            let edge = smoothstep(0.08, 0.92, dens + lock * 1.22 * dens * (1.0 - dens));
            let fine = 1.0 - smoothstep(0.00015, 0.0006, px);
            let grain = noise3(p * 4200.0);
            let broken = smoothstep(0.0, 1.0, (edge * 1.25 - grain * 0.5) / 0.35);
            cover = mix(edge, broken, fine * (1.0 - edge) * smoothstep(0.0, 0.15, edge) * 2.0);
            cover = clamp(cover, 0.0, 1.0);
            // Hair v2 (4N *Hair*): the strands follow the style's flow –
            // lines of equal blue (× HAIR_FLOW_SPAN m across the strands)
            // – in the texture the alpha codes (1 − code / 100); the green
            // shades hair and skin alike (the tie, the curls' hollows).
            let texture = u32(round((1.0 - vc.a) * 100.0));
            let s = vc.b * HAIR_FLOW_SPAN;
            let strand = hair_strand(texture, s, p);
            let clump = noise3(vec3<f32>(s * 160.0, p.y * 8.0, p.z * 8.0 + p.x * 8.0));
            let hair = albedo * mix(1.0, (0.72 + 0.56 * strand) * (0.85 + 0.3 * clump), close);
            albedo = mix(look.first.rgb, hair, cover) * vc.g;
            rough = mix(0.65, rough * mix(1.0, 0.8 + 0.3 * strand, close), cover);
            // The strands' relief: a fine bump across them, so the light
            // runs along the hair (fades out with the strands).
            let ds = dflow * HAIR_FLOW_SPAN;
            let h0 = strand;
            let h1 = hair_strand(texture, s + ds.x, p + f.l1);
            let h2 = hair_strand(texture, s + ds.y, p + f.l2);
            hair_dh = vec2<f32>(h1 - h0, h2 - h0) * 0.00012 * close * cover;
        } else {
            let strand = noise3(vec3<f32>(p.x * 900.0, p.y * 110.0, p.z * 900.0));
            let hair = mix(albedo, albedo * (0.72 + 0.56 * strand), close);
            // Match the shade and warmth of the underlying cheek. Older
            // facial hair stored the same density in red and blue.
            let blush = clamp((vc.b - vc.r) / max(1.0 - vc.r, 0.01), 0.0, vc.g);
            let tint = vec3<f32>(vc.g) - blush * vec3<f32>(0.0, 1.0, 0.87);
            albedo = mix(look.first.rgb * tint, hair, cover);
            rough = mix(0.65, rough, cover);
        }
    }

    // The detail of the material, fading out as the pixel grows: slopes
    // from the height one pixel over (rest coordinates).
    let fade = 1.0 - smoothstep(size * 0.15, size * 0.6, px);
    var dhx = 0.0;
    var dhy = 0.0;
    let textured_kind = kind == KIND_CARBON || kind == KIND_KNIT || kind == KIND_LEATHER;
    if textured_kind && textured {
        let layer = select(select(2, 0, kind == KIND_KNIT), 1, kind == KIND_CARBON);
        let tfade = 1.0 - smoothstep(look.layers[layer].w * 0.004, look.layers[layer].w * 0.03, px);
        let nl = to_rest(f, n);
        let d = triplanar(look, slot, layer, p, nl, f, albedo, strength);
        albedo = mix(albedo, d.albedo, tfade);
        rough = mix(rough, mix(rough, d.rough, 0.5), tfade);
        dhx = d.dhx * tfade;
        dhy = d.dhy * tfade;
    } else if kind == KIND_CARBON {
        let nl = abs(to_rest(f, n));
        var plane = 2u;
        if nl.x > nl.y && nl.x > nl.z {
            plane = 0u;
        } else if nl.y > nl.z {
            plane = 1u;
        }
        let h0 = h_twill(p, plane, strength);
        dhx = (h_twill(p + f.l1, plane, strength).x - h0.x) * fade;
        dhy = (h_twill(p + f.l2, plane, strength).x - h0.x) * fade;
        albedo = albedo * mix(1.0, h0.y, fade);
        // The tows along u a little glossier: the weave shows in the
        // highlights of the dark base, too.
        rough = rough * mix(1.0, select(1.15, 0.8, h0.y > 1.0), fade);
    } else if kind == KIND_METAL {
        // Spun about an axle, or brushed along a tube (spec §14 Phase 8 T6:
        // fork stanchions, posts, rails, spokes), plain on flat faces.
        let nl = to_rest(f, n);
        var c = dn1 - n * dot(dn1, n);
        let c2 = dn2 - n * dot(dn2, n);
        if dot(c2, c2) > dot(c, c) {
            c = c2;
        }
        var axis_w = vec3<f32>(0.0);
        var al = vec3<f32>(0.0);
        // Curved: the normal turns by more than ~0.1° per pixel.
        if dot(c, c) > 3e-6 {
            axis_w = normalize(cross(n, normalize(c)));
            al = to_rest(f, axis_w);
        }
        let mode = brush(nl, al, p);
        if mode == BRUSH_LINEAR {
            var ref_dir = vec3<f32>(0.0, 1.0, 0.0);
            if abs(al.y) > 0.9 {
                ref_dir = vec3<f32>(1.0, 0.0, 0.0);
            }
            let b1 = normalize(cross(al, ref_dir));
            let b2 = cross(al, b1);
            let h0 = h_brushed(p, al, b1, b2, size, strength);
            dhx = (h_brushed(p + f.l1, al, b1, b2, size, strength) - h0) * fade;
            dhy = (h_brushed(p + f.l2, al, b1, b2, size, strength) - h0) * fade;
            var t = axis_w - n * dot(axis_w, n);
            if look.params.w > 0.0 && dot(t, t) > 1e-8 {
                t = normalize(t);
                pbr_input.anisotropy_strength = look.params.w;
                pbr_input.anisotropy_T = t;
                pbr_input.anisotropy_B = normalize(cross(n, t));
            }
        } else if mode == BRUSH_SPUN {
            let h0 = h_metal(p, size, strength);
            dhx = (h_metal(p + f.l1, size, strength) - h0) * fade;
            dhy = (h_metal(p + f.l2, size, strength) - h0) * fade;
            // Highlights stretched along the rings (anisotropic).
            let tl = vec3<f32>(0.0, -p.z, p.y);
            if look.params.w > 0.0 && dot(tl, tl) > 1e-10 {
                var t = to_world(f, normalize(tl));
                t = t - n * dot(t, n);
                if dot(t, t) > 1e-8 {
                    t = normalize(t);
                    pbr_input.anisotropy_strength = look.params.w;
                    pbr_input.anisotropy_T = t;
                    pbr_input.anisotropy_B = normalize(cross(n, t));
                }
            }
        }
    } else if kind == KIND_FLAKE {
        // The "newk it" paint (spec 14 Phase 15, *The "newk it" bike*; Rust:
        // gear::FLAKE_FADE, FLAKE_SIZE_M, pearl_share, flake_share): a deep
        // glossy black at the front fading towards the rear into a
        // colour-shift pearl, both under the clear coat (whose own normal
        // stays smooth: sharp highlights over all of it).
        let fz = p.z + look.second.z * (p.y - 0.7);
        let m = smoothstep(look.second.x, look.second.y, fz);
        // The pearl: fuchsia face on, burgundy, then gold to green at
        // grazing angles, with a fine metallic grain (no glitter).
        let cos_v = clamp(dot(n, pbr_input.V), 0.0, 1.0);
        let gfade = 1.0 - smoothstep(PEARL_GRAIN_M * 0.3, PEARL_GRAIN_M * 1.5, px);
        let grain = (hash1(floor(p / PEARL_GRAIN_M)) - 0.5) * 0.6 * gfade;
        albedo = mix(albedo, pearl_colour(cos_v) * (1.0 + grain), m);
        pbr_input.material.metallic = PEARL_METALLIC * m;
        rough = mix(BLACK_ROUGH, PEARL_ROUGH, m);
        // The holographic slivers, only on the black: short needles in two
        // offset layers, each a foil facet of its own tilt and a rainbow
        // colour that shifts with the view, so they glint densely round a
        // highlight and few in the shade. Finer than a pixel they keep
        // their facet with their share of the pixel; from afar (a pixel
        // over a couple of cells) they melt into a faint sheen.
        let share = look.second.w * (1.0 - m) * (1.0 - m) * (1.0 - m);
        let ffade = 1.0 - smoothstep(size * 0.6, size * 2.5, px);
        albedo = albedo + vec3<f32>(0.012) * share * (1.0 - ffade);
        if share > 0.0 && ffade > 0.0 {
            let nl = abs(to_rest(f, n));
            var uv = p.xy;
            if nl.x > nl.y && nl.x > nl.z {
                uv = p.yz;
            } else if nl.y > nl.z {
                uv = p.xz;
            }
            let a = sliver(uv, 0.0, size, share, px);
            let b = sliver(uv + vec2<f32>(0.5, 0.37) * size, 1.0, size, share, px);
            var s = a;
            if b.x > a.x {
                s = b;
            }
            let cover = s.x * ffade;
            if cover > 0.002 {
                let tilt = (s.yzw - 0.5) * 2.0 * SLIVER_TILT;
                let ns = normalize(n + tilt - n * dot(tilt, n));
                let hue = fract(s.y * 3.0 + 1.6 * dot(ns, pbr_input.V) + dot(tilt, pbr_input.V));
                // A foil reflects the room only where its facet turns the
                // eye's ray to a bright spot: dim (SLIVER_DIM) but for the
                // facets facing the eye; the lamps' and the sun's own
                // highlights come from the lighting.
                let glint = pow(max(dot(ns, pbr_input.V), 0.0), 30.0);
                let foil = (rainbow(hue) * 0.85 + 0.15) * mix(SLIVER_DIM, 1.0, glint);
                // (Where the black fades into the pearl, the few slivers
                // left fade with it, not darkening the pearl.)
                let k = 1.0 - m;
                albedo = mix(albedo, foil, cover * k);
                pbr_input.material.metallic = mix(pbr_input.material.metallic, 1.0, k);
                rough = mix(rough, SLIVER_ROUGH, k);
                n = normalize(mix(n, ns, k));
            }
        }
    } else if make >= FINISH_RUBBER && make != FINISH_COVER {
        // (Finer than the slot's own detail: it fades out sooner.)
        let near = 1.0 - smoothstep(0.0005, 0.0022, px);
        if near > 0.0 {
            let h0 = h_finish(make, along, p);
            dhx = (h_finish(make, along + packed_dx, p + f.l1) - h0) * near;
            dhy = (h_finish(make, along + packed_dy, p + f.l2) - h0) * near;
        }
    } else if hair_flow {
        dhx = hair_dh.x;
        dhy = hair_dh.y;
    } else if kind != KIND_PLAIN && kind != KIND_PAINT && kind != KIND_PLASTIC && kind != KIND_LENS && fade > 0.0 {
        let h0 = detail_height(kind, p, size, strength);
        dhx = (detail_height(kind, p + f.l1, size, strength) - h0) * fade;
        dhy = (detail_height(kind, p + f.l2, size, strength) - h0) * fade;
        if kind == KIND_TYRE {
            rough = rough - 0.1 * (1.0 - smoothstep(0.003, 0.006, abs(p.x)));
        }
    }
    if kind == KIND_CARBON {
        // Near-black under the clear coat: little of the ambient light (its
        // specular on the base read grey-brown in the bright workshop); the
        // lamps' highlights on the coat and the weave stay.
        pbr_input.diffuse_occlusion = pbr_input.diffuse_occlusion * CARBON_AMBIENT;
    }

    // Mesh side panels of the jersey: a perforated knit under the arms.
    if (flags & 4u) != 0u {
        let panel = select(0.0, 1.0, region == 0u) * over(abs(p.x), 0.15, 0.01) * (1.0 - over(p.y, 0.4, 0.01));
        let cell = p.yz / 0.004;
        let q = fract(cell) - 0.5;
        let hole = 1.0 - smoothstep(0.18, 0.3, length(q));
        let pfade = 1.0 - smoothstep(0.0006, 0.002, px);
        albedo = albedo * (1.0 - 0.35 * hole * panel * pfade);
    }

    // The race number: the paper bib on the jersey's back, the paper
    // plates on the hips (on the pelvis: on the thighs the digits turned
    // with the pedals).
    let number = u32(look.params.x + 0.5);
    // Where on its paper the digits are read: turned round for 13.
    let turn = select(1.0, -1.0, number == UPSIDE_DOWN_NUMBER);
    if number > 0u && garment == 1u && region == 0u && p.z > BIB_BACK_Z {
        let uv = p.xy - BIB_CENTRE;
        let paper = within(uv.x, BIB_HALF.x, aa) * within(uv.y, BIB_HALF.y, aa);
        let ink = digits_cover(number, turn * uv.x, turn * uv.y, BIB_DIGIT, aa) * paper;
        albedo = mix(albedo, vec3<f32>(0.82, 0.82, 0.79), paper);
        albedo = mix(albedo, vec3<f32>(0.012, 0.012, 0.014), ink);
        rough = mix(rough, 0.85, paper);
    }
    if number > 0u && garment == 2u && region == 0u && abs(p.x) > HIP_X {
        let u = select(-p.z, p.z, p.x < 0.0) - HIP_CENTRE.x;
        let v = turn * (p.y - HIP_CENTRE.y);
        let ink = digits_cover(number, turn * u, v, HIP_DIGIT, aa);
        albedo = mix(vec3<f32>(0.82, 0.82, 0.79), vec3<f32>(0.012, 0.012, 0.014), ink);
        rough = 0.85;
        dhx = 0.0;
        dhy = 0.0;
    }

    // The rider's own name on the newk.it kit: the left chest and sleeve,
    // the shorts' back, in the third colour (pink).
    if pattern == 6u && look.name.w > 0u && (garment == 1u || garment == 2u) {
        let ink = nk_name_cover(look.name, nk_name_spot(garment, region, p), aa);
        albedo = mix(albedo, look.third.rgb, ink);
    }

    if dhx != 0.0 || dhy != 0.0 {
        n = bump(n, f, dhx, dhy);
    }

    // (The alpha is 1 but for the clear lenses, which are drawn blended.)
    pbr_input.material.base_color = vec4<f32>(albedo, pbr_input.material.base_color.a);
    pbr_input.material.perceptual_roughness = clamp(rough, 0.04, 1.0);
    pbr_input.N = n;

    // The self-tinting lens' picture: the rider's right half clear.
    if kind == KIND_LENS && look.second.y > 0.5 && p.x > 0.0 {
        pbr_input.material.base_color = look.third;
    }

    var out: FragmentOutput;
    if bike {
        // What it mirrors in the place of the flat light Bevy takes for it.
        let v = pbr_input.V;
        let light = pbr_ambient::sky_light(n, in.world_position.xyz);
        pbr_ambient::sky_light_is_in();
        var open = 1.0;
        if globals.scene[0].w >= 0.5 && lights.ambient_color.a == 0.0 {
            let open_light = mix(globals.scene[1].rgb + 0.5 * globals.scene[2].rgb, globals.scene[0].rgb, 0.5 * n.y + 0.5);
            open = clamp(dot(light, LUMA) / max(dot(open_light, LUMA), 1e-4), 0.0, 1.0);
        }
        // The lamps' and the sun's highlight in a tube a few pixels wide is as
        // broad as the tube turns within a pixel, not a row of dots.
        let r1 = pbr_input.material.perceptual_roughness;
        let turn = min(0.5 * spread * spread, 0.18);
        pbr_input.material.perceptual_roughness = pow(r1 * r1 * r1 * r1 + turn, 0.25);
        let c1 = pbr_input.material.clearcoat_perceptual_roughness;
        pbr_input.material.clearcoat_perceptual_roughness = pow(c1 * c1 * c1 * c1 + turn, 0.25);
        let base_share = pbr_input.diffuse_occlusion;
        pbr_input.diffuse_occlusion = base_share * light;
        out.color = apply_pbr_lighting(pbr_input);
        let facing = clamp(dot(n, v), 0.0001, 1.0);
        let r0 = pbr_input.material.perceptual_roughness;
        let f0 = calculate_F0(albedo, pbr_input.material.metallic, pbr_input.material.reflectance);
        let share = EnvBRDFApprox(f0, F_AB(r0, facing)) * clamp(dot(f0, vec3<f32>(16.5)), 0.0, 1.0);
        let flat_light = share * view.exposure * lights.ambient_color.rgb * pbr_input.diffuse_occlusion;
        var mirror = share * base_share * shade * bike_world(reflect(-v, n), r1, spread, open);
        let coat = pbr_input.material.clearcoat;
        if coat > 0.0 {
            let smooth_n = normalize(in.world_normal) * select(-1.0, 1.0, is_front);
            let nv = clamp(dot(smooth_n, v), 0.0, 1.0);
            let fresnel = coat * (0.04 + 0.96 * pow(1.0 - nv, 5.0));
            mirror = mirror * (1.0 - fresnel)
                + fresnel * bike_world(reflect(-v, smooth_n), c1, spread, open);
        }
        out.color = vec4<f32>(max(out.color.rgb - flat_light, vec3<f32>(0.0)) + mirror, out.color.a);
    } else {
        out.color = apply_pbr_lighting(pbr_input);
    }
    if kind == KIND_LENS {
        // Over the eyes seen through the tint: what the lens mirrors, more
        // of it at a grazing angle. A reflection covers what is behind it.
        let nv = clamp(dot(n, pbr_input.V), 0.0, 1.0);
        let r = reflect(-pbr_input.V, n);
        let share = look.first.a + (1.0 - look.first.a) * pow(1.0 - nv, 5.0);
        let mirror = lens_world(r, look.second.x) * mix(vec3<f32>(1.0), look.first.rgb, 1.0 - pow(1.0 - nv, 5.0));
        let a = out.color.a * (1.0 - share);
        let cover = max(a + share, 0.001);
        out.color = vec4<f32>((out.color.rgb * a + mirror * share) / cover, cover);
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
