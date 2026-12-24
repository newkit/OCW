// The surfaces of bridges (spec 4.8.6 *Materials*), of the walls beside the
// roads (`road_walls.rs`) and of fences and gates (`obstacles.rs`),
// drawn by the house shader (`building.wesl`): a mesh whose material code is
// 256 or more (`bridge_look::STRUCTURE`). A house's wall is short enough to
// repeat a 2 m picture; a viaduct is not. So each picture is laid anew where
// its own joints hide the cut: concrete by formwork panel, timber by board;
// rubble has no joints and is two layings that meet along the stones.

// Codes (`ocw_world::looks::bridge_look`).
const STRUCTURE: u32 = 1u;
const BEAM: u32 = 2u;
const EDGE: u32 = 4u;
const PAINTED: u32 = 14u;
const GALVANISED: u32 = 13u;
const TIMBER: u32 = 2u;
const STONE: u32 = 6u;
const CONCRETE: u32 = 7u;
const BASALT: u32 = 11u;

// The concrete picture: two by two formwork panels, their joints at these
// fractions of it and half a picture further.
const PANEL_JOINT: vec2<f32> = vec2<f32>(0.2642, 0.2886);
// The timber picture: this many boards one above the other, the first joint
// at this fraction of a board.
const BOARDS: f32 = 14.0;
const BOARD_JOINT: f32 = 0.465;
// A board is this many pictures long (4.7 m).
const BOARD_LENGTH: f32 = 3.0;

struct Laid {
    // Where in the picture, and a second place for `other` of it.
    uv: vec2<f32>,
    uv2: vec2<f32>,
    // The picture is mirrored where negative (its normals too).
    side: vec2<f32>,
    // 0 … 1: how far along to the second place (0: only the first).
    other: f32,
    // The colour's factor, about 1.
    tone: f32,
}

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn cell_hash(c: vec2<f32>) -> u32 {
    return pcg((bitcast<u32>(i32(c.x)) * 2654435761u) ^ pcg(bitcast<u32>(i32(c.y)) + 40503u));
}

fn unit(v: u32) -> f32 {
    return f32(v >> 8u) / 16777216.0;
}

// Smooth noise, 0 … 1, one cell per unit. Its hash is the cheapest that
// still looks random at this size: six multiplications for four corners.
fn corner(h: u32) -> f32 {
    let g = (h ^ (h >> 15u)) * 0x2C1B3C6Du;
    return f32(g >> 16u) / 65535.0;
}

fn noise(p: vec2<f32>) -> f32 {
    let c = floor(p);
    let f = p - c;
    let w = f * f * (3.0 - 2.0 * f);
    let x = bitcast<u32>(i32(c.x)) * 0x9E3779B1u;
    let y = bitcast<u32>(i32(c.y)) * 0x85EBCA77u;
    let x1 = x + 0x9E3779B1u;
    let y1 = y + 0x85EBCA77u;
    let a = mix(corner(x ^ y), corner(x1 ^ y), w.x);
    let b = mix(corner(x ^ y1), corner(x1 ^ y1), w.x);
    return mix(a, b, w.y);
}

// How the picture of `layer` lies at `uv` (in pictures, v down) on a face
// at `m` (metres).
fn lay(layer: u32, beam: bool, uv: vec2<f32>, m: vec2<f32>) -> Laid {
    var l: Laid;
    l.uv = uv;
    l.uv2 = uv;
    l.side = vec2<f32>(1.0);
    l.other = 0.0;
    // Lighter and darker places of 5 to 10 m; on concrete stains, longer
    // down than along.
    let concrete = layer == CONCRETE;
    l.tone = 0.92 + 0.16 * noise(m * select(vec2<f32>(0.14), vec2<f32>(0.4, 0.13), concrete));
    if concrete {
        // One of the four panels, half of them mirrored.
        let p = (uv - PANEL_JOINT) * 2.0;
        let cell = floor(p);
        let h = cell_hash(cell);
        var q = p - cell;
        if (h & 4u) != 0u {
            q.x = 1.0 - q.x;
            l.side.x = -1.0;
        }
        l.uv = PANEL_JOINT + (q + vec2<f32>(f32(h & 1u), f32((h >> 1u) & 1u))) * 0.5;
        l.tone = l.tone * (0.965 + 0.07 * unit(pcg(h)));
    } else if layer == TIMBER && beam {
        // One piece of wood: the inside of a single board, mirrored to and
        // fro round the member, no joint.
        let y = uv.y * BOARDS / 1.2;
        let t = y - floor(y);
        l.side.y = select(1.0, -1.0, t > 0.5);
        l.uv.y = (BOARD_JOINT + 5.2 + 0.6 * (1.0 - abs(2.0 * t - 1.0))) / BOARDS;
    } else if layer == TIMBER {
        // Every board from another place of its row.
        let row = floor(uv.y * BOARDS - BOARD_JOINT);
        let start = uv.x / BOARD_LENGTH + unit(cell_hash(vec2<f32>(row, 7.0)));
        let h = cell_hash(vec2<f32>(floor(start), row));
        l.uv.x = uv.x + unit(h);
        l.tone = l.tone * (0.92 + 0.16 * unit(pcg(h)));
    } else if layer == STONE || layer == BASALT {
        // Two of four layings, from place to place.
        let n = 4.0 * noise(uv * 0.45);
        let i = floor(n);
        let a = cell_hash(vec2<f32>(i, 11.0));
        let b = cell_hash(vec2<f32>(i + 1.0, 11.0));
        l.uv = uv + vec2<f32>(unit(a), unit(pcg(a)));
        l.uv2 = uv + vec2<f32>(unit(b), unit(pcg(b)));
        l.other = n - i;
    }
    return l;
}

// The share of the second laying at brightnesses `a` and `b`: a narrow
// border that follows the stones instead of a wide blend of both.
fn border(other: f32, a: f32, b: f32) -> f32 {
    return smoothstep(0.0, 1.0, (other - 0.5) * 6.0 + (b - a) * 3.0 + 0.5);
}

// An arch's ring and a parapet's coping (m wide), its slabs (m long).
const RING: f32 = 0.45;
const COPING: f32 = 0.16;
const SLAB: f32 = 0.9;

struct Edge {
    // The share of dressed stone: smoother and lighter than the rubble.
    dressed: f32,
    // The colour's factor.
    tone: f32,
}

// A joint 2 cm wide, `d` from its middle, seen `aa` metres to the pixel.
fn joint(d: f32, aa: f32) -> f32 {
    return (1.0 - smoothstep(0.01, 0.01 + aa, abs(d))) * min(1.0, 0.02 / (0.5 * aa + 0.001));
}

// How a piece's set-off edge looks `at` metres from it, on a face at `m`.
fn edge(layer: u32, coping: bool, at: f32, m: vec2<f32>, aa: f32) -> Edge {
    var e: Edge;
    e.dressed = 0.0;
    e.tone = 1.0;
    if layer == CONCRETE {
        // Water runs down a deck's side and hangs at its lower edge.
        if at > 1.1 {
            return e;
        }
        let far = smoothstep(0.08, 0.35, aa);
        let streak = mix(noise(vec2<f32>(m.x * 3.1, m.y * 0.4)), 0.5, far);
        e.tone = 1.0 - 0.36 * (1.0 - smoothstep(0.0, 0.15 + 0.95 * streak, at));
    } else if layer == STONE || layer == BASALT {
        let width = select(RING, COPING, coping);
        e.dressed = 1.0 - smoothstep(-aa, aa, at - width);
        var line = joint(at - width, aa);
        if coping {
            let s = m.x / SLAB;
            let to_joint = (0.5 - abs(fract(s) - 0.5)) * SLAB;
            line = max(line, joint(to_joint, aa) * e.dressed);
            e.tone = mix(1.0, 0.93 + 0.14 * unit(cell_hash(vec2<f32>(floor(s), 3.0))), e.dressed);
        }
        e.tone = e.tone * (1.0 - 0.55 * line);
    }
    return e;
}
