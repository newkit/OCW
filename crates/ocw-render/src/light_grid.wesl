// The light grid (global illumination, spec 4.6.6; `light_grid.rs`): the
// indirect light around the rider from probes, in one 3D texture. Three
// levels one inside the other, each with its probes' light from six
// directions; a surface takes the three it faces, weighed by its squared
// normal, half a cell off it, so never from the probes behind it.
// `ocw_world::light::LightGrid::shade` is the CPU's reference, `read` in
// `light_grid/tests.rs` the twin of this file.

// The texture is one of the view's own (`gpu.rs`), and where the grid is
// stands in the globals every view binds (`LightGridUniform::vectors`): so
// the world's materials (`terrain_shadow::ambient`) and everything with
// Bevy's own (`pbr_ambient::sky_light`) read the same with the same code.
// Only for shaders with `APP_VIEW_TEXTURE`.

import bevy_pbr::render::mesh_view_bindings::{globals, app_view_texture, app_view_sampler};

// The places in `globals.scene`, the fields of `LightGridUniform`.
const FRAME: u32 = 32u;
const SHARE: u32 = 33u;
const FLOOR: u32 = 34u;
const SIZE: u32 = 35u;
const MIDDLE: u32 = 36u;
const FIRST: u32 = 37u;
const WRAP: u32 = 40u;

// Cells over which a level fades into the next (`grid::FADE`).
const FADE: vec3<f32> = vec3<f32>(4.0, 2.0, 4.0);
// A direction that counts less than this is not read, and the others count
// that much less too, so no line is seen where it begins: on nearly level
// ground and upright walls one read is enough.
const LEAST: f32 = 0.01;

fn turned(d: vec3<f32>) -> vec3<f32> {
    let f = globals.scene[FRAME];
    return vec3<f32>(f.x * d.x + f.y * d.z, d.y, -f.y * d.x + f.x * d.z);
}

// One direction's light: `t` the place in the texture but for the band.
fn side(face: f32, t: vec3<f32>, band: f32, weight: f32) -> vec3<f32> {
    if weight <= 0.0 {
        return vec3<f32>(0.0);
    }
    let uvw = vec3<f32>(t.x, t.y + face * band, t.z);
    return weight * textureSampleLevel(app_view_texture, app_view_sampler, uvw, 0.0).rgb;
}

// The grid's light on a surface at `p` (drawn metres) with the normal
// `surface` (zero: a small thing that stands free, which takes the light at
// its place) that is lit as if it faced `n`: rgb its shares of the flat
// ambient light, a how much the grid counts there (the rest is the light
// beyond it, `sky_light` of the caller).
fn at(p: vec3<f32>, surface: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    let most = globals.scene[SHARE].w;
    if most <= 0.0 || globals.scene[SIZE].w < 1.0 {
        return vec4<f32>(0.0);
    }
    let f = globals.scene[FRAME];
    let q = vec3<f32>(f.x * p.x + f.y * p.z + f.z, p.y, -f.y * p.x + f.x * p.z + f.w);
    let off = turned(surface) * globals.scene[FLOOR].w;
    let size = globals.scene[SIZE].xyz;
    let levels = u32(globals.scene[SIZE].w);
    // How far a level reaches around the rider (cells; `GridSpec::reach`).
    let middle = globals.scene[MIDDLE];
    let low = vec3<f32>(size.x * 0.5, middle.w + 0.5, size.z * 0.5) - 1.0;
    let high = size - 3.0 - low;
    // All levels share their centre and lift in cells. Outside the last,
    // the finer levels also have zero weight. Distant scenery can stop here.
    let delta = q - middle.xyz;
    let outer = delta * globals.scene[FIRST + levels - 1u].w + off;
    if any(outer <= -low) || any(outer >= high) {
        return vec4<f32>(0.0);
    }
    let d = turned(n);
    var k = d * d;
    k = max(k - LEAST, vec3<f32>(0.0));
    k = k / max(k.x + k.y + k.z, 1e-6);
    // The band of each axis' direction: + first, then −.
    let face = vec3<f32>(0.0, 2.0, 4.0) + select(vec3<f32>(0.0), vec3<f32>(1.0), d < vec3<f32>(0.0));
    let rows = size.y + 2.0;
    let height = rows * 6.0 * globals.scene[SIZE].w;
    var rgb = vec3<f32>(0.0);
    var left = 1.0;
    for (var i = 0u; i < levels; i = i + 1u) {
        let first = globals.scene[FIRST + i];
        let c = delta * first.w + off;
        let edge = min(c + low, high - c) / FADE;
        let w = left * clamp(min(edge.x, min(edge.y, edge.z)), 0.0, 1.0);
        if w <= 0.0 {
            continue;
        }
        let u = (q - first.xyz) * first.w + off;
        let wrap = globals.scene[WRAP + i];
        var row = u.y + wrap.y;
        if row >= size.y {
            row = row - size.y;
        }
        let t = vec3<f32>(
            (u.x + wrap.x + 0.5) / size.x,
            (wrap.w + 1.0 + row + 0.5) / height,
            (u.z + wrap.z + 0.5) / size.z
        );
        rgb = rgb + side(face.x, t, rows / height, w * k.x)
            + side(face.y, t, rows / height, w * k.y)
            + side(face.z, t, rows / height, w * k.z);
        left = left - w;
        if left <= 0.0 {
            break;
        }
    }
    let there = 1.0 - left;
    let light = max(rgb / max(there, 1e-6), globals.scene[FLOOR].rgb) * globals.scene[SHARE].rgb;
    return vec4<f32>(light, there * most);
}
