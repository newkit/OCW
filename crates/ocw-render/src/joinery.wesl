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

// A recessed window, measured on the wall in metres. The same
// thickness separates the reveal from the sash at every angle.
// The glass fraction applies to reflections and room light too.
struct Window {
    paint: vec3<f32>,
    glass: f32,
    through: f32,
}

const RECESS: f32 = 0.105;
const SASH: f32 = 0.062;
const MULLION: f32 = 0.048;
const PITCH: f32 = 0.84;

fn inside(d: f32, aa: f32) -> f32 {
    return 1.0 - smoothstep(-aa, aa, d);
}

// ray: direction towards the eye in wall axes (along, up, outward).
// p: offset from the centre of the opening in the wall. r: its half size.
fn window(
    p: vec2<f32>, r: vec2<f32>, ray: vec3<f32>, aa: f32, detail: f32,
    paint: vec3<f32>, plaster: vec3<f32>, room: vec3<f32>, day: f32, shop: bool,
) -> Window {
    // Intersect the ray with the glass. Limit the shift near a grazing
    // view, where a pixel can cover most of a window anyway.
    let slope = ray.xy / max(ray.z, 0.22);
    let at = p - RECESS * slope * detail;
    let edge = abs(at) - r;
    let inset = max(edge.x, edge.y);
    let sash = inside(inset, aa);
    var glass = inside(inset + SASH, aa);
    // Keep a narrow single casement, split ordinary windows, and
    // divide larger spans evenly. A shop has high transom lights.
    let count = clamp(floor(2.0 * r.x / PITCH + 0.85), 1.0, 5.0);
    let pitch = 2.0 * r.x / count;
    let mid = abs(fract((at.x + r.x) / pitch + 0.5) - 0.5) * pitch;
    let bar = min(mid, select(2.0, abs(at.y - 0.49 * r.y), shop || r.y > 0.73));
    glass *= 1.0 - detail * inside(bar - MULLION * 0.5, aa);

    // The stone beneath a recessed frame catches light. The lintel
    // and the sides remain in shade.
    let bottom = smoothstep(-0.02, 0.02, -at.y - r.y);
    let reveal = plaster * mix(0.39, 0.96, bottom);
    let head = 1.0 - smoothstep(0.0, 0.22, r.y - at.y);
    let side = 1.0 - smoothstep(0.0, 0.13, r.x - abs(at.x));
    let shade = 1.0 - detail * (0.32 * head + 0.16 * side);
    let frame = mix(reveal, paint * shade, sash);

    // A blind or curtains sit farther into the room. Keep their place
    // in the bay as the viewer moves. Avoid patterns below pixel size.
    let rear = at - 0.19 * slope;
    let blind = inside(r.y * (0.89 - 1.4 * room.y) - rear.y, aa);
    let drape = inside(r.x * (0.49 + 0.5 * room.z) - abs(rear.x), aa);
    var cloth = select(drape, blind, room.x > 0.68);
    cloth *= select(0.0, 1.0, !shop && r.y > 0.45 && room.x > 0.23);
    let folds = select(rear.x, rear.y, room.x > 0.68);
    let pleat = 1.0 + 0.095 * sin(43.0 * folds) * (1.0 - smoothstep(0.02, 0.065, aa));
    let interior = mix(vec3<f32>(0.018, 0.025, 0.035) * (0.65 + room.z),
                       vec3<f32>(0.195, 0.165, 0.126) * pleat, cloth);
    // A high window reflects more of the sky than one seen from
    // above. This is diffuse tint, leaving highlights to the PBR pass.
    let sky = smoothstep(-0.09, 0.34, -ray.y);
    let grazing = 1.0 - clamp(ray.z, 0.0, 1.0);
    let tint = vec3<f32>(0.078, 0.129, 0.18) * (0.10 + 0.78 * sky + 0.54 * grazing * grazing);
    let pane = (interior + tint * day) * shade;
    return Window(mix(frame, pane, glass), glass, 1.0 - 0.58 * cloth * detail);
}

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
