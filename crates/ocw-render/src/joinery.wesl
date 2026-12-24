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

// The picture of a leaf at a pixel.
struct Leaf {
    // Where on its sheet.
    place: vec2<f32>,
    // Shares of the sheet per metre along the wall and up it; x is below 0
    // where the hinge is on the right.
    scale: vec2<f32>,
    // How much of the picture is drawn, 0 … 1.
    share: f32,
    // The kind of a door, 0 for a shutter.
    door: u32,
}

// Leaves left and right of a window `ww` wide, or closed in front of it;
// `lu` from the window's middle, `lv` from its storey's floor; a pixel is
// `px` metres.
fn shutter(lu: f32, lv: f32, ww: f32, wh: f32, sill: f32, closed: bool, kind: u32, px: f32) -> Leaf {
    var x = abs(lu) - ww * 0.5;
    var side = select(-1.0, 1.0, lu > 0.0);
    if closed {
        x = -x;
        side = -side;
    }
    let size = vec2<f32>(ww * 0.5, wh);
    return on_sheet(vec2<f32>(x / size.x, 1.0 - (lv - sill) / wh), size, side, kind, 0u, px);
}

// The leaf or the two leaves of a door `w` wide and `h` high.
fn door(lu: f32, lv: f32, w: f32, h: f32, kind: u32, px: f32) -> Leaf {
    let y = 1.0 - lv / h;
    if w < TWO_LEAVES {
        return on_sheet(vec2<f32>(lu / w + 0.5, y), vec2<f32>(w, h), 1.0, kind, kind, px);
    }
    let size = vec2<f32>(w * 0.5, h);
    return on_sheet(vec2<f32>(1.0 - abs(lu) / size.x, y), size, select(1.0, -1.0, lu > 0.0), kind, kind, px);
}

// `at`: 0 … 1 from the hinge and from the top; `size` in metres; `side` 1:
// the hinge is on the left, -1: on the right; the picture is cell `kind` - 1.
fn on_sheet(at: vec2<f32>, size: vec2<f32>, side: f32, kind: u32, door_kind: u32, px: f32) -> Leaf {
    let grid = vec2<f32>(f32(COLUMNS), f32(ROWS));
    let picture = 1.0 / grid - 2.0 * GUTTER;
    let cell = kind - 1u;
    let corner = vec2<f32>(f32(cell % COLUMNS), f32(cell / COLUMNS)) / grid + GUTTER;
    var l: Leaf;
    l.place = corner + clamp(at, vec2<f32>(0.0), vec2<f32>(1.0)) * picture;
    l.scale = vec2<f32>(side, -1.0) * picture / size;
    // Less where the leaf is a few pixels wide: there the plain colour,
    // which is the picture's mean.
    l.share = smoothstep(5.0, 12.0, size.x / max(px, 1e-5));
    l.door = door_kind;
    return l;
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
