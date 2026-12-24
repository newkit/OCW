// Shutters and front doors (spec 4.6 *Shutters and doors*, realism plan
// TX29a) on the houses' façades (`building.wesl`): where in the sheets of
// `ocw_assets::joinery` a leaf's picture lies, and its colour. The constants
// are that module's (`building_material`'s tests compare them).

const COLUMNS: u32 = 4u;
const ROWS: u32 = 2u;
const GUTTER: f32 = 0.0078125;
const NEUTRAL: f32 = 0.4;
// Roughness: up to the first no paint (glass, steel), from the second on
// all paint, between them part of both.
const BARE: vec2<f32> = vec2<f32>(0.16, 0.54);
// The least of its colour the paint keeps, however much glass and steel add.
const PAINT_LEAST: f32 = 0.25;
// A door this wide (m) has two leaves, one the mirror of the other.
const TWO_LEAVES: f32 = 1.5;

// A leaf at a pixel.
struct Leaf {
    // Where on it: 0 … 1 from the hinge, 0 … 1 from its top.
    at: vec2<f32>,
    // Its width and height (m).
    size: vec2<f32>,
    // 1: the hinge is on the left, -1: on the right.
    side: f32,
}

// Leaves left and right of a window `ww` wide, or closed in front of it;
// `lu` from the window's middle, `lv` from its sill `sill`.
fn shutter(lu: f32, lv: f32, ww: f32, wh: f32, sill: f32, closed: bool) -> Leaf {
    var l: Leaf;
    l.size = vec2<f32>(ww * 0.5, wh);
    let right = lu > 0.0;
    var x = abs(lu) - ww * 0.5;
    l.side = select(-1.0, 1.0, right);
    if closed {
        x = -x;
        l.side = -l.side;
    }
    l.at = vec2<f32>(x / l.size.x, 1.0 - (lv - sill) / wh);
    return l;
}

// The leaf or the two leaves of a door `w` wide and `h` high.
fn door(lu: f32, lv: f32, w: f32, h: f32) -> Leaf {
    var l: Leaf;
    l.side = 1.0;
    if w < TWO_LEAVES {
        l.size = vec2<f32>(w, h);
        l.at = vec2<f32>(lu / w + 0.5, 1.0 - lv / h);
    } else {
        l.size = vec2<f32>(w * 0.5, h);
        l.side = select(1.0, -1.0, lu > 0.0);
        l.at = vec2<f32>(1.0 - abs(lu) / l.size.x, 1.0 - lv / h);
    }
    return l;
}

// How much of the picture is drawn where a pixel is `px` metres: less where
// the leaf is a few pixels wide, there the plain colour, which is the
// picture's mean.
fn share(l: Leaf, px: f32) -> f32 {
    return smoothstep(5.0, 12.0, l.size.x / max(px, 1e-5));
}

// The size of a picture on its sheet.
fn picture() -> vec2<f32> {
    return 1.0 / vec2<f32>(f32(COLUMNS), f32(ROWS)) - 2.0 * GUTTER;
}

// Where the picture of `cell` has the leaf's place.
fn place(l: Leaf, cell: u32) -> vec2<f32> {
    let corner = vec2<f32>(f32(cell % COLUMNS), f32(cell / COLUMNS))
        / vec2<f32>(f32(COLUMNS), f32(ROWS)) + GUTTER;
    return corner + clamp(l.at, vec2<f32>(0.0), vec2<f32>(1.0)) * picture();
}

// Shares of the sheet per metre along the wall and up it.
fn scale(l: Leaf) -> vec2<f32> {
    return vec2<f32>(l.side, -1.0) * picture() / l.size;
}

struct Look {
    albedo: vec3<f32>,
    // The share of glass and steel.
    bare: f32,
}

// A texel on a leaf of colour `tone`; `bare` is what glass and steel add to
// the picture's mean: the paint makes up for it (twin: `joinery::colour_of`).
fn colour(texel: vec4<f32>, tone: vec3<f32>, bare: f32) -> Look {
    var o: Look;
    let painted = saturate((texel.a - BARE.x) / (BARE.y - BARE.x));
    let paint = max(tone - bare, PAINT_LEAST * tone);
    let own = max(texel.rgb - painted * NEUTRAL, vec3<f32>(0.0)) * min(4.0 * (1.0 - painted), 1.0);
    o.albedo = min((texel.rgb - own) / NEUTRAL * paint, vec3<f32>(1.0)) + own;
    o.bare = 1.0 - painted;
    return o;
}
