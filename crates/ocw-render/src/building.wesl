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
import ocw_render::lod_blend;
import ocw_render::world_globals::{world, season_snow, flight_detail, flight_land};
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
    if world.flight.x > 0.0 {
        let detail = flight_detail(lod_blend::ground_distance(in.world_position.xyz))
            * flight_land(in.world_position.xz);
        if lod_blend::noise(in.position.xy) >= detail {
            discard;
        }
    }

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
        var nt = maps::lean(textureSampleGrad(normal_array, array_sampler, uv, i32(layer), g1, g2));
        if is_structure {
            if laid.other > 0.2 {
                let a2 = textureSampleGrad(albedo_array, array_sampler, laid.uv2, i32(layer), g1, g2);
                let n2 = maps::lean(textureSampleGrad(normal_array, array_sampler, laid.uv2, i32(layer), g1, g2));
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
        // (The gradients the picture is read with.)
        let nw = normalize(n + look.mode.w * (maps::along(n, dp1, dp2, g1, g2) * nt));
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
            // picture is read once, below. Little is kept until then: every
            // house pixel pays for the registers (spec 4.6).
            var leaf: joinery::Leaf;
            leaf.share = 0.0;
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
                    leaf = joinery::door(lu, lv, p2.w, min(p3.w, storey_h), door_kind, max(fw.x, fw.y));
                    leaf.share *= is_door * fade;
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
                        leaf = joinery::shutter(lu, lv, ww, wh, sill, closed, shutter_kind, max(fw.x, fw.y));
                        leaf.share *= shutter * fade;
                    }
                }
                // A narrow projecting sill and the strip of shade it
                // casts. Both fade before either becomes a thin line.
                if lv < sill + aa {
                    let ledge = (1.0 - smoothstep(0.03, 0.095, aa)) * fade
                        * cover(du - 0.065, aa) * (1.0 - is_door);
                    let below = sill - lv;
                    let lip = cover(abs(below - 0.031) - 0.031, aa);
                    let shade = cover(abs(below - 0.098) - 0.037, aa);
                    albedo *= 1.0 - ledge * 0.39 * shade;
                    albedo = mix(albedo, 0.75 * p1.rgb + vec3<f32>(0.06), ledge * lip);
                }
                // Choose a room by integer address. Interpolated wall
                // colours can vary in their low bits across triangles.
                if whole > 0.0 {
                    let key = pcg(light_seed ^ pcg(bitcast<u32>(i32(cell)) * 7013u + u32(storey) * 15731u));
                    let h = unit(key);
                    let pane = vec3<f32>(0.035, 0.045, 0.055) + vec3<f32>(0.05, 0.045, 0.04) * h;
                    var surface = mix(p1.rgb, pane, glass / whole);
                    var through = 1.0;
                    let detail = (1.0 - smoothstep(52.0, 110.0, dist))
                        * (1.0 - smoothstep(0.04, 0.14, aa));
                    if detail > 0.0 {
                        let eye = pbr_input.V;
                        let ray = vec3<f32>(dot(eye.xz, vec2<f32>(-wall_n.z, wall_n.x)), eye.y, dot(eye, wall_n));
                        let room = vec3<f32>(h, unit(pcg(key + 11u)), unit(pcg(key + 41u)));
                        let at = vec2<f32>(lu, lv - sill - 0.5 * wh);
                        let opening = joinery::window(at, 0.5 * vec2<f32>(ww, wh), ray,
                            aa, detail, p1.rgb, albedo, room, 1.0 - look.facade.z, (flags & 2u) != 0u && storey < 0.5);
                        surface = mix(surface, opening.paint, detail);
                        glass = mix(glass, opening.glass * whole, detail);
                        through = opening.through;
                    }
                    albedo = mix(albedo, surface, whole * fade);
                    rough = mix(rough, 0.12, glass * fade);
                    pane_share = max(pane_share, glass * fade);
                    n = normalize(mix(n, wall_n, whole));
                    let light = window_light(light_seed, i32(cell), i32(storey));
                    emissive = light * look.facade.w * look.facade.z * glass * fade * through;
                }
            }
            // Its picture over the plain colour, which is the picture's mean.
            if leaf.share > 0.0 && look.joinery.x > 0.5 {
                let k = leaf.share;
                let sheet = i32(look.joinery.x + select(0.0, 1.0, leaf.door > 0u) + 0.5);
                let g1 = duv1 * leaf.scale;
                let g2 = duv2 * leaf.scale;
                let texel = textureSampleGrad(albedo_array, array_sampler, leaf.place, sheet, g1, g2);
                let nt = maps::lean(textureSampleGrad(normal_array, array_sampler, leaf.place, sheet, g1, g2));
                var bare = 0.0;
                if leaf.door > 0u {
                    bare = look.door_bare[(leaf.door - 1u) / 4u][(leaf.door - 1u) % 4u];
                }
                let c = joinery::colour(texel, albedo, bare);
                albedo = mix(albedo, c.albedo, k);
                rough = mix(rough, texel.a, k);
                pane_share = max(pane_share, c.bare * k);
                // A wall with windows stands upright and its u runs along
                // cross(normal, up) (a test of `houses`): no derivatives.
                let l = nt * sign(leaf.scale);
                n = normalize(n + look.mode.w * k * vec3<f32>(-wall_n.z * l.x, l.y, wall_n.x * l.x));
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
    pbr_input.directional_shadow_factor = terrain_shadow::faces_sun(normalize(in.world_normal));

    var out: FragmentOutput;
    out.color = wet::lit_building(pbr_input, film);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
