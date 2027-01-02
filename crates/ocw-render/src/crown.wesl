// Leaves and needles on the closed tree crowns (spec 4.6.1 *Leaf and needle
// patterns*; `crowns.rs` in Rust): where a point of a crown lies on its
// picture, and the slow change that breaks the crown's flat sides.

// The layers (`crowns::LEAF` … + 1) and the numbers' place (`LOOK`).
const LEAF: u32 = 10u;
const PALM: u32 = 12u;
const LOOK: u32 = 13u;
// `crowns::plane`.
const SECTOR: f32 = 0.7853982;
const RAGGED: f32 = 0.2;
// A plane is cut into pieces this large (m), each from another place of the
// picture: no repeat shows.
const PIECE_M: f32 = 1.9;
// How far the pieces' borders stray (m).
const STRAY_M: f32 = 0.35;
// The slow change: of the brightness and of the direction.
const CLUMP_M: f32 = 1.6;
const CLUMP_LIGHT: f32 = 0.22;
const CLUMP_TILT: f32 = 0.12;
// How much stronger the sprays of leaves and of needles are drawn from afar.
const FAR_LEAF: f32 = 1.5;
const FAR_NEEDLE: f32 = 1.9;
// How rough a dry leaf is at least: a sheen would make the crown paler.
const DRY_ROUGH: f32 = 0.93;
// Rain on the leaves: darker by this share, and this rough.
const WET_DARK: f32 = 0.18;
const WET_ROUGH: f32 = 0.55;

// Whether the layer is laid on by the place in the world.
fn projected(layer: u32) -> bool {
    return layer >= LEAF && layer < PALM;
}

// Whether it is a crown's.
fn is_crown(layer: u32) -> bool {
    return layer >= LEAF && layer <= PALM;
}

// Excess of linear green over both other channels. Brown leaves
// and pale blossom stay below the low end in both levels of detail.
const GREEN_MIN: f32 = 0.008;
const GREEN_FULL: f32 = 0.075;
// The projected layer is 16 units wide in bark::decode. Store height
// in metres in its first 12 units, leaving room before the next layer.
const HEIGHT_UNIT: f32 = 8.0;
const HEIGHT_LIMIT: f32 = 12.0;

// Light in green foliage. Both crown meshes use the same metre frame
// and the same vertex calculation. A stand varies slowly in temperature,
// even where the geometry and the leaf pattern have changed resolution.
// The coating of snow and the wet sheen are applied later.
fn foliage(c: vec3<f32>, n: vec3<f32>, p: vec2<f32>, sun: vec2<f32>, leaf: bool) -> vec3<f32> {
    let green = smoothstep(GREEN_MIN, GREEN_FULL, c.g - max(c.r, c.b));
    let up = smoothstep(-0.55, 0.78, n.y);
    // Two broad, overlapping bands of trees, fixed to the landscape.
    let site = 0.5 * sin(dot(p, vec2<f32>(0.041, 0.027)))
        + 0.5 * sin(dot(p, vec2<f32>(0.016, -0.082)));
    // A dense crown shades its own underside. A little light passes
    // through the upper layer of broad leaves on the side away from the sun.
    let open = mix(0.66, 1.0, up);
    let glow = select(0.0, 0.14, leaf) * up * max(-dot(n.xz, sun), 0.0);
    let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    let light = smoothstep(0.045, 0.24, c.g);
    let soft = mix(c, vec3<f32>(luma), 0.11 + 0.13 * light);
    let pigment = vec3<f32>(1.0 + 0.15 * site + glow, 0.94 + 0.04 * site + glow, 1.0 - 0.11 * site);
    let shade = open * (1.0 - 0.29 * light);
    return mix(c, soft * pigment * shade, green);
}

// Broad sprays remain visible beyond the range of individual needles.
// Offset their height by the position of the branches. A sloping view
// can fit several tiers into a pixel, so fade to their mean before then.
// The phase uses unswayed metres and height above the tree's own foot.
fn boughs(p: vec2<f32>, height: f32, footprint: f32) -> f32 {
    let contrast = 1.0 - smoothstep(0.35, 1.4, footprint);
    let wave = dot(p, vec2<f32>(0.53, 0.72));
    let offset = sin(wave + height * 0.35) + 0.6 * sin(dot(p, vec2<f32>(1.31, -0.75)));
    let phase = height * 2.45 + offset;
    let tier = sin(phase) + 0.30 * sin(phase * 2.0);
    return 1.0 + 0.25 * contrast * tier;
}

// Three uneven numbers (−1 … 1) that change over 0.2 – 0.7 m.
fn stray(p: vec3<f32>) -> vec3<f32> {
    let a = sin(dot(p, vec3<f32>(7.1, 3.3, -5.2)) + 1.3 * sin(dot(p, vec3<f32>(-3.9, 8.3, 2.7))));
    let b = sin(dot(p, vec3<f32>(-6.3, -7.7, 4.1)) + 1.3 * sin(dot(p, vec3<f32>(9.2, -2.1, 4.4))));
    let c = sin(dot(p, vec3<f32>(-13.0, 17.0, 11.0)) + 2.0 * a);
    return vec3<f32>(0.65 * a + 0.35 * c, 0.65 * b - 0.35 * c, 0.6 * a - 0.4 * b);
}

// A piece's own place on the picture.
fn piece_hash(c: vec2<f32>, k: vec2<f32>) -> vec2<f32> {
    let q = c - 64.0 * floor(c / 64.0);
    let s = vec2<f32>(
        dot(q, vec2<f32>(12.71, 31.17)) + dot(k, vec2<f32>(7.43, 21.9)),
        dot(q, vec2<f32>(26.95, 18.33)) + dot(k, vec2<f32>(16.1, 3.77)),
    );
    return fract(sin(s) * 4375.85);
}

struct Spot {
    // On the picture (its up is +y), and how that changes to the next pixels.
    uv: vec2<f32>,
    duv1: vec2<f32>,
    duv2: vec2<f32>,
    // The picture's right and up.
    right: vec3<f32>,
    up: vec3<f32>,
}

// Where the point `p` of a crown's surface with the direction `n` lies on
// its picture, `size` m wide; `dp1` / `dp2` the steps to the next pixels.
fn spot(p: vec3<f32>, n: vec3<f32>, dp1: vec3<f32>, dp2: vec3<f32>, size: f32) -> Spot {
    let s = stray(p);
    // The nearest of the planes, 45° apart.
    let turn = round(atan2(n.z, n.x) / SECTOR + RAGGED * s.x);
    let lift = clamp(round(asin(clamp(n.y, -1.0, 1.0)) / SECTOR + RAGGED * s.y), -2.0, 2.0);
    let az = turn * SECTOR;
    let el = lift * SECTOR;
    var out: Spot;
    out.right = vec3<f32>(sin(az), 0.0, -cos(az));
    out.up = vec3<f32>(-cos(az) * sin(el), cos(el), -sin(az) * sin(el));
    let at = vec2<f32>(dot(p, out.right), dot(p, out.up));
    let piece = floor((at + STRAY_M * s.zx) / PIECE_M);
    let k = vec2<f32>(turn - 8.0 * floor(turn / 8.0), lift);
    out.uv = at / size + piece_hash(piece, k);
    out.duv1 = vec2<f32>(dot(dp1, out.right), dot(dp1, out.up)) / size;
    out.duv2 = vec2<f32>(dot(dp2, out.right), dot(dp2, out.up)) / size;
    return out;
}

// Three numbers (−1 … 1) of a corner of the noise's grid, the same on every
// graphics card.
fn corner(c: vec3<f32>) -> vec3<f32> {
    var v = bitcast<vec3<u32>>(vec3<i32>(c)) * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return vec3<f32>(v >> vec3<u32>(16u)) / 32767.5 - 1.0;
}

// Uneven waves without a direction or a repeat (simplex noise): xyz how
// steep, w how high (about −1 … 1, 0 on average).
fn waves(p: vec3<f32>) -> vec4<f32> {
    let c0 = floor(p + dot(p, vec3<f32>(1.0 / 3.0)));
    let x0 = p - c0 + dot(c0, vec3<f32>(1.0 / 6.0));
    let g = step(x0.yzx, x0.xyz);
    let l = 1.0 - g;
    let c1 = min(g, l.zxy);
    let c2 = max(g, l.zxy);
    var x = array<vec3<f32>, 4>(x0, x0 - c1 + 1.0 / 6.0, x0 - c2 + 1.0 / 3.0, x0 - 0.5);
    var c = array<vec3<f32>, 4>(c0, c0 + c1, c0 + c2, c0 + 1.0);
    var out = vec4<f32>(0.0);
    for (var i = 0; i < 4; i++) {
        let w = max(0.5 - dot(x[i], x[i]), 0.0);
        let d = corner(c[i]);
        let h = dot(d, x[i]);
        out += vec4<f32>(w * d - 8.0 * h * x[i], w * h) * w * w * w;
    }
    return out * 90.0;
}

// The slow change at `p`: xyz how the surface leans, w how much brighter it
// is (0 on average, both). A bright place is a bulge: its sides lean away
// from it, against the way it rises.
fn clump(p: vec3<f32>) -> vec4<f32> {
    return waves(p / CLUMP_M) * vec4<f32>(vec3<f32>(-CLUMP_TILT), CLUMP_LIGHT);
}

// How much stronger the picture's light and dark is drawn where a pixel is
// as wide as many leaves (`px`, m): the small sizes of the picture have lost
// the leaves, and the sprays alone are pale. The mean stays.
fn contrast(layer: u32, px: f32) -> f32 {
    let far = select(FAR_LEAF, FAR_NEEDLE, layer == LEAF + 1u);
    return mix(1.0, far, smoothstep(0.003, 0.02, px));
}
