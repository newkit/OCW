// Which trees need a test per pixel (spec 4.6.1 *Trees without a pixel
// test*, realism plan O4a; `tree_path` in Rust is the CPU twin of every
// function here): decided for the whole tree in the vertex stage, so the
// other trees are drawn by a pipeline that cannot discard and the graphics
// card can reject their hidden pixels before it shades them.
//
// A mesh with feet (`uv_b`) can be drawn twice: by the solid pipeline
// (`TREE_SOLID`), which leaves out every tree that needs the test, and by
// the tested one, which draws only those. Every vertex of a tree has the
// same foot, so all of them decide alike. The tested one takes trees up to
// `EPS_M` beyond the limit: at the limit a tree is drawn twice with the same
// pixels, never left out.

import ocw_render::world_globals::world;

// The ordered dither's first and last threshold (`bayer4`): a share below
// the first hides every pixel, one at or above the last shows every pixel.
const FIRST: f32 = 0.5 / 16.0;
const LAST: f32 = 15.5 / 16.0;
const EPS_M: f32 = 0.01;
const EPS_SHARE: f32 = 0.002;
// How a vertex carries its foot (`tree_path::encode`).
const CODE_STEP: f32 = 1024.0;
const REACH_STEP_M: f32 = 1.5;
const REACH_ANY: f32 = 7.0;
// How far a crown sways to the side at the full sway (m).
const SWAY_M: f32 = 3.8;

struct Foot {
    // The foot across the ground (world).
    at: vec2<f32>,
    // The plant lies within this distance of it (m; huge: always test it).
    reach: f32,
    // 1: it has a close model.
    close: f32,
}

fn foot_of(code: vec2<f32>, world_from_local: mat4x4<f32>) -> Foot {
    let k = floor(code / CODE_STEP + 0.5);
    let p = code - k * CODE_STEP;
    var f: Foot;
    f.at = (world_from_local * vec4<f32>(p.x, 0.0, p.y, 1.0)).xz;
    f.reach = select((k.x + 1.0) * REACH_STEP_M, 1.0e9, k.x >= REACH_ANY);
    f.close = k.y;
    return f;
}

// Ordered dither threshold in (0, 1) for a pixel (4 × 4 Bayer matrix).
fn bayer4(frag_xy: vec2<f32>) -> f32 {
    var m = array<f32, 16>(
        0.0, 8.0, 2.0, 10.0,
        12.0, 4.0, 14.0, 6.0,
        3.0, 11.0, 1.0, 9.0,
        15.0, 7.0, 13.0, 5.0,
    );
    let c = vec2<u32>(floor(frag_xy)) % 4u;
    return (m[c.y * 4u + c.x] + 0.5) / 16.0;
}

// The close level of the plants (spec 4.6.1 T2; `close_plants::basic_share`):
// how much of the tree with its foot at `foot` (across the ground) the
// basic model draws at radius `r` over the band `band` (0 all close, 1 all
// basic).
fn close_share(foot: vec2<f32>, r: f32, band: f32) -> f32 {
    let d = distance(foot, world.close.xy);
    if band <= 0.0 {
        return select(0.0, 1.0, d >= r);
    }
    return clamp((d - (r - band)) / band, 0.0, 1.0);
}

// How much of the tree the basic model draws; 1 without a close model.
fn basic_share(f: Foot, r: f32, band: f32) -> f32 {
    if f.close < 0.5 {
        return 1.0;
    }
    return close_share(f.at, r, band);
}

// Whether the other level draws all of the tree (`side`: 0 the basic
// models, 1 the close ones).
fn level_hidden(share: f32, side: f32) -> bool {
    if side > 0.5 {
        return share >= LAST;
    }
    return share < FIRST;
}

// Whether both levels draw some of its pixels.
fn in_band(share: f32, eps: f32) -> bool {
    return share >= FIRST - eps && share < LAST + eps;
}

// Whether a part of the tree can lie where the lens or the line of sight to
// the rider fades it (`see_through_keep`), judged across the ground.
fn in_sight(f: Foot, eye: vec3<f32>, focus: vec4<f32>, shape: vec4<f32>, eps: f32) -> bool {
    let reach = f.reach + SWAY_M * world.wind.y + shape.w + eps;
    let d = f.at - eye.xz;
    if length(d) < shape.x + reach {
        return true;
    }
    if focus.w < 0.0 {
        return false;
    }
    let line = focus.xz - eye.xz;
    let t = clamp(dot(d, line) / max(dot(line, line), 1e-6), 0.0, 1.0);
    return length(d - line * t) < max(shape.y, shape.z) + reach;
}

// Whether the pipeline this runs in draws the vertex's tree.
// `rest`: the tested pipeline beside a solid one draws only what that
// leaves out (else it draws the whole mesh, as a mesh without feet needs).
fn drawn_solid(hidden: bool, tested: bool, alpha: f32) -> bool {
    return !hidden && !tested && alpha >= LAST;
}

fn drawn_tested(hidden: bool, tested: bool, alpha: f32, rest: f32) -> bool {
    if rest < 0.5 {
        return true;
    }
    return !hidden && (tested || alpha < LAST);
}

// Where a vertex goes that is not drawn: beside the picture, all of a
// triangle's vertices at one point.
const NOWHERE: vec4<f32> = vec4<f32>(2.0, 2.0, 2.0, 1.0);
