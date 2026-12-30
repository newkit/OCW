// Water (spec 4.6 *Water surfaces*, v6.58): lakes, rivers and the sea with
// the colour of their depth, the sky reflected by the Fresnel law,
// ripples that move with the wind and soft, shallow shores. Streams
// with current add velocity in uv_b (m/s, zero on still water).
//
// Vertex data (ocw-render `water`): uv.x = the water's depth there (m;
// below 0 where the shore rises out of it: the surface fades out before
// the shoreline, so the land and the water meet softly), uv.y = the kind
// (-1 detailed pond, 0 lake, 1 river, 1.25 fitted stream,
// 1.375 draped stream, 2 sea). Vertex alpha falls to zero at a
// tributary mouth or a temporary tip on visible ground.
// The sky is the fog's colour (the haze at the
// horizon as the screen shows it) turning bluer towards the zenith, or
// where the desktop draws its sky (`world.sky_*`) that sky's own colours; the
// sun's glint is the PBR light's specular on the rippled normal. Cheap
// enough for the Quest and WebGL 2: no additional texture or pass.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
    mesh_view_bindings::{view, globals, fog},
};
import ocw_render::terrain_shadow;
import ocw_render::ground_noise::{bank, snow_patch};
import ocw_render::world_globals::{world, season_snow};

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

// Slope (d height / dx, dz) of a few directional waves and a noise layer.
fn ripple_slope(p: vec2<f32>, t: f32, wind: vec2<f32>, footprint: f32) -> vec2<f32> {
    var s = vec2<f32>(0.0);
    // Wavelength (m), amplitude share, turn from the wind.
    let waves = array<vec3<f32>, 4>(
        vec3<f32>(7.0, 0.55, 0.0),
        vec3<f32>(3.1, 0.35, 0.6),
        vec3<f32>(1.7, 0.25, -0.5),
        vec3<f32>(0.9, 0.15, 1.1),
    );
    for (var i = 0u; i < 4u; i = i + 1u) {
        let w = waves[i];
        // Waves shorter than a few pixels fade out (no shimmer far away).
        let keep = 1.0 - smoothstep(w.x * 0.15, w.x * 0.6, footprint);
        let c = cos(w.z);
        let sn = sin(w.z);
        let dir = vec2<f32>(wind.x * c - wind.y * sn, wind.x * sn + wind.y * c);
        let k = 6.2831853 / w.x;
        let speed = sqrt(9.81 / k);
        let phase = dot(dir, p) * k - speed * k * t;
        s = s + dir * cos(phase) * w.y * keep;
    }
    let nk = 1.0 - smoothstep(0.4, 1.6, footprint);
    let q = p * 1.3 + wind * t * 0.6;
    let e = 0.15;
    let n0 = vnoise(q);
    s = s + vec2<f32>(vnoise(q + vec2<f32>(e, 0.0)) - n0, vnoise(q + vec2<f32>(0.0, e)) - n0) / e * 0.08 * nk;
    return s;
}

// Two patches of broken light move with the stream, independent of
// wind. Each passes through zero weight when its clock wraps. Keeping
// the travel time short avoids stretching at bends and slow margins.
@if(VERTEX_UVS_B)
fn broken_light(p: vec2<f32>, velocity: vec2<f32>, phase: f32, fine: f32) -> f32 {
    // Change the sample origin while hidden. Sixteen seconds divides
    // the engine's wrapped hour, so that boundary also stays continuous.
    let origin = fract(floor(phase) * 0.125) * vec2<f32>(27.1, 41.3);
    let advected = p + origin - velocity * (2.0 * fract(phase) - 1.0);
    let coarse = vnoise(advected * 4.0);
    if fine <= 0.0 {
        return coarse;
    }
    let q = vec2<f32>(advected.x * 8.0 + advected.y * 6.0, advected.y * 8.0 - advected.x * 6.0);
    return mix(coarse, vnoise(q), 0.45 * fine);
}

@if(VERTEX_UVS_B)
fn carried(p: vec2<f32>, velocity: vec2<f32>, t: f32, footprint: f32) -> f32 {
    let a = t * 0.5;
    let k = smoothstep(0.0, 1.0, 1.0 - abs(fract(a) * 2.0 - 1.0));
    let fine = 1.0 - smoothstep(0.02, 0.075, footprint);
    let n1 = broken_light(p, velocity, a, fine);
    let n2 = broken_light(p + vec2<f32>(17.1, 38.3), velocity, a + 0.5, fine);
    // Keep contrast through the cross-fade, avoiding a pulse every second.
    let gain = inverseSqrt(k * k + (1.0 - k) * (1.0 - k));
    return 0.5 + (mix(n2, n1, k) - 0.5) * gain;
}

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let wp = in.world_position.xyz;
    let depth = in.uv.x;
    let kind = in.uv.y;
    let to_eye = view.world_position.xyz - wp;
    let dist = length(to_eye);
    let v = to_eye / max(dist, 1e-3);
    // The size of a pixel on the water (m).
    let footprint = length(fwidth(wp.xz));
    let bank_pixel = max(length(dpdx(wp.xz)), length(dpdy(wp.xz)));

    // Ripples: stronger with wind, calmer on small lakes than on the sea.
    let wind_dir = vec2<f32>(cos(world.water.z), sin(world.water.z));
    let calm = select(1.0, 1.4, kind > 1.5);
    let strength = world.water.x * calm * clamp(0.25 + world.water.y / 8.0, 0.25, 1.6);
    // The ripples in the session's metres (spec 4.7.5 E3 part 2).
    let p = terrain_shadow::pattern_xz(wp.xz);
    var slope = terrain_shadow::pattern_back(
        ripple_slope(p, globals.time, terrain_shadow::pattern_dir(wind_dir), footprint),
    ) * 0.09 * strength;
    var glint = 0.0;
    var opaque_depth = 0.35;
@if(VERTEX_UVS_B) {
    // Flow and noise must use the same persistent session frame. A
    // stopped, reloaded or newly visible tile has no local clock.
    let speed = length(in.uv_b);
    let keep = (1.0 - smoothstep(35.0, 100.0, dist))
        * (1.0 - smoothstep(0.045, 0.18, footprint));
    if speed > 0.01 && keep > 0.0 {
        let n = carried(p, terrain_shadow::pattern_dir(in.uv_b), globals.time, footprint);
        // Shallow moving water scatters light sooner, still fading
        // to the old shore at quiet joins and for distant pixels.
        opaque_depth = mix(0.35, 0.17, keep * smoothstep(0.01, 0.18, speed));
        let current = keep * smoothstep(0.03, 0.75, speed) * smoothstep(0.0, 0.13, depth);
        slope = slope + (in.uv_b / speed) * (n - 0.5) * 0.24 * current;
        glint = smoothstep(0.55, 0.95, n) * current;
    }
}
    let n = normalize(vec3<f32>(-slope.x, 1.0, -slope.y));
    pbr_input.N = n;
    pbr_input.world_normal = n;

    // The water's own colour by depth and kind (linear): shallow water
    // shows the brown-green of its bed, deep water dark blue-green;
    // rivers greener and murkier, the sea bluer.
    let deep_lake = vec3<f32>(0.010, 0.034, 0.040);
    let deep_river = vec3<f32>(0.020, 0.045, 0.035);
    let deep_sea = vec3<f32>(0.004, 0.030, 0.060);
    var deep = deep_lake;
    if kind > 1.5 {
        deep = deep_sea;
    } else if kind > 0.5 {
        deep = deep_river;
    }
    // Both sides of a stream join have the same shallow-water colour
    // and opacity. Motion can slow to a stop without changing either.
    let stream = select(0.0, smoothstep(1.0, 1.25, kind), kind < 1.5);
    let fitted = select(stream, 1.0, kind < -0.5);
    let shallow = vec3<f32>(0.090, 0.090, 0.060);
    let draped = select(0.0, smoothstep(1.25, 1.375, kind), kind < 1.5);
    // The line's depth is a triangle for fading the banks. Round the
    // deepest 18 cm so the two halves meet with zero slope instead
    // of drawing a dark crease down the middle.
    let column = max(depth, 0.0);
    let core = clamp(column - 0.17, 0.0, 0.18);
    let d = mix(column, min(column, 0.17) + core * (1.0 - core / 0.36), draped);
    let ordinary = mix(deep, shallow, exp(-d / 1.2));
    let clear = mix(vec3<f32>(0.054, 0.091, 0.074), vec3<f32>(0.011, 0.041, 0.038),
        smoothstep(0.0, 0.42, d));
    // Bright snow below the water can expose the triangular end
    // of a fitted bed. Use the same patches as the dry bank. Even
    // thin snow shows through, so cover it before it turns white.
    let amount = max(world.weather.z, season_snow(wp.y));
    var snow = 0.0;
    if stream > 0.0 && amount > 0.0 {
        snow = stream;
        if amount < 1.0 {
            snow = stream * smoothstep(0.0, 0.40, snow_patch(p, amount));
        }
    }
    // A draped reach cannot expose a carved bank. Show wet gravel
    // through the shallow margin of its existing surface. Stay inside
    // the checked footprint, including under roads and at bends.
    var bed = 0.0;
    var apron = 0.0;
    var cover = 0.0;
    var body = mix(ordinary, clear, fitted);
    if draped > 0.0 && dist < 110.0 {
        apron = draped * (1.0 - smoothstep(35.0, 110.0, dist));
        // The largest displacement is 9 cm. Past it the centre
        // cannot show gravel and needs no samples of the bank.
        cover = 1.0;
        if depth < 0.25 {
            let soil = bank(p, bank_pixel);
            let edge = depth + 0.11 * (soil.variation - 0.5) + 0.07 * (soil.gravel - 0.5);
            bed = apron * (1.0 - 0.8 * snow) * (1.0 - smoothstep(0.05, 0.16, edge));
            cover = smoothstep(-0.02, 0.04, depth) * smoothstep(-0.06, 0.08, edge);
            body = mix(body, soil.colour, bed);
        }
    }
    pbr_input.material.base_color = vec4<f32>(body, 1.0);
    pbr_input.material.perceptual_roughness = mix(0.06, 0.53, bed);
    pbr_input.material.reflectance = vec3<f32>(0.02);
    pbr_input.material.metallic = 0.0;

    var out: FragmentOutput;
    // As in terrain_shadow::lit. Keep the existing light sample so
    // pond reflections can use the local sky visibility too.
    let sun = terrain_shadow::terrain_sun(wp);
    let light = terrain_shadow::ambient(wp, normalize(n), n, sun, 1.0);
    let lit = terrain_shadow::lit_in_sun(pbr_input, sun, light);

    // The sky in the water: the horizon's haze towards a bluer zenith, by
    // Schlick's Fresnel term (2 % looking down, all of it at grazing view).
    let r = reflect(-v, n);
    let up = clamp(r.y, 0.0, 1.0);
    let horizon = fog.base_color.rgb;
    let zenith = horizon * vec3<f32>(0.55, 0.72, 1.05);
    var sky = mix(horizon, zenith, pow(up, 0.6));
    if world.sky_away.w > 0.0 {
        let towards = dot(r.xz, vec2<f32>(world.sky_sun.w, world.sky_high.w)) / max(length(r.xz), 1e-4);
        // Half way at 45° from the sun: the glow round a low sun is narrow.
        let low = mix(world.sky_away.rgb, world.sky_sun.rgb, pow(max(towards, 0.0), 2.0));
        sky = mix(low, world.sky_high.rgb, pow(up, 0.6));
    }
@if(APP_VIEW_TEXTURE) {
    // At a shaded pond the local light grid already contains the
    // effect of trees. Reduce the sky reflection under that canopy
    // without another light-grid lookup or reflection pass.
    if kind < -0.5 {
        let open_sky = terrain_shadow::sky_light(n, sun);
        let luma = vec3<f32>(0.2126, 0.7152, 0.0722);
        let share = (0.01 + dot(light, luma)) / (0.01 + dot(open_sky, luma));
        sky = sky * clamp(share, 0.35, 1.0);
    }
}
    let cos_v = clamp(dot(n, v), 0.0, 1.0);
    let fresnel = 0.02 + 0.98 * pow(1.0 - cos_v, 5.0);
    let rgb = mix(lit.rgb, sky, clamp(fresnel * world.water.w, 0.0, 1.0) * (1.0 - bed));

    // The shore: a light, broken band of foam on the shallowest water,
    // and the surface fading out where it gets thin, so the bank shows
    // through instead of a hard edge.
    // Streams have moving glints, and calm ponds have neither.
    var foam = 0.0;
    if fitted < 1.0 && depth < 0.22 && dist < 120.0 {
        let foam_n = vnoise(p * 0.9 + vec2<f32>(globals.time * 0.15, 0.0));
        foam = (1.0 - fitted) * (1.0 - smoothstep(0.02, 0.22, depth))
            * smoothstep(0.35, 0.75, foam_n) * (1.0 - smoothstep(30.0, 120.0, dist));
    }
    // Broken water is as bright as the light that falls on it: under trees
    // and on a shaded slope no white flecks.
    let luma_of = vec3<f32>(0.2126, 0.7152, 0.0722);
    let fall = dot(lit.rgb, luma_of) / max(dot(body, luma_of), 1e-4);
    let white = min(vec3<f32>(0.60, 0.62, 0.62) * fall, horizon * 1.6 + vec3<f32>(0.05));
    var foam_rgb = mix(rgb, white, foam * 0.35);
    foam_rgb = mix(foam_rgb, min(vec3<f32>(0.40, 0.43, 0.42) * fall, horizon * 1.6), glint * 0.30);
    let alpha = smoothstep(-0.02, mix(opaque_depth, 0.162, fitted), depth)
        * mix(0.82, 0.97, smoothstep(0.0, 1.5, d));
    let wet = mix(alpha, 0.98 * cover, apron);
    let snowy = smoothstep(-0.02, 0.065, depth);
    out.color = vec4<f32>(foam_rgb, mix(wet, snowy, snow));
    // Fade the last part of a tributary mouth or an exposed tip.
    // The continuing channel keeps its own current and depth.
@if(VERTEX_COLORS)
    out.color.a *= smoothstep(0.0, 0.3, in.color.a);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
