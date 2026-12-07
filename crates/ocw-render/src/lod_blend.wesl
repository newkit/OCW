// The levels of detail meet without a line, and the Earth is round (spec
// 4.7.4 Q12; `ocw_world::lod::blend` is the CPU twin of every function
// here):
//
// - `curve_drop`: the Earth's curvature – a point at horizontal distance d from
//   the eye lies d² / 2R below its tangent plane, less 13 % for the air's
//   refraction. Every material of the terrain, the far view, the water,
//   the roads, the houses and the trees moves its vertices down by it.
// - `morph`: the share a finer level's vertex has moved to the coarser
//   level's surface (its offset in uv_b.x) over the last 15 % of its reach.
// - `keep`: the per-pixel cross-fade over the same band – a finer level
//   keeps a pixel where the screen noise is below 1 − s(d), the coarser one
//   where it is at or above it, so every pixel is drawn exactly once; a
//   band with its start below 0 is off.

import bevy_pbr::render::mesh_view_bindings::view;

// (1 − 0.13) / (2 × 6,371 km).
const CURVE_K: f32 = 6.827813e-8;

fn curve_drop(d: f32) -> f32 {
    return d * d * CURVE_K;
}

// The horizontal distance from the eye (m).
fn ground_distance(p: vec3<f32>) -> f32 {
    return length(p.xz - view.world_position.xz);
}

// A world position lowered by the curvature.
fn curved(p: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(p.x, p.y - curve_drop(ground_distance(p.xyz)), p.z, p.w);
}

fn ramp(a: f32, b: f32, x: f32) -> f32 {
    if b <= a {
        return select(1.0, 0.0, x < a);
    }
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// How far a vertex at distance `d` has moved to the coarser surface in
// `band` (start, end); 0 where the band is off.
fn morph(d: f32, band: vec2<f32>) -> f32 {
    if band.x < 0.0 {
        return 0.0;
    }
    return ramp(band.x, band.y, d);
}

// Interleaved gradient noise of the pixel (0 … 1).
fn noise(frag: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(floor(frag), vec2<f32>(0.06711056, 0.00583715))));
}

// Whether the pixel is drawn: fading in over `inner` (the finer level's
// band, where it is drawn over this one), out over `outer` (this level's
// own band, where the coarser one is there).
fn keep(n: f32, d: f32, inner: vec2<f32>, outer: vec2<f32>) -> bool {
    var i = 1.0;
    if inner.x >= 0.0 {
        i = ramp(inner.x, inner.y, d);
    }
    var o = 0.0;
    if outer.x >= 0.0 {
        o = ramp(outer.x, outer.y, d);
    }
    return n >= 1.0 - i && n < 1.0 - o;
}
