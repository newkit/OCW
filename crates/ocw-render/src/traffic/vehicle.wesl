// Road vehicles (spec 14 Phase 18, 18E T7 and *Materials*): the standard PBR
// fragment shader with each vehicle's paint and lamps from its instance tag,
// so all vehicles of a model and level of detail are one instanced draw, and
// a material per part from its role and the vehicles' picture sheets
// (`sheet.rs`, one array texture for all).
//
// Vertex data (ocw-render `traffic::skin`): uv.x = role + 16 x layer of the
// sheet + 256 x how dirty the model gets (0 ... 15), the same at a
// triangle's three vertices; uv.y = its perceptual roughness; uv_b = the
// place on the sheet; the vertex colour is the slot's colour (paint: the
// model's shading only, the tag gives the colour), its alpha the height over
// the ground / HEIGHT_M. The roles are `lamps::Role`'s.
//
// A motorbike rider's kit (the fixed role on the motorbike's layer) has its
// part (`skin::KIT`) in the place of the dirt.
//
// The tag (`lamps::tag`): bits 0-23 the paint (sRGB 0xRRGGBB), 24 dipped
// headlights, 25 daytime running lights, 26 brake, 27 / 28 left / right
// indicator lit, 29 interior lights, 30-31 the variant (`lamps::variant`).
// Rust twin of `lamp_level`: `lamps::lamp_level`.
//
// VEHICLE_SHEET: the materials; without it (`traffic.look plain`) one flat
// colour a slot, as before them, for comparisons. VEHICLE_FINE (Medium and
// High): dirt in patches, metallic flakes, the inside behind the glass.
//
// **What the paint and the glass mirror** (`mirrored_sky`): the drawn sky's
// colours over a line of hills and trees, the ground below. It takes the
// place of the flat light Bevy's ambient mirrors (as on wet roads,
// `wet.wesl`); under a bridge, in a gallery or a narrow street the light
// grid's light at the place dims it.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing, visibility_range_dither, calculate_F0},
    mesh_bindings::mesh,
    mesh_view_bindings::{globals, lights, view},
};
@if(!VEHICLE_SHEET)
import bevy_pbr::render::view_transformations::{direction_view_to_world, frag_coord_to_ndc, position_ndc_to_view};
@if(VEHICLE_SHEET)
import bevy_pbr::render::{
    pbr_ambient,
    pbr_lighting::{EnvBRDFApprox, F_AB},
};
@if(VEHICLE_FINE)
import bevy_pbr::render::mesh_functions::get_world_from_local;

struct VehicleGlow {
    // The lamps' brightness (display-referred, by the scene's light):
    // x headlamps, y brake / tail, z indicators, w interior.
    level: vec4<f32>,
    // The drawn sky (display-referred): low away from the sun (w: how wet
    // the vehicles are), low towards it (w: the sun's x across the ground),
    // high up (w: its z).
    sky_away: vec4<f32>,
    sky_sun: vec4<f32>,
    sky_high: vec4<f32>,
    // x: the plates' row (`sheet::PlateStyle`).
    place: vec4<f32>,
    // Per layer: texture units a metre of the side's view (across, up) and
    // of the front's.
    scales: array<vec4<f32>, 11>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> vehicle_glow: VehicleGlow;
@if(VEHICLE_SHEET) {
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var sheet: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var sheet_sampler: sampler;
}

const TAG_HEAD: u32 = 16777216u;
const TAG_DRL: u32 = 33554432u;
const TAG_BRAKE: u32 = 67108864u;
const TAG_LEFT: u32 = 134217728u;
const TAG_RIGHT: u32 = 268435456u;
const TAG_INTERIOR: u32 = 536870912u;

const FIXED: u32 = 0u;
const PAINT: u32 = 1u;
const HEAD: u32 = 2u;
const BRAKE: u32 = 3u;
const INTERIOR: u32 = 6u;
const METAL: u32 = 7u;
const GLASS: u32 = 8u;
const TYRE: u32 = 9u;
const RIM: u32 = 10u;
const TRIM: u32 = 11u;
const PLATE: u32 = 12u;
const CARGO: u32 = 13u;
const SIGN: u32 = 14u;
const COAT: u32 = 15u;

// `VehicleModel::ALL`'s places and `sheet::{TRAILER, COMMON}`.
const VAN: u32 = 3u;
const BUS: u32 = 6u;
const MOTORBIKE: u32 = 7u;
const TRACTOR: u32 = 8u;
const TRAILER: u32 = 9u;
const COMMON: i32 = 10;
// `skin::HEIGHT_M`.
const HEIGHT_M: f32 = 4.0;
// `sheet::common::{PLATE, PLATE_TWO, NOISE, NOISE_EDGE}`.
const PLATE_STEP: vec2<f32> = vec2<f32>(0.25, 0.0625);
const PLATE_TWO_STEP: vec2<f32> = vec2<f32>(0.1875, 0.125);
const PLATE_TWO_V: f32 = 0.5625;
const NOISE: vec4<f32> = vec4<f32>(0.75, 0.5625, 0.25, 0.25);
const NOISE_EDGE: f32 = 0.015625;
// `sheet::{INSIDE_SIDE, INSIDE_FRONT}` and the views they are of.
const INSIDE_SIDE: vec4<f32> = vec4<f32>(0.72, 0.40, 0.28, 0.18);
const INSIDE_FRONT: vec4<f32> = vec4<f32>(0.72, 0.58, 0.28, 0.18);
const SIDE_V: f32 = 0.40;
const FRONT_W: f32 = 0.36;

const DUST: vec3<f32> = vec3<f32>(0.19, 0.155, 0.115);
const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

fn has(tag: u32, bit: u32) -> bool {
    return (tag & bit) != 0u;
}

fn lamp_level(role: u32, tag: u32) -> f32 {
    if role == HEAD {
        if has(tag, TAG_HEAD) {
            return 1.0;
        }
        if has(tag, TAG_DRL) {
            return 0.35;
        }
        return 0.0;
    }
    if role == BRAKE {
        if has(tag, TAG_BRAKE) {
            return 1.0;
        }
        if has(tag, TAG_HEAD) {
            return 0.3;
        }
        return 0.0;
    }
    if role == 4u {
        return select(0.0, 1.0, has(tag, TAG_LEFT));
    }
    if role == 5u {
        return select(0.0, 1.0, has(tag, TAG_RIGHT));
    }
    if role == INTERIOR {
        return select(0.0, 1.0, has(tag, TAG_INTERIOR));
    }
    return 0.0;
}

fn lamp_colour(role: u32) -> vec3<f32> {
    if role == BRAKE {
        return vec3<f32>(1.0, 0.06, 0.03) * vehicle_glow.level.y;
    }
    if role == 4u || role == 5u {
        return vec3<f32>(1.0, 0.45, 0.02) * vehicle_glow.level.z;
    }
    if role == INTERIOR {
        return vec3<f32>(1.0, 0.86, 0.6) * vehicle_glow.level.w;
    }
    return vec3<f32>(1.0, 0.95, 0.85) * vehicle_glow.level.x;
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn paint_of(tag: u32) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear(f32((tag >> 16u) & 255u) / 255.0),
        srgb_to_linear(f32((tag >> 8u) & 255u) / 255.0),
        srgb_to_linear(f32(tag & 255u) / 255.0),
    );
}

// `skin::KIT`'s places.
const KIT_JACKET: u32 = 0u;
const KIT_ACCENT: u32 = 1u;
const KIT_TROUSERS: u32 = 2u;
const KIT_HELMET: u32 = 3u;

// What a motorbike's rider wears, by the vehicle's seed: leather or textile
// jackets with their panels, trousers, helmets (rgb linear; w: how rough).
// Hands, feet, seals and vents are black.
fn kit_of(part: u32, tag: u32) -> vec4<f32> {
    let paint = paint_of(tag);
    let seed = (((tag & 16777215u) * 2654435761u) >> 20u) + (tag >> 30u) * 5u;
    let jacket = seed % 7u;
    if part == KIT_JACKET || part == KIT_ACCENT {
        let panel = part == KIT_ACCENT;
        switch jacket {
            // Leather: black, black with a white yoke, brown, dark red.
            case 0u: { return vec4<f32>(select(vec3<f32>(0.016, 0.016, 0.018), vec3<f32>(0.045, 0.046, 0.050), panel), 0.42); }
            case 1u: { return vec4<f32>(select(vec3<f32>(0.016, 0.016, 0.018), vec3<f32>(0.52, 0.51, 0.48), panel), 0.42); }
            case 2u: { return vec4<f32>(select(vec3<f32>(0.085, 0.040, 0.020), vec3<f32>(0.050, 0.022, 0.012), panel), 0.48); }
            case 3u: { return vec4<f32>(select(vec3<f32>(0.17, 0.012, 0.012), vec3<f32>(0.018, 0.018, 0.020), panel), 0.44); }
            // Textile: graphite with a bright yoke, sand and black, dark blue.
            case 4u: { return vec4<f32>(select(vec3<f32>(0.050, 0.054, 0.060), vec3<f32>(0.52, 0.62, 0.035), panel), 0.85); }
            case 5u: { return vec4<f32>(select(vec3<f32>(0.27, 0.24, 0.185), vec3<f32>(0.030, 0.030, 0.030), panel), 0.85); }
            default: { return vec4<f32>(select(vec3<f32>(0.018, 0.034, 0.085), vec3<f32>(0.20, 0.21, 0.22), panel), 0.85); }
        }
    }
    if part == KIT_TROUSERS {
        switch (seed / 7u) % 3u {
            case 0u: { return vec4<f32>(0.016, 0.016, 0.018, select(0.85, 0.45, jacket < 4u)); }
            case 1u: { return vec4<f32>(0.046, 0.048, 0.052, 0.85); }
            default: { return vec4<f32>(0.024, 0.036, 0.070, 0.88); }
        }
    }
    if part == KIT_HELMET {
        switch (seed / 3u) % 5u {
            case 0u: { return vec4<f32>(0.76, 0.76, 0.74, 0.16); }
            case 1u: { return vec4<f32>(0.014, 0.014, 0.015, 0.16); }
            case 2u: { return vec4<f32>(0.33, 0.34, 0.36, 0.2); }
            case 3u: { return vec4<f32>(paint, 0.16); }
            default: { return vec4<f32>(0.040, 0.042, 0.046, 0.5); }
        }
    }
    return vec4<f32>(0.013, 0.013, 0.014, 0.6);
}

@if(VEHICLE_SHEET) {
// What a smooth surface mirrors towards `r` (display-referred), its edges
// `blur` soft: the ground, a dark line of trees and houses that rises and
// falls round the vehicle, the sky from its horizon up.
fn mirrored_sky(r: vec3<f32>, blur: f32) -> vec3<f32> {
    let across = normalize(r.xz + vec2<f32>(1e-4, 0.0));
    let sun = 0.5 + 0.5 * dot(across, vec2<f32>(vehicle_glow.sky_sun.w, vehicle_glow.sky_high.w));
    let low = mix(vehicle_glow.sky_away.rgb, vehicle_glow.sky_sun.rgb, sun * sun);
    let sky = mix(low, vehicle_glow.sky_high.rgb, smoothstep(0.05, 0.75, r.y));
    let below = view.exposure * lights.ambient_color.rgb * (globals.scene[1].rgb + 0.6 * globals.scene[2].rgb);
    let top = 0.13 + 0.05 * sin(across.x * 7.0 + across.y * 4.0) + 0.03 * sin(across.y * 17.0 - across.x * 9.0);
    let ground = mix(0.35 * below, below, smoothstep(0.02, -0.12 - blur, r.y));
    return mix(ground, sky, smoothstep(top - 0.02 - blur, top + 0.02 + blur, r.y));
}

// A lorry's box and curtains by variant.
fn cargo_colour(layer: u32, variant: u32) -> vec3<f32> {
    if layer == TRAILER {
        switch variant {
            case 0u: { return vec3<f32>(0.60, 0.61, 0.62); }
            case 1u: { return vec3<f32>(0.05, 0.13, 0.30); }
            case 2u: { return vec3<f32>(0.72, 0.70, 0.64); }
            default: { return vec3<f32>(0.33, 0.35, 0.37); }
        }
    }
    return vec3<f32>(select(0.80, 0.62, variant == 0u));
}
}

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);

    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let tag = mesh[in.instance_index].tag;
    var code = 0u;
    var rough = 0.5;
    var place = vec2<f32>(0.0);
    var place_dx = vec2<f32>(0.0);
    var place_dy = vec2<f32>(0.0);
@if(VERTEX_UVS_A) {
    code = u32(in.uv.x + 0.5);
    rough = in.uv.y;
}
@if(VERTEX_UVS_B) {
    place = in.uv_b;
    place_dx = dpdx(in.uv_b);
    place_dy = dpdy(in.uv_b);
}
    let role = code & 15u;
    let level = lamp_level(role, tag);
    var out: FragmentOutput;

@if(!VEHICLE_SHEET) {
    // One colour a slot on flat faces.
    // (From the place in the camera's frame: the world's, kilometres from
    // its middle, is too coarse for differences between pixels.)
    let seen = position_ndc_to_view(frag_coord_to_ndc(in.position));
    let flat_n = direction_view_to_world(normalize(cross(dpdy(seen), dpdx(seen))));
    pbr_input.N = select(-flat_n, flat_n, dot(flat_n, pbr_input.world_normal) > 0.0);
    pbr_input.world_normal = pbr_input.N;
    pbr_input.material.perceptual_roughness = clamp(rough, 0.04, 1.0);
    pbr_input.material.base_color.a = 1.0;
    if role == METAL || role == RIM {
        pbr_input.material.metallic = 0.85;
    }
    if role == FIXED && ((code >> 4u) & 15u) == MOTORBIKE {
        pbr_input.material.base_color = vec4<f32>(kit_of(code >> 8u, tag).rgb, 1.0);
    }
    if role == PAINT {
        pbr_input.material.base_color = vec4<f32>(pbr_input.material.base_color.rgb * paint_of(tag), 1.0);
        pbr_input.material.metallic = 0.25;
    }
    if level > 0.0 {
        // Display-referred (alpha 0: not scaled by the exposure).
        pbr_input.material.emissive = vec4<f32>(lamp_colour(role) * level, 0.0);
    }
    out.color = apply_pbr_lighting(pbr_input);
}
@else {
    let layer = (code >> 4u) & 15u;
    let is_kit = role == FIXED && layer == MOTORBIKE;
    let grime = select(f32(code >> 8u) / 15.0, 0.06, is_kit);
    let variant = tag >> 30u;
    let wet = vehicle_glow.sky_away.w;
    var height = HEIGHT_M;
@if(VERTEX_COLORS) {
    height = in.color.a * HEIGHT_M;
}

    // The sheet (its derivatives before any branch).
    let at_sheet = place;
    if role == PLATE {
        let two = place.y > PLATE_TWO_V;
        place += select(PLATE_STEP, PLATE_TWO_STEP, two) * vec2<f32>(f32(variant), vehicle_glow.place.x);
    }
    let s = textureSampleGrad(sheet, sheet_sampler, place, i32(layer), place_dx, place_dy).rg;
    let shade = s.r * 1.25;
    let mark = s.g;

    let N = pbr_input.N;
    let V = pbr_input.V;
    let NdotV = max(dot(N, V), 0.0001);
    let own = pbr_input.material.base_color.rgb;
    let paint = paint_of(tag);

    var base = own * shade;
    var metallic = 0.0;
    // How much of the surface is lacquered (mirrors the sky), and how much
    // it mirrors looked at straight.
    var coat = 0.0;
    var f0 = 0.04;
    var glow = vec3<f32>(0.0);
    let bus = layer == BUS;
    // A tractor's cab has no lights: there the role is its beacon.
    let beacon = role == INTERIOR && layer == TRACTOR;
    let is_glass = role == GLASS || (role == INTERIOR && !beacon);
    // The paint's share here: a window's frame is painted.
    var painted = 0.0;
    var plastic = 0.0;
    if role == PAINT {
        painted = select(1.0 - mark, 1.0, bus);
        plastic = 1.0 - painted;
    } else if is_glass {
        painted = select(mark, 0.0, bus || layer == VAN + 1u || layer == VAN + 2u || layer == TRACTOR);
    } else if role == COAT {
        painted = 1.0;
    }

    // How coarse its cloth is (leather's folds, a textile's weave).
    var cloth = 0.0;
    if is_kit {
        let k = kit_of(code >> 8u, tag);
        base = k.rgb;
        rough = k.w;
        cloth = select(0.6, 0.35, k.w < 0.6);
        coat = select(0.0, 0.45, k.w < 0.6);
        f0 = 0.035;
        if (code >> 8u) == KIT_HELMET {
            cloth = 0.0;
            coat = select(0.2, 1.0, k.w < 0.3);
            f0 = 0.045;
        }
    } else if is_glass {
        base = vec3<f32>(0.012, 0.014, 0.015);
        rough = 0.06;
        coat = 1.0;
        f0 = 0.07;
    } else if role == TYRE {
        rough = 0.9;
    } else if role == RIM {
        // Cast or steel, silver.
        base = mix(vec3<f32>(0.42, 0.43, 0.45) * shade, vec3<f32>(0.012), mark);
        metallic = 0.6 * (1.0 - mark);
        rough = 0.38;
        coat = 0.8 * (1.0 - mark);
        f0 = 0.12;
    } else if role == METAL {
        base = own * shade;
        metallic = 0.75;
        rough = 0.3;
        coat = 1.0;
        f0 = 0.35;
    } else if role == TRIM {
        base = own * shade;
        rough = 0.6;
        coat = 0.35;
        f0 = 0.03;
    } else if role == PLATE {
        base = mix(vec3<f32>(0.85), vec3<f32>(0.01, 0.06, 0.45), mark) * s.r;
        rough = 0.4;
        coat = 0.4;
    } else if role == CARGO {
        let tarp = layer == TRAILER;
        base = mix(cargo_colour(layer, variant), paint, mark) * shade;
        rough = select(0.42, 0.62, tarp);
        coat = select(0.5, 0.2, tarp);
    } else if role == SIGN {
        base = vec3<f32>(0.01);
        glow = vec3<f32>(1.0, 0.42, 0.03) * s.r * (0.6 + 0.12 * vehicle_glow.level.z);
        rough = 0.1;
        coat = 1.0;
    } else if role == HEAD || role == BRAKE || role == 4u || role == 5u || beacon {
        coat = 1.0;
        rough = 0.12;
        f0 = 0.06;
    }

    // The paint: old vehicles and vans are dull, greys and dark colours of the
    // others metallic (never a tractor's).
    let old = variant == 0u || layer == VAN;
    if painted > 0.0 || plastic > 0.0 {
        var colour = paint;
        if role == COAT {
            colour = own;
        } else if bus {
            // The operator's second colour: white, on a white bus a green.
            let second = select(vec3<f32>(0.78), vec3<f32>(0.02, 0.20, 0.13), dot(paint, LUMA) > 0.45);
            colour = mix(paint, second, select(mark, 0.0, is_glass));
        } else if role == PAINT {
            colour = paint * own;
        }
        colour *= shade;
        var gloss = select(1.0, 0.45, old);
        let lum = dot(paint, LUMA);
        let hue = max(paint.r, max(paint.g, paint.b)) - min(paint.r, min(paint.g, paint.b));
        let flakes = select(0.0, 1.0, !old && role != COAT && !bus && layer != TRACTOR && lum < 0.7 && hue < 0.35);
        // Metallic paint is light where it faces the eye and dark aslant.
        colour *= mix(1.0, 0.80 + 0.50 * NdotV, flakes);
        base = mix(base, colour, painted);
        metallic = mix(metallic, 0.35 * flakes, painted);
        rough = mix(rough, select(0.30, 0.5, old), painted);
        coat = mix(coat, gloss, painted);
        f0 = mix(f0, 0.045, painted);
        if plastic > 0.0 {
            base = mix(base, vec3<f32>(0.014) * shade, plastic);
            rough = mix(rough, 0.6, plastic);
            coat = mix(coat, 0.3, plastic);
        }
    }

    // Road dirt: low down, behind the wheels, on old and farm vehicles more.
    var noise = vec2<f32>(0.5);
    var far = 1.0;
    var dirt = grime * (0.55 + 0.25 * f32((variant + 1u) & 3u) / 1.5);
@if(VEHICLE_FINE) {
    // (Its place moves with the vehicle: the tag's colour and variant.)
    let phase = vec2<f32>(f32(variant) * 0.31 + f32(tag & 15u) * 0.17, f32((tag >> 8u) & 15u) * 0.13);
    let q = at_sheet * vec2<f32>(4.0, 3.0);
    let at = NOISE.xy + NOISE_EDGE + fract(q + phase) * (NOISE.zw - 2.0 * NOISE_EDGE);
    let k = NOISE.zw - 2.0 * NOISE_EDGE;
    noise = textureSampleGrad(sheet, sheet_sampler, at, COMMON, place_dx * vec2<f32>(4.0, 3.0) * k, place_dy * vec2<f32>(4.0, 3.0) * k).rg;
    far = smoothstep(4.0, 14.0, distance(view.world_position.xyz, in.world_position.xyz));
    // Flakes glint one by one up close.
    base *= 1.0 + (1.0 - far) * metallic * painted * 1.1 * (noise.g - 0.5);
    let up = 0.9 * smoothstep(1.3, 0.15, height + 0.9 * (noise.r - 0.5));
    // (The patches of dust get fewer upwards: rain washes the high parts.)
    let patches = 0.22 * smoothstep(0.55, 0.95, noise.r) * smoothstep(3.2, 0.9, height);
    dirt = clamp(dirt * (up + patches + 0.08), 0.0, 0.9);
    base *= 1.0 + cloth * (noise.r - 0.5) + cloth * (1.0 - far) * 0.4 * (noise.g - 0.5);
}
@else {
    dirt = clamp(dirt * (0.9 * smoothstep(1.2, 0.2, height) + 0.1), 0.0, 0.9);
}
    dirt *= select(1.0, 0.35, is_glass || role == PLATE || role == SIGN || level > 0.0);
    base = mix(base, DUST * (0.6 + 0.4 * shade) * (1.0 - 0.45 * wet), dirt);
    rough = mix(rough, 0.92, dirt);
    metallic *= 1.0 - dirt;
    coat *= 1.0 - 0.9 * dirt;

    // Rain: matt surfaces darken, a film of water over all of them.
    base *= 1.0 - 0.3 * wet * (1.0 - max(painted, coat));
    coat = mix(coat, max(coat, 0.65), wet);
    rough = mix(rough, rough * 0.55, wet);
@if(VEHICLE_FINE) {
    // Drops.
    coat *= 1.0 - 0.35 * wet * (1.0 - far) * smoothstep(0.62, 0.70, noise.g);
}

    pbr_input.material.base_color = vec4<f32>(base, 1.0);
    pbr_input.material.metallic = metallic;
    pbr_input.material.perceptual_roughness = clamp(rough, 0.06, 1.0);

    // The ambient light here, once for everything below.
    let p = in.world_position.xyz;
    let light = pbr_ambient::sky_light(N, p);
    pbr_ambient::sky_light_is_in();
    let ambient = view.exposure * lights.ambient_color.rgb * light;
    // How open the place is: of the light of the open sky and ground.
    let open_light = mix(globals.scene[1].rgb + 0.5 * globals.scene[2].rgb, globals.scene[0].rgb, 0.5 * N.y + 0.5);
    let open_sky = clamp(dot(light, LUMA) / max(dot(open_light, LUMA), 1e-4), 0.0, 1.0);

    if is_glass && painted < 1.0 {
        var inside = vec3<f32>(0.10) * ambient;
        var lit = 1.0;
@if(VEHICLE_FINE) {
        // The inside lies behind the pane: what is seen there moves with the
        // eye. (The model has no scale: the matrix' turn is its inverse's.)
        let m = get_world_from_local(in.instance_index);
        let v = vec3<f32>(dot(m[0].xyz, V), dot(m[1].xyz, V), dot(m[2].xyz, V));
        let scale = vehicle_glow.scales[layer];
        var cell = INSIDE_SIDE;
        var view_uv = at_sheet;
        var size = vec2<f32>(1.0, SIDE_V);
        if at_sheet.y < SIDE_V {
            view_uv -= clamp(v.zy / max(abs(v.x), 0.25), vec2<f32>(-2.0), vec2<f32>(2.0)) * 0.5 * scale.xy;
        } else {
            cell = INSIDE_FRONT;
            view_uv -= clamp(v.xy / max(abs(v.z), 0.25), vec2<f32>(-2.0), vec2<f32>(2.0)) * 0.6 * scale.zw;
            view_uv -= vec2<f32>(select(0.0, FRONT_W, at_sheet.x > FRONT_W), SIDE_V);
            size = vec2<f32>(FRONT_W);
        }
        var place = view_uv / size;
        // Through the rear window: a bus's last seats, not its driver's face
        // (the half without them, twice); a tractor's driver from behind.
        let behind = at_sheet.y >= SIDE_V && at_sheet.x > FRONT_W;
        if behind && bus {
            place.x = 0.5 + abs(place.x - 0.5);
        }
        let room = cell.xy + clamp(place, vec2<f32>(0.02), vec2<f32>(0.98)) * cell.zw;
        var seen = textureSampleLevel(sheet, sheet_sampler, room, i32(layer), 0.0).rg;
        if behind && layer == TRACTOR {
            seen.r = min(seen.r, 0.3);
        }
        inside = ambient * 0.16 * seen.r * seen.r
            + 0.10 * seen.g * mix(vec3<f32>(dot(vehicle_glow.sky_away.rgb, LUMA)), vehicle_glow.sky_away.rgb, 0.4) * open_sky;
        lit = 0.15 + 0.9 * seen.r * seen.r;
}
        glow += (1.0 - painted) * (1.0 - dirt) * inside * (1.0 - mark * f32(!bus));
        if role == INTERIOR {
            glow += lamp_colour(role) * level * lit;
        }
    } else if level > 0.0 {
        // Bright at the bulb, dim at the lens' edge.
        // (A beacon's flash stays amber: less light than a lamp's.)
        glow += select(lamp_colour(role), 0.3 * lamp_colour(4u), beacon) * level * (0.25 + 0.95 * s.r * s.r);
    }

    // What it mirrors: the sky over the ground instead of the flat light
    // Bevy takes for it.
    let F0 = calculate_F0(base, metallic, pbr_input.material.reflectance);
    let flat_mirror = EnvBRDFApprox(F0, F_AB(pbr_input.material.perceptual_roughness, NdotV))
        * saturate(dot(F0, vec3<f32>(50.0 * 0.33)));
    let fresnel = f0 + (1.0 - f0) * pow(1.0 - NdotV, 5.0);
    let sky = mirrored_sky(reflect(-V, N), 0.5 * rough * rough + 0.02) * open_sky;
    let gloss_part = coat * fresnel * min(shade, 1.0);
    // Metal mirrors in its own colour, metallic paint a little.
    let mirror = sky * (gloss_part + 0.8 * metallic * base * coat);
    pbr_input.diffuse_occlusion = pbr_input.diffuse_occlusion * light;
    pbr_input.material.emissive = vec4<f32>(glow, 0.0);
    out.color = apply_pbr_lighting(pbr_input);
    out.color = vec4<f32>(max(out.color.rgb - coat * flat_mirror * ambient, vec3<f32>(0.0)) + mirror, out.color.a);
}
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
