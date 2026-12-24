// Houses (spec §14 Phase 8 T4): the standard PBR fragment shader with the
// building materials of the library (plaster, timber, stone, brick,
// concrete, metal, clay tiles, slates; glass untextured) and procedural
// façades: windows per bay and storey, one door, shutters, shop fronts, lit
// windows at night. Vertex data (ocw-render `houses`): uv = (along, up) in
// metres; uv_b.x = lower layer + 16 × upper layer + 2048 × shutter kind +
// 16384 × door kind (`joinery.wesl`; 0: plain); uv_b.y = window style +
// 1 + 16 × (storey height in dm + 64 × storeys); colour = the lower layer's
// colour (linear), alpha = door bay + 1. Window code 15 on roof faces: the
// dormers' and roof windows' detail (v3.26), the storey field their foot up
// the slope (dm), the storeys field kind (1 roof windows, 2 gabled dormers,
// 3 shed dormers) + 4 × count + 64 × cell size (dm), uv = (along the eave
// from the first cell, up the slope from the eaves). Independent of the
// light setup.
//
// Bridges (spec 4.8.6 *Materials*, `bridges`) are drawn with it too: a layer
// code with 256 in it, no windows, the colour's alpha the share of rain and
// snow that reaches the face; how their pictures lie is in `structure.wesl`.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing, visibility_range_dither},
    mesh_view_bindings::view,
};
import ocw_render::terrain_shadow;
import ocw_render::world_globals::{world, season_snow};
import ocw_render::wet;
import ocw_render::maps;
import ocw_render::structure;
import ocw_render::joinery;

struct BuildingLook {
    // x: textured; y, z: texture fade start, end (m); w: normal strength.
    mode: vec4<f32>,
    // x, y: window fade start, end (m); z: night (lit windows, 0-1);
    // w: brightness of a lit window (emissive, physical units).
    facade: vec4<f32>,
    // Repeat size (m) of the 16 layers.
    sizes: array<vec4<f32>, 4>,
    // Mean albedo of each layer (linear): the upper floors' colour, and
    // what the texture is divided by to take the vertex colour.
    means: array<vec4<f32>, 16>,
    // Per window style: (bay, width, height, sill), (frame rgb, flags:
    // 1 shutters, 2 shop front), (shutter rgb, door width), (door rgb,
    // door height).
    windows: array<vec4<f32>, 64>,
    // x: the layer of the shutters' sheet, the doors' is the next (0: no
    // sheets, plain shutters and doors).
    joinery: vec4<f32>,
    // What glass and steel add to each door's mean colour.
    door_bare: array<vec4<f32>, 2>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> look: BuildingLook;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var albedo_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var array_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103)
var normal_array: texture_2d_array<f32>;

fn hash2(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

// PCG hash (exact integer arithmetic: the Rust twin
// `building_material::window_light` gives the same windows).
fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn unit(v: u32) -> f32 {
    return f32(v >> 8u) / 16777216.0;
}

// The light behind window (cell, storey) of the building with light seed
// `seed` at night (spec §14 Phase 9, 9I-S2): rgb × relative brightness, 0
// when dark. Each building has its own share of lit windows (some none);
// mostly warm incandescent light, some warm-white and a few cool LED / TV
// rooms; each window its own brightness.
fn window_light(seed: u32, cell: i32, storey: i32) -> vec3<f32> {
    let b = unit(pcg(seed * 3u + 1u));
    var share = 0.0;
    if b >= 0.12 {
        share = 0.12 + 0.4 * (b - 0.12) / 0.88;
    }
    let key = pcg(seed ^ pcg((bitcast<u32>(cell) * 2654435761u) ^ pcg(bitcast<u32>(storey) + 40503u)));
    if unit(key) >= share {
        return vec3<f32>(0.0);
    }
    let hue = unit(pcg(key ^ 0x9E3779B9u));
    var c = vec3<f32>(1.0, 0.56, 0.26);
    if hue >= 0.86 {
        c = vec3<f32>(0.62, 0.74, 1.0);
    } else if hue >= 0.62 {
        c = vec3<f32>(1.0, 0.74, 0.5);
    }
    let k = 0.3 + 0.7 * unit(pcg(key ^ 0x85EBCA6Bu));
    return c * k;
}

// Whether the shutters of window (cell, storey) are closed (twin:
// `building_material::shutters_closed`): on some houses a few.
fn shutters_closed(seed: u32, cell: i32, storey: i32) -> bool {
    let b = unit(pcg(seed * 5u + 3u));
    if b >= 0.4 {
        return false;
    }
    let key = pcg(seed ^ pcg((bitcast<u32>(cell) * 2246822519u) ^ pcg(bitcast<u32>(storey) + 9973u)));
    return unit(key) < 0.05 + 0.3 * b;
}

// The tangent frame of `n` from the derivatives of the position and of the
// wall's metres: T along +u, B along +v (up the wall or slope).
fn tangents(n: vec3<f32>, dp1: vec3<f32>, dp2: vec3<f32>, duv1: vec2<f32>, duv2: vec2<f32>) -> mat2x3<f32> {
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let tt = dp2perp * duv1.x + dp1perp * duv2.x;
    let bb = dp2perp * duv1.y + dp1perp * duv2.y;
    let inv = inverseSqrt(max(max(dot(tt, tt), dot(bb, bb)), 1e-12));
    return mat2x3<f32>(tt * inv, bb * inv);
}

// -1 where the screen's derivatives give `tangents` pointing left and down
// (they do wherever the screen's y runs down); a slat leaning the wrong way
// is seen, unlike the grain of a wall (twin: `building_material`'s tests).
fn turned(dp1: vec3<f32>, dp2: vec3<f32>, n: vec3<f32>) -> f32 {
    return select(1.0, -1.0, dot(cross(dp1, dp2), n) < 0.0);
}

// Coverage of a box given its signed distance (negative inside), smoothed
// over `aa` (anti-aliasing).
fn cover(d: f32, aa: f32) -> f32 {
    return 1.0 - smoothstep(-aa, aa, d);
}

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);

    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let wp = in.world_position.xyz;
    let dist = distance(wp, view.world_position.xyz);
    // Derivatives in uniform control flow.
    let dp1 = dpdx(wp);
    let dp2 = dpdy(wp);
    let duv1 = dpdx(in.uv);
    let duv2 = dpdy(in.uv);
    let fw = fwidth(in.uv);

    let lcode = u32(in.uv_b.x + 0.5);
    let lower = lcode % 16u;
    let upper = (lcode / 16u) % 16u;
    let kind = (lcode / 256u) % 8u;
    let shutter_kind = (lcode / 2048u) % 8u;
    let door_kind = (lcode / 16384u) % 16u;
    let is_structure = (kind & structure::STRUCTURE) != 0u;
    // Undersides of bridges stay dry; houses get all of it.
    let exposed = select(1.0, in.color.a, is_structure);
    // A bridge has no windows: there it is a distance (`structure::edge`).
    let fcode = select(u32(in.uv_b.y + 0.5), 0u, is_structure);
    let win = fcode % 16u;
    let storey_h = f32((fcode / 16u) % 64u) / 10.0;
    let levels = fcode / 1024u;
    let alpha = u32(in.color.a + 0.5);
    let door_bay = alpha % 64u;
    let light_seed = alpha / 64u;

    // The floors above the first storey (timber upper floors).
    var layer = lower;
    var tone = in.color.rgb;
    if upper != lower && storey_h > 0.0 && in.uv.y > storey_h {
        layer = upper;
        tone = look.means[upper].rgb;
    }

    var albedo = tone;
    var rough = pbr_input.material.perceptual_roughness;
    var n = normalize(in.world_normal);
    // The edge of a bridge's deck, arch or parapet.
    var rim: structure::Edge;
    rim.dressed = 0.0;
    rim.tone = 1.0;
    if (kind & structure::EDGE) != 0u && look.mode.x > 0.5 {
        let aa = max(max(fw.x, fw.y), 0.004);
        rim = structure::edge(layer, (kind & structure::BEAM) != 0u, in.uv_b.y * 0.01, in.uv, aa);
    }
    // Glass is as smooth dry as wet: no water film on it.
    var pane_share = 0.0;
    if layer == 15u {
        // Glass: untextured, glossy.
        rough = 0.12;
        pane_share = 1.0;
    } else if is_structure && (layer == structure::PAINTED || layer == structure::GALVANISED) {
        // Steel: smooth paint or dull zinc, no picture. From afar matt: a
        // thin rail's glint would flicker.
        let near = 1.0 - smoothstep(40.0, 160.0, dist);
        if layer == structure::PAINTED {
            rough = mix(rough, 0.42, near);
        } else {
            rough = mix(rough, 0.5, near);
            pbr_input.material.metallic = 0.5 * near;
        }
    } else if look.mode.x > 0.5 && dist < look.mode.z {
        let s = look.sizes[layer / 4u][layer % 4u];
        // Image up = +v (up the wall or slope): the texture's v runs down.
        let flip = vec2<f32>(1.0, -1.0);
        var uv = in.uv * flip / s;
        let g1 = duv1 * flip / s;
        let g2 = duv2 * flip / s;
        var laid: structure::Laid;
        if is_structure {
            laid = structure::lay(layer, (kind & structure::BEAM) != 0u, uv, in.uv);
            uv = laid.uv;
        }
        var a = textureSampleGrad(albedo_array, array_sampler, uv, i32(layer), g1, g2);
        var nt = maps::normal_xy(textureSampleGrad(normal_array, array_sampler, uv, i32(layer), g1, g2));
        if is_structure {
            if laid.other > 0.2 {
                let a2 = textureSampleGrad(albedo_array, array_sampler, laid.uv2, i32(layer), g1, g2);
                let n2 = maps::normal_xy(textureSampleGrad(normal_array, array_sampler, laid.uv2, i32(layer), g1, g2));
                let k = structure::border(laid.other, a.g, a2.g);
                a = mix(a, a2, k);
                nt = mix(nt, n2, k);
            }
            a = vec4<f32>(a.rgb * laid.tone, a.a);
            nt = nt * laid.side * (1.0 - 0.75 * rim.dressed);
        }
        // The texture takes the face's colour: divided by its own mean.
        let mean = max(look.means[layer].rgb, vec3<f32>(0.02));
        let tinted = clamp(a.rgb * tone / mean, vec3<f32>(0.0), vec3<f32>(1.0));
        let t = smoothstep(look.mode.y, look.mode.z, dist);
        albedo = mix(tinted, tone, t);
        rough = mix(clamp(a.a, 0.35, 1.0), rough, t);
        // GL normal maps: green up = image up = +v here (up the wall).
        let nw = normalize(n + look.mode.w * (tangents(n, dp1, dp2, duv1, duv2) * nt));
        n = normalize(mix(nw, n, t));
    }

    if is_structure {
        // Dressed stone: a little greyer and lighter, its grain weak.
        let grey = dot(tone, vec3<f32>(0.2126, 0.7152, 0.0722));
        let cut = mix(tone, vec3<f32>(grey), 0.35) * 1.2;
        albedo = mix(albedo, cut, 0.75 * rim.dressed) * rim.tone;
    }

    // Procedural façade: windows per bay and storey, one door.
    var emissive = vec3<f32>(0.0);
    if win > 0u && win < 15u && levels > 0u && storey_h > 0.0 && dist < look.facade.y {
        let w = (win - 1u) * 4u;
        let p0 = look.windows[w];
        let p1 = look.windows[w + 1u];
        let p2 = look.windows[w + 2u];
        let p3 = look.windows[w + 3u];
        let flags = u32(p1.w + 0.5);
        let bay = max(p0.x, 0.5);
        let cell = floor(in.uv.x / bay);
        let lu = in.uv.x - (cell + 0.5) * bay;
        let storey = floor(in.uv.y / storey_h);
        let lv = in.uv.y - storey * storey_h;
        let fade = 1.0 - smoothstep(look.facade.x, look.facade.y, dist);
        let aa = max(max(fw.x, fw.y), 0.01);
        if storey >= 0.0 && storey < f32(levels) {
            let wall_n = normalize(in.world_normal);
            // The leaf of a shutter or a door at this pixel, if any: its
            // picture is read once, below.
            var leaf: joinery::Leaf;
            var leaf_kind = 0u;
            var leaf_layer = 0.0;
            var leaf_tone = vec3<f32>(0.0);
            var leaf_cover = 0.0;
            var leaf_bare = 0.0;
            var is_door = 0.0;
            let in_door_bay = storey < 0.5 && door_bay > 0u && u32(cell + 0.5) + 1u == door_bay;
            if in_door_bay {
                let d = max(abs(lu) - p2.w * 0.5, lv - p3.w);
                is_door = cover(d, aa);
                albedo = mix(albedo, p3.rgb, is_door * fade);
                rough = mix(rough, 0.6, is_door * fade);
                n = normalize(mix(n, wall_n, is_door));
                if is_door > 0.0 && door_kind > 0u {
                    // Under a low storey the door is as high as that.
                    leaf = joinery::door(lu, lv, p2.w, min(p3.w, storey_h));
                    leaf_kind = door_kind;
                    leaf_layer = 1.0;
                    leaf_tone = p3.rgb;
                    leaf_cover = is_door;
                    leaf_bare = look.door_bare[(door_kind - 1u) / 4u][(door_kind - 1u) % 4u];
                }
            }
            var ww = p0.y;
            var wh = p0.z;
            var sill = p0.w;
            if (flags & 2u) != 0u && storey < 0.5 {
                // Shop front on the ground floor.
                ww = bay * 0.8;
                sill = 0.45;
                wh = min(storey_h - 0.9, 2.6);
            } else if in_door_bay {
                // The door takes the window's place, its shutters' too.
                ww = 0.0;
            }
            if ww > 0.0 && wh > 0.0 {
                let du = abs(lu) - ww * 0.5;
                let dv = max(sill - lv, lv - (sill + wh));
                var whole = cover(max(du, dv), aa) * (1.0 - is_door);
                var glass = cover(max(du, dv) + 0.07, aa) * (1.0 - is_door);
                if (flags & 1u) != 0u && !((flags & 2u) != 0u && storey < 0.5) {
                    // Shutters left and right of the window, or closed in
                    // front of it.
                    let closed = shutters_closed(light_seed, i32(cell), i32(storey));
                    var shutter = whole;
                    if closed {
                        whole = 0.0;
                        glass = 0.0;
                    } else {
                        shutter = cover(max(abs(abs(lu) - ww * 0.75) - ww * 0.25, dv), aa) * (1.0 - is_door);
                    }
                    albedo = mix(albedo, p2.rgb, shutter * fade);
                    n = normalize(mix(n, wall_n, shutter));
                    if shutter > 0.0 && shutter_kind > 0u {
                        leaf = joinery::shutter(lu, lv, ww, wh, sill, closed);
                        leaf_kind = shutter_kind;
                        leaf_layer = 0.0;
                        leaf_tone = p2.rgb;
                        leaf_cover = shutter;
                        leaf_bare = 0.0;
                    }
                }
                // Panes: dark, a little different behind each window
                // (curtains, rooms), some lit at night.
                let h = hash2(vec2<f32>(cell + in.color.r * 97.0, storey + in.color.g * 131.0));
                let pane = vec3<f32>(0.035, 0.045, 0.055) + vec3<f32>(0.05, 0.045, 0.04) * h;
                albedo = mix(albedo, p1.rgb, (whole - glass) * fade);
                albedo = mix(albedo, pane, glass * fade);
                rough = mix(rough, 0.08, glass * fade);
                pane_share = max(pane_share, glass * fade);
                n = normalize(mix(n, wall_n, whole));
                let light = window_light(light_seed, i32(cell), i32(storey));
                emissive = light * look.facade.w * look.facade.z * glass * fade;
            }
            // Its picture over the plain colour, which is the picture's mean.
            if leaf_kind > 0u && look.joinery.x > 0.5 {
                let k = leaf_cover * fade * joinery::share(leaf, max(fw.x, fw.y));
                if k > 0.0 {
                    let at = joinery::place(leaf, leaf_kind - 1u);
                    let to_sheet = joinery::scale(leaf);
                    let sheet = i32(look.joinery.x + leaf_layer + 0.5);
                    let g1 = duv1 * to_sheet;
                    let g2 = duv2 * to_sheet;
                    let texel = textureSampleGrad(albedo_array, array_sampler, at, sheet, g1, g2);
                    let nt = maps::normal_xy(textureSampleGrad(normal_array, array_sampler, at, sheet, g1, g2));
                    let c = joinery::colour(texel, leaf_tone, leaf_bare);
                    albedo = mix(albedo, c.albedo, k);
                    rough = mix(rough, texel.a, k);
                    pane_share = max(pane_share, c.bare * k);
                    let across = vec2<f32>(nt.x * leaf.side, nt.y);
                    let relief = turned(dp1, dp2, wall_n) * (tangents(wall_n, dp1, dp2, duv1, duv2) * across);
                    n = normalize(mix(n, normalize(wall_n + look.mode.w * relief), k));
                }
            }
        }
    }

    // The roof's detail (spec §14 Phase 8 T4, v3.26): dormers and roof
    // windows painted on the slope where the mid level stands in for the
    // near one's geometry – a roof window's glass in its dark frame, a
    // dormer as a shaded patch with a white-framed window.
    if win == 15u && dist < look.facade.y {
        let kind = levels % 4u;
        let count = (levels / 4u) % 16u;
        let spacing = max(f32(levels / 64u) / 10.0, 0.5);
        let cell = floor(in.uv.x / spacing);
        if cell >= 0.0 && cell < f32(count) {
            let lu = in.uv.x - (cell + 0.5) * spacing;
            let lv = in.uv.y - storey_h;
            let fade = 1.0 - smoothstep(look.facade.x, look.facade.y, dist);
            let aa = max(max(fw.x, fw.y), 0.01);
            var gw = 0.4;
            var g0 = 0.0;
            var g1 = 1.2;
            var frame_rgb = vec3<f32>(0.06, 0.06, 0.065);
            if kind >= 2u {
                let hw = select(1.3, 0.9, kind == 2u);
                let len = select(2.8, 2.2, kind == 2u);
                let shade = cover(max(abs(lu) - hw, max(-lv, lv - len)), aa);
                albedo = mix(albedo, albedo * 0.45, shade * fade);
                gw = 0.5;
                g0 = 0.2;
                g1 = 1.0;
                frame_rgb = vec3<f32>(0.62, 0.61, 0.58);
            }
            let frame = cover(max(abs(lu) - gw - 0.07, max(g0 - 0.07 - lv, lv - g1 - 0.07)), aa);
            let glass = cover(max(abs(lu) - gw, max(g0 - lv, lv - g1)), aa);
            albedo = mix(albedo, frame_rgb, (frame - glass) * fade);
            albedo = mix(albedo, vec3<f32>(0.03, 0.04, 0.05), glass * fade);
            rough = mix(rough, 0.08, glass * fade);
            pane_share = max(pane_share, glass * fade);
            n = normalize(mix(n, normalize(in.world_normal), frame));
            let light = window_light(light_seed, i32(cell), 90);
            emissive = light * look.facade.w * look.facade.z * glass * fade;
        }
    }

    // The weather (spec §14 Phase 9, S4): rain darkens walls and roofs a
    // little, snow lies on the roofs (the faces looking up): the weather's
    // or the season's (S8, `season::lying_snow`), whichever covers more.
    let wx = world.weather;
    // The water film on walls and roofs (`wet::lit`).
    let wet_share = wx.x * exposed;
    var film = wet_share * (1.0 - pane_share);
    if wet_share > 0.0 {
        albedo = albedo * mix(1.0, 0.82, wet_share);
        rough = rough * mix(1.0, 0.7, wet_share);
    }
    let snow = max(wx.z, season_snow(wp.y)) * exposed;
    if snow > 0.0 {
        let up = normalize(in.world_normal).y;
        let s = smoothstep(0.3, 0.6, up) * smoothstep(0.0, 0.6, snow);
        albedo = mix(albedo, vec3<f32>(0.88, 0.9, 0.94), s);
        rough = mix(rough, 0.6, s);
        film = film * (1.0 - s);
        n = normalize(mix(n, normalize(in.world_normal), s));
    }
    pbr_input.material.base_color = vec4<f32>(albedo, 1.0);
    pbr_input.material.perceptual_roughness = rough;
    pbr_input.material.emissive = vec4<f32>(emissive, 1.0);
    pbr_input.N = n;

    var out: FragmentOutput;
    out.color = wet::lit(pbr_input, film);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
