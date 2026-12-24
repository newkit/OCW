// Bark on trunks and branches (spec 4.6.1 *Bark*; `bark.rs` in Rust): where
// a vertex lies on the bark, from its code in `TEXCOORD_0.y`, and the
// relief of a picture on a surface.

// `bark::encode`.
const ALONG_STEPS: f32 = 1024.0;
const LAYER_STEP: f32 = 1048576.0;
const AROUND_PER_PICTURE: f32 = 128.0;
const ALONG_PER_PICTURE: f32 = 24.0;
// The birch's layer (`FOOT_LAYER` + 1): dark and rough at the foot.
const BIRCH: u32 = 5u;
// The layer reaches the fragments with the coordinate round the trunk (at
// most 8 pictures); it is the same at a triangle's three vertices.
const SPREAD: f32 = 16.0;

// The code as the coordinates between the shader's stages: x the layer
// (1 … 15, 0: no bark) × SPREAD + the pictures round the wood, y the
// pictures along it.
fn decode(code: f32) -> vec2<f32> {
    let layer = floor(code / LAYER_STEP);
    if layer < 1.0 {
        return vec2<f32>(0.0, 0.0);
    }
    let rest = code - layer * LAYER_STEP;
    let around = floor(rest / ALONG_STEPS);
    let along = rest - around * ALONG_STEPS;
    return vec2<f32>(
        layer * SPREAD + around / AROUND_PER_PICTURE,
        along / ALONG_PER_PICTURE,
    );
}

// The layer of the coordinates (0: no bark).
fn layer_of(uv: vec2<f32>) -> u32 {
    return u32(max(floor((uv.x + 0.5) / SPREAD), 0.0));
}

// How light the bark `layer` is at `along` pictures (a birch's trunk starts
// at the ground or, on a slope, up to 1 m in it), `light` the picture
// against its mean: the dark foot ends in a ragged edge that follows the
// picture.
fn foot(layer: u32, along: f32, light: f32) -> f32 {
    if layer != BIRCH {
        return 1.0;
    }
    return mix(0.22, 1.0, smoothstep(0.4, 1.7, along + (light - 1.0) * 0.8));
}

// The normal `n` with the relief `xy` of a picture whose coordinates change
// by `duv1` / `duv2` (image up = +v) where the place changes by `dp1` /
// `dp2`: the cotangent frame, as on the houses.
fn relief(n: vec3<f32>, xy: vec2<f32>, dp1: vec3<f32>, dp2: vec3<f32>, duv1: vec2<f32>, duv2: vec2<f32>) -> vec3<f32> {
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    let inv = inverseSqrt(max(max(dot(t, t), dot(b, b)), 1e-20));
    return normalize(n + (t * xy.x + b * xy.y) * inv);
}
